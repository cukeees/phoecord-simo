//! Saving a Discord attachment to the Downloads folder (task P.49, DirectFileDownload), as
//! Vencord's native `saveAttachment` hands it to Electron's download manager.
//!
//! Only `https` links of Discord's attachment hosts are taken (Vencord's `ALLOWED_HOSTS`:
//! `cdn.discordapp.com`, `media.discordapp.net`). The file is written on a thread of its own,
//! straight to disk, so a large video does not hold the plugin chain; [`start`] answers with the
//! path at once. A file that cannot be fetched whole is removed. The request carries no
//! credentials and follows no redirects. The name is claimed with `create_new`, so a file already
//! there is never overwritten. Like the loader's other calls (`net.rs`), a download is refused
//! when `upstream` is set in `config.toml`, rather than going out directly; the plugin
//! then opens the link in the browser.

use phoecord_transport::config::{Config, Paths};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Vencord's `ALLOWED_HOSTS`.
pub const HOSTS: [&str; 2] = ["cdn.discordapp.com", "media.discordapp.net"];
/// The largest file saved (Discord's own upload limit is lower).
pub const MAX_FILE: u64 = 2 << 30;
/// No byte for this long fails a download (there is no limit on the whole of it: a big video on a
/// slow line may take as long as it keeps moving). It is tried once more, from where it stopped.
const STALL: Duration = Duration::from_secs(30);

/// Whether `url` may be downloaded: `https`, one of [`HOSTS`], no spaces or control characters.
pub fn allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    HOSTS.contains(&host.to_ascii_lowercase().as_str())
        && !url.chars().any(|c| c.is_control() || c == ' ')
}

/// `name` as a Windows file name: no folders, no reserved characters, no trailing dots or
/// spaces, not a device name; `attachment` when nothing is left.
pub fn file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    while out.ends_with(['.', ' ']) {
        out.pop();
    }
    let stem = out.split('.').next().unwrap_or("").to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if device {
        out.insert(0, '_');
    }
    if out.trim().is_empty() {
        "attachment".into()
    } else {
        out.chars().take(200).collect()
    }
}

/// The most ` (n)` names tried for one file.
const MAX_TRIES: usize = 10_000;

/// Creates a new file in `dir` for `name`: `name`, else `stem (1).ext`, `stem (2).ext`… Each is
/// created with `create_new`, so a file that is there (or appears meanwhile) is never truncated;
/// `None` when every name is taken or the folder cannot be written.
pub fn claim(dir: &Path, name: &str) -> Option<(PathBuf, File)> {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let names = std::iter::once(name.to_string())
        .chain((1..MAX_TRIES).map(|n| format!("{stem} ({n}){ext}")));
    for candidate in names {
        let path = dir.join(candidate);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Some((path, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// Whether `config.toml` at `path` names an upstream proxy (or cannot be read, so it may):
/// downloads are then refused, as `net.rs` refuses its calls. A missing file has none.
pub fn upstream_set(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    match Config::load(path) {
        Ok(c) => c.upstream.as_deref().is_some_and(|u| !u.trim().is_empty()),
        Err(_) => true,
    }
}

/// The Downloads folder: `%USERPROFILE%\Downloads` (or `$HOME/Downloads`) when it exists, else
/// the temporary folder.
pub fn downloads() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|h| PathBuf::from(h).join("Downloads"))
        .filter(|d| d.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

fn fetch_to(url: &str, mut file: File) -> Result<(), String> {
    use phoecord_core::stall::{self, Opened};
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_resolve(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // Only so a connection left behind by a stall ends some day.
        .timeout_global(Some(Duration::from_secs(2 * 60 * 60)))
        .max_redirects(0)
        .proxy(None)
        .build()
        .into();
    stall::download(
        |from| {
            let mut req = agent.get(url);
            if from > 0 {
                req = req.header("Range", format!("bytes={from}-"));
            }
            let resp = req.call().map_err(|e| match e {
                ureq::Error::Timeout(t) => format!("timed out: {t}"),
                e => e.to_string(),
            })?;
            let resumed = resp.status().as_u16() == 206;
            Ok(Opened {
                reader: Box::new(resp.into_body().into_with_config().limit(MAX_FILE).reader()),
                resumed,
            })
        },
        MAX_FILE,
        STALL,
        2,
        |_| std::thread::sleep(Duration::from_secs(2)),
        |chunk| file.write_all(chunk),
    )
    .map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())
}

/// Marks the file at `path` as one from the internet, as a browser does (the `Zone.Identifier`
/// stream): Windows then checks a program with SmartScreen before it runs and Office opens a
/// document in Protected View. A drive without streams (FAT) keeps no mark.
fn mark_from_internet(path: &Path) {
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// Starts saving `url` as `name` in the Downloads folder; the path it will have, or `None` when
/// the link is refused, an upstream proxy is set or no name could be claimed.
pub fn start(url: &str, name: &str) -> Option<String> {
    if !allowed(url) || upstream_set(&Paths::resolve().config) {
        return None;
    }
    // Claim the name now, so two downloads at once get two names.
    let (path, file) = claim(&downloads(), &file_name(name))?;
    let (url, at) = (url.to_string(), path.clone());
    std::thread::spawn(move || {
        // Before the first byte: the file is never there without it.
        mark_from_internet(&at);
        if let Err(e) = fetch_to(&url, file) {
            let _ = std::fs::remove_file(&at);
            crate::log::Logger::from_env().log(&format!("DirectFileDownload: not saved ({e})"));
        }
    });
    Some(path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_discords_attachment_hosts_over_https() {
        assert!(allowed(
            "https://cdn.discordapp.com/attachments/1/2/a.png?ex=1"
        ));
        assert!(allowed(
            "https://MEDIA.discordapp.net/attachments/1/2/a.mp4"
        ));
        assert!(!allowed("http://cdn.discordapp.com/attachments/1/2/a.png"));
        assert!(!allowed("https://cdn.discordapp.com.evil.example/a.png"));
        assert!(!allowed("https://example.com/cdn.discordapp.com/a.png"));
        assert!(!allowed("https://cdn.discordapp.com/a b.png"));
    }

    #[test]
    fn names_are_made_safe_and_unique() {
        assert_eq!(file_name("..\\..\\evil.exe"), "evil.exe");
        assert_eq!(file_name("a:b*c?.txt"), "a_b_c_.txt");
        assert_eq!(file_name("con.txt"), "_con.txt");
        assert_eq!(file_name("COM1"), "_COM1");
        assert_eq!(file_name("report. "), "report");
        assert_eq!(file_name(""), "attachment");
        let dir = std::env::temp_dir().join(format!("phoecord-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let claimed = |name: &str| claim(&dir, name).map(|(p, _)| p);
        assert_eq!(claimed("a.png"), Some(dir.join("a.png")));
        std::fs::write(dir.join("a (1).png"), b"keep").unwrap();
        // `a.png` was claimed above and `a (1).png` is a user's file: neither is touched.
        assert_eq!(claimed("a.png"), Some(dir.join("a (2).png")));
        assert_eq!(std::fs::read(dir.join("a (1).png")).unwrap(), b"keep");
        std::fs::write(dir.join("noext"), b"x").unwrap();
        assert_eq!(claimed("noext"), Some(dir.join("noext (1)")));
        assert_eq!(claim(&dir.join("missing"), "a.png").map(|(p, _)| p), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_saved_file_is_marked_as_from_the_internet() {
        let dir = std::env::temp_dir().join(format!("phoecord-dl-zone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, mut file) = claim(&dir, "setup.exe").unwrap();
        mark_from_internet(&path);
        file.write_all(b"MZ").unwrap();
        drop(file);
        assert_eq!(std::fs::read(&path).unwrap(), b"MZ");
        let mark = std::fs::read_to_string(dir.join("setup.exe:Zone.Identifier")).unwrap();
        assert!(mark.contains("ZoneId=3"), "{mark}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_upstream_proxy_or_an_unreadable_config_refuses_downloads() {
        let dir = std::env::temp_dir().join(format!("phoecord-dl-up-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = dir.join("config.toml");
        assert!(!upstream_set(&cfg));
        std::fs::write(&cfg, "").unwrap();
        assert!(!upstream_set(&cfg));
        std::fs::write(&cfg, "upstream = \"  \"\n").unwrap();
        assert!(!upstream_set(&cfg));
        std::fs::write(&cfg, "upstream = \"socks5://127.0.0.1:1080\"\n").unwrap();
        assert!(upstream_set(&cfg));
        std::fs::write(&cfg, "not = [toml").unwrap();
        assert!(upstream_set(&cfg));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
