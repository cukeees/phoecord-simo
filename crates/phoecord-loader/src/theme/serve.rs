//! The theme's background picture over loopback HTTP (task 3.1.4).
//!
//! The client's image element loads a picture from a URL with the client's own HTTP stack
//! ([`crate::hooks::image`]); it has no way to read a file. So the loader serves the one picture
//! `theme.toml`'s `[background]` names on `127.0.0.1`, on a port the system picks, and draws
//! `http://127.0.0.1:<port>/phoecord/background/<token>.<ext>` behind the client
//! ([`crate::hooks::background`]).
//!
//! - Only the current picture's path is answered (`404` for anything else). The token changes
//!   with every picture, so the client's image cache, keyed by URL, never shows an old one.
//! - Only `GET` and `HEAD`, one request per connection, a short read timeout, a request line of
//!   at most [`MAX_REQUEST`] bytes. The listener is bound to `127.0.0.1` only.
//! - A picture larger than [`MAX_PICTURE`] is refused.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The largest picture served.
pub const MAX_PICTURE: u64 = 32 * 1024 * 1024;
/// The longest request head read.
pub const MAX_REQUEST: usize = 8 * 1024;
const PREFIX: &str = "/phoecord/background/";
/// Where [`serve_icons`] answers.
const ICONS: &str = "/phoecord/icons/";

#[derive(Clone)]
struct Served {
    /// The URL path, `PREFIX<token>.<ext>`.
    path: String,
    mime: &'static str,
    bytes: Arc<Vec<u8>>,
}

/// The served picture and the URL it is drawn from.
#[derive(Clone)]
pub struct PictureServer {
    port: u16,
    current: Arc<Mutex<Option<Served>>>,
}

/// The `Content-Type` of a picture file, by its extension.
pub fn mime_of(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return None,
    })
}

fn token() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    format!(
        "{:016x}",
        nanos.rotate_left(17) ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15)
    )
}

impl PictureServer {
    /// Binds `127.0.0.1:0` and answers on a thread of its own, serving nothing until
    /// [`PictureServer::set`].
    pub fn start() -> std::io::Result<PictureServer> {
        let current: Arc<Mutex<Option<Served>>> = Arc::default();
        let served = current.clone();
        let port = listen("phoecord-background", move |target| {
            served
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
                .filter(|s| s.path == target)
        })?;
        Ok(PictureServer { port, current })
    }

    /// Serves the picture at `path` from now on (`None`: nothing), and returns its URL.
    pub fn set(&self, path: Option<&Path>) -> Result<Option<String>, String> {
        let served = match path {
            None => None,
            Some(path) => {
                let mime = mime_of(path).ok_or("not a png, jpg, webp or gif picture")?;
                let len = std::fs::metadata(path)
                    .map_err(|e| format!("{}: {e}", path.display()))?
                    .len();
                if len > MAX_PICTURE {
                    return Err(format!(
                        "{}: larger than {} MB",
                        path.display(),
                        MAX_PICTURE / 1024 / 1024
                    ));
                }
                let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
                let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png");
                Some(Served {
                    path: format!("{PREFIX}{}.{}", token(), ext.to_ascii_lowercase()),
                    mime,
                    bytes: Arc::new(bytes),
                })
            }
        };
        let url = served.as_ref().map(|s| self.url_of(&s.path));
        *self.current.lock().unwrap_or_else(PoisonError::into_inner) = served;
        Ok(url)
    }

    /// The URL of the picture served now.
    pub fn url(&self) -> Option<String> {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|s| self.url_of(&s.path))
    }

    fn url_of(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

/// Binds `127.0.0.1:0` and answers there, on a thread called `name`, with what `find` has for a
/// request's path. Returns the port.
fn listen(
    name: &str,
    find: impl Fn(&str) -> Option<Served> + Send + 'static,
) -> std::io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = answer(stream, &find);
            }
        })?;
    Ok(port)
}

/// Serves the small pictures PhoeCord draws itself: `icon` makes the PNG of a file name, or
/// `None` (`404`). Returns what their URLs begin with.
pub fn serve_icons(
    icon: impl Fn(&str) -> Option<Vec<u8>> + Send + 'static,
) -> std::io::Result<String> {
    let port = listen("phoecord-icons", move |target| {
        let bytes = icon(target.strip_prefix(ICONS)?)?;
        Some(Served {
            path: target.to_string(),
            mime: "image/png",
            bytes: Arc::new(bytes),
        })
    })?;
    Ok(format!("http://127.0.0.1:{port}{ICONS}"))
}

/// Whether `url` is one [`PictureServer`] or [`serve_icons`] hands out: loopback HTTP on a port,
/// under its prefix.
pub fn is_served_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://127.0.0.1:") else {
        return false;
    };
    let Some((port, path)) = rest.split_once('/') else {
        return false;
    };
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && [PREFIX, ICONS]
            .iter()
            .any(|prefix| format!("/{path}").starts_with(prefix))
        && url.len() <= 256
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b))
}

fn answer(stream: TcpStream, find: &impl Fn(&str) -> Option<Served>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream.try_clone()?).take(MAX_REQUEST as u64);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    // The rest of the head: read and dropped, up to the blank line.
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header.trim().is_empty() {
            break;
        }
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut stream = stream;
    let found = find(target);
    match (method, found) {
        ("GET" | "HEAD", Some(s)) => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\n\
                 Cache-Control: max-age=31536000, immutable\r\nConnection: close\r\n\r\n",
                s.mime,
                s.bytes.len()
            )?;
            if method == "GET" {
                stream.write_all(&s.bytes)?;
            }
        }
        ("GET" | "HEAD", None) => {
            stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
        }
        _ => {
            stream.write_all(
                b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
        }
    }
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(url: &str, method: &str) -> (String, Vec<u8>) {
        let rest = url.strip_prefix("http://").unwrap();
        let (host, path) = rest.split_once('/').unwrap();
        let mut s = TcpStream::connect(host).unwrap();
        write!(s, "{method} /{path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut all = Vec::new();
        s.read_to_end(&mut all).unwrap();
        let split = all.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&all[..split]).into_owned();
        (head, all[split + 4..].to_vec())
    }

    fn temp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("phoecord-serve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn serves_the_current_picture_only_and_a_new_one_gets_a_new_url() {
        let server = PictureServer::start().unwrap();
        assert_eq!(server.url(), None);
        let first = temp("a.png", b"\x89PNG first");
        let url = server.set(Some(&first)).unwrap().unwrap();
        assert!(is_served_url(&url), "{url}");
        assert_eq!(server.url().as_deref(), Some(url.as_str()));
        let (head, body) = get(&url, "GET");
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("Content-Type: image/png"));
        assert_eq!(body, b"\x89PNG first");
        let (head, body) = get(&url, "HEAD");
        assert!(head.starts_with("HTTP/1.1 200"));
        assert!(body.is_empty());

        let second = temp("b.JPG", b"jpeg bytes");
        let next = server.set(Some(&second)).unwrap().unwrap();
        assert_ne!(next, url);
        assert!(next.ends_with(".jpg"));
        assert!(get(&url, "GET").0.starts_with("HTTP/1.1 404"));
        let (head, body) = get(&next, "GET");
        assert!(head.contains("image/jpeg"));
        assert_eq!(body, b"jpeg bytes");
        assert!(get(&next, "POST").0.starts_with("HTTP/1.1 405"));

        assert_eq!(server.set(None).unwrap(), None);
        assert!(get(&next, "GET").0.starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn icons_are_made_by_name_and_only_under_their_own_path() {
        let base = serve_icons(|name| (name == "a.png").then(|| b"icon".to_vec())).unwrap();
        let url = format!("{base}a.png");
        assert!(is_served_url(&url), "{url}");
        let (head, body) = get(&url, "GET");
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(head.contains("image/png"));
        assert_eq!(body, b"icon");
        for other in [
            format!("{base}b.png"),
            url.replace("/icons/", "/background/"),
        ] {
            assert!(get(&other, "GET").0.starts_with("HTTP/1.1 404"), "{other}");
        }
    }

    #[test]
    fn refuses_what_is_not_a_picture_or_missing() {
        let server = PictureServer::start().unwrap();
        assert!(server.set(Some(&temp("notes.txt", b"x"))).is_err());
        assert!(server.set(Some(Path::new("/nowhere/x.png"))).is_err());
        assert_eq!(server.url(), None);
    }

    #[test]
    fn only_its_own_urls_are_served_urls() {
        assert!(is_served_url(
            "http://127.0.0.1:51234/phoecord/background/0123abcd.png"
        ));
        for bad in [
            "https://127.0.0.1:51234/phoecord/background/a.png",
            "http://127.0.0.1/phoecord/background/a.png",
            "http://127.0.0.1:51234/other/a.png",
            "http://localhost:51234/phoecord/background/a.png",
            "http://127.0.0.1:51234/phoecord/background/a b.png",
            "http://127.0.0.1:5a/phoecord/background/a.png",
        ] {
            assert!(!is_served_url(bad), "{bad}");
        }
    }
}
