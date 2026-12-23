//! Follows the client folder a `launch` started (Windows), and the other clients its proxy serves.
//!
//! Phoenix's launcher can start another Discord process and exit at once (the updater pattern):
//! the process PhoeCord spawned is gone, yet Discord runs on. The launch then keeps serving, and
//! must stop when the last Discord process of *that folder* ends, or its proxy and its portable
//! cleanup (CA, `%LOCALAPPDATA%\DiscordPhoenix`) would never end. Only processes whose executable
//! lies under the launched folder count; a Discord of another folder (the installed one) is none
//! of this launch's business.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often the process list is read.
pub const POLL: Duration = Duration::from_secs(2);

/// How long no process may be seen before the launch stops: an update restart closes Discord and
/// starts it again within a few seconds.
pub const GRACE: Duration = Duration::from_secs(10);

/// A path in the form used to compare: Win32 separators, no `\\?\`, no trailing separator,
/// lower case (Windows paths do not differ by case).
fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_lowercase()
}

/// Whether the executable `image` lies inside `dir`.
pub fn is_inside(image: &Path, dir: &Path) -> bool {
    let dir = norm(dir);
    if dir.is_empty() {
        return false;
    }
    norm(image).starts_with(&format!("{dir}\\"))
}

/// Whether any of `images` (the executables of all running processes) lies inside `dir`.
pub fn any_inside(images: &[PathBuf], dir: &Path) -> bool {
    images.iter().any(|i| is_inside(i, dir))
}

/// What to do after a look at the process list.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Keep,
    Stop,
}

/// Decides from a series of looks: stop once no process of the folder has been seen for
/// [`GRACE`]. Time is the caller's clock (time since the first look), so tests need no waiting.
#[derive(Debug, Default)]
pub struct Tracker {
    /// When a process was last seen (or the first look, if none yet).
    last_seen: Option<Duration>,
}

impl Tracker {
    /// `now` is the time since the first look; `alive` is whether a process of the folder ran.
    pub fn look(&mut self, now: Duration, alive: bool) -> Verdict {
        if alive {
            self.last_seen = Some(now);
            return Verdict::Keep;
        }
        let since = *self.last_seen.get_or_insert(now);
        if now.saturating_sub(since) > GRACE {
            Verdict::Stop
        } else {
            Verdict::Keep
        }
    }
}

/// The executables of all running processes; `None` where this cannot be read (not Windows, or
/// the snapshot failed), then the launch keeps serving until Ctrl+C as before.
#[cfg(windows)]
pub fn running_images() -> Option<Vec<PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    // SAFETY: plain calls; every handle is checked and closed exactly once, and the entry struct
    // is zeroed with its size set before the first call, as the API requires.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut out = Vec::new();
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        while ok != 0 {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
            if !h.is_null() {
                let mut buf = [0u16; 1024];
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 {
                    out.push(PathBuf::from(std::ffi::OsString::from_wide(
                        &buf[..len as usize],
                    )));
                }
                CloseHandle(h);
            }
            ok = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
        Some(out)
    }
}

#[cfg(not(windows))]
pub fn running_images() -> Option<Vec<PathBuf>> {
    None
}

/// Resolves once no process of `dir` has run for [`GRACE`]. Never resolves when the process list
/// cannot be read (so the launch serves until Ctrl+C, as before).
pub async fn gone(dir: PathBuf) {
    let start = std::time::Instant::now();
    let mut tracker = Tracker::default();
    loop {
        let d = dir.clone();
        let images = tokio::task::spawn_blocking(running_images)
            .await
            .ok()
            .flatten();
        let Some(images) = images else {
            std::future::pending::<()>().await;
            return;
        };
        if tracker.look(start.elapsed(), any_inside(&images, &d)) == Verdict::Stop {
            return;
        }
        tokio::time::sleep(POLL).await;
    }
}

/// How long the connections of a client that just ended may take to close.
const SETTLE: Duration = Duration::from_secs(1);

/// How long nobody may use the proxy, once another client did, before it stops: a client that is
/// restarted, or started just now, needs a while until it connects.
const OTHERS_GRACE: Duration = Duration::from_secs(30);

/// Resolves when the proxy of a launch whose own client is gone has nobody left to serve. With no
/// other client that is at once. `gateways` counts the open gateway connections and `loaders` the
/// connected loaders; with `others_only` the second leaves the own client out (its process is
/// known), else it only counts once another client was seen, since the proxy hears late that a
/// loader is gone.
pub async fn others_gone(
    gateways: impl Fn() -> usize,
    loaders: impl Fn() -> usize,
    others_only: bool,
) {
    let ended = tokio::time::Instant::now();
    while gateways() > 0 || (others_only && loaders() > 0) {
        if ended.elapsed() < SETTLE {
            tokio::time::sleep(Duration::from_millis(50)).await;
            continue;
        }
        tracing::info!("another Discord uses this proxy: it goes on until that one is closed too");
        let mut seen = tokio::time::Instant::now();
        while seen.elapsed() < OTHERS_GRACE {
            tokio::time::sleep(POLL).await;
            if gateways() + loaders() > 0 {
                seen = tokio::time::Instant::now();
            }
        }
        tracing::info!("no Discord uses this proxy any more; stopping");
        return;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long [`others_gone`] takes when the gateway count is `gateways(seconds)` and the
    /// loader count `loaders(seconds)`.
    async fn stops_after(
        gateways: impl Fn(u64) -> usize,
        loaders: impl Fn(u64) -> usize,
    ) -> Duration {
        let start = tokio::time::Instant::now();
        let at = || start.elapsed().as_secs();
        others_gone(|| gateways(at()), || loaders(at()), false).await;
        start.elapsed()
    }

    #[tokio::test(start_paused = true)]
    async fn the_only_client_gone_stops_the_proxy_at_once() {
        // Its loader is still counted for a while.
        assert_eq!(stops_after(|_| 0, |_| 3).await, Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_closes_in_a_moment_is_no_other_client() {
        let start = tokio::time::Instant::now();
        let open = || usize::from(start.elapsed() < Duration::from_millis(300));
        others_gone(open, || 1, false).await;
        assert!(start.elapsed() < SETTLE);
    }

    #[tokio::test(start_paused = true)]
    async fn another_client_keeps_it_and_the_last_one_ends_it() {
        let took = stops_after(|s| usize::from(s < 600), |_| 0).await;
        let after = took - Duration::from_secs(600);
        assert!(
            after >= OTHERS_GRACE - POLL && after <= OTHERS_GRACE + 2 * POLL,
            "{took:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn another_client_not_signed_in_yet_counts_by_its_loader() {
        let start = tokio::time::Instant::now();
        let loaders = || usize::from(start.elapsed() < Duration::from_secs(300));
        others_gone(|| 0, loaders, true).await;
        assert!(start.elapsed() >= Duration::from_secs(300));
    }

    #[tokio::test(start_paused = true)]
    async fn a_reconnect_or_a_restart_of_the_other_client_is_waited_for() {
        // Away from 100 to 120 s; back with its loader first, then its gateway, until 200 s.
        let gateways = |s| usize::from(s < 100 || (130..200).contains(&s));
        let loaders = |s| usize::from((120..200).contains(&s));
        assert!(stops_after(gateways, loaders).await >= Duration::from_secs(200));
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn only_processes_under_the_launched_folder_count() {
        let dir = p(r"C:\P\phoenix\DiscordPhoenix\app");
        let imgs = vec![
            p(r"C:\Windows\explorer.exe"),
            p(r"C:\Users\x\AppData\Local\DiscordPhoenix\app\Discord.exe"),
            p(r"C:\P\phoenix\DiscordPhoenix\app-2\Discord.exe"),
            p(r"C:\P\phoenix\DiscordPhoenix\app"),
        ];
        assert!(!any_inside(&imgs, &dir));
        let mut imgs = imgs;
        imgs.push(p(r"c:\p\PHOENIX\discordphoenix\app\1.2.3\discord.EXE"));
        assert!(any_inside(&imgs, &dir));
    }

    #[test]
    fn separators_prefix_and_trailing_slash_do_not_matter() {
        let dir = p(r"\\?\C:\P\app\");
        assert!(is_inside(&p("C:/P/app/Discord.exe"), &dir));
        assert!(!is_inside(&p("C:/P/app/Discord.exe"), &p("")));
    }

    #[test]
    fn keeps_while_a_process_runs_and_stops_after_the_grace() {
        let mut t = Tracker::default();
        let s = Duration::from_secs;
        assert_eq!(t.look(s(0), false), Verdict::Keep);
        assert_eq!(t.look(s(2), true), Verdict::Keep);
        assert_eq!(t.look(s(60), true), Verdict::Keep);
        assert_eq!(t.look(s(62), false), Verdict::Keep);
        assert_eq!(t.look(s(70), false), Verdict::Keep);
        assert_eq!(t.look(s(72), false), Verdict::Stop);
    }

    #[test]
    fn an_update_restart_inside_the_grace_keeps_serving() {
        let mut t = Tracker::default();
        let s = Duration::from_secs;
        assert_eq!(t.look(s(0), true), Verdict::Keep);
        assert_eq!(t.look(s(2), false), Verdict::Keep);
        assert_eq!(t.look(s(8), false), Verdict::Keep);
        assert_eq!(t.look(s(10), true), Verdict::Keep);
        // The clock starts over from the last sighting.
        assert_eq!(t.look(s(12), false), Verdict::Keep);
        assert_eq!(t.look(s(20), false), Verdict::Keep);
        assert_eq!(t.look(s(22), false), Verdict::Stop);
    }

    #[test]
    fn never_seen_at_all_stops_after_the_grace_from_the_first_look() {
        let mut t = Tracker::default();
        let s = Duration::from_secs;
        assert_eq!(t.look(s(0), false), Verdict::Keep);
        assert_eq!(t.look(s(9), false), Verdict::Keep);
        assert_eq!(t.look(s(10), false), Verdict::Keep);
        assert_eq!(t.look(s(12), false), Verdict::Stop);
    }
}
