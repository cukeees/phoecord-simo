//! Portable mode's proxy certificate (PhoeCord Portable M3, Windows only).
//!
//! **One PhoeCord CA per PC** (owner decision 2026-12-13, after the P5 live run on 1.0.5). A
//! portable folder no longer makes a CA of its own in `<root>\data\phoecord`: [`choose`] picks the
//! CA this PC already has, in this order, preferring one Windows trusts already so that no second
//! PhoeCord CA is ever added to Current User > Trusted Root:
//!
//! 1. the installed PhoeCord's CA, `%APPDATA%\phoecord\ca.pem` + `ca.key` (read only, never
//!    written by portable mode);
//! 2. the shared portable CA, `%LOCALAPPDATA%\PhoeCord-Portable\ca.pem` + `ca.key`: the same folder
//!    for every portable folder on the PC, and the one thing portable mode leaves on the PC
//!    outside its own folder;
//! 3. none readable: the shared portable CA is created there once (under a lock file, so two
//!    portable folders starting at once still make one).
//!
//! The proxy signs its leaf certificates with the chosen CA's key, which stays where it is (the
//! user's own profile folders, readable by that user only, as for an installed PhoeCord).
//!
//! [`ensure_trusted`] trusts the chosen CA once per PC and keeps it (no removal on exit). A folder
//! that 1.0.5 or older gave its own CA ([`retire_legacy`]) removes exactly that certificate from
//! Trusted Root (by thumbprint, after the shared one is trusted) and deletes its `ca.pem` / `ca.key`;
//! any other PhoeCord certificate is left alone. Outside portable mode every function here does
//! nothing (`portable == false`), and an installed PhoeCord keeps its CA in its data folder as
//! before.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The 1.0.4 marker's name in the data folder (no longer written).
pub const MARKER: &str = "proxy-ca.trusted";

/// The shared portable CA's folder under `%LOCALAPPDATA%`.
pub const SHARED_DIR: &str = "PhoeCord-Portable";

/// The lock file that makes the shared CA's creation one at a time.
const LOCK: &str = "ca.lock";

/// The certificate store, behind a trait so tests never touch the real one.
pub trait CaStore {
    /// Add the CA in `ca_pem` (Current User > Trusted Root).
    fn add(&self, ca_pem: &Path) -> Result<()>;
    /// Is the certificate in `ca_pem` in the store?
    fn has(&self, ca_pem: &Path) -> Result<bool>;
    /// Remove exactly the certificate in `ca_pem` (by thumbprint), nothing else.
    fn remove(&self, ca_pem: &Path) -> Result<()>;
}

/// The real store (`certutil -user`, no admin).
pub struct RealStore;

impl CaStore for RealStore {
    fn add(&self, ca_pem: &Path) -> Result<()> {
        phoecord_proxy::trust::install(ca_pem)
    }
    fn has(&self, ca_pem: &Path) -> Result<bool> {
        phoecord_proxy::trust::is_trusted(ca_pem)
    }
    fn remove(&self, ca_pem: &Path) -> Result<()> {
        let sha1 = phoecord_proxy::trust::thumbprint(ca_pem)?;
        phoecord_proxy::trust::uninstall_thumbprint(&sha1)?;
        // Like adding, a declined Windows confirmation still exits 0: the store says.
        if phoecord_proxy::trust::is_trusted(ca_pem)? {
            bail!("the certificate is still trusted (the Windows confirmation was declined)");
        }
        Ok(())
    }
}

/// Where a portable PhoeCord looks for the PC's CA.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places {
    /// The installed PhoeCord's data folder (`%APPDATA%\phoecord`).
    pub installed: Option<PathBuf>,
    /// The shared portable CA's folder (`%LOCALAPPDATA%\PhoeCord-Portable`).
    pub shared: Option<PathBuf>,
}

impl Places {
    /// The real folders of this user. `dirs` asks Windows for the known folders, so the portable
    /// folder's own `data\local` / `data\roaming` (given only to the client) never stand in.
    pub fn system() -> Places {
        Places {
            installed: dirs::data_dir().map(|d| d.join("phoecord")),
            shared: dirs::data_local_dir().map(|d| d.join(SHARED_DIR)),
        }
    }

    fn pems(&self) -> impl Iterator<Item = PathBuf> + '_ {
        [&self.installed, &self.shared]
            .into_iter()
            .flatten()
            .map(|d| d.join("ca.pem"))
    }
}

/// Which CA [`choose`] picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The installed PhoeCord's.
    Installed,
    /// The shared portable CA, there already.
    Shared,
    /// The shared portable CA, made just now.
    SharedNew,
}

/// The CA a portable launch uses: `dir` holds `ca.pem` + `ca.key`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub dir: PathBuf,
    pub source: Source,
}

impl Choice {
    pub fn ca_pem(&self) -> PathBuf {
        self.dir.join("ca.pem")
    }
}

/// A CA in `dir` that loads (certificate and key both readable and valid).
fn usable(dir: &Option<PathBuf>) -> Option<&PathBuf> {
    dir.as_ref()
        .filter(|d| phoecord_proxy::ca::Authority::load(d).is_ok())
}

/// Pick the PC's one PhoeCord CA for a portable folder (see the module docs). Creates only the
/// shared CA, and only when neither CA exists; reads the store, never changes it.
pub fn choose(store: &dyn CaStore, places: &Places) -> Result<Choice> {
    if let Some(c) = find(store, places) {
        return Ok(c);
    }
    let Some(dir) = &places.shared else {
        bail!("no %LOCALAPPDATA% folder for the shared PhoeCord certificate");
    };
    let made = create_shared(dir)?;
    Ok(Choice {
        dir: dir.clone(),
        source: if made {
            Source::SharedNew
        } else {
            Source::Shared
        },
    })
}

/// [`choose`] without creating anything: `None` when the PC has no PhoeCord CA yet.
pub fn find(store: &dyn CaStore, places: &Places) -> Option<Choice> {
    let installed = usable(&places.installed);
    let shared = usable(&places.shared);
    let trusted = |d: &PathBuf| store.has(&d.join("ca.pem")).unwrap_or(false);
    let pick = |d: &PathBuf, source| Choice {
        dir: d.clone(),
        source,
    };
    // One that Windows trusts already first: then nothing is added to the store at all.
    installed
        .filter(|d| trusted(d))
        .map(|d| pick(d, Source::Installed))
        .or_else(|| {
            shared
                .filter(|d| trusted(d))
                .map(|d| pick(d, Source::Shared))
        })
        .or_else(|| installed.map(|d| pick(d, Source::Installed)))
        .or_else(|| shared.map(|d| pick(d, Source::Shared)))
}

/// Make the shared CA in `dir` unless another portable PhoeCord did meanwhile. `true` when this
/// call made it.
fn create_shared(dir: &Path) -> Result<bool> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let _lock = CaLock::take(dir)?;
    if phoecord_proxy::ca::Authority::load(dir).is_ok() {
        Ok(false)
    } else {
        phoecord_proxy::ca::Authority::load_or_create(dir).map(|_| true)
    }
}

/// How long one PhoeCord waits for another to make the CA.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// The lock on the shared CA's folder, held until dropped.
///
/// On Windows (the only system with portable mode) it is `ca.lock` opened with no sharing: the
/// system releases it when the holder exits, crash included, so there is no stale lock to take
/// over. The file is never deleted: a create that meets a file whose delete is still pending fails
/// with "Access is denied", which is how one of two folders starting at once used to fail.
struct CaLock {
    #[cfg(windows)]
    _file: std::fs::File,
    #[cfg(not(windows))]
    path: PathBuf,
}

impl CaLock {
    #[cfg(windows)]
    fn take(dir: &Path) -> Result<CaLock> {
        use std::os::windows::fs::OpenOptionsExt;
        /// `ERROR_SHARING_VIOLATION`: another handle has the file open.
        const SHARING_VIOLATION: i32 = 32;
        let path = dir.join(LOCK);
        let started = Instant::now();
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(&path)
            {
                Ok(file) => return Ok(CaLock { _file: file }),
                Err(e)
                    if e.raw_os_error() == Some(SHARING_VIOLATION)
                        && started.elapsed() < LOCK_WAIT =>
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e).with_context(|| format!("locking {}", path.display())),
            }
        }
    }

    /// Elsewhere (tests only): the file's existence is the lock.
    #[cfg(not(windows))]
    fn take(dir: &Path) -> Result<CaLock> {
        let path = dir.join(LOCK);
        let started = Instant::now();
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => return Ok(CaLock { path }),
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists
                        && started.elapsed() < LOCK_WAIT =>
                {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Err(e) => return Err(e).with_context(|| format!("locking {}", path.display())),
            }
        }
    }
}

#[cfg(not(windows))]
impl Drop for CaLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `<data>\proxy-ca.trusted`.
pub fn marker_path(data: &Path) -> PathBuf {
    data.join(MARKER)
}

/// Delete the marker a 1.0.4 session left; the certificate stays. `true` when a marker was there.
pub fn drop_old_marker(portable: bool, data: &Path) -> bool {
    portable && std::fs::remove_file(marker_path(data)).is_ok()
}

/// A portable launch that uses the proxy: make sure the CA at `ca_pem` is trusted. `Ok(false)`
/// when not portable or when it is trusted already (no prompt), `Ok(true)` when it was added now.
pub fn ensure_trusted(
    portable: bool,
    store: &dyn CaStore,
    data: &Path,
    ca_pem: &Path,
) -> Result<bool> {
    if !portable {
        return Ok(false);
    }
    drop_old_marker(portable, data);
    if store.has(ca_pem).unwrap_or(false) {
        return Ok(false);
    }
    if let Err(e) = store.add(ca_pem) {
        bail!(
            "Windows did not trust the PhoeCord certificate. Press \"Yes\" in the Windows \
             certificate window and start again ({e:#})"
        );
    }
    Ok(true)
}

/// What [`retire_legacy`] did with the folder's own CA of 1.0.5 and older.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Legacy {
    /// The folder has no CA of its own (or it is the PC's CA itself): nothing to do.
    None,
    /// It was trusted: removed from the store, and its files deleted.
    Removed,
    /// It was not trusted: only its files deleted.
    Deleted,
}

fn same_cert(a: &Path, b: &Path) -> bool {
    match (
        phoecord_proxy::trust::thumbprint(a),
        phoecord_proxy::trust::thumbprint(b),
    ) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// After the PC's CA (`chosen_pem`) is trusted: the CA an older portable PhoeCord made in this
/// folder's `data` is taken out of Trusted Root, by its own thumbprint only, and its `ca.pem` /
/// `ca.key` deleted. Never touches a certificate that is the installed or shared CA. A refused
/// removal keeps the files, so the next start tries again.
pub fn retire_legacy(
    portable: bool,
    store: &dyn CaStore,
    data: &Path,
    chosen_pem: &Path,
    places: &Places,
) -> Result<Legacy> {
    let pem = data.join("ca.pem");
    if !portable || !pem.is_file() {
        return Ok(Legacy::None);
    }
    if same_cert(&pem, chosen_pem) || places.pems().any(|p| same_cert(&pem, &p)) {
        return Ok(Legacy::None);
    }
    let was_trusted = store.has(&pem).unwrap_or(false);
    if was_trusted {
        store
            .remove(&pem)
            .context("removing this folder's old PhoeCord certificate from Windows")?;
    }
    for f in ["ca.pem", "ca.key"] {
        let _ = std::fs::remove_file(data.join(f));
    }
    Ok(if was_trusted {
        Legacy::Removed
    } else {
        Legacy::Deleted
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// A fake store: the certificates it holds, by thumbprint (by path for a file that is not
    /// there, as in the tests that only count prompts).
    #[derive(Default)]
    struct Fake {
        trusted: RefCell<bool>,
        certs: RefCell<Vec<String>>,
        adds: RefCell<u32>,
        removes: RefCell<Vec<String>>,
        deny_add: bool,
        deny_remove: bool,
    }

    fn id(p: &Path) -> String {
        phoecord_proxy::trust::thumbprint(p).unwrap_or_else(|_| p.display().to_string())
    }

    impl CaStore for Fake {
        fn add(&self, p: &Path) -> Result<()> {
            *self.adds.borrow_mut() += 1;
            if self.deny_add {
                bail!("declined");
            }
            *self.trusted.borrow_mut() = true;
            self.certs.borrow_mut().push(id(p));
            Ok(())
        }
        fn has(&self, p: &Path) -> Result<bool> {
            if !p.is_file() {
                return Ok(*self.trusted.borrow());
            }
            Ok(self.certs.borrow().contains(&id(p)))
        }
        fn remove(&self, p: &Path) -> Result<()> {
            if self.deny_remove {
                bail!("declined");
            }
            let id = id(p);
            self.removes.borrow_mut().push(id.clone());
            self.certs.borrow_mut().retain(|c| *c != id);
            Ok(())
        }
    }

    impl Fake {
        fn trust(&self, pem: &Path) {
            self.certs.borrow_mut().push(id(pem));
        }
        fn count(&self) -> usize {
            self.certs.borrow().len()
        }
    }

    fn pem() -> PathBuf {
        PathBuf::from("ca.pem")
    }

    /// A CA made the way an installed (or older portable) PhoeCord makes one, in `dir`.
    fn make_ca(dir: &Path) -> PathBuf {
        phoecord_proxy::ca::Authority::load_or_create(dir)
            .unwrap()
            .ca_pem_path
    }

    /// A temp PC: `installed` (`%APPDATA%\phoecord`), `shared` (`%LOCALAPPDATA%\PhoeCord-Portable`)
    /// and two portable folders' `data`, all empty.
    struct Pc {
        _t: tempfile::TempDir,
        places: Places,
        folder_a: PathBuf,
        folder_b: PathBuf,
    }

    fn new_pc() -> Pc {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().to_path_buf();
        let folder_a = r.join("a").join("data");
        let folder_b = r.join("b").join("data");
        std::fs::create_dir_all(&folder_a).unwrap();
        std::fs::create_dir_all(&folder_b).unwrap();
        Pc {
            places: Places {
                installed: Some(r.join("roaming").join("phoecord")),
                shared: Some(r.join("local").join(SHARED_DIR)),
            },
            folder_a,
            folder_b,
            _t: t,
        }
    }

    /// One portable launch: choose, trust, retire the folder's own CA.
    fn launch(f: &Fake, pc: &Pc, data: &Path) -> (Choice, Legacy) {
        let c = choose(f, &pc.places).unwrap();
        ensure_trusted(true, f, data, &c.ca_pem()).unwrap();
        let l = retire_legacy(true, f, data, &c.ca_pem(), &pc.places).unwrap();
        (c, l)
    }

    #[test]
    fn reuses_the_installed_phoecords_ca() {
        let pc = new_pc();
        let f = Fake::default();
        let installed = make_ca(pc.places.installed.as_ref().unwrap());
        f.trust(&installed);
        let (c, _) = launch(&f, &pc, &pc.folder_a);
        assert_eq!(c.source, Source::Installed);
        assert_eq!(c.ca_pem(), installed);
        assert_eq!(*f.adds.borrow(), 0, "no prompt: it is trusted already");
        assert!(!pc.places.shared.as_ref().unwrap().exists());
        assert!(!pc.folder_a.join("ca.pem").exists());
        // The proxy can sign with it: the key is readable from there.
        let a = phoecord_proxy::ca::Authority::load(&c.dir).unwrap();
        a.leaf("discord.com").unwrap();
    }

    #[test]
    fn reuses_the_shared_ca() {
        let pc = new_pc();
        let f = Fake::default();
        let shared = make_ca(pc.places.shared.as_ref().unwrap());
        f.trust(&shared);
        let (c, _) = launch(&f, &pc, &pc.folder_a);
        assert_eq!(c.source, Source::Shared);
        assert_eq!(c.ca_pem(), shared);
        assert_eq!(*f.adds.borrow(), 0);
    }

    #[test]
    fn creates_the_shared_ca_once_for_every_folder() {
        let pc = new_pc();
        let f = Fake::default();
        let (a, _) = launch(&f, &pc, &pc.folder_a);
        assert_eq!(a.source, Source::SharedNew);
        assert_eq!(a.dir, *pc.places.shared.as_ref().unwrap());
        assert_eq!(*f.adds.borrow(), 1);
        let first = std::fs::read(a.ca_pem()).unwrap();
        // A second folder, and the first one again: the same CA, no new prompt.
        let (b, _) = launch(&f, &pc, &pc.folder_b);
        let (a2, _) = launch(&f, &pc, &pc.folder_a);
        for c in [&b, &a2] {
            assert_eq!(c.source, Source::Shared);
            assert_eq!(std::fs::read(c.ca_pem()).unwrap(), first);
        }
        assert_eq!(*f.adds.borrow(), 1);
        assert!(
            !pc.places.installed.as_ref().unwrap().exists(),
            "%APPDATA% untouched"
        );
        CaLock::take(pc.places.shared.as_ref().unwrap()).expect("the lock is free");
    }

    #[test]
    fn two_folders_starting_at_once_make_one_shared_ca() {
        // Many rounds: a fault in the hand-over of the lock shows in only some of them.
        for round in 0..50 {
            let t = tempfile::tempdir().unwrap();
            let dir = t.path().join(SHARED_DIR);
            let made: Vec<bool> = std::thread::scope(|s| {
                let h: Vec<_> = (0..4)
                    .map(|_| s.spawn(|| create_shared(&dir).unwrap()))
                    .collect();
                h.into_iter().map(|h| h.join().unwrap()).collect()
            });
            assert_eq!(
                made.iter().filter(|m| **m).count(),
                1,
                "round {round}: {made:?}"
            );
            phoecord_proxy::ca::Authority::load(&dir).unwrap();
            CaLock::take(&dir).expect("the lock is free");
        }
    }

    /// The file a crashed PhoeCord leaves behind holds nothing.
    #[cfg(windows)]
    #[test]
    fn a_lock_file_left_behind_does_not_hold_the_lock() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join(LOCK), "").unwrap();
        assert!(create_shared(t.path()).unwrap());
    }

    #[test]
    fn never_two_phoecord_cas_trusted() {
        // Both exist, the shared one trusted, the installed one not: keep the trusted one.
        let pc = new_pc();
        let f = Fake::default();
        make_ca(pc.places.installed.as_ref().unwrap());
        let shared = make_ca(pc.places.shared.as_ref().unwrap());
        f.trust(&shared);
        let (c, _) = launch(&f, &pc, &pc.folder_a);
        assert_eq!(c.source, Source::Shared);
        assert_eq!((*f.adds.borrow(), f.count()), (0, 1));
        // Neither trusted: the installed one is trusted, and only it.
        let pc2 = new_pc();
        let f = Fake::default();
        let installed = make_ca(pc2.places.installed.as_ref().unwrap());
        make_ca(pc2.places.shared.as_ref().unwrap());
        let (c, _) = launch(&f, &pc2, &pc2.folder_a);
        assert_eq!(c.ca_pem(), installed);
        launch(&f, &pc2, &pc2.folder_b);
        assert_eq!((*f.adds.borrow(), f.count()), (1, 1));
    }

    #[test]
    fn a_folders_own_old_ca_is_removed_and_nothing_else() {
        let pc = new_pc();
        let f = Fake::default();
        // Two folders of 1.0.5 with a CA each, both trusted, and the installed PhoeCord's.
        let old_a = make_ca(&pc.folder_a);
        let old_b = make_ca(&pc.folder_b);
        let installed = make_ca(pc.places.installed.as_ref().unwrap());
        for p in [&old_a, &old_b, &installed] {
            f.trust(p);
        }
        let (id_a, id_b, id_i) = (id(&old_a), id(&old_b), id(&installed));
        let (c, l) = launch(&f, &pc, &pc.folder_a);
        assert_eq!(c.source, Source::Installed);
        assert_eq!(l, Legacy::Removed);
        assert_eq!(*f.removes.borrow(), vec![id_a.clone()]);
        assert!(!f.certs.borrow().contains(&id_a));
        assert!(
            f.certs.borrow().contains(&id_b),
            "another folder's CA stays"
        );
        assert!(f.certs.borrow().contains(&id_i));
        assert!(!pc.folder_a.join("ca.pem").exists() && !pc.folder_a.join("ca.key").exists());
        // Folder b's turn comes when it starts.
        let (_, l) = launch(&f, &pc, &pc.folder_b);
        assert_eq!(l, Legacy::Removed);
        assert_eq!(*f.certs.borrow(), vec![id_i]);
        // Next start: nothing left to do.
        assert_eq!(launch(&f, &pc, &pc.folder_a).1, Legacy::None);
    }

    #[test]
    fn an_old_ca_that_is_not_trusted_only_loses_its_files() {
        let pc = new_pc();
        let f = Fake::default();
        make_ca(&pc.folder_a);
        let (_, l) = launch(&f, &pc, &pc.folder_a);
        assert_eq!(l, Legacy::Deleted);
        assert!(f.removes.borrow().is_empty());
        assert!(!pc.folder_a.join("ca.key").exists());
    }

    #[test]
    fn a_refused_removal_keeps_the_old_files_for_next_time() {
        let pc = new_pc();
        let f = Fake {
            deny_remove: true,
            ..Fake::default()
        };
        let old = make_ca(&pc.folder_a);
        f.trust(&old);
        let c = choose(&f, &pc.places).unwrap();
        ensure_trusted(true, &f, &pc.folder_a, &c.ca_pem()).unwrap();
        assert!(retire_legacy(true, &f, &pc.folder_a, &c.ca_pem(), &pc.places).is_err());
        assert!(old.exists() && pc.folder_a.join("ca.key").exists());
    }

    #[test]
    fn the_pcs_ca_in_the_data_folder_is_never_retired() {
        // PHOECORD_DATA pointing at the installed folder: its CA is the chosen one, kept.
        let pc = new_pc();
        let f = Fake::default();
        let installed_dir = pc.places.installed.clone().unwrap();
        let pem = make_ca(&installed_dir);
        f.trust(&pem);
        let (_, l) = launch(&f, &pc, &installed_dir);
        assert_eq!(l, Legacy::None);
        assert!(pem.exists() && f.count() == 1);
        assert_eq!(
            retire_legacy(false, &f, &pc.folder_a, &pem, &pc.places).unwrap(),
            Legacy::None
        );
    }

    #[test]
    fn the_first_portable_launch_trusts_once_and_keeps_it() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        assert!(ensure_trusted(true, &f, d.path(), &pem()).unwrap());
        assert!(*f.trusted.borrow());
        // The next launch: already trusted, no second prompt.
        assert!(!ensure_trusted(true, &f, d.path(), &pem()).unwrap());
        assert_eq!(*f.adds.borrow(), 1);
        assert!(!marker_path(d.path()).exists());
    }

    #[test]
    fn a_certificate_trusted_before_needs_no_prompt() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        *f.trusted.borrow_mut() = true;
        assert!(!ensure_trusted(true, &f, d.path(), &pem()).unwrap());
        assert_eq!(*f.adds.borrow(), 0);
    }

    #[test]
    fn not_portable_touches_nothing() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        std::fs::write(marker_path(d.path()), "x\n").unwrap();
        assert!(!ensure_trusted(false, &f, d.path(), &pem()).unwrap());
        assert!(!drop_old_marker(false, d.path()));
        assert_eq!(*f.adds.borrow(), 0);
        assert!(marker_path(d.path()).exists());
    }

    #[test]
    fn an_old_marker_is_deleted_and_the_certificate_kept() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        *f.trusted.borrow_mut() = true;
        std::fs::write(
            marker_path(d.path()),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        ensure_trusted(true, &f, d.path(), &pem()).unwrap();
        assert!(!marker_path(d.path()).exists());
        assert!(*f.trusted.borrow());
    }

    #[test]
    fn a_declined_prompt_says_to_press_yes_and_start_again() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake {
            deny_add: true,
            ..Fake::default()
        };
        let e = ensure_trusted(true, &f, d.path(), &pem()).unwrap_err();
        let msg = format!("{e:#}");
        assert!(msg.contains("Press \"Yes\""), "{msg}");
        assert!(msg.contains("start again"), "{msg}");
    }
}
