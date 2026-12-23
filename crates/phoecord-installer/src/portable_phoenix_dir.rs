//! Portable mode's tidy-up of `%LOCALAPPDATA%\DiscordPhoenix` (PhoeCord Portable M9, Windows).
//!
//! Phoenix resolves the known folder itself (`SHGetKnownFolderPath`), so it writes caches and logs
//! to the PC's own `%LOCALAPPDATA%\DiscordPhoenix` although the environment points into the
//! portable folder. A portable run must leave the PC as it found it, so [`Guard::begin`] notes
//! whether that folder exists before the client starts; only when it did not, a marker
//! `<data>\phoenix-appdata.created` (the folder's path, then the PC's name) is written, and
//! [`Guard::end`] deletes the folder once the client is gone. [`cleanup_leftover`] does the same for
//! what a crash left behind, on the next portable launch, and only when the marker names that very
//! folder on this very PC. A folder that existed before is never touched.
//!
//! The folder is also where an installed Phoenix lives (`app`, `phoecord-builds`, `accounts.json`,
//! `store`), and one may have been installed since the marker was written. So it is deleted only
//! while it holds nothing but [`OWN`], what a portable client writes there; with anything else in
//! it, only the marker goes. Outside portable mode every function does nothing.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// The marker's name in the data folder.
pub const MARKER: &str = "phoenix-appdata.created";

/// The folder's name under `%LOCALAPPDATA%`.
pub const FOLDER: &str = "DiscordPhoenix";

/// All that a portable client writes into the PC's folder: its accounts, messages and settings go to
/// `LIBDISCORD_DATA_DIR`, in the portable folder.
const OWN: [&str; 2] = ["cache", "logs"];

/// `<data>\phoenix-appdata.created`.
pub fn marker_path(data: &Path) -> PathBuf {
    data.join(MARKER)
}

/// The PC's own `DiscordPhoenix` folder: the known folder, not `LOCALAPPDATA` (which portable mode
/// points into its own folder).
pub fn real_dir() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(FOLDER))
}

/// This PC's name, for the marker: a portable folder on a stick meets other PCs, where the same
/// user name gives the same path.
fn this_pc() -> Option<String> {
    let name = std::env::var("COMPUTERNAME").ok()?;
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Whether the marker's text says PhoeCord saw `dir` missing on the PC `pc`. A damaged marker, one
/// of another PC and one that names no PC (written before 1.4.4) do not.
fn marks(text: &str, dir: &Path, pc: Option<&str>) -> bool {
    let mut lines = text.lines().map(str::trim);
    let path = lines.next().filter(|l| !l.is_empty());
    let on = lines.next().filter(|l| !l.is_empty());
    path.is_some_and(|p| Path::new(p) == dir) && on.is_some() && on == pc
}

/// Whether `dir` is a plain folder with nothing in it but [`OWN`] folders. `false` when it cannot be
/// read.
fn only_own(dir: &Path) -> bool {
    let plain = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    plain(dir)
        && std::fs::read_dir(dir).is_ok_and(|entries| {
            entries.into_iter().all(|e| {
                e.is_ok_and(|e| OWN.iter().any(|n| e.file_name() == *n) && plain(&e.path()))
            })
        })
}

/// Deletes the marker, and `dir` before it while it is [`only_own`]. `Ok(true)` when the folder was
/// removed.
fn remove_both(dir: &Path, marker: &Path) -> Result<bool> {
    let ours = only_own(dir);
    if ours {
        for name in OWN {
            match std::fs::remove_dir_all(dir.join(name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("deleting {}", dir.display()));
                }
                _ => {}
            }
        }
        // Not `remove_dir_all`: what came into the folder meanwhile stays.
        std::fs::remove_dir(dir).with_context(|| format!("deleting {}", dir.display()))?;
    } else if dir.exists() {
        tracing::info!(
            "portable: {} holds more than a portable run leaves; keeping it",
            dir.display()
        );
    }
    std::fs::remove_file(marker).with_context(|| format!("deleting {}", marker.display()))?;
    Ok(ours)
}

/// Start of a portable launch: delete the folder a crashed session left. Only when the marker
/// names exactly `real` on this PC (any other marker deletes nothing but itself) and the folder
/// holds only what a portable client makes. `Ok(true)` when a folder was removed.
pub fn cleanup_leftover(portable: bool, real: &Path, data: &Path) -> Result<bool> {
    cleanup_leftover_on(this_pc().as_deref(), portable, real, data)
}

fn cleanup_leftover_on(pc: Option<&str>, portable: bool, real: &Path, data: &Path) -> Result<bool> {
    let marker = marker_path(data);
    if !portable || !marker.exists() {
        return Ok(false);
    }
    if std::fs::read_to_string(&marker).is_ok_and(|t| marks(&t, real, pc)) {
        return remove_both(real, &marker);
    }
    std::fs::remove_file(&marker).ok();
    Ok(false)
}

/// A portable session that must remove the folder the client creates.
#[derive(Debug)]
pub struct Guard {
    dir: PathBuf,
    marker: PathBuf,
}

impl Guard {
    /// Before the client starts. `Ok(None)` when not portable and when the folder exists already
    /// (the PC's own, never PhoeCord's to delete).
    pub fn begin(portable: bool, real: &Path, data: &Path) -> Result<Option<Guard>> {
        Guard::begin_on(this_pc().as_deref(), portable, real, data)
    }

    fn begin_on(
        pc: Option<&str>,
        portable: bool,
        real: &Path,
        data: &Path,
    ) -> Result<Option<Guard>> {
        if !portable || real.exists() {
            return Ok(None);
        }
        let marker = marker_path(data);
        std::fs::create_dir_all(data).ok();
        std::fs::write(
            &marker,
            format!("{}\n{}\n", real.display(), pc.unwrap_or_default()),
        )
        .with_context(|| format!("writing {}", marker.display()))?;
        Ok(Some(Guard {
            dir: real.to_path_buf(),
            marker,
        }))
    }

    /// The client has exited: delete what it created, unless a Phoenix was installed there
    /// meanwhile. `Ok(true)` when a folder was removed. On a
    /// failure the marker stays, so the next portable launch tries again.
    pub fn end(self) -> Result<bool> {
        remove_both(&self.dir, &self.marker)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const PC: Option<&str> = Some("DESKTOP-1");

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("phoecord-pdir-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn created_by_the_client_is_removed_at_the_end() {
        let t = temp("created");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        let g = Guard::begin_on(PC, true, &real, &data).unwrap().unwrap();
        assert!(marker_path(&data).exists());
        fs::create_dir_all(real.join("cache")).unwrap();
        fs::write(real.join("cache").join("hw-caps-v1.json"), "{}").unwrap();
        assert!(g.end().unwrap());
        assert!(!real.exists());
        assert!(!marker_path(&data).exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_folder_that_existed_is_never_touched() {
        let t = temp("existed");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        fs::create_dir_all(&real).unwrap();
        assert!(Guard::begin_on(PC, true, &real, &data).unwrap().is_none());
        assert!(!marker_path(&data).exists());
        assert!(real.exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn not_portable_does_nothing() {
        let t = temp("plain");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        assert!(Guard::begin_on(PC, false, &real, &data).unwrap().is_none());
        assert!(!marker_path(&data).exists());
        fs::create_dir_all(&real).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(
            marker_path(&data),
            format!("{}\nDESKTOP-1\n", real.display()),
        )
        .unwrap();
        assert!(!cleanup_leftover_on(PC, false, &real, &data).unwrap());
        assert!(real.exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_crash_leftover_goes_on_the_next_launch() {
        let t = temp("crash");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        let _ = Guard::begin_on(PC, true, &real, &data).unwrap().unwrap();
        fs::create_dir_all(real.join("logs")).unwrap();
        // The launcher died: no `end`.
        assert!(cleanup_leftover_on(PC, true, &real, &data).unwrap());
        assert!(!real.exists());
        assert!(!marker_path(&data).exists());
        assert!(!cleanup_leftover_on(PC, true, &real, &data).unwrap());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_marker_for_another_path_deletes_nothing() {
        let t = temp("other");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        let elsewhere = t.join("Important");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(&real).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(
            marker_path(&data),
            format!("{}\nDESKTOP-1\n", elsewhere.display()),
        )
        .unwrap();
        assert!(!cleanup_leftover_on(PC, true, &real, &data).unwrap());
        assert!(elsewhere.exists() && real.exists());
        assert!(!marker_path(&data).exists());
        fs::write(marker_path(&data), "").unwrap();
        assert!(!cleanup_leftover_on(PC, true, &real, &data).unwrap());
        assert!(real.exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn end_when_the_client_made_nothing() {
        let t = temp("nothing");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        let g = Guard::begin_on(PC, true, &real, &data).unwrap().unwrap();
        assert!(!g.end().unwrap());
        assert!(!marker_path(&data).exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_phoenix_installed_since_the_crash_is_kept() {
        for real_thing in ["app", "phoecord-builds", "store"] {
            let t = temp(&format!("installed-{real_thing}"));
            let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
            let _ = Guard::begin_on(PC, true, &real, &data).unwrap().unwrap();
            fs::create_dir_all(real.join("logs")).unwrap();
            fs::create_dir_all(real.join(real_thing)).unwrap();
            assert!(!cleanup_leftover_on(PC, true, &real, &data).unwrap());
            assert!(real.join(real_thing).exists() && real.join("logs").exists());
            assert!(!marker_path(&data).exists());
            let _ = fs::remove_dir_all(&t);
        }
    }

    #[test]
    fn a_phoenix_installed_during_the_session_is_kept() {
        let t = temp("during");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        let g = Guard::begin_on(PC, true, &real, &data).unwrap().unwrap();
        fs::create_dir_all(real.join("cache")).unwrap();
        fs::write(real.join("accounts.json"), "{}").unwrap();
        assert!(!g.end().unwrap());
        assert!(real.join("accounts.json").exists() && real.join("cache").exists());
        assert!(!marker_path(&data).exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_marker_from_another_pc_or_of_no_pc_deletes_nothing() {
        let t = temp("otherpc");
        let (real, data) = (t.join("DiscordPhoenix"), t.join("data"));
        fs::create_dir_all(real.join("cache")).unwrap();
        fs::create_dir_all(&data).unwrap();
        for (written, here) in [
            ("DESKTOP-2\n", PC),
            ("", PC), // a marker of 1.4.3 and before
            ("DESKTOP-1\n", None),
            ("", None),
        ] {
            fs::write(marker_path(&data), format!("{}\n{written}", real.display())).unwrap();
            assert!(!cleanup_leftover_on(here, true, &real, &data).unwrap());
            assert!(real.join("cache").exists());
            assert!(!marker_path(&data).exists());
        }
        let _ = fs::remove_dir_all(&t);
    }
}
