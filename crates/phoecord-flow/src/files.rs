//! Reading files so that nobody can change them between the check and the use.

use crate::table::Table;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Opens `path` for reading; while the handle is open nobody can write, replace or delete the file
/// (Windows), nor rename a folder above it.
pub fn open_locked(path: &Path) -> io::Result<File> {
    let mut o = File::options();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        o.share_mode(FILE_SHARE_READ);
    }
    o.open(path)
}

/// At most `limit` bytes of `path`; a bigger file is an error.
pub fn read_limited(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_locked(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::other("the file is too big"));
    }
    Ok(bytes)
}

fn hash(file: &mut File) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0; 64 << 10];
    loop {
        match file.read(&mut buf)? {
            0 => return Ok(hex(&h.finalize())),
            n => h.update(&buf[..n]),
        }
    }
}

/// What an antivirus did to `name`, if this error looks like it. Windows says it outright for a file
/// found infected (225, 226); one that vanished, or that even an administrator may not open, was most
/// likely taken by one too, and that is how it is said.
pub fn blocked(name: &str, e: &io::Error) -> Option<String> {
    const VIRUS_INFECTED: i32 = 225;
    const VIRUS_DELETED: i32 = 226;
    if cfg!(windows) && matches!(e.raw_os_error(), Some(VIRUS_INFECTED | VIRUS_DELETED)) {
        return Some(format!("{name} was blocked by an antivirus"));
    }
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
    .then(|| format!("{name} was blocked or removed, most likely by an antivirus"))
}

/// A file that is not as it was installed.
#[derive(Debug, PartialEq, Eq)]
pub struct Broken {
    pub name: String,
    /// By an antivirus, as far as can be told ([`blocked`]).
    pub blocked: bool,
    /// For the user; names the file.
    pub why: String,
}

impl Broken {
    pub fn new(name: &str, e: &io::Error) -> Broken {
        let taken = blocked(name, e);
        Broken {
            name: name.to_string(),
            blocked: taken.is_some(),
            why: taken.unwrap_or_else(|| format!("{name} cannot be read: {e}")),
        }
    }
}

/// Checks every pinned file in `dir`. The handles keep the files as they are: hold them until winws2
/// has started.
pub fn check_all(dir: &Path, table: &Table) -> Result<Vec<File>, Broken> {
    let mut held = Vec::new();
    for f in &table.files {
        let bad = |e| Broken::new(&f.name, &e);
        let mut file = open_locked(&dir.join(&f.name)).map_err(bad)?;
        if hash(&mut file).map_err(bad)? != f.sha256 {
            return Err(Broken {
                name: f.name.clone(),
                blocked: false,
                why: format!("{} is not the file PhoeCord installed", f.name),
            });
        }
        held.push(file);
    }
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::PinnedFile;

    fn table_of(files: &[(&str, &[u8])]) -> Table {
        Table {
            revision: 1,
            common: vec![],
            strategies: vec![],
            files: files
                .iter()
                .map(|(n, b)| PinnedFile {
                    name: n.to_string(),
                    sha256: sha256_hex(b),
                })
                .collect(),
        }
    }

    #[test]
    fn a_changed_or_missing_file_is_named() {
        let d = tempfile::tempdir().unwrap();
        let t = table_of(&[("a.exe", b"one"), ("b.sys", b"two")]);
        std::fs::write(d.path().join("a.exe"), b"one").unwrap();
        let e = check_all(d.path(), &t).unwrap_err();
        assert_eq!((e.name.as_str(), e.blocked), ("b.sys", true));
        assert!(e.why.contains("b.sys") && e.why.contains("antivirus"));
        std::fs::write(d.path().join("b.sys"), b"twO").unwrap();
        // Changed is not blocked: no antivirus is blamed for it.
        let e = check_all(d.path(), &t).unwrap_err();
        assert_eq!((e.name.as_str(), e.blocked), ("b.sys", false));
        assert!(e.why.contains("b.sys") && !e.why.contains("antivirus"));
        std::fs::write(d.path().join("b.sys"), b"two").unwrap();
        assert_eq!(check_all(d.path(), &t).unwrap().len(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn windows_own_word_for_it_is_told_as_certain() {
        for code in [225, 226] {
            let t = blocked("winws2.exe", &io::Error::from_raw_os_error(code)).unwrap();
            assert_eq!(t, "winws2.exe was blocked by an antivirus");
        }
        let denied = blocked("winws2.exe", &io::Error::from_raw_os_error(5)).unwrap();
        assert!(denied.contains("most likely"));
        // A full disk is not an antivirus.
        assert_eq!(blocked("x", &io::Error::from_raw_os_error(112)), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_checked_file_cannot_be_replaced_while_held() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.exe");
        std::fs::write(&p, b"one").unwrap();
        let held = check_all(d.path(), &table_of(&[("a.exe", b"one")])).unwrap();
        assert!(std::fs::write(&p, b"evil").is_err());
        assert!(std::fs::remove_file(&p).is_err());
        assert!(std::fs::rename(&p, d.path().join("b.exe")).is_err());
        drop(held);
        std::fs::write(&p, b"free").unwrap();
    }

    #[test]
    fn a_big_file_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x");
        std::fs::write(&p, [0; 11]).unwrap();
        assert!(read_limited(&p, 10).is_err());
        assert_eq!(read_limited(&p, 11).unwrap().len(), 11);
    }
}
