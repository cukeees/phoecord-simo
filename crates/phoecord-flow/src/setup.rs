//! The elevated steps: putting Flow into its protected folder and taking it out. Windows is behind
//! [`Host`], so tests go through every step without rights and without a service.

use crate::table::Table;
use crate::{BIN, EXE, Exit, VERSION_FILE, files, package, version_text};
use std::io;
use std::path::Path;

/// The files being checked, inside the protected folder.
const NEW: &str = "new";
const OLD: &str = "old";

pub trait Host {
    /// Makes `root`, or takes it over, so that only administrators can write to it. Refuses a link.
    fn protect(&self, root: &Path) -> io::Result<()>;
    /// Stops the service and waits; no service is fine.
    fn stop_service(&self) -> Result<(), String>;
    /// No service is fine.
    fn delete_service(&self) -> Result<(), String>;
    /// Makes the service, or points the one that is there at `exe`.
    fn create_service(&self, exe: &Path) -> Result<(), String>;
    /// Ends a winws2 of `root` that outlived its service, and unloads the driver if it is `root`'s
    /// and nobody else uses it.
    fn clean_up(&self, root: &Path);
    /// The files have just been written into `bin`; tests take one away here, as an antivirus would.
    fn written(&self, _bin: &Path) {}
    /// Deletes `root`, also when the running program is in it. No folder is fine.
    fn remove(&self, root: &Path) -> io::Result<()>;
}

/// Installs, or replaces, Flow from the three files in `from` (a folder anyone may write to).
///
/// They are copied into the protected folder first and checked there: what is checked is what is
/// used, whoever changes the originals meanwhile.
pub fn install(
    host: &dyn Host,
    root: &Path,
    from: &Path,
    key: &str,
    version: &str,
    table: &Table,
) -> Result<(), Exit> {
    host.protect(root).map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied => Exit::NotAdmin,
        _ => Exit::Folder,
    })?;
    let new = root.join(NEW);
    let done = place(host, root, &new, from, key, version, table);
    let _ = std::fs::remove_dir_all(&new);
    if done.is_err() && !root.join(VERSION_FILE).exists() {
        // Half of it may be there: leave nothing. An older Flow that was not touched yet stays.
        let _ = uninstall(host, root);
    }
    done
}

fn place(
    host: &dyn Host,
    root: &Path,
    new: &Path,
    from: &Path,
    key: &str,
    version: &str,
    table: &Table,
) -> Result<(), Exit> {
    let folder = |_: io::Error| Exit::Folder;
    gone(std::fs::remove_dir_all(new)).map_err(folder)?;
    std::fs::create_dir(new).map_err(folder)?;
    let name = package::asset_name(version);
    let taken = |file: &str, e: io::Error, or: Exit| match files::blocked(file, &e) {
        Some(_) => Exit::Taken,
        None => or,
    };
    let copy = |file: &str, limit: u64| {
        let bytes =
            files::read_limited(&from.join(file), limit).map_err(|e| taken(file, e, Exit::Copy))?;
        std::fs::write(new.join(file), bytes).map_err(|e| taken(file, e, Exit::Folder))?;
        // Read again from the protected folder.
        files::read_limited(&new.join(file), limit).map_err(|e| taken(file, e, Exit::Folder))
    };
    let sums = copy(package::SUMS, package::SUMS_LIMIT)?;
    let sig = copy(package::SUMS_SIG, package::SIG_LIMIT)?;
    let zip = copy(&name, package::ZIP_LIMIT)?;
    package::verify(key, &sums, &sig, &zip, version).map_err(|e| match e {
        package::Bad::Signature | package::Bad::Version(_) => Exit::Signature,
        _ => Exit::Package,
    })?;
    let unpacked = package::unpack(&zip, table).map_err(|_| Exit::Package)?;
    let bin_new = new.join(BIN);
    std::fs::create_dir_all(bin_new.join("licenses")).map_err(folder)?;
    let parts = package::parts(unpacked.keys().map(String::as_str));
    let broken = |b: files::Broken| match parts.iter().position(|p| *p == b.name) {
        Some(n) if b.blocked => Exit::Blocked(n as u8),
        _ => Exit::Folder,
    };
    for (file, bytes) in &unpacked {
        std::fs::write(bin_new.join(file), bytes)
            .map_err(|e| broken(files::Broken::new(file, &e)))?;
    }
    host.written(&bin_new);
    // An antivirus may have taken one of them on the way in.
    let there = |bin: &Path| {
        files::check_all(bin, table).map_err(broken)?;
        files::open_locked(&bin.join(EXE)).map_err(|e| broken(files::Broken::new(EXE, &e)))
    };
    drop(there(&bin_new)?);

    host.stop_service().map_err(|_| Exit::Stop)?;
    host.clean_up(root);
    // From here until the last line Flow counts as not installed.
    gone(std::fs::remove_file(root.join(VERSION_FILE))).map_err(folder)?;
    let (bin, old) = (root.join(BIN), root.join(OLD));
    gone(std::fs::remove_dir_all(&old)).map_err(folder)?;
    gone(std::fs::rename(&bin, &old)).map_err(folder)?;
    std::fs::rename(&bin_new, &bin).map_err(folder)?;
    host.create_service(&bin.join(EXE))
        .map_err(|_| Exit::Service)?;
    // Once more where they stay: with a file gone Flow is not installed, and all of it goes.
    drop(there(&bin)?);
    let text = version_text(version, table.revision, parts.iter().map(String::as_str));
    std::fs::write(root.join(VERSION_FILE), text).map_err(folder)?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Removes everything, whatever part of it is there. Every step is tried; the first failure is told.
pub fn uninstall(host: &dyn Host, root: &Path) -> Result<(), Exit> {
    let stopped = host.stop_service();
    host.clean_up(root);
    let deleted = host.delete_service();
    let _ = std::fs::remove_file(root.join(VERSION_FILE));
    let removed = host.remove(root);
    match (removed, deleted, stopped) {
        (Err(e), ..) if e.kind() == io::ErrorKind::PermissionDenied => Err(Exit::NotAdmin),
        (Ok(()), Ok(()), Ok(())) => Ok(()),
        _ => Err(Exit::Remove),
    }
}

fn gone(r: io::Result<()>) -> io::Result<()> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::tests::{V, good_zip, signed, small_table, zip_of};
    use crate::test_key::PUBLIC;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        log: RefCell<Vec<&'static str>>,
        no_stop: bool,
        no_service: bool,
        no_folder: bool,
        /// Taken away by the "antivirus": before anything was touched, or after the service was made.
        virus_early: Option<&'static str>,
        virus_late: Option<&'static str>,
    }

    impl Fake {
        fn say(&self, s: &'static str) {
            self.log.borrow_mut().push(s);
        }
    }

    impl Host for Fake {
        fn protect(&self, root: &Path) -> io::Result<()> {
            self.say("protect");
            if self.no_folder {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            std::fs::create_dir_all(root)
        }
        fn stop_service(&self) -> Result<(), String> {
            self.say("stop");
            if self.no_stop {
                Err("no".into())
            } else {
                Ok(())
            }
        }
        fn delete_service(&self) -> Result<(), String> {
            self.say("delete");
            Ok(())
        }
        fn create_service(&self, exe: &Path) -> Result<(), String> {
            self.say("create");
            assert!(exe.is_file());
            if let Some(f) = self.virus_late {
                std::fs::remove_file(exe.with_file_name(f)).unwrap();
            }
            if self.no_service {
                Err("no".into())
            } else {
                Ok(())
            }
        }
        fn clean_up(&self, _: &Path) {
            self.say("clean");
        }
        fn written(&self, bin: &Path) {
            if let Some(f) = self.virus_early {
                std::fs::remove_file(bin.join(f)).unwrap();
            }
        }
        fn remove(&self, root: &Path) -> io::Result<()> {
            self.say("remove");
            gone(std::fs::remove_dir_all(root))
        }
    }

    struct Place {
        _dir: tempfile::TempDir,
        from: std::path::PathBuf,
        root: std::path::PathBuf,
    }

    fn place_with(zip: &[u8], version: &str) -> Place {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        std::fs::create_dir(&from).unwrap();
        let (sums, sig) = signed(zip, version);
        std::fs::write(from.join(package::SUMS), sums).unwrap();
        std::fs::write(from.join(package::SUMS_SIG), sig).unwrap();
        std::fs::write(from.join(package::asset_name(version)), zip).unwrap();
        Place {
            root: dir.path().join("root"),
            from,
            _dir: dir,
        }
    }

    fn run(h: &Fake, p: &Place, version: &str) -> Result<(), Exit> {
        install(h, &p.root, &p.from, PUBLIC, version, &small_table())
    }

    #[test]
    fn a_signed_package_is_installed_and_removed() {
        let p = place_with(&good_zip(), V);
        let h = Fake::default();
        run(&h, &p, V).unwrap();
        assert_eq!(*h.log.borrow(), ["protect", "stop", "clean", "create"]);
        assert_eq!(
            std::fs::read(p.root.join(BIN).join("winws2.exe")).unwrap(),
            b"winws"
        );
        assert!(p.root.join(BIN).join("licenses/zlib.txt").is_file());
        assert_eq!(
            std::fs::read_to_string(p.root.join(VERSION_FILE)).unwrap(),
            "1.5.0\nrevision 4\nfile phoecord-flow.exe\nfile winws2.exe\n"
        );
        let left: Vec<_> = std::fs::read_dir(&p.root).unwrap().collect();
        assert_eq!(left.len(), 2);
        uninstall(&h, &p.root).unwrap();
        assert!(!p.root.exists());
        // And again, with nothing there.
        uninstall(&h, &p.root).unwrap();
    }

    #[test]
    fn a_newer_version_replaces_an_older_one() {
        let p = place_with(&good_zip(), V);
        run(&Fake::default(), &p, V).unwrap();
        std::fs::write(p.root.join(BIN).join("leftover.txt"), "x").unwrap();
        let newer = place_with(&good_zip(), "1.6.0");
        let newer = Place {
            root: p.root.clone(),
            ..newer
        };
        run(&Fake::default(), &newer, "1.6.0").unwrap();
        let text = std::fs::read_to_string(p.root.join(VERSION_FILE)).unwrap();
        assert!(text.starts_with("1.6.0\n"));
        assert!(!p.root.join(BIN).join("leftover.txt").exists());
        assert!(!p.root.join(OLD).exists());
    }

    #[test]
    fn a_wrong_package_never_touches_what_is_installed() {
        let p = place_with(&good_zip(), V);
        run(&Fake::default(), &p, V).unwrap();
        for (file, exit) in [
            (package::SUMS.to_string(), Exit::Signature),
            (package::SUMS_SIG.to_string(), Exit::Signature),
            (package::asset_name(V), Exit::Package),
        ] {
            let bad = place_with(&good_zip(), V);
            std::fs::write(bad.from.join(&file), "changed").unwrap();
            let bad = Place {
                root: p.root.clone(),
                ..bad
            };
            let h = Fake::default();
            assert_eq!(run(&h, &bad, V), Err(exit), "{file}");
            assert_eq!(*h.log.borrow(), ["protect"]);
            assert!(p.root.join(VERSION_FILE).is_file());
            assert!(!p.root.join(NEW).exists());
        }
    }

    #[test]
    fn a_signed_package_of_another_version_is_refused_and_leaves_nothing() {
        let p = place_with(&good_zip(), "1.4.0");
        // The files under the new names, with the old signature.
        std::fs::rename(
            p.from.join(package::asset_name("1.4.0")),
            p.from.join(package::asset_name(V)),
        )
        .unwrap();
        assert_eq!(run(&Fake::default(), &p, V), Err(Exit::Signature));
        assert!(!p.root.exists());
    }

    #[test]
    fn a_signed_package_with_a_strange_file_is_refused() {
        let zip = zip_of(&[
            ("winws2.exe", b"winws"),
            (EXE, b"service"),
            ("version.dll", b"evil"),
        ]);
        let p = place_with(&zip, V);
        assert_eq!(run(&Fake::default(), &p, V), Err(Exit::Package));
        assert!(!p.root.exists());
    }

    #[test]
    fn a_file_an_antivirus_takes_is_named_and_nothing_is_left() {
        let p = place_with(&good_zip(), V);
        let names = package::parts_of(&good_zip());
        for (n, file) in [(0, EXE), (1, "winws2.exe")] {
            assert_eq!(names[n], file);
            let early = Fake {
                virus_early: Some(file),
                ..Fake::default()
            };
            assert_eq!(run(&early, &p, V), Err(Exit::Blocked(n as u8)));
            // No service was made, and nothing stays.
            assert!(!early.log.borrow().contains(&"create"));
            assert!(!p.root.exists());
            let late = Fake {
                virus_late: Some(file),
                ..Fake::default()
            };
            assert_eq!(run(&late, &p, V), Err(Exit::Blocked(n as u8)));
            assert!(late.log.borrow().ends_with(&["delete", "remove"]));
            assert!(!p.root.exists());
        }
        // The one that worked before stays when the new one is blocked at once.
        run(&Fake::default(), &p, V).unwrap();
        let early = Fake {
            virus_early: Some("winws2.exe"),
            ..Fake::default()
        };
        assert_eq!(run(&early, &p, V), Err(Exit::Blocked(1)));
        assert!(p.root.join(VERSION_FILE).is_file());
        assert!(p.root.join(BIN).join("winws2.exe").is_file());
        // The package itself.
        std::fs::remove_file(p.from.join(package::asset_name(V))).unwrap();
        assert_eq!(run(&Fake::default(), &p, V), Err(Exit::Taken));
    }

    #[test]
    fn failures_on_the_way_are_told_and_cleaned() {
        let p = place_with(&good_zip(), V);
        let h = Fake {
            no_folder: true,
            ..Fake::default()
        };
        assert_eq!(run(&h, &p, V), Err(Exit::NotAdmin));
        let h = Fake {
            no_service: true,
            ..Fake::default()
        };
        assert_eq!(run(&h, &p, V), Err(Exit::Service));
        assert!(!p.root.exists());
        assert!(
            h.log
                .borrow()
                .ends_with(&["stop", "clean", "delete", "remove"])
        );
        // The old service hangs: the old Flow stays installed.
        run(&Fake::default(), &p, V).unwrap();
        let h = Fake {
            no_stop: true,
            ..Fake::default()
        };
        assert_eq!(run(&h, &p, V), Err(Exit::Stop));
        assert!(p.root.join(VERSION_FILE).is_file());
        // Taking it off goes through every step all the same.
        assert_eq!(uninstall(&h, &p.root), Err(Exit::Remove));
        assert!(!p.root.exists());
    }
}
