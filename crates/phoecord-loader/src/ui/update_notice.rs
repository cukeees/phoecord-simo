//! PhoeCord's own updates, told inside Discord (task 2.4.5, owner 2026-12-11): a toast of the
//! overlay (2.3.21), from `<data>/updates/state.json`, the file `phoecord_installer::update`
//! keeps.
//!
//! Two toasts, each once:
//!
//! - **Updated**: the update that went in is this build (`applied.to`), and Discord has not said
//!   so yet (`applied.toast_shown`): "PhoeCord updated to {version}" with the release's page.
//! - **Ready**: a verified download waits (`pending`, newer than this build, not given up on),
//!   automatic updates are on, and this version has not been toasted (`ready_toast`): "PhoeCord
//!   {version} is ready: it installs the next time you start Discord".
//!
//! A "ready" toast says to restart Discord: the restart (Ctrl+R, or "Restart Discord" in the
//! settings) goes through `phoecord launch --after-exit`, which installs the download before the
//! client starts. The overlay's cards have no buttons yet, so there is no "Restart now" action.
//!
//! The loader writes only those two marks, into the JSON as it finds it, so every other field the
//! updater keeps stays as it was. [`watch`] reads the file when the overlay is up and then every
//! [`RECHECK`], since the running proxy downloads while Discord is open.

use crate::ui::overlay::Overlay;
use phoecord_i18n::{Args, Localizer};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// The updater's file, in the data folder.
pub const STATE: &str = "updates/state.json";
/// `phoecord_installer::update::MAX_ATTEMPTS`: a download that failed to install this often waits
/// for `phoecord upgrade`, so it is not "ready" any more.
pub const MAX_ATTEMPTS: u64 = 2;
/// How often the file is read again while Discord is open, whatever its time says.
pub const RECHECK: Duration = Duration::from_secs(5 * 60);
/// How often the file's modification time is looked at (a `stat`, no read). The running proxy or
/// the launch's check writes the file when a download is done, and the toast follows within this
/// (2026-12-13: it used to wait for the next [`RECHECK`], minutes after the download).
pub const POLL: Duration = Duration::from_secs(2);
/// The first read, after the client has drawn its window.
pub const FIRST_READ: Duration = Duration::from_secs(8);

/// One toast to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateToast {
    Updated { version: String },
    Ready { version: String },
}

/// The release page of `version`: what's new in it.
pub fn release_link(version: &str) -> String {
    format!("https://github.com/Nanda070/phoecord/releases/tag/v{version}")
}

/// `x.y.z` as numbers; anything else (a pre-release, garbage) is `None`.
fn triple(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().split('.').map(|p| p.parse::<u64>().ok());
    let t = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(t)
}

fn newer(v: &str, than: &str) -> bool {
    matches!((triple(v), triple(than)), (Some(a), Some(b)) if a > b)
}

/// What to show now, at most one toast: the update that went in first. `current` is this build's
/// version, `auto` the `[update] auto` setting.
pub fn decide(state: &Value, current: &str, auto: bool) -> Option<UpdateToast> {
    let applied = &state["applied"];
    if applied["to"].as_str() == Some(current) && !applied["toast_shown"].as_bool().unwrap_or(false)
    {
        return Some(UpdateToast::Updated {
            version: current.to_string(),
        });
    }
    let pending = &state["pending"];
    let version = pending["version"].as_str()?;
    let given_up = pending["attempts"].as_u64().unwrap_or(0) >= MAX_ATTEMPTS;
    (auto && !given_up && newer(version, current) && state["ready_toast"].as_str() != Some(version))
        .then(|| UpdateToast::Ready {
            version: version.to_string(),
        })
}

/// Records in `state` that `toast` was shown.
pub fn mark(state: &mut Value, toast: &UpdateToast) {
    if !state.is_object() {
        *state = Value::Object(Default::default());
    }
    match toast {
        UpdateToast::Updated { .. } => {
            if let Some(a) = state["applied"].as_object_mut() {
                a.insert("toast_shown".into(), true.into());
            }
        }
        UpdateToast::Ready { version } => {
            state["ready_toast"] = version.as_str().into();
        }
    }
}

/// The toast's title and body in the user's language.
pub fn words(toast: &UpdateToast, tr: &Localizer) -> (String, String) {
    let mut args = Args::new();
    match toast {
        UpdateToast::Updated { version } => {
            args.set("version", version.clone());
            args.set("link", release_link(version));
            (
                tr.t_args("overlay-update-applied-title", &args),
                tr.t_args("overlay-update-applied-body", &args),
            )
        }
        UpdateToast::Ready { version } => {
            args.set("version", version.clone());
            (
                tr.t_args("overlay-update-ready-title", &args),
                tr.t_args("overlay-update-ready-body", &args),
            )
        }
    }
}

/// Whether the updater's file has to be read now: its modification time is not the one seen at
/// the last read (a download was recorded, or the file appeared), or `since_read` has reached
/// [`RECHECK`] (a clock or a filesystem that does not move the time).
pub fn should_read(
    seen: Option<std::time::SystemTime>,
    now: Option<std::time::SystemTime>,
    since_read: Duration,
) -> bool {
    seen != now || since_read >= RECHECK
}

/// The modification time of the updater's file; `None` when there is none.
fn modified(data: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(data.join(STATE))
        .and_then(|m| m.modified())
        .ok()
}

/// `[update] auto` in `config.toml`; on when it is missing or unreadable, as the updater reads it.
pub fn auto_enabled(config: &Path) -> bool {
    std::fs::read_to_string(config)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
        .and_then(|t| t.get("update")?.get("auto")?.as_bool())
        .unwrap_or(true)
}

/// One read of the updater's file: the toast to show, already marked as shown in the file.
/// `None` when there is nothing to say, or the mark cannot be written (better no toast than the
/// same toast at every read).
pub fn take(data: &Path, config: &Path, current: &str) -> Option<UpdateToast> {
    let file = data.join(STATE);
    let mut state: Value = serde_json::from_slice(&std::fs::read(&file).ok()?).ok()?;
    let toast = decide(&state, current, auto_enabled(config))?;
    mark(&mut state, &toast);
    let tmp = file.with_extension("json.loader");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&state).ok()?).ok()?;
    std::fs::rename(&tmp, &file).ok()?;
    Some(toast)
}

/// Reads the file after [`FIRST_READ`] and then every [`RECHECK`], on a thread of its own, and
/// adds each toast to `overlay`. `log` hears what was shown.
pub fn watch(
    data: PathBuf,
    config: PathBuf,
    overlay: Arc<Mutex<Overlay>>,
    tr: Localizer,
    log: impl Fn(&str) + Send + 'static,
) {
    let current = env!("CARGO_PKG_VERSION");
    let spawned = std::thread::Builder::new()
        .name("phoecord-update-notice".into())
        .spawn(move || {
            std::thread::sleep(FIRST_READ);
            let mut seen = None;
            let mut read_at: Option<std::time::Instant> = None;
            loop {
                let now = modified(&data);
                let since = read_at.map_or(RECHECK, |t| t.elapsed());
                if should_read(seen, now, since) {
                    seen = now;
                    read_at = Some(std::time::Instant::now());
                    if let Some(toast) = take(&data, &config, current) {
                        let (title, body) = words(&toast, &tr);
                        log(&format!("update notice: {title}"));
                        overlay
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .toast(&title, &body);
                    }
                }
                std::thread::sleep(POLL);
            }
        });
    if let Err(e) = spawned {
        crate::log::Logger::from_env().log(&format!("update notice: off ({e})"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(applied: Value, pending: Value) -> Value {
        json!({ "last_check": 1, "applied": applied, "pending": pending, "error": null })
    }

    fn pending(version: &str, attempts: u64) -> Value {
        json!({ "version": version, "from": "0.10.2", "file": "f.exe", "sha256": "ab",
                "page": "p", "attempts": attempts })
    }

    fn applied(to: &str, toast_shown: Option<bool>) -> Value {
        let mut a = json!({ "from": "0.10.2", "to": to, "page": "p", "shown": true });
        if let Some(t) = toast_shown {
            a["toast_shown"] = t.into();
        }
        a
    }

    #[test]
    fn the_update_that_went_in_is_told_once() {
        let mut s = state(applied("0.10.3", None), Value::Null);
        let t = decide(&s, "0.10.3", true);
        assert_eq!(
            t,
            Some(UpdateToast::Updated {
                version: "0.10.3".into()
            })
        );
        mark(&mut s, &t.unwrap());
        assert_eq!(decide(&s, "0.10.3", true), None);
        assert_eq!(
            s["applied"]["shown"], true,
            "the window's mark is left alone"
        );
        assert_eq!(s["last_check"], 1, "other fields stay");
    }

    #[test]
    fn an_older_update_is_not_told_by_a_newer_build() {
        let s = state(applied("0.10.3", Some(false)), Value::Null);
        assert_eq!(decide(&s, "0.10.4", true), None);
    }

    #[test]
    fn a_ready_download_is_told_once_per_version() {
        let mut s = state(Value::Null, pending("0.10.4", 0));
        let t = decide(&s, "0.10.3", true).unwrap();
        assert_eq!(
            t,
            UpdateToast::Ready {
                version: "0.10.4".into()
            }
        );
        mark(&mut s, &t);
        assert_eq!(decide(&s, "0.10.3", true), None);
        // A newer download replaces it: told again.
        s["pending"] = pending("0.10.5", 0);
        assert!(decide(&s, "0.10.3", true).is_some());
    }

    #[test]
    fn no_ready_toast_when_it_will_not_install_on_its_own() {
        let s = state(Value::Null, pending("0.10.4", 0));
        assert_eq!(decide(&s, "0.10.3", false), None, "auto off");
        let s = state(Value::Null, pending("0.10.4", MAX_ATTEMPTS));
        assert_eq!(decide(&s, "0.10.3", true), None, "given up after the tries");
        let s = state(Value::Null, pending("0.10.3", 0));
        assert_eq!(decide(&s, "0.10.3", true), None, "already this build");
        let s = state(Value::Null, pending("1.0.0-rc.1", 0));
        assert_eq!(decide(&s, "0.10.3", true), None, "not a release version");
        assert_eq!(decide(&Value::Null, "0.10.3", true), None);
    }

    #[test]
    fn updated_comes_before_ready() {
        let s = state(applied("0.10.3", Some(false)), pending("0.10.4", 0));
        assert!(matches!(
            decide(&s, "0.10.3", true),
            Some(UpdateToast::Updated { .. })
        ));
    }

    #[test]
    fn a_new_download_is_noticed_within_a_poll_not_a_recheck() {
        use std::time::{Duration, SystemTime};
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let t1 = t0 + Duration::from_secs(3);
        let soon = Duration::from_secs(2);
        assert!(!should_read(Some(t0), Some(t0), soon), "nothing changed");
        assert!(
            should_read(Some(t0), Some(t1), soon),
            "the file was written"
        );
        assert!(should_read(None, Some(t0), soon), "the file appeared");
        assert!(!should_read(None, None, soon), "still no file");
        assert!(
            should_read(Some(t0), Some(t0), RECHECK),
            "the slow recheck stays"
        );
        assert!(POLL < Duration::from_secs(10), "seconds, not minutes");
    }

    #[test]
    fn a_download_made_after_the_first_read_gets_its_toast_at_the_next_read() {
        let t = tempfile::tempdir().unwrap();
        let (data, config) = (t.path().join("data"), t.path().join("config.toml"));
        std::fs::create_dir_all(data.join("updates")).unwrap();
        std::fs::write(
            data.join(STATE),
            serde_json::to_vec(&state(Value::Null, Value::Null)).unwrap(),
        )
        .unwrap();
        assert_eq!(
            take(&data, &config, "1.0.1"),
            None,
            "first read: nothing yet"
        );
        // The background check downloads: the updater records it.
        let s = state(Value::Null, pending("1.0.2", 0));
        std::fs::write(data.join(STATE), serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(
            take(&data, &config, "1.0.1"),
            Some(UpdateToast::Ready {
                version: "1.0.2".into()
            })
        );
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(!newer("0.9.9", "0.10.0"));
        assert!(!newer("1.0", "0.1.0"));
    }

    #[test]
    fn the_words_carry_the_version_and_the_release_link() {
        for lang in ["en", "ru"] {
            let tr = Localizer::new(lang);
            let (title, body) = words(
                &UpdateToast::Updated {
                    version: "0.10.3".into(),
                },
                &tr,
            );
            assert!(title.contains("0.10.3"), "{lang}: {title}");
            assert!(
                body.contains("https://github.com/Nanda070/phoecord/releases/tag/v0.10.3"),
                "{lang}: {body}"
            );
            let (title, body) = words(
                &UpdateToast::Ready {
                    version: "0.10.4".into(),
                },
                &tr,
            );
            assert!(title.contains("0.10.4"), "{lang}: {title}");
            assert!(!body.is_empty());
        }
    }

    #[test]
    fn a_read_marks_the_file_and_keeps_the_rest() {
        let t = tempfile::tempdir().unwrap();
        let (data, config) = (t.path().join("data"), t.path().join("config.toml"));
        assert_eq!(take(&data, &config, "0.10.3"), None, "no file");
        std::fs::create_dir_all(data.join("updates")).unwrap();
        let s = state(applied("0.10.3", None), pending("0.10.4", 0));
        std::fs::write(data.join(STATE), serde_json::to_vec(&s).unwrap()).unwrap();
        assert!(matches!(
            take(&data, &config, "0.10.3"),
            Some(UpdateToast::Updated { .. })
        ));
        assert!(matches!(
            take(&data, &config, "0.10.3"),
            Some(UpdateToast::Ready { .. })
        ));
        assert_eq!(take(&data, &config, "0.10.3"), None);
        let back: Value =
            serde_json::from_slice(&std::fs::read(data.join(STATE)).unwrap()).unwrap();
        assert_eq!(back["pending"]["sha256"], "ab");
        assert_eq!(back["ready_toast"], "0.10.4");
        // `[update] auto = false`: no "ready" toast.
        std::fs::write(&config, "[update]\nauto = false\n").unwrap();
        assert!(!auto_enabled(&config));
    }
}
