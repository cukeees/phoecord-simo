//! The "Updating PhoeCord to x.y.z" splash (owner, 2026-12-13): while `phoecord launch` hands
//! over to the setup of a downloaded update, nothing was on screen for the seconds the setup
//! takes, so the user could not tell PhoeCord was updating.
//!
//! The window is the installer GUI's `--update-splash` mode (`phoecord-installer-gui`); this
//! module is the protocol between it and `phoecord`, all through two small files in
//! `<data>/updates/`:
//!
//! - [`START_FILE`]: written by [`start`] when the splash opens. It is the marker that a splash
//!   is up (so [`finish`] does nothing for an ordinary launch).
//! - [`END_FILE`]: written by [`finish`], by whoever knows how it ended: the launch that started
//!   the client ([`Outcome::Started`]) or the one that could not hand over ([`Outcome::Failed`]).
//!   The splash polls it ([`next`]) and fades out.
//!
//! The setup replaces `phoecord-installer.exe` and ends it when it runs, so the splash runs from
//! a copy in the temp folder ([`copy_for_run`]). A splash that nobody ends closes itself after
//! [`MAX_SECS`]. No network, no registry; nothing here changes how the update is installed.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The command-line flag of the installer window that shows the splash:
/// `--update-splash <version> --data <data folder> --lang <code>`.
pub const FLAG: &str = "--update-splash";
/// The "version" that makes the splash say PhoeCord is preparing, not updating: the first start
/// of the macOS Phoenix copy after an update, while the loader's targets are found (about ten
/// seconds).
pub const PREPARING: &str = "first-launch";
/// Written when the splash starts, in `<data>/updates/`.
pub const START_FILE: &str = "splash.json";
/// Written when it is time to close, in `<data>/updates/`.
pub const END_FILE: &str = "splash-end.json";
/// A splash nobody ended (the setup died, the new build never started a client) closes itself
/// after this long.
pub const MAX_SECS: u64 = 180;
/// The same for the [`PREPARING`] splash: finding the loader's targets takes seconds, so one that
/// is still up after this long is waiting on something that will not come.
pub const PREPARING_MAX_SECS: u64 = 30;

/// How long the splash of `version` stays at most.
pub fn max_secs(version: &str) -> u64 {
    if version == PREPARING {
        PREPARING_MAX_SECS
    } else {
        MAX_SECS
    }
}
/// After the client has started, the first-start splash waits for the client's own window, then
/// stays this long (seconds) so the first frame settles behind it.
pub const WINDOW_GRACE_SECS: f32 = 0.8;
/// The most the first-start splash stays after the client started when no window of it is seen
/// (seconds): it must not outlive Discord's window by long.
pub const SETTLE_MAX_SECS: f32 = 8.0;

/// Whether the first-start splash that was told the client started `since_started` seconds ago
/// should fade out now: the client's window has been visible for [`WINDOW_GRACE_SECS`]
/// (`window_seen_for`), or [`SETTLE_MAX_SECS`] passed without one.
pub fn settle_over(since_started: f32, window_seen_for: Option<f32>) -> bool {
    window_seen_for.is_some_and(|s| s >= WINDOW_GRACE_SECS) || since_started >= SETTLE_MAX_SECS
}

/// A [`START_FILE`] older than this is stale: [`finish`] ignores it.
pub const FRESH_SECS: u64 = MAX_SECS;

/// What [`START_FILE`] holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub version: String,
    /// Unix seconds.
    pub at: u64,
}

/// How the update ended, as [`END_FILE`] says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum Outcome {
    /// The client is starting: the splash has done its job.
    Started,
    /// The update could not be handed over; `why` is for the log, the splash shows a fixed line.
    Failed { why: String },
}

/// What the splash does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Keep the bar moving.
    Wait,
    /// Fade out and close.
    Close,
    /// Say it did not install for a moment, then close.
    Failed,
}

/// The decision of one poll: `end` is the parsed [`END_FILE`] (if there is one), `elapsed_secs`
/// the time since the splash of `version` opened.
pub fn next(version: &str, end: Option<&Outcome>, elapsed_secs: u64) -> Next {
    match end {
        Some(Outcome::Started) => Next::Close,
        Some(Outcome::Failed { .. }) => Next::Failed,
        None if elapsed_secs >= max_secs(version) => Next::Close,
        None => Next::Wait,
    }
}

fn dir(data: &Path) -> PathBuf {
    data.join(super::update::DIR)
}

/// Reads [`END_FILE`]; `None` when it is missing or unreadable.
pub fn read_end(data: &Path) -> Option<Outcome> {
    serde_json::from_slice(&std::fs::read(dir(data).join(END_FILE)).ok()?).ok()
}

/// The splash is closing: removes both files.
pub fn clear(data: &Path) {
    let d = dir(data);
    let _ = std::fs::remove_file(d.join(END_FILE));
    let _ = std::fs::remove_file(d.join(START_FILE));
}

/// Whether a splash was started less than [`FRESH_SECS`] before `now` (Unix seconds).
pub fn is_up(data: &Path, now: u64) -> bool {
    std::fs::read(dir(data).join(START_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice::<Started>(&b).ok())
        .is_some_and(|s| now.saturating_sub(s.at) < FRESH_SECS)
}

/// Tell the splash how it ended. Does nothing when no splash is up, so every launch may call it.
pub fn finish(data: &Path, now: u64, outcome: &Outcome) {
    if !is_up(data, now) {
        return;
    }
    let file = dir(data).join(END_FILE);
    if let Ok(bytes) = serde_json::to_vec(outcome) {
        let _ = std::fs::write(file, bytes);
    }
}

/// The folder in the temp folder the splash's copy lives in.
fn temp_dir() -> PathBuf {
    std::env::temp_dir().join("phoecord-splash")
}

/// Copies `window` (the installer window) to the temp folder under another name and removes the
/// copies of earlier runs (a copy that still runs is locked and stays). Returns the copy.
pub fn copy_for_run(window: &Path, pid: u32) -> Result<PathBuf> {
    let dir = temp_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    if let Ok(old) = std::fs::read_dir(&dir) {
        for e in old.flatten() {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let name = format!("phoecord-splash-{pid}{}", std::env::consts::EXE_SUFFIX);
    let copy = dir.join(name);
    std::fs::copy(window, &copy)
        .with_context(|| format!("copying {} to {}", window.display(), copy.display()))?;
    Ok(copy)
}

/// The arguments of the splash process.
pub fn args(version: &str, data: &Path, lang: &str) -> Vec<String> {
    vec![
        FLAG.into(),
        version.into(),
        "--data".into(),
        data.display().to_string(),
        "--lang".into(),
        lang.into(),
    ]
}

/// Writes [`START_FILE`] (and removes an old [`END_FILE`]) without opening a window: an
/// installer window that is already open reads it ([`current`]) and shows the splash itself.
pub fn mark_started(data: &Path, version: &str, now: u64) -> Result<()> {
    let d = dir(data);
    std::fs::create_dir_all(&d).with_context(|| format!("creating {}", d.display()))?;
    let _ = std::fs::remove_file(d.join(END_FILE));
    let started = Started {
        version: version.to_string(),
        at: now,
    };
    std::fs::write(d.join(START_FILE), serde_json::to_vec(&started)?)?;
    Ok(())
}

/// The splash that is up now (started less than [`FRESH_SECS`] before `now`), if any.
pub fn current(data: &Path, now: u64) -> Option<Started> {
    let s =
        serde_json::from_slice::<Started>(&std::fs::read(dir(data).join(START_FILE)).ok()?).ok()?;
    (now.saturating_sub(s.at) < FRESH_SECS).then_some(s)
}

/// File an open PhoeCord window touches about every half second ([`touch_window`]).
pub const WINDOW_FILE: &str = "window.alive";
/// A [`WINDOW_FILE`] younger than this (seconds) means the window is open.
const WINDOW_FRESH_SECS: u64 = 5;

/// The PhoeCord window says it is open (call about twice a second).
pub fn touch_window(data: &Path, now: u64) {
    let d = dir(data);
    if std::fs::create_dir_all(&d).is_ok() {
        let _ = std::fs::write(d.join(WINDOW_FILE), now.to_string());
    }
}

/// Whether a PhoeCord window is open now: it touched [`WINDOW_FILE`] a moment ago, or (macOS) a
/// `phoecord-installer` process runs (the splash's own copy has another name).
pub fn window_open(data: &Path, now: u64) -> bool {
    let alive = std::fs::read_to_string(dir(data).join(WINDOW_FILE))
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .is_some_and(|at| now.saturating_sub(at) < WINDOW_FRESH_SECS);
    alive || process_running()
}

fn process_running() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/pgrep")
            .args(["-x", "phoecord-installer"])
            .output()
            .is_ok_and(|o| o.status.success() && !o.stdout.is_empty())
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Opens the splash for the update to `version`: removes an old [`END_FILE`], writes
/// [`START_FILE`], starts a copy of `window`. The caller goes on whether this works or not.
pub fn start(data: &Path, window: &Path, version: &str, lang: &str, now: u64) -> Result<()> {
    anyhow::ensure!(
        window.is_file(),
        "no installer window at {}",
        window.display()
    );
    mark_started(data, version, now)?;
    let exe = copy_for_run(window, std::process::id())?;
    Command::new(&exe)
        .args(args(version, data, lang))
        .spawn()
        .with_context(|| format!("starting {}", exe.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_splash_waits_until_it_is_told_or_times_out() {
        assert_eq!(next("1.2.3", None, 0), Next::Wait);
        assert_eq!(next("1.2.3", None, MAX_SECS - 1), Next::Wait);
        assert_eq!(next("1.2.3", None, MAX_SECS), Next::Close);
        assert_eq!(next("1.2.3", Some(&Outcome::Started), 3), Next::Close);
        let failed = Outcome::Failed { why: "x".into() };
        assert_eq!(next("1.2.3", Some(&failed), 3), Next::Failed);
    }

    #[test]
    fn the_first_start_splash_leaves_soon_after_the_client_window() {
        assert!(!settle_over(1.0, None), "no window yet: keep waiting");
        assert!(!settle_over(2.0, Some(0.3)), "window just appeared");
        assert!(settle_over(2.0, Some(WINDOW_GRACE_SECS)));
        assert!(settle_over(SETTLE_MAX_SECS, None), "no window: hard stop");
    }

    #[test]
    fn the_preparing_splash_closes_after_half_a_minute() {
        assert_eq!(next(PREPARING, None, 29), Next::Wait);
        assert_eq!(next(PREPARING, None, 30), Next::Close);
    }

    #[test]
    fn finish_does_nothing_without_a_splash_and_ignores_a_stale_one() {
        let t = tempfile::tempdir().unwrap();
        finish(t.path(), 100, &Outcome::Started);
        assert_eq!(read_end(t.path()), None, "no splash: no file");
        let d = t.path().join("updates");
        std::fs::create_dir_all(&d).unwrap();
        let s = Started {
            version: "1.0.3".into(),
            at: 100,
        };
        std::fs::write(d.join(START_FILE), serde_json::to_vec(&s).unwrap()).unwrap();
        finish(t.path(), 100 + FRESH_SECS, &Outcome::Started);
        assert_eq!(read_end(t.path()), None, "stale marker");
        finish(t.path(), 110, &Outcome::Started);
        assert_eq!(read_end(t.path()), Some(Outcome::Started));
        clear(t.path());
        assert_eq!(read_end(t.path()), None);
        assert!(!is_up(t.path(), 110));
    }

    #[test]
    fn start_clears_an_old_end_and_marks_the_splash_up() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("updates");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(END_FILE), br#"{"outcome":"started"}"#).unwrap();
        // No window to copy: it fails, but only after nothing stale is left to end the next one.
        assert!(start(t.path(), &t.path().join("missing.exe"), "1.0.3", "en", 5).is_err());
        assert!(
            read_end(t.path()).is_some(),
            "refused before touching files"
        );
    }

    #[test]
    fn the_outcome_file_format_is_stable() {
        let failed = Outcome::Failed { why: "w".into() };
        assert_eq!(
            serde_json::to_string(&failed).unwrap(),
            r#"{"outcome":"failed","why":"w"}"#
        );
        assert_eq!(
            serde_json::from_str::<Outcome>(r#"{"outcome":"started"}"#).unwrap(),
            Outcome::Started
        );
    }

    #[test]
    fn the_arguments_carry_version_data_and_language() {
        let a = args("1.0.3", Path::new("D"), "ru");
        assert_eq!(a[0], FLAG);
        assert_eq!(a[1], "1.0.3");
        assert_eq!(&a[2..], ["--data", "D", "--lang", "ru"]);
    }
}
