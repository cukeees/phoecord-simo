//! ExportMessages' files: the plugin asks for messages from the newest back, a page at a time,
//! and a file reads from the oldest on. Each page is written at once to a spool in PhoeCord's own
//! folder (`<data>/export`), so nothing but the pages' places is kept in memory; [`Spool::save`]
//! then writes the pages in reverse into a new file of the Downloads folder.
//!
//! The spool is deleted when it is dropped (saved, or cancelled). One that a crash or a closed
//! client left behind is deleted at the next start once it is a day old ([`clean`]): another
//! running client may be writing a younger one.

use crate::download::{claim, downloads, file_name};
use phoecord_plugins::outside::ExportFile;
use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The spools' extension.
const EXTENSION: &str = "part";
/// A spool nobody wrote to for this long is left over.
const LEFT_OVER: Duration = Duration::from_secs(24 * 60 * 60);

/// Where spools are.
pub fn folder() -> PathBuf {
    phoecord_transport::config::Paths::resolve()
        .data
        .join("export")
}

/// Pages written so far.
pub struct Spool {
    path: PathBuf,
    /// `None` only while dropping.
    file: Option<File>,
    /// Each page's length, in the order they came.
    pages: Vec<u64>,
    len: u64,
    /// Where [`Spool::save`] puts the file.
    target: PathBuf,
}

impl Spool {
    /// An empty spool in `dir`, for a file in `target`.
    pub fn new(dir: &Path, target: &Path) -> io::Result<Spool> {
        std::fs::create_dir_all(dir)?;
        for n in 0..1000 {
            let path = dir.join(format!("{}-{n}.{EXTENSION}", std::process::id()));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => {
                    return Ok(Spool {
                        path,
                        file: Some(file),
                        pages: Vec::new(),
                        len: 0,
                        target: target.to_path_buf(),
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    fn file(&mut self) -> io::Result<&mut File> {
        self.file
            .as_mut()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn copy_to(&mut self, out: &mut File, head: &str, between: &str, tail: &str) -> io::Result<()> {
        let mut out = BufWriter::new(out);
        out.write_all(head.as_bytes())?;
        let mut end = self.len;
        for (i, len) in self.pages.clone().into_iter().rev().enumerate() {
            if i > 0 {
                out.write_all(between.as_bytes())?;
            }
            end -= len;
            let file = self.file()?;
            file.seek(SeekFrom::Start(end))?;
            if io::copy(&mut file.take(len), &mut out)? != len {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        out.write_all(tail.as_bytes())?;
        out.flush()
    }
}

impl ExportFile for Spool {
    fn write(&mut self, page: &str) -> io::Result<()> {
        let at = self.len;
        let file = self.file()?;
        file.seek(SeekFrom::Start(at))?;
        // A page that did not fit is written over by the next try: `len` stays.
        file.write_all(page.as_bytes())?;
        self.len += page.len() as u64;
        self.pages.push(page.len() as u64);
        Ok(())
    }

    fn save(&mut self, name: &str, head: &str, between: &str, tail: &str) -> io::Result<String> {
        let (path, mut out) =
            claim(&self.target, &file_name(name)).ok_or(io::ErrorKind::PermissionDenied)?;
        match self.copy_to(&mut out, head, between, tail) {
            Ok(()) => Ok(path.display().to_string()),
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&path);
                Err(e)
            }
        }
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        self.file = None;
        let _ = std::fs::remove_file(&self.path);
    }
}

/// A new spool for a file in the Downloads folder.
pub fn start() -> io::Result<Box<dyn ExportFile>> {
    Ok(Box::new(Spool::new(&folder(), &downloads())?))
}

/// Deletes the spools in `dir` that were last written before `now` by [`LEFT_OVER`] or more.
pub fn clean(dir: &Path, now: SystemTime) {
    let Ok(files) = std::fs::read_dir(dir) else {
        return;
    };
    for f in files.flatten() {
        let old = f
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age >= LEFT_OVER);
        if old && f.path().extension().is_some_and(|e| e == EXTENSION) {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_come_back_oldest_first_and_the_spool_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (spools, target) = (dir.path().join("export"), dir.path().join("dl"));
        std::fs::create_dir_all(&target).unwrap();
        let mut s = Spool::new(&spools, &target).unwrap();
        for page in ["5,6", "3,4", "é,2"] {
            s.write(page).unwrap();
        }
        let path = s.save("a:b.json", "[", ",", "]").unwrap();
        assert_eq!(Path::new(&path), target.join("a_b.json"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[é,2,3,4,5,6]");
        // A second one never writes over the first, and one with no page is only its ends.
        let mut empty = Spool::new(&spools, &target).unwrap();
        let second = empty.save("a:b.json", "[", ",", "]").unwrap();
        assert_eq!(Path::new(&second), target.join("a_b (1).json"));
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "[]");
        drop((s, empty));
        assert_eq!(std::fs::read_dir(&spools).unwrap().count(), 0);
    }

    #[test]
    fn a_file_that_cannot_be_saved_keeps_the_pages() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("later");
        let mut s = Spool::new(dir.path(), &target).unwrap();
        s.write("x").unwrap();
        assert!(s.save("a.txt", "", "", "").is_err());
        std::fs::create_dir_all(&target).unwrap();
        let path = s.save("a.txt", "", "", "").unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "x");
    }

    #[test]
    fn a_hundred_thousand_messages_go_through_in_pages() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Spool::new(&dir.path().join("e"), dir.path()).unwrap();
        for page in (0..1000).rev() {
            let text: Vec<String> = (0..100).map(|i| format!("{}", page * 100 + i)).collect();
            s.write(&text.join("\n")).unwrap();
        }
        assert_eq!(s.pages.len(), 1000);
        let path = s.save("big.txt", "", "\n", "\n").unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        assert!(text.lines().enumerate().all(|(i, l)| l == i.to_string()));
        assert_eq!(text.lines().count(), 100_000);
    }

    #[test]
    fn only_old_spools_are_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("1-0.part"), "x").unwrap();
        std::fs::write(dir.path().join("mine.txt"), "x").unwrap();
        clean(dir.path(), SystemTime::now());
        assert!(dir.path().join("1-0.part").exists());
        clean(dir.path(), SystemTime::now() + LEFT_OVER * 2);
        assert!(!dir.path().join("1-0.part").exists());
        assert!(dir.path().join("mine.txt").exists());
        clean(&dir.path().join("none"), SystemTime::now());
    }
}
