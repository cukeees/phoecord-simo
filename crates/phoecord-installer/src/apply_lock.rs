//! One PhoeCord update is put in at a time.
//!
//! Two starts can come together: a second click on the shortcut while the setup runs, or the proxy
//! and Discord both starting at sign-in. Each found the same download ready and started a setup of
//! its own; the second one ended the `phoecord.exe` the first had just used to open Discord.
//!
//! The lock is `<data>/updates/apply.lock`, held by the operating system, not by the file being
//! there: it ends with the process that holds it, however that ends. On Windows the file is open
//! without sharing and the setup gets the open file as its standard input
//! ([`ApplyLock::into_stdin`]), so the lock lives until the setup is done although the process that
//! started it is long gone. (NSIS starts programs without passing its handles on.) Elsewhere it is
//! `flock`, held by the process that replaces the files. A setup started by hand or by an older
//! PhoeCord does not hold it: the setup's own mutex (`installer.nsi`) keeps those apart.

use std::fs::File;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

pub const FILE: &str = "apply.lock";

/// How long a start waits for an update that another one is putting in.
pub const WAIT: Duration = Duration::from_secs(60);

/// Held until dropped.
#[derive(Debug)]
pub struct ApplyLock(#[cfg_attr(not(windows), allow(dead_code))] File);

impl ApplyLock {
    /// Takes the lock in `dir` (`<data>/updates`); `None` when another process holds it.
    pub fn take(dir: &Path) -> io::Result<Option<ApplyLock>> {
        std::fs::create_dir_all(dir)?;
        Ok(open(&dir.join(FILE))?.map(ApplyLock))
    }

    /// Whether another process holds the lock in `dir`. Creates nothing.
    #[must_use]
    pub fn is_held(dir: &Path) -> bool {
        let file = dir.join(FILE);
        file.is_file() && matches!(open(&file), Ok(None))
    }

    /// Waits until nobody holds the lock in `dir`, at most `limit`. `false`: still held.
    pub fn wait(dir: &Path, limit: Duration) -> bool {
        let start = Instant::now();
        while ApplyLock::is_held(dir) {
            if start.elapsed() >= limit {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    }

    /// The lock as the standard input of the setup about to start, which then holds it.
    #[cfg(windows)]
    pub fn into_stdin(self) -> std::process::Stdio {
        self.0.into()
    }
}

/// `file` opened and locked; `None` when another process holds it.
#[cfg(windows)]
pub(crate) fn open(file: &Path) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt;
    /// `ERROR_SHARING_VIOLATION`: another process has the file open.
    const SHARING_VIOLATION: i32 = 32;
    match File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(file)
    {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error() == Some(SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}

/// `file` opened and locked; `None` when another process holds it.
#[cfg(unix)]
pub(crate) fn open(file: &Path) -> io::Result<Option<File>> {
    use rustix::fs::{FlockOperation, flock};
    let f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(file)?;
    match flock(&f, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(f)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_at_a_time_and_a_left_over_file_blocks_nobody() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("updates");
        assert!(!ApplyLock::is_held(&dir));
        assert!(!dir.exists(), "asking creates nothing");
        let lock = ApplyLock::take(&dir).unwrap().expect("free");
        assert!(ApplyLock::is_held(&dir));
        assert!(ApplyLock::take(&dir).unwrap().is_none());
        assert!(!ApplyLock::wait(&dir, Duration::from_millis(150)));
        drop(lock);
        // What a crash leaves: the file, held by nobody.
        assert!(dir.join(FILE).is_file());
        assert!(ApplyLock::wait(&dir, Duration::ZERO));
        assert!(ApplyLock::take(&dir).unwrap().is_some());
    }

    /// The process that started the setup is gone, the setup still holds the lock.
    #[cfg(windows)]
    #[test]
    fn the_started_setup_holds_the_lock_until_it_ends() {
        let t = tempfile::tempdir().unwrap();
        let lock = ApplyLock::take(t.path()).unwrap().unwrap();
        let mut setup = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdin(lock.into_stdin())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert!(ApplyLock::is_held(t.path()));
        setup.kill().unwrap();
        setup.wait().unwrap();
        assert!(ApplyLock::wait(t.path(), Duration::from_secs(5)));
    }
}
