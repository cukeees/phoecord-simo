//! Append-only log file of the loader: `%LOCALAPPDATA%\PhoeCord\loader.log` on Windows,
//! `loader.log` in PhoeCord's data folder on Linux and macOS ([`linux_data_dir`], [`mac_data_dir`]: where the proxy and the
//! CLI keep `ca.pem` and the plugins, `~/.local/share/phoecord` by default).
//!
//! Plain `std::fs`, no logging framework: the loader lives inside someone else's process and must
//! not install global state (a `tracing` subscriber, a panic hook) the client could trip over.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// `<local app data>/PhoeCord/loader.log`.
pub fn log_path(local_app_data: Option<OsString>) -> Option<PathBuf> {
    let base = PathBuf::from(local_app_data?);
    (!base.as_os_str().is_empty()).then(|| base.join("PhoeCord").join("loader.log"))
}

/// PhoeCord's data folder on Linux, as `phoecord_transport::config::Paths::resolve` finds it:
/// `$PHOECORD_DATA`, else `$XDG_DATA_HOME/phoecord` (an absolute one only, as the XDG spec and the
/// `dirs` crate want), else `$HOME/.local/share/phoecord`. The loader runs inside the client, which
/// `phoecord launch` started with its own environment, so both ends read the same variables.
pub fn linux_data_dir(
    phoecord_data: Option<OsString>,
    xdg_data_home: Option<OsString>,
    home: Option<OsString>,
) -> Option<PathBuf> {
    let set = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(d) = set(phoecord_data) {
        return Some(d);
    }
    // Absolute the Linux way, whatever OS runs the tests.
    let base = match set(xdg_data_home).filter(|p| p.to_string_lossy().starts_with('/')) {
        Some(xdg) => xdg,
        None => set(home)?.join(".local").join("share"),
    };
    Some(base.join("phoecord"))
}

/// PhoeCord's data folder on macOS (P.89), as the proxy finds it: `$PHOECORD_DATA`, else
/// `$HOME/Library/Application Support/phoecord`.
pub fn mac_data_dir(phoecord_data: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let set = |v: Option<OsString>| v.filter(|v| !v.is_empty()).map(PathBuf::from);
    set(phoecord_data).or_else(|| {
        set(home).map(|h| {
            h.join("Library")
                .join("Application Support")
                .join("phoecord")
        })
    })
}

/// [`linux_data_dir`] (or [`mac_data_dir`] on macOS) from this process's environment.
pub fn data_dir_from_env() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        return mac_data_dir(std::env::var_os("PHOECORD_DATA"), std::env::var_os("HOME"));
    }
    linux_data_dir(
        std::env::var_os("PHOECORD_DATA"),
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("HOME"),
    )
}

/// Default location: from the `LOCALAPPDATA` environment variable on Windows, in PhoeCord's data
/// folder on Linux.
pub fn default_log_path() -> Option<PathBuf> {
    // The unit tests run on a developer's PC: their lines stay out of its real log.
    if cfg!(test) {
        let dir = std::env::temp_dir().join("phoecord-loader-tests");
        return Some(dir.join("loader.log"));
    }
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        return data_dir_from_env().map(|d| d.join("loader.log"));
    }
    log_path(phoecord_core::portable::local_app_data())
}

/// One line: `[<unix seconds>.<millis>] [pid <pid>] <message>`.
pub fn format_line(now: SystemTime, pid: u32, msg: &str) -> String {
    let d = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    format!(
        "[{}.{:03}] [pid {pid}] {msg}\n",
        d.as_secs(),
        d.subsec_millis()
    )
}

/// Appends a line, creating the folder and file if needed.
pub fn append(path: &Path, msg: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(format_line(SystemTime::now(), std::process::id(), msg).as_bytes())
}

/// Past this size the log is set aside when a client starts. "Collect logs" takes as much of a log.
const MAX_BYTES: u64 = 4 * 1024 * 1024;
/// What the new log takes over at most, in whole sessions (one is some 30 KB, a long one 300 KB).
const KEEP_BYTES: u64 = 2 * 1024 * 1024;

/// `loader.log.old`, beside the log, as `proxy.log.old` is.
fn old_path(path: &Path) -> PathBuf {
    path.with_extension("log.old")
}

/// Held by the one client that sets the log aside; freed by the system when that client dies.
/// `None`: another one is at it.
#[cfg(windows)]
fn rotation_lock(path: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(path.with_extension("log.lock"))
        .ok()
}

/// As on Windows, with a lock on the log's folder, so no lock file is left behind.
#[cfg(unix)]
fn rotation_lock(path: &Path) -> Option<File> {
    use std::os::fd::AsRawFd;
    let dir = File::open(path.parent()?).ok()?;
    // SAFETY: `dir` is open for the whole call; `flock` touches no memory of ours.
    (unsafe { libc::flock(dir.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(dir)
}

/// The pid of a line written by [`format_line`].
fn line_pid(line: &[u8]) -> Option<&[u8]> {
    const MARK: &[u8] = b"] [pid ";
    let at = line.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let len = line[at..].iter().position(|&b| b == b']')?;
    Some(&line[at..at + len])
}

/// Whether the line is the one every client start writes (the three entries).
fn starts_session(line: &[u8]) -> bool {
    let has = |what: &[u8]| line.windows(what.len()).any(|w| w == what);
    has(b"] phoecord-loader ") && (has(b" started in ") || has(b" gate-only: "))
}

/// Where the first session that is whole in `text` (the end of a log) begins. A start writes a few
/// lines before the one that names it, and two clients' lines can alternate, so a session begins
/// at the first line of its process. One that begins on the very first line may have begun earlier.
fn first_whole_session(text: &[u8]) -> Option<usize> {
    let mut begins: HashMap<&[u8], usize> = HashMap::new();
    let mut named: HashMap<&[u8], bool> = HashMap::new();
    let mut first: Option<usize> = None;
    let mut at = 0;
    for line in text.split_inclusive(|&b| b == b'\n') {
        if let Some(pid) = line_pid(line) {
            if starts_session(line) {
                // The same pid again, much later: another process.
                if named.insert(pid, true).is_some() {
                    begins.insert(pid, at);
                }
                let begin = *begins.entry(pid).or_insert(at);
                if begin > 0 {
                    first = Some(first.map_or(begin, |f| f.min(begin)));
                }
            } else {
                begins.entry(pid).or_insert(at);
            }
        }
        at += line.len();
    }
    first
}

/// The last whole sessions of the log at `path`, `keep` bytes at most.
fn last_sessions(path: &Path, keep: u64) -> io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    let from = f.metadata()?.len().saturating_sub(keep);
    f.seek(SeekFrom::Start(from))?;
    let mut text = Vec::new();
    f.take(keep).read_to_end(&mut text)?;
    // The first line is cut.
    let line = text.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    text.drain(..line);
    let begin = first_whole_session(&text).unwrap_or(text.len());
    text.drain(..begin);
    Ok(text)
}

/// Sets a log larger than `max` aside as `loader.log.old` and begins a new one with its last whole
/// sessions, so `loader.log` alone still shows the crash before this start.
///
/// Other clients write meanwhile, each line with its own open: a rename loses none of them (a line
/// lands in one file or the other), and the sessions are appended, never written over a line that
/// came first. Two clients that start at once set it aside once: the size is read under the lock.
fn set_aside(path: &Path, max: u64, keep: u64) -> io::Result<()> {
    let large = || fs::metadata(path).is_ok_and(|m| m.len() > max);
    if !large() {
        return Ok(());
    }
    let Some(_lock) = rotation_lock(path) else {
        return Ok(());
    };
    if !large() {
        return Ok(());
    }
    let old = old_path(path);
    fs::rename(path, &old)?;
    let mut text = format_line(
        SystemTime::now(),
        std::process::id(),
        "the log grew large: everything before this start is in loader.log.old, its last sessions \
         are repeated here",
    )
    .into_bytes();
    text.extend(last_sessions(&old, keep)?);
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(&text)
}

/// Logger that never fails the caller: a log problem must not affect the client.
pub struct Logger(Option<PathBuf>);

impl Logger {
    pub fn new(path: Option<PathBuf>) -> Logger {
        Logger(path)
    }

    pub fn from_env() -> Logger {
        Logger(default_log_path())
    }

    /// Before a client start's first line: keeps the log from growing for ever ([`set_aside`]).
    pub fn begin_session(&self) {
        if let Some(p) = &self.0 {
            let _ = set_aside(p, MAX_BYTES, KEEP_BYTES);
        }
    }

    pub fn log(&self, msg: &str) {
        if let Some(p) = &self.0 {
            let _ = append(p, msg);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mac_data_dir_is_application_support_unless_set() {
        use super::mac_data_dir;
        assert_eq!(
            mac_data_dir(None, Some("/Users/u".into())),
            Some(std::path::PathBuf::from(
                "/Users/u/Library/Application Support/phoecord"
            ))
        );
        assert_eq!(
            mac_data_dir(Some("/x".into()), Some("/Users/u".into())),
            Some(std::path::PathBuf::from("/x"))
        );
        assert_eq!(mac_data_dir(Some("".into()), None), None);
    }

    use super::*;
    use std::time::Duration;

    #[test]
    fn path_layout() {
        assert_eq!(
            log_path(Some("C:/Users/x/AppData/Local".into())),
            Some(PathBuf::from(
                "C:/Users/x/AppData/Local/PhoeCord/loader.log"
            ))
        );
        assert_eq!(log_path(None), None);
        assert_eq!(log_path(Some("".into())), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_linux_data_folder_follows_the_proxy_s() {
        let d = |p: Option<&str>, x: Option<&str>, h: Option<&str>| {
            linux_data_dir(p.map(Into::into), x.map(Into::into), h.map(Into::into))
        };
        assert_eq!(
            d(None, None, Some("/home/u")),
            Some(PathBuf::from("/home/u/.local/share/phoecord"))
        );
        assert_eq!(
            d(None, Some("/data/xdg"), Some("/home/u")),
            Some(PathBuf::from("/data/xdg/phoecord"))
        );
        assert_eq!(
            d(None, Some("relative/xdg"), Some("/home/u")),
            Some(PathBuf::from("/home/u/.local/share/phoecord")),
            "a relative XDG_DATA_HOME is ignored"
        );
        assert_eq!(
            d(Some("/tmp/pc"), Some("/data/xdg"), Some("/home/u")),
            Some(PathBuf::from("/tmp/pc"))
        );
        assert_eq!(d(None, None, None), None);
        assert_eq!(d(Some(""), Some(""), Some("")), None);
    }

    #[test]
    fn line_format() {
        let t = UNIX_EPOCH + Duration::from_millis(1_700_000_000_042);
        assert_eq!(format_line(t, 7, "hi"), "[1700000000.042] [pid 7] hi\n");
    }

    #[test]
    fn appends_and_creates_folders() {
        let dir = std::env::temp_dir().join(format!("phoecord-log-test-{}", std::process::id()));
        let path = dir.join("PhoeCord").join("loader.log");
        let log = Logger::new(Some(path.clone()));
        log.log("one");
        log.log("two");
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(text.lines().next().unwrap().ends_with("one"));
    }

    fn line(pid: u32, msg: &str) -> String {
        format_line(UNIX_EPOCH, pid, msg)
    }

    /// A start as the Windows entry writes it: a line before the one that names it.
    fn session(pid: u32, body: usize) -> String {
        line(pid, "portable: root R")
            + &line(pid, "phoecord-loader 1.4.4 started in Discord.exe")
            + &"x"
                .repeat(body)
                .as_bytes()
                .chunks(20)
                .map(|c| line(pid, &String::from_utf8_lossy(c)))
                .collect::<String>()
    }

    fn after_first_line(path: &Path) -> String {
        let text = fs::read_to_string(path).unwrap();
        text.split_once('\n').unwrap().1.to_string()
    }

    #[test]
    fn a_large_log_is_set_aside_and_its_last_sessions_stay_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loader.log");
        let last = session(3, 150) + &session(4, 150);
        let all = session(1, 900) + &session(2, 900) + &last;
        fs::write(&path, &all).unwrap();
        set_aside(&path, all.len() as u64, 1200).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), all, "not over the size");
        assert!(!old_path(&path).exists());
        set_aside(&path, 2000, 1200).unwrap();
        assert_eq!(fs::read_to_string(old_path(&path)).unwrap(), all);
        assert_eq!(after_first_line(&path), last);
        let names = fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(names, 2, "no lock file is left");
    }

    #[test]
    fn a_session_larger_than_what_is_kept_is_whole_in_the_old_log() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loader.log");
        let all = session(1, 10) + &session(2, 3000);
        fs::write(&path, &all).unwrap();
        set_aside(&path, 2000, 1200).unwrap();
        assert_eq!(fs::read_to_string(old_path(&path)).unwrap(), all);
        assert_eq!(after_first_line(&path), "");
    }

    #[test]
    fn a_session_is_whole_between_another_client_s_lines() {
        let cut = line(1, "of a session begun before");
        let kept = line(2, "portable: root R")
            + &line(1, "more")
            + &line(2, "phoecord-loader 1.4.4 gate-only: only the access gate")
            + &session(3, 5);
        assert_eq!(
            first_whole_session((cut.clone() + &kept).as_bytes()),
            Some(cut.len())
        );
        // The start of the only session is not there, or may not be all of it.
        assert_eq!(first_whole_session(cut.as_bytes()), None);
        assert_eq!(first_whole_session(session(2, 5).as_bytes()), None);
        // A pid given out again is another session.
        let again = session(2, 5) + &session(2, 6);
        assert!(first_whole_session(again.as_bytes()).unwrap() > session(2, 5).len() / 2);
        // The web view host's line starts no session.
        let host = cut
            + &line(
                5,
                "phoecord-loader 1.4.4 in the web view host: frame scripts",
            );
        assert_eq!(first_whole_session(host.as_bytes()), None);
    }

    /// Clients that start at once while others write: one of them sets the log aside, and every
    /// line is in one of the two files.
    #[test]
    fn clients_starting_and_writing_at_once_lose_no_line() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loader.log");
        let before = session(1, 1500) + &session(2, 1500) + &session(3, 200);
        fs::write(&path, &before).unwrap();
        let max = 3500;
        std::thread::scope(|s| {
            for t in 0..6 {
                let path = &path;
                s.spawn(move || {
                    for n in 0..5 {
                        append(path, &format!("line {t}.{n}.")).unwrap();
                        set_aside(path, max, 1200).unwrap();
                    }
                });
            }
        });
        let old = fs::read_to_string(old_path(&path)).unwrap();
        let new = fs::read_to_string(&path).unwrap();
        assert!(old.starts_with(&before), "set aside once, not replaced");
        assert_eq!(new.matches("the log grew large").count(), 1);
        assert!(new.contains(&session(3, 200)));
        for t in 0..6 {
            for n in 0..5 {
                let l = format!("line {t}.{n}.");
                assert!(old.contains(&l) || new.contains(&l), "{l}");
            }
        }
    }
}
