//! The re-signed copy of Discord Phoenix that PhoeCord starts on macOS (P.89).
//!
//! Phoenix is signed with the hardened runtime: dyld ignores `DYLD_INSERT_LIBRARIES` for it and
//! refuses libraries Discord did not sign, and its code pages may not be changed. So
//! `phoecord launch --channel phoenix` never starts Discord's own bundle with the loader: it keeps
//! a copy in PhoeCord's data folder (`<data>/phoenix-macos/Discord.app`), signed ad hoc without
//! the hardened runtime, and starts that. Discord's own bundle is never written to, so its updates
//! never undo PhoeCord and an uninstall leaves it as it was.
//!
//! The copy is made again whenever the source changes: [`Stamp`] records the source's path,
//! bundle version and executable size and time; a copy whose stamp matches is reused. A new copy
//! is built beside the old one and renamed into place, so a half-written copy is never started.
//!
//! What the copy loses: the restricted entitlements (keychain access groups, the associated
//! domain) cannot be kept by an ad hoc signature, so Discord may ask to log in once in the copy.
//! Its data folder (`~/Library/Application Support/discord/phoenix`) is the same.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The folder in PhoeCord's data folder that holds the copy.
pub const COPY_DIR: &str = "phoenix-macos";
/// The file in [`COPY_DIR`] that records what the copy was made from.
const STAMP: &str = "source.txt";

/// What a copy was made from: when any of it differs, the copy is made again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub source: PathBuf,
    pub version: String,
    pub exe_len: u64,
    pub exe_modified: u64,
}

impl Stamp {
    /// The stamp of the bundle `app` whose executable is `exe`.
    pub fn of(app: &Path, exe: &Path) -> Result<Stamp> {
        let meta = std::fs::metadata(exe).with_context(|| format!("reading {}", exe.display()))?;
        let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap_or_default();
        let version = crate::discord_build::plist_string(&plist, "CFBundleVersion")
            .or_else(|| crate::discord_build::plist_string(&plist, "CFBundleShortVersionString"))
            .unwrap_or_default();
        let exe_modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        Ok(Stamp {
            source: app.to_path_buf(),
            version,
            exe_len: meta.len(),
            exe_modified,
        })
    }

    pub fn to_text(&self) -> String {
        format!(
            "{}\n{}\n{}\n{}\n",
            self.source.display(),
            self.version,
            self.exe_len,
            self.exe_modified
        )
    }

    pub fn parse(text: &str) -> Option<Stamp> {
        let mut lines = text.lines();
        Some(Stamp {
            source: PathBuf::from(lines.next()?),
            version: lines.next()?.to_string(),
            exe_len: lines.next()?.parse().ok()?,
            exe_modified: lines.next()?.parse().ok()?,
        })
    }
}

/// The app bundle that holds `exe` (`…/Discord.app/Contents/MacOS/Discord` → `…/Discord.app`).
pub fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    (macos.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && app.extension().is_some_and(|x| x == "app"))
    .then(|| app.to_path_buf())
}

/// Where the copy of `app` lives under `data`, and its executable.
pub fn copy_paths(data: &Path, app: &Path, exe: &Path) -> Option<(PathBuf, PathBuf)> {
    let bundle = data.join(COPY_DIR).join(app.file_name()?);
    let exe = bundle.join(exe.strip_prefix(app).ok()?);
    Some((bundle, exe))
}

/// Whether the copy at `copy_dir` was made from exactly `stamp`.
pub fn is_current(copy_dir: &Path, bundle: &Path, stamp: &Stamp) -> bool {
    bundle.is_dir()
        && std::fs::read_to_string(copy_dir.join(STAMP))
            .ok()
            .and_then(|t| Stamp::parse(&t))
            .is_some_and(|s| &s == stamp)
}

/// The re-signed copy of the Phoenix whose executable is `exe`, made (or remade) under `data` when
/// it is missing or stale. Returns the copy's executable.
pub fn ensure(data: &Path, exe: &Path) -> Result<PathBuf> {
    let app =
        bundle_of(exe).with_context(|| format!("{} is not inside an app bundle", exe.display()))?;
    let stamp = Stamp::of(&app, exe)?;
    let (bundle, copy_exe) =
        copy_paths(data, &app, exe).context("cannot name the copy of the Phoenix bundle")?;
    let copy_dir = data.join(COPY_DIR);
    if is_current(&copy_dir, &bundle, &stamp) {
        return Ok(copy_exe);
    }
    std::fs::create_dir_all(&copy_dir)
        .with_context(|| format!("creating {}", copy_dir.display()))?;
    remove_unfinished(&copy_dir, std::time::SystemTime::now());
    let name = app.file_name().context("bundle name")?;
    let fresh = copy_dir.join(format!(
        "{}.new-{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    if let Err(e) = run(Command::new("/usr/bin/ditto").arg(&app).arg(&fresh)) {
        // A full disk: half a copy must not keep it full.
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(e.context(format!("copying {}", app.display())));
    }
    // Ad hoc, without `--options runtime` and without Discord's entitlements.
    let signed = run(Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(&fresh));
    if let Err(e) = signed {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(e.context("re-signing the copy of Phoenix"));
    }
    let _ = std::fs::remove_dir_all(&bundle);
    std::fs::rename(&fresh, &bundle)
        .with_context(|| format!("moving the copy to {}", bundle.display()))?;
    std::fs::write(copy_dir.join(STAMP), stamp.to_text())
        .with_context(|| format!("writing {}", copy_dir.join(STAMP).display()))?;
    Ok(copy_exe)
}

/// Removes the half-made copies (`Discord.app.new-<pid>`, hundreds of MB each) that starts which
/// were stopped or ran out of disk left in `copy_dir`. One changed in the last minutes may be
/// another start's and stays.
fn remove_unfinished(copy_dir: &Path, now: std::time::SystemTime) {
    const RECENT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
    for entry in std::fs::read_dir(copy_dir).into_iter().flatten().flatten() {
        let unfinished = entry
            .file_name()
            .to_str()
            .and_then(|n| n.rsplit_once(".app.new-"))
            .is_some_and(|(_, pid)| pid.parse::<u32>().is_ok());
        let recent = entry
            .metadata()
            .and_then(|m| changed(&m))
            .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age < RECENT));
        if unfinished && !recent {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// When the folder itself last changed. Not its modification time on Unix: `ditto` sets that to
/// the original's, so a copy made a second ago looks as old as Discord's bundle.
#[cfg(unix)]
fn changed(m: &std::fs::Metadata) -> std::io::Result<std::time::SystemTime> {
    let secs = std::os::unix::fs::MetadataExt::ctime(m);
    Ok(std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::try_from(secs).unwrap_or(0)))
}

#[cfg(not(unix))]
fn changed(m: &std::fs::Metadata) -> std::io::Result<std::time::SystemTime> {
    m.modified()
}

/// Bakes the loader and transport variables `vars` into the copy `bundle`'s `Info.plist` as
/// `LSEnvironment`, so a relaunch through LaunchServices carries them (P.89).
///
/// Phoenix's own restart (Cmd+R / "Restart Discord") reopens its bundle through LaunchServices,
/// which does not inherit the launching process's environment. On Windows and Linux PhoeCord hooks
/// that restart to route it back through `phoecord launch` (`hooks::restart`), but that hook is
/// x86-64 only; on Apple Silicon the reopened process would come up with no `DYLD_INSERT_LIBRARIES`
/// and no proxy, so Phoenix shows the "No Access" screen again. `LSEnvironment` is the bundle-level
/// fallback: every launch of the copy, the first one included, then carries the loader.
///
/// Only the keys in `vars` are touched; the bundle's own `LSEnvironment` entries (Phoenix sets a
/// few) are kept. `Info.plist` is sealed by the code signature, so the copy is re-signed ad hoc
/// (no hardened runtime, as [`ensure`] signs it) when anything changed. Unchanged launches neither
/// rewrite nor re-sign, so this adds nothing to the common path.
#[cfg(target_os = "macos")]
pub fn bake_run_env(bundle: &Path, vars: &[(String, String)]) -> Result<()> {
    let plist = bundle.join("Contents/Info.plist");
    if vars
        .iter()
        .all(|(k, v)| lsenv_value(&plist, k).as_deref() == Some(v.as_str()))
    {
        return Ok(());
    }
    // Phoenix ships an LSEnvironment dict; make sure one exists before writing into it.
    let _ = Command::new("/usr/bin/plutil")
        .args(["-insert", "LSEnvironment", "-dictionary"])
        .arg(&plist)
        .output();
    for (k, v) in vars {
        run(Command::new("/usr/bin/plutil")
            .arg("-replace")
            .arg(format!("LSEnvironment.{k}"))
            .arg("-string")
            .arg(v)
            .arg(&plist))
        .with_context(|| format!("setting LSEnvironment.{k} in the copy"))?;
    }
    run(Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(bundle))
    .context("re-signing the copy after baking LSEnvironment")
}

/// The string value of `LSEnvironment.<key>` in `plist`, or `None` when it is absent.
#[cfg(target_os = "macos")]
fn lsenv_value(plist: &Path, key: &str) -> Option<String> {
    let out = Command::new("/usr/bin/plutil")
        .arg("-extract")
        .arg(format!("LSEnvironment.{key}"))
        .args(["raw", "-o", "-"])
        .arg(plist)
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn run(cmd: &mut Command) -> Result<()> {
    let out = cmd
        .output()
        .with_context(|| format!("running {:?}", cmd.get_program()))?;
    if !out.status.success() {
        bail!(
            "{:?} failed: {}",
            cmd.get_program(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_reads_back_what_it_wrote() {
        let s = Stamp {
            source: PathBuf::from(
                "/Users/u/Library/Application Support/discord/phoenix-2.0.101321/Discord.app",
            ),
            version: "2.0.101321".into(),
            exe_len: 340_215_984,
            exe_modified: 1_765_000_000,
        };
        assert_eq!(Stamp::parse(&s.to_text()), Some(s));
        assert_eq!(Stamp::parse("x\ny\nnot a number\n1\n"), None);
    }

    #[test]
    fn half_made_copies_of_stopped_starts_are_removed() {
        let t = tempfile::tempdir().unwrap();
        for d in ["Discord.app", "Discord.app.new-41", "Discord.app.new-x"] {
            std::fs::create_dir_all(t.path().join(d).join("Contents")).unwrap();
        }
        let left = |after: u64| {
            let now = std::time::SystemTime::now() + std::time::Duration::from_secs(after);
            remove_unfinished(t.path(), now);
            let mut names: Vec<String> = std::fs::read_dir(t.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(left(60).len(), 3, "another start may be making it now");
        assert_eq!(left(3600), ["Discord.app", "Discord.app.new-x"]);
    }

    #[test]
    fn the_copy_mirrors_the_bundle_s_layout() {
        let exe = Path::new("/a/phoenix-2.0.1/Discord.app/Contents/MacOS/Discord");
        let app = bundle_of(exe).unwrap();
        assert_eq!(app, Path::new("/a/phoenix-2.0.1/Discord.app"));
        let (bundle, copy) = copy_paths(Path::new("/data"), &app, exe).unwrap();
        assert_eq!(bundle, Path::new("/data/phoenix-macos/Discord.app"));
        assert_eq!(
            copy,
            Path::new("/data/phoenix-macos/Discord.app/Contents/MacOS/Discord")
        );
        assert_eq!(bundle_of(Path::new("/usr/bin/discord")), None);
    }

    #[test]
    fn a_copy_is_current_only_for_its_own_stamp() {
        let t = tempfile::tempdir().unwrap();
        let copy_dir = t.path().join(COPY_DIR);
        let bundle = copy_dir.join("Discord.app");
        std::fs::create_dir_all(&bundle).unwrap();
        let s = Stamp {
            source: PathBuf::from("/a/Discord.app"),
            version: "2.0.1".into(),
            exe_len: 10,
            exe_modified: 20,
        };
        assert!(!is_current(&copy_dir, &bundle, &s));
        std::fs::write(copy_dir.join(STAMP), s.to_text()).unwrap();
        assert!(is_current(&copy_dir, &bundle, &s));
        let newer = Stamp {
            version: "2.0.2".into(),
            ..s
        };
        assert!(!is_current(&copy_dir, &bundle, &newer));
    }

    /// `bake_run_env` writes the variables as `LSEnvironment`, keeps the bundle's own entries, and
    /// leaves the copy ad-hoc signed without the hardened runtime, so a LaunchServices relaunch
    /// (Cmd+R) still gets the loader (P.89).
    #[cfg(target_os = "macos")]
    #[test]
    fn bake_run_env_writes_lsenvironment_and_keeps_the_signature() {
        let t = tempfile::tempdir().unwrap();
        let bundle = t.path().join("Discord.app");
        let exe = bundle.join("Contents/MacOS/Discord");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::copy("/usr/bin/true", &exe).unwrap();
        // A plist that already carries one LSEnvironment key of the bundle's own.
        std::fs::write(
            bundle.join("Contents/Info.plist"),
            "<?xml version=\"1.0\"?><plist><dict>\
             <key>CFBundleExecutable</key><string>Discord</string>\
             <key>CFBundleIdentifier</key><string>com.hnc.Discord</string>\
             <key>LSEnvironment</key><dict><key>MallocLargeCache</key><string>0</string></dict>\
             </dict></plist>",
        )
        .unwrap();
        run(Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-"])
            .arg(&bundle))
        .unwrap();

        let loader = "/Users/u/Library/Application Support/phoecord/libphoecord_loader.dylib";
        let vars = vec![
            ("DYLD_INSERT_LIBRARIES".to_string(), loader.to_string()),
            (
                "HTTPS_PROXY".to_string(),
                "http://127.0.0.1:18463".to_string(),
            ),
        ];
        bake_run_env(&bundle, &vars).unwrap();

        let plist = bundle.join("Contents/Info.plist");
        // The loader path (which has a space) round-trips, the bundle's own key is kept.
        assert_eq!(
            lsenv_value(&plist, "DYLD_INSERT_LIBRARIES").as_deref(),
            Some(loader)
        );
        assert_eq!(
            lsenv_value(&plist, "HTTPS_PROXY").as_deref(),
            Some("http://127.0.0.1:18463")
        );
        assert_eq!(
            lsenv_value(&plist, "MallocLargeCache").as_deref(),
            Some("0")
        );

        let out = Command::new("/usr/bin/codesign")
            .args(["-dv"])
            .arg(&bundle)
            .output()
            .unwrap();
        let info = String::from_utf8_lossy(&out.stderr);
        assert!(info.contains("Signature=adhoc"), "{info}");
        assert!(!info.contains("runtime"), "{info}");

        // A second call with the same values changes nothing (idempotent, no needless re-sign).
        bake_run_env(&bundle, &vars).unwrap();
        assert_eq!(
            lsenv_value(&plist, "DYLD_INSERT_LIBRARIES").as_deref(),
            Some(loader)
        );
    }

    /// The real thing on a small bundle: copied, signed ad hoc without the runtime, reused.
    #[cfg(target_os = "macos")]
    #[test]
    fn ensure_makes_an_ad_hoc_copy_and_reuses_it() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("src/Discord.app");
        let exe = app.join("Contents/MacOS/Discord");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::copy("/usr/bin/true", &exe).unwrap();
        std::fs::write(
            app.join("Contents/Info.plist"),
            "<?xml version=\"1.0\"?><plist><dict><key>CFBundleExecutable</key><string>Discord</string>\
             <key>CFBundleIdentifier</key><string>com.hnc.Discord</string>\
             <key>CFBundleVersion</key><string>2.0.1</string></dict></plist>",
        )
        .unwrap();
        let data = t.path().join("data");
        let copy = ensure(&data, &exe).unwrap();
        assert!(copy.is_file());
        let out = Command::new("/usr/bin/codesign")
            .args(["-dv"])
            .arg(copy.parent().unwrap().parent().unwrap().parent().unwrap())
            .output()
            .unwrap();
        let info = String::from_utf8_lossy(&out.stderr);
        assert!(info.contains("Signature=adhoc"), "{info}");
        assert!(!info.contains("runtime"), "{info}");
        // Unchanged source: the same copy, not made again.
        let marker = copy.with_file_name("marker");
        std::fs::write(&marker, "x").unwrap();
        assert_eq!(ensure(&data, &exe).unwrap(), copy);
        assert!(marker.is_file());
    }
}
