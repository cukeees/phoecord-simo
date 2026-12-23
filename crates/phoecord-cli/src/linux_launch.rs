//! `phoecord launch --channel phoenix` on Linux (task 3.4.3) and macOS (P.89, the same steps with
//! `DYLD_INSERT_LIBRARIES` into PhoeCord's re-signed copy, `phoecord_installer::mac_copy`): Discord Phoenix started with
//! PhoeCord's loader preloaded (`LD_PRELOAD`), the same `PHOECORD_*` variables as the Windows
//! launch, and the proxy in front of it.
//!
//! The client itself (`Client { exe, root }`) is what discovery found (task 3.4.5); this module only
//! starts it. The pieces are plain functions, tested on every OS; `main.rs` calls them on Linux.
//!
//! - **Loader.** `libphoecord_loader.so` where `phoecord_installer::loader::default_source` finds
//!   it (beside the `phoecord` binary, in its `loader` folder, or where the `.deb` / `.rpm` put it).
//! - **Transport.** `auto` and `proxy` are the proxy (`--proxy-server`, `HTTPS_PROXY` and
//!   `ALL_PROXY`); the loader's in-process transport needs the network detours' System V entries
//!   (3.4.4), so `auto` does not pick it yet. `in-process`, asked for explicitly, is passed on as
//!   on Windows and the loader logs that it cannot run it.
//! - **No gate-only.** Linux Phoenix has no access screen to pass, so every start is a full one;
//!   `PHOECORD_GATE_ONLY` inherited from a Windows-style restart is removed from the client's
//!   environment.
//! - **Process.** Started from its install folder; the `Child` is kept so `launch` can wait for
//!   it ([`wait_exit`]); a process that is not our child (a restart's `--after-exit`) is waited
//!   for through `/proc`.

use anyhow::{Context, Result};
use phoecord_installer::phoenix::{Choice, Injected, Why};
use phoecord_loader::choice::{ENV_GATE_ONLY, ENV_LAUNCHER, Mode};
use phoecord_proxy::config::PhoenixTransport;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// The transport of a full Linux start: `None` when in-process was asked for and there is no
/// loader to run it.
pub fn mode(requested: PhoenixTransport, has_loader: bool) -> Option<Mode> {
    match requested {
        PhoenixTransport::InProcess if !has_loader => None,
        PhoenixTransport::InProcess => Some(Mode::InProcess),
        PhoenixTransport::Proxy | PhoenixTransport::Auto => Some(Mode::Proxy),
    }
}

/// The start of a full launch: [`phoecord_installer::phoenix::injected`]'s variables
/// (`PHOECORD_TRANSPORT`, the proxy's address in `--proxy-server` and `HTTPS_PROXY`, or the check
/// cache in-process), with `ALL_PROXY` on top for clients that only read that one.
pub fn full(
    client: &phoecord_installer::discover::Client,
    mode: Mode,
    loader: &Path,
    proxy: Option<&str>,
    cache: &Path,
    also: &[PathBuf],
) -> Option<Injected> {
    let choice = Choice {
        mode,
        why: Why::Forced,
        missing: Vec::new(),
        loader: Some(loader.to_path_buf()),
        signatures_hash: None,
        cache_error: None,
    };
    let mut s = phoecord_installer::phoenix::injected(client, &choice, proxy, cache, also)?;
    if let (Mode::Proxy, Some(addr)) = (mode, proxy) {
        for k in ["ALL_PROXY", "all_proxy"] {
            s.env.push((k.to_string(), format!("http://{addr}")));
        }
    }
    Some(s)
}

/// `LD_PRELOAD` for a start: PhoeCord's loader first, then the user's other libraries, then what
/// the variable already held (colon or space separated, as `ld.so` reads it).
pub fn preload(dll: &Path, also: &[PathBuf], existing: Option<&str>) -> String {
    let mut parts: Vec<String> = std::iter::once(dll)
        .chain(also.iter().map(PathBuf::as_path))
        .map(|p| p.display().to_string())
        .collect();
    for p in existing
        .unwrap_or("")
        .split([':', ' '])
        .filter(|p| !p.is_empty())
    {
        if !parts.iter().any(|q| q == p) {
            parts.push(p.to_string());
        }
    }
    parts.join(":")
}

/// `loader` by a path `LD_PRELOAD` can hold. The linker splits the variable at spaces and colons and
/// has no way to quote one, so a PhoeCord unpacked in "My programs" would start Discord without
/// its loader: such a loader is preloaded through a link in `data`, made anew each time. The path
/// itself when the link cannot be made or the data folder has such a name too.
#[cfg(target_os = "linux")]
pub fn preloadable(loader: &Path, data: &Path) -> PathBuf {
    let splits = |p: &Path| p.to_string_lossy().contains([' ', ':']);
    if !splits(loader) {
        return loader.to_path_buf();
    }
    let link = data.join(phoecord_installer::loader::PRELOAD_LINK);
    let made = if splits(data) {
        Err(std::io::Error::other("the data folder has one too"))
    } else {
        // Renamed over the old one: another start may be reading it.
        let new = link.with_extension(format!("{}.new", std::process::id()));
        std::os::unix::fs::symlink(loader, &new).and_then(|()| std::fs::rename(&new, &link))
    };
    match made {
        Ok(()) => link,
        Err(e) => {
            tracing::warn!(
                "Discord will start without plugins: LD_PRELOAD cannot hold {} (a space or a \
                 colon in it): {e}",
                loader.display()
            );
            loader.to_path_buf()
        }
    }
}

/// The folder the client starts in: its install folder (`phoenix-x.y.z`), the parent of `bin` for
/// the ELF itself.
pub fn work_dir(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?;
    match (dir.file_name(), dir.parent()) {
        (Some(n), Some(up)) if n == "bin" => Some(up.to_path_buf()),
        _ => Some(dir.to_path_buf()),
    }
}

/// The variable that names the certificates Phoenix trusts instead of the system's
/// (`rustls-native-certs`, under its `rustls-platform-verifier`).
#[cfg(target_os = "linux")]
pub const CERT_FILE_VAR: &str = "SSL_CERT_FILE";

/// The variable the dynamic linker reads the libraries to insert from: `LD_PRELOAD` on Linux,
/// `DYLD_INSERT_LIBRARIES` on macOS (colon-separated there).
pub const PRELOAD_VAR: &str = if cfg!(target_os = "macos") {
    "DYLD_INSERT_LIBRARIES"
} else {
    "LD_PRELOAD"
};

/// The command for `s`: its exe, arguments and variables, `LD_PRELOAD`, and where the settings
/// page's "Restart Discord" finds this program again ([`ENV_LAUNCHER`]).
pub fn command(
    s: &Injected,
    existing_preload: Option<&str>,
    launcher: Option<&Path>,
) -> std::process::Command {
    let mut c = std::process::Command::new(&s.exe);
    c.args(&s.args);
    c.envs(s.env.iter().map(|(k, v)| (k, v)));
    c.env(PRELOAD_VAR, preload(&s.dll, &s.also, existing_preload));
    c.env_remove(ENV_GATE_ONLY);
    if let Some(l) = launcher {
        c.env(ENV_LAUNCHER, l);
    }
    if let Some(d) = work_dir(&s.exe) {
        c.current_dir(d);
    }
    c
}

/// Bakes `s`'s variables into the copy's bundle as `LSEnvironment` (`mac_copy::bake_run_env`), so a
/// relaunch through LaunchServices (Phoenix's Cmd+R / "Restart Discord") carries the loader and the
/// proxy and does not fall to "No Access". The same set [`command`] applies: `s.env`, the loader in
/// [`PRELOAD_VAR`], and the launcher. Best-effort — a failure is logged, never fatal.
#[cfg(target_os = "macos")]
fn bake_macos_restart_env(s: &Injected, existing: Option<&str>, launcher: Option<&Path>) {
    let Some(bundle) = phoecord_installer::mac_copy::bundle_of(&s.exe) else {
        return;
    };
    let mut vars: Vec<(String, String)> = s.env.clone();
    vars.push((PRELOAD_VAR.to_string(), preload(&s.dll, &s.also, existing)));
    if let Some(l) = launcher.and_then(Path::to_str) {
        vars.push((ENV_LAUNCHER.to_string(), l.to_string()));
    }
    if let Err(e) = phoecord_installer::mac_copy::bake_run_env(&bundle, &vars) {
        eprintln!("phoecord: could not prepare the copy for Cmd+R restart: {e:#}");
    }
}

/// macOS: starts the copy in `s.exe` with `open -n`. The loader and the proxy variables travel in
/// the bundle's `LSEnvironment` ([`bake_macos_restart_env`]), the arguments through `--args`.
/// Returns the new process id (found by its executable's path), or `None` when `open` fails or the
/// process never shows up, so the caller falls back to a direct start.
#[cfg(target_os = "macos")]
fn open_through_launch_services(s: &Injected) -> Option<u32> {
    let bundle = phoecord_installer::mac_copy::bundle_of(&s.exe)?;
    let exe = s.exe.to_string_lossy().into_owned();
    let before = pids_of(&exe);
    let status = std::process::Command::new("/usr/bin/open")
        .arg("-n")
        .arg(&bundle)
        .arg("--args")
        .args(&s.args)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    for _ in 0..100 {
        if let Some(pid) = pids_of(&exe).into_iter().find(|p| !before.contains(p)) {
            return Some(pid);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

/// The ids of the processes whose command line holds `exe` (macOS).
#[cfg(target_os = "macos")]
fn pids_of(exe: &str) -> Vec<u32> {
    let out = std::process::Command::new("/usr/bin/pgrep")
        .args(["-f", "--", exe])
        .output();
    out.map(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| l.trim().parse().ok())
            .collect()
    })
    .unwrap_or_default()
}

/// The clients this process started, so [`wait_exit`] can reap them.
fn children() -> &'static Mutex<HashMap<u32, std::process::Child>> {
    static C: std::sync::OnceLock<Mutex<HashMap<u32, std::process::Child>>> =
        std::sync::OnceLock::new();
    C.get_or_init(Default::default)
}

/// Starts `s` with the loader preloaded; returns the process id.
pub fn spawn(s: &Injected) -> Result<u32> {
    let launcher = std::env::current_exe().ok();
    let existing = std::env::var(PRELOAD_VAR).ok();
    // macOS: bake the same variables into the copy's bundle so Phoenix's own restart (Cmd+R, which
    // reopens the bundle through LaunchServices and does not inherit this process's environment)
    // brings the loader back instead of falling to "No Access" (P.89). Best-effort: a failure here
    // only costs the restart's loader, not the launch.
    #[cfg(target_os = "macos")]
    {
        bake_macos_restart_env(s, existing.as_deref(), launcher.as_deref());
        // Through LaunchServices, so the copy is its own responsible process: a child of
        // PhoeCord.app would make macOS ask for permissions in PhoeCord's name (Input Monitoring)
        // and deny its reads of Discord's data folder ("No Access" at start).
        if let Some(pid) = open_through_launch_services(s) {
            return Ok(pid);
        }
    }
    let child = command(s, existing.as_deref(), launcher.as_deref())
        .spawn()
        .with_context(|| format!("starting {}", s.exe.display()))?;
    let pid = child.id();
    if let Ok(mut c) = children().lock() {
        c.insert(pid, child);
    }
    Ok(pid)
}

/// Blocks until the process `pid` ends; its exit code when it was started by [`spawn`] (a
/// signal's end is `128 + signal`, as a shell says it), else 0 once it is gone.
pub fn wait_exit(pid: u32) -> Result<u32> {
    let child = children().lock().ok().and_then(|mut c| c.remove(&pid));
    if let Some(mut child) = child {
        let status = child
            .wait()
            .with_context(|| format!("waiting for process {pid}"))?;
        use std::os::unix::process::ExitStatusExt;
        let code = status
            .code()
            .or_else(|| status.signal().map(|s| 128 + s))
            .unwrap_or(0);
        return Ok(u32::try_from(code).unwrap_or(0));
    }
    while running(pid) {
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(0)
}

/// Whether the process `pid` (not our child) still runs: through `/proc` on Linux, `ps` on macOS.
fn running(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        let proc = PathBuf::from(format!("/proc/{pid}"));
        return proc.exists() && !is_zombie(&proc);
    }
    std::process::Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .is_ok_and(|o| {
            let stat = String::from_utf8_lossy(&o.stdout);
            o.status.success() && !stat.trim().is_empty() && !stat.trim().starts_with('Z')
        })
}

/// A process that has ended but was not reaped yet (`Z` in `/proc/<pid>/stat`).
fn is_zombie(proc: &Path) -> bool {
    std::fs::read_to_string(proc.join("stat"))
        .ok()
        .and_then(|s| {
            s.rsplit_once(')')
                .map(|(_, r)| r.trim_start().starts_with('Z'))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_installer::Channel;
    use phoecord_installer::discover::{Client, Source};

    fn client() -> Client {
        Client {
            channel: Channel::Phoenix,
            source: Source::Native,
            root: PathBuf::from("/home/u/.config/discord/phoenix-2.0.101321"),
            exe: PathBuf::from("/home/u/.config/discord/phoenix-2.0.101321/Discord"),
            version: Some("2.0.101321".into()),
        }
    }

    #[test]
    fn auto_is_the_proxy_on_linux() {
        assert_eq!(mode(PhoenixTransport::Auto, true), Some(Mode::Proxy));
        assert_eq!(mode(PhoenixTransport::Proxy, true), Some(Mode::Proxy));
        assert_eq!(
            mode(PhoenixTransport::InProcess, true),
            Some(Mode::InProcess)
        );
        assert_eq!(mode(PhoenixTransport::InProcess, false), None);
    }

    #[test]
    fn a_proxy_start_gets_the_windows_variables_and_all_proxy() {
        let so = Path::new("/opt/phoecord/loader/libphoecord_loader.so");
        let s = full(
            &client(),
            Mode::Proxy,
            so,
            Some("127.0.0.1:8080"),
            Path::new("/data/phoenix-check.json"),
            &[],
        )
        .unwrap();
        let env: HashMap<_, _> = s.env.iter().cloned().collect();
        assert_eq!(
            env.get("PHOECORD_TRANSPORT").map(String::as_str),
            Some("proxy")
        );
        assert_eq!(
            env.get("HTTPS_PROXY").map(String::as_str),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            env.get("ALL_PROXY").map(String::as_str),
            Some("http://127.0.0.1:8080")
        );
        assert!(
            s.args
                .contains(&"--proxy-server=http://127.0.0.1:8080".to_string())
        );
        assert_eq!(s.dll, so);
        let inproc = full(
            &client(),
            Mode::InProcess,
            so,
            None,
            Path::new("/c.json"),
            &[],
        )
        .unwrap();
        let env: HashMap<_, _> = inproc.env.iter().cloned().collect();
        assert_eq!(
            env.get("PHOECORD_TRANSPORT").map(String::as_str),
            Some("in-process")
        );
        assert_eq!(
            env.get("PHOECORD_CHECK_CACHE").map(String::as_str),
            Some("/c.json")
        );
        assert!(!env.contains_key("ALL_PROXY"));
    }

    #[test]
    fn ld_preload_puts_phoecord_first_and_keeps_the_rest() {
        let so = Path::new("/a/libphoecord_loader.so");
        assert_eq!(preload(so, &[], None), "/a/libphoecord_loader.so");
        assert_eq!(
            preload(
                so,
                &[PathBuf::from("/b/mod.so")],
                Some("/c/x.so /d/y.so:/a/libphoecord_loader.so")
            ),
            "/a/libphoecord_loader.so:/b/mod.so:/c/x.so:/d/y.so"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_loader_in_a_folder_with_a_space_is_preloaded_through_a_link() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("My programs");
        std::fs::create_dir(&dir).unwrap();
        let so = dir.join("libphoecord_loader.so");
        std::fs::write(&so, b"so").unwrap();
        for _ in 0..2 {
            let path = preloadable(&so, t.path());
            assert!(!path.to_str().unwrap().contains(' '));
            assert_eq!(std::fs::read(&path).unwrap(), b"so");
        }
        assert_eq!(
            preloadable(Path::new("/a/l.so"), t.path()),
            Path::new("/a/l.so")
        );
        assert_eq!(preloadable(&so, &dir), so, "no path without a space");
    }

    #[test]
    fn the_client_starts_in_its_install_folder() {
        assert_eq!(
            work_dir(Path::new("/p/phoenix-2.0.1/bin/discord-phoenix")),
            Some(PathBuf::from("/p/phoenix-2.0.1"))
        );
        assert_eq!(
            work_dir(Path::new("/p/phoenix-2.0.1/Discord")),
            Some(PathBuf::from("/p/phoenix-2.0.1"))
        );
        let s = full(
            &client(),
            Mode::Proxy,
            Path::new("/a/l.so"),
            Some("127.0.0.1:1"),
            Path::new("/c"),
            &[],
        )
        .unwrap();
        let c = command(&s, Some("/x.so"), Some(Path::new("/usr/bin/phoecord")));
        let envs: HashMap<String, Option<String>> = c
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_str()?.into(),
                    v.and_then(|v| v.to_str()).map(Into::into),
                ))
            })
            .collect();
        assert_eq!(envs[PRELOAD_VAR].as_deref(), Some("/a/l.so:/x.so"));
        assert_eq!(envs[ENV_LAUNCHER].as_deref(), Some("/usr/bin/phoecord"));
        assert_eq!(envs[ENV_GATE_ONLY], None, "removed: no gate-only on Linux");
        assert_eq!(
            c.get_current_dir(),
            Some(Path::new("/home/u/.config/discord/phoenix-2.0.101321"))
        );
    }
}
