//! The loader ↔ proxy IPC ([`crate::ipc`]) over a Unix domain socket: `crate::pipe` on Linux and
//! the other Unix systems (task 3.4.3), with the API of the Windows named pipe (`pipe.rs`).
//!
//! The socket is per user, like the pipe: `$XDG_RUNTIME_DIR/phoecord/loader.sock`, or
//! `/tmp/phoecord-<uid>/loader.sock` without a runtime folder ([`socket_path`]). Who may connect:
//!
//! - the folder is created `0700` and must belong to this user and be closed to everyone else, or
//!   the server refuses to bind (another user could have prepared it in `/tmp`);
//! - the socket file is `0600`;
//! - every accepted connection's peer must run as this user (`SO_PEERCRED`, `getpeereid` on
//!   macOS), else it is dropped.
//!
//! A second server for the same path is refused while the first one answers (the name is taken,
//! as `FILE_FLAG_FIRST_PIPE_INSTANCE` makes it on Windows); a socket file nobody answers on (a
//! proxy that crashed) is replaced.

use std::{
    ffi::OsString,
    fs, io,
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// One connection to the proxy (a `File` over the named pipe on Windows).
pub type Conn = UnixStream;

/// The socket's file name in its folder.
pub const SOCKET_FILE: &str = "loader.sock";

/// This process's user id.
pub fn current_uid() -> u32 {
    // SAFETY: `getuid` takes no arguments and cannot fail.
    unsafe { libc::getuid() }
}

/// The socket for user `uid`: in `runtime_dir` (`$XDG_RUNTIME_DIR`, when it is set and absolute),
/// else in a per-user folder of `tmp`.
pub fn socket_path(runtime_dir: Option<OsString>, uid: u32, tmp: &Path) -> PathBuf {
    let runtime = runtime_dir
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .filter(|d| d.is_absolute());
    match runtime {
        Some(d) => d.join("phoecord").join(SOCKET_FILE),
        None => tmp.join(format!("phoecord-{uid}")).join(SOCKET_FILE),
    }
}

/// The socket path for the current user, as text (the proxy logs it; the loader connects to it).
pub fn current_pipe_name() -> io::Result<String> {
    socket_path(
        std::env::var_os("XDG_RUNTIME_DIR"),
        current_uid(),
        Path::new("/tmp"),
    )
    .into_os_string()
    .into_string()
    .map_err(|p| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "the socket path is not UTF-8: {}",
                PathBuf::from(p).display()
            ),
        )
    })
}

/// Creates `dir` for this user only, or checks that an existing one is: owned by `uid` and closed
/// to group and others.
fn private_dir(dir: &Path, uid: u32) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() || m.uid() != uid || m.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "{} is not a folder of this user's alone (mode {:o}, owner {})",
                dir.display(),
                m.mode() & 0o7777,
                m.uid()
            ),
        ));
    }
    Ok(())
}

/// The credentials of the process at the other end of `s` (`SO_PEERCRED`).
#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_cred(s: &UnixStream) -> io::Result<libc::ucred> {
    use std::os::fd::AsRawFd;
    // SAFETY: `ucred` is plain data, zeroed; `getsockopt` writes at most `len` bytes into it, and
    // `s` is an open socket for the whole call.
    unsafe {
        let mut cred: libc::ucred = std::mem::zeroed();
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let r = libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::from_mut(&mut cred).cast(),
            &mut len,
        );
        if r != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred)
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    peer_cred(s).map(|c| c.uid)
}

/// The process at the other end of `s`, a connection [`PipeServer::accept`] gave. The system
/// tells it, so it holds for a loader of any version; `None` when it is not visible from here
/// (another pid namespace).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn peer_pid(s: &UnixStream) -> Option<u32> {
    let pid = peer_cred(s).ok()?.pid;
    u32::try_from(pid).ok().filter(|p| *p != 0)
}

/// The process at the other end of `s` (`LOCAL_PEERPID`).
#[cfg(target_os = "macos")]
pub fn peer_pid(s: &UnixStream) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: `s` is an open socket for the whole call; it writes at most `len` bytes into `pid`.
    let r = unsafe {
        libc::getsockopt(
            s.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            std::ptr::from_mut(&mut pid).cast(),
            &mut len,
        )
    };
    u32::try_from(pid).ok().filter(|p| r == 0 && *p != 0)
}

/// Not known elsewhere.
#[cfg(not(any(target_os = "linux", target_os = "android", target_os = "macos")))]
pub fn peer_pid(_: &UnixStream) -> Option<u32> {
    None
}

/// The user id of the process at the other end of `s` (`getpeereid`, macOS and the BSDs).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn peer_uid(s: &UnixStream) -> io::Result<u32> {
    use std::os::fd::AsRawFd;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: both out-pointers are to locals that outlive the call; `s` is an open socket.
    if unsafe { libc::getpeereid(s.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(uid)
}

/// The server end of the socket: hands out one connected stream per client.
pub struct PipeServer {
    listener: UnixListener,
    path: PathBuf,
    uid: u32,
}

impl PipeServer {
    /// Listens on `name` for the current user. Fails when a server already answers there.
    pub fn bind(name: &str) -> io::Result<PipeServer> {
        let path = PathBuf::from(name);
        let uid = current_uid();
        if let Some(dir) = path.parent() {
            private_dir(dir, uid)?;
        }
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("{name} is served already"),
                ));
            }
            // Nobody answers: what a proxy that ended without cleaning up left behind.
            fs::remove_file(&path)?;
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        Ok(PipeServer {
            listener,
            path,
            uid,
        })
    }

    /// Waits for a client and returns the connection. An error means this attempt failed (a
    /// client of another user, one that vanished); the server is still usable, call again.
    pub fn accept(&mut self) -> io::Result<UnixStream> {
        let (s, _) = self.listener.accept()?;
        let peer = peer_uid(&s)?;
        if peer != self.uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("a client of user {peer} was refused"),
            ));
        }
        Ok(s)
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Connects as a client. Does not wait: no server gives `NotFound` or `ConnectionRefused`.
pub fn connect(name: &str) -> io::Result<UnixStream> {
    UnixStream::connect(name)
}

/// How long [`connect_waiting`] retries a server whose backlog is full.
const BUSY_WAIT: Duration = Duration::from_secs(1);

/// [`connect`], retrying for a moment while the server's backlog is full (`EAGAIN`), as the pipe
/// version waits for a free instance.
pub fn connect_waiting(name: &str) -> io::Result<UnixStream> {
    let until = Instant::now() + BUSY_WAIT;
    loop {
        match connect(name) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(2));
            }
            other => return other,
        }
    }
}

/// Sends `msgs` to the proxy in order over one new connection, then closes it.
pub fn send_all(name: &str, msgs: &[crate::ipc::Msg]) -> io::Result<()> {
    use std::io::Write;
    let mut s = connect_waiting(name)?;
    for m in msgs {
        let line = crate::ipc::encode_line(m).map_err(io::Error::other)?;
        s.write_all(&line)?;
    }
    s.flush()
}

/// Sends `msg` over one new connection and returns the first line the proxy answers with.
pub fn request(name: &str, msg: &crate::ipc::Msg) -> io::Result<crate::ipc::Msg> {
    let mut first = request_until(name, msg, |_| true)?;
    Ok(first.remove(0))
}

/// Sends `msg` over one new connection and returns the lines the proxy answers with, up to and
/// including the first one `last` accepts.
pub fn request_until(
    name: &str,
    msg: &crate::ipc::Msg,
    last: impl Fn(&crate::ipc::Msg) -> bool,
) -> io::Result<Vec<crate::ipc::Msg>> {
    use std::io::{BufReader, Write};
    let mut s = connect_waiting(name)?;
    let line = crate::ipc::encode_line(msg).map_err(io::Error::other)?;
    s.write_all(&line)?;
    s.flush()?;
    let mut r = BufReader::new(s);
    let mut out = Vec::new();
    loop {
        match crate::ipc::read_line(&mut r)? {
            Ok(crate::ipc::Read1::Line(l)) => {
                let m = crate::ipc::decode_line(&l).map_err(io::Error::other)?;
                let done = last(&m);
                out.push(m);
                if done {
                    return Ok(out);
                }
            }
            Ok(crate::ipc::Read1::Eof) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the proxy closed the socket without a whole answer",
                ));
            }
            Err(e) => return Err(io::Error::other(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::Msg;
    use std::io::{BufRead, BufReader, Write};

    fn temp_socket(tag: &str) -> (PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("pc-ipc-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join(SOCKET_FILE);
        let name = path.to_str().unwrap().to_string();
        (dir, name)
    }

    #[test]
    fn the_path_is_per_user() {
        let tmp = Path::new("/tmp");
        assert_eq!(
            socket_path(Some("/run/user/1000".into()), 1000, tmp),
            PathBuf::from("/run/user/1000/phoecord/loader.sock")
        );
        assert_eq!(
            socket_path(None, 1000, tmp),
            PathBuf::from("/tmp/phoecord-1000/loader.sock")
        );
        assert_eq!(
            socket_path(Some("relative".into()), 7, tmp),
            PathBuf::from("/tmp/phoecord-7/loader.sock")
        );
        assert_eq!(
            socket_path(Some("".into()), 7, tmp),
            PathBuf::from("/tmp/phoecord-7/loader.sock")
        );
    }

    #[test]
    fn a_request_gets_the_server_s_answer() {
        let (dir, name) = temp_socket("req");
        let mut server = PipeServer::bind(&name).unwrap();
        let mode = fs::metadata(&dir).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o700);
        let sock = fs::metadata(&name).unwrap().mode() & 0o777;
        assert_eq!(sock, 0o600);
        let serving = std::thread::spawn(move || {
            let conn = server.accept().unwrap();
            let mut line = String::new();
            BufReader::new(&conn).read_line(&mut line).unwrap();
            let answer = Msg::Status {
                ui: true,
                reason: Some(line.trim().len().to_string()),
            };
            (&conn)
                .write_all(&crate::ipc::encode_line(&answer).unwrap())
                .unwrap();
            server
        });
        let asked = Msg::Status {
            ui: false,
            reason: None,
        };
        let got = request(&name, &asked).unwrap();
        assert!(matches!(got, Msg::Status { ui: true, .. }));
        drop(serving.join().unwrap());
        assert!(!Path::new(&name).exists(), "the server removes its socket");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_served_name_is_taken_and_a_dead_one_is_replaced() {
        let (dir, name) = temp_socket("taken");
        let first = PipeServer::bind(&name).unwrap();
        let e = PipeServer::bind(&name).err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::AddrInUse);
        drop(first);
        // A socket file without a listener behind it, as a crashed proxy leaves it.
        drop(UnixListener::bind(&name).unwrap());
        assert!(Path::new(&name).exists());
        let second = PipeServer::bind(&name).unwrap();
        drop(second);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nobody_listening_is_an_error() {
        let (dir, name) = temp_socket("nobody");
        assert!(connect(&name).is_err());
        assert!(send_all(&name, &[]).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_open_to_others_is_refused() {
        let (dir, name) = temp_socket("open");
        fs::create_dir_all(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o777)).unwrap();
        let e = PipeServer::bind(&name).err().unwrap();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        fs::remove_dir_all(&dir).unwrap();
    }
}
