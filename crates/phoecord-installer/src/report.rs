//! "Collect logs": one zip with what is needed to fix a tester's problem, every text in it passed
//! through [`Redactor`]. Nothing is sent anywhere; the user hands the file over.
//!
//! Only named files go in. Never: keys and tokens (`ca.key`, `dev-token`), the message logger's
//! file, plugin settings, themes.

use crate::redact::Redactor;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The newest part of a log that goes in.
const TAIL: usize = 4 * 1024 * 1024;
/// Crash reports: how many, and how old at most.
const CRASHES: usize = 3;
const CRASH_AGE: Duration = Duration::from_secs(14 * 24 * 3600);
/// Discord Phoenix's logs together: the newest this many bytes.
const PHOENIX_BUDGET: usize = 8 * 1024 * 1024;
/// ... and the end of its newest `libdiscord` log.
const LIBDISCORD_BUDGET: usize = 4 * 1024 * 1024;

/// Files of the data folder that go in, when they are there.
const FILES: &[&str] = &[
    "loader.log.old",
    "loader.log",
    "proxy.log.old",
    "proxy.log",
    "launch.log",
    "phoecord.log",
    // `phoecord_bypass::STATUS_FILE`: what the bypass tried, in words.
    "bypass-status.json",
    "install.log",
    "locators.json",
    "plugins/quest_master/questmaster.log",
];

/// Where the report's content comes from.
pub struct Sources {
    pub data: PathBuf,
    pub config: PathBuf,
    pub home: Option<PathBuf>,
    /// `~/Library/Logs/DiagnosticReports` on macOS.
    pub crashes: Option<PathBuf>,
    /// Discord Phoenix's own `logs` folder (JSON lines). Only the Windows place is known
    /// (`%LOCALAPPDATA%\Discord-PhoenixData\logs`); on Linux and macOS it is `None` until someone
    /// finds where Phoenix keeps it.
    pub phoenix_logs: Option<PathBuf>,
    /// `(name, value)` lines for `info.txt`.
    pub info: Vec<(String, String)>,
    pub user: Option<String>,
    pub host: Option<String>,
}

impl Sources {
    /// This machine's, for the data folder and config of this run.
    pub fn this_machine(data: PathBuf, config: PathBuf) -> Sources {
        let home = dirs::home_dir();
        let output = |program: &str, args: &[&str]| {
            std::process::Command::new(program)
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let mut info = vec![
            (
                "phoecord".to_string(),
                crate::update::current_version().to_string(),
            ),
            (
                "os".to_string(),
                format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
            ),
        ];
        if cfg!(target_os = "macos")
            && let Some(v) = output("/usr/bin/sw_vers", &["-productVersion"])
        {
            info.push(("macos".into(), v));
        }
        Sources {
            phoenix_logs: dirs::data_local_dir()
                .filter(|_| cfg!(windows))
                .map(|d| d.join("Discord-PhoenixData").join("logs")),
            crashes: home
                .as_ref()
                .filter(|_| cfg!(target_os = "macos"))
                .map(|h| h.join("Library/Logs/DiagnosticReports")),
            user: std::env::var("USER")
                .or_else(|_| std::env::var("USERNAME"))
                .ok(),
            host: if cfg!(target_os = "macos") {
                output("/usr/sbin/scutil", &["--get", "LocalHostName"])
            } else {
                None
            },
            data,
            config,
            home,
            info,
        }
    }
}

/// The end of the file, from a line's start, at most `max` bytes.
fn tail(path: &Path, max: usize) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(max as u64);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    f.take(max as u64).read_to_end(&mut bytes).ok()?;
    if from > 0 {
        let cut = bytes.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
        bytes.drain(..cut);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Which plugins are on and how Discord is run; no plugin settings, they hold the user's own texts
/// and lists.
fn config_summary(path: &Path) -> String {
    let Some(table) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| t.parse::<toml::Table>().ok())
    else {
        return "config.toml is missing or cannot be read\n".into();
    };
    let mut out = String::new();
    if let Some(v) = table.get("listen") {
        out += &format!("listen = {v}\n");
    }
    out += &format!("upstream proxy set: {}\n", table.contains_key("upstream"));
    if let Some(v) = table.get("phoenix") {
        out += &format!("phoenix = {v}\n");
    }
    out += "plugins on:\n";
    if let Some(plugins) = table.get("plugins").and_then(|p| p.as_table()) {
        for (id, settings) in plugins {
            if settings.get("enabled").and_then(|e| e.as_bool()) == Some(true) {
                out += &format!("  {id}\n");
            }
        }
    }
    out
}

/// The newest crash reports of a Discord that had PhoeCord's loader in it, or of PhoeCord itself.
fn crash_reports(dir: &Path, now: SystemTime) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(SystemTime, String, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let lower = name.to_ascii_lowercase();
            let ours = lower.starts_with("discord") || lower.starts_with("phoecord");
            let at = e.metadata().ok()?.modified().ok()?;
            let fresh = now.duration_since(at).map_or(true, |age| age <= CRASH_AGE);
            (ours && lower.ends_with(".ips") && fresh).then(|| (at, name, e.path()))
        })
        .collect();
    found.sort_by_key(|a| std::cmp::Reverse(a.0));
    found
        .into_iter()
        .filter_map(|(_, name, path)| Some((name, tail(&path, TAIL)?)))
        .filter(|(_, text)| text.to_ascii_lowercase().contains("phoecord"))
        .take(CRASHES)
        .collect()
}

/// Phoenix's log files in `dir` as `(name, text)`: `discord-desktop.log` and its rotations (newest
/// first, `PHOENIX_BUDGET` bytes in all) and the end of the newest `libdiscord*.log`
/// (`LIBDISCORD_BUDGET`). Not the `.lock` file, not `discord_clips.log`. `None`: no such folder.
fn phoenix_logs(dir: &Path) -> Option<Vec<(String, String)>> {
    let mut desktop: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    let mut lib: Vec<(SystemTime, String, PathBuf)> = Vec::new();
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let Ok(name) = e.file_name().into_string() else {
            continue;
        };
        let Ok(meta) = e.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let at = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let entry = (at, name, e.path());
        if lower.starts_with("discord-desktop.log") {
            desktop.push(entry);
        } else if lower.starts_with("libdiscord") && lower.contains(".log") {
            lib.push(entry);
        }
    }
    desktop.sort_by_key(|a| std::cmp::Reverse(a.0));
    lib.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut left = PHOENIX_BUDGET;
    let mut out = Vec::new();
    for (_, name, path) in desktop {
        if left == 0 {
            break;
        }
        if let Some(text) = tail(&path, left.min(TAIL)) {
            left = left.saturating_sub(text.len().max(1));
            out.push((name, text));
        }
    }
    if let Some((_, name, path)) = lib.into_iter().next()
        && let Some(text) = tail(&path, LIBDISCORD_BUDGET)
    {
        out.push((name, text));
    }
    Some(out)
}

/// Keys of Phoenix's JSON lines whose value is hidden whatever it looks like.
const SECRET_KEYS: &[&str] = &[
    "token",
    "authorization",
    "cookie",
    "password",
    "passwd",
    "secret",
    "email",
    "phone",
    "ticket",
    "session",
    "api_key",
    "apikey",
    "fingerprint",
];

fn hide_secret_fields(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                let k = k.to_ascii_lowercase();
                if SECRET_KEYS.iter().any(|s| k.contains(s)) {
                    *val = serde_json::Value::String("<hidden>".into());
                } else {
                    hide_secret_fields(val);
                }
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(hide_secret_fields),
        _ => {}
    }
}

/// Phoenix's log with the fields that can hold secrets hidden by name; the [`Redactor`] then goes
/// over all of it. A line that is not JSON is left to the redactor alone.
fn mask_phoenix_log(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match serde_json::from_str::<serde_json::Value>(line) {
            Ok(mut v) if v.is_object() => {
                hide_secret_fields(&mut v);
                out += &v.to_string();
            }
            _ => out += line,
        }
        out.push('\n');
    }
    out
}

/// Writes the report's files, masked, into `dir` (made here).
pub fn stage(src: &Sources, dir: &Path, now: SystemTime) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let home = src.home.as_ref().and_then(|h| h.to_str());
    let mut red = Redactor::new(home, src.user.as_deref(), src.host.as_deref());
    let mut put = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, red.redact(text))
            .with_context(|| format!("writing {}", path.display()))
    };
    let mut info: String = src
        .info
        .iter()
        .map(|(k, v)| format!("{k}: {v}\n"))
        .collect();
    info += &format!(
        "verbose logs: {}\n",
        phoecord_core::verbose::is_on(&src.data)
    );
    put("info.txt", &info)?;
    put("config-summary.txt", &config_summary(&src.config))?;
    for name in FILES {
        if let Some(text) = tail(&src.data.join(name), TAIL) {
            put(name.rsplit('/').next().unwrap_or(name), &text)?;
        }
    }
    let phoenix = src.phoenix_logs.as_deref().and_then(phoenix_logs);
    match phoenix {
        Some(files) if !files.is_empty() => {
            for (name, text) in files {
                put(&format!("phoenix-{name}"), &mask_phoenix_log(&text))?;
            }
        }
        _ => {
            let mut info = std::fs::read_to_string(dir.join("info.txt")).unwrap_or_default();
            info += "Discord Phoenix log: not found\n";
            std::fs::write(dir.join("info.txt"), info)?;
        }
    }
    if let Some(crashes) = &src.crashes {
        for (name, text) in crash_reports(crashes, now) {
            put(&format!("crash-{name}"), &text)?;
        }
    }
    Ok(())
}

/// Every file of `dir` into a zip at `zip`, under a top folder named like `dir`.
fn write_zip(dir: &Path, zip: &Path) -> Result<()> {
    use std::io::Write;
    let top = dir.file_name().and_then(|n| n.to_str()).unwrap_or("logs");
    let file = std::fs::File::create(zip).with_context(|| format!("creating {}", zip.display()))?;
    let mut w = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for e in std::fs::read_dir(dir)?.flatten() {
        if !e.path().is_file() {
            continue;
        }
        let name = format!("{top}/{}", e.file_name().to_string_lossy());
        w.start_file(name, opts)?;
        w.write_all(&std::fs::read(e.path())?)?;
    }
    w.finish()?;
    Ok(())
}

/// `phoecord-logs-<time>.zip` in `out`.
pub fn collect(src: &Sources, out: &Path) -> Result<PathBuf> {
    let now = SystemTime::now();
    let t = time::OffsetDateTime::from(now);
    let name = format!(
        "phoecord-logs-{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    );
    let work = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    let stage_dir = work.join(&name);
    let zip = out.join(format!("{name}.zip"));
    let result = stage(src, &stage_dir, now).and_then(|()| {
        std::fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
        write_zip(&stage_dir, &zip)
    });
    let _ = std::fs::remove_dir_all(&work);
    result.map(|()| zip)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn sources(root: &Path) -> Sources {
        Sources {
            data: root.join("data"),
            config: root.join("config.toml"),
            home: Some(root.to_path_buf()),
            crashes: Some(root.join("crashes")),
            phoenix_logs: Some(root.join("phoenix/logs")),
            info: vec![("phoecord".into(), "1.0.0".into())],
            user: None,
            host: None,
        }
    }

    #[test]
    fn only_the_named_files_go_in_and_they_are_masked() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        write(&root.join("data/loader.log"), "mail me@example.com\n");
        write(&root.join("data/bypass-status.json"), "{}");
        write(&root.join("data/bypass-networks.json"), "{}");
        write(&root.join("data/dev-token"), "secret");
        write(&root.join("data/ca.key"), "key");
        write(&root.join("data/loader.log.old"), "before\n");
        write(
            &root.join("data/plugins/message_logger/messages.jsonl"),
            "hi",
        );
        write(
            &root.join("data/plugins/quest_master/questmaster.log"),
            "q\n",
        );
        write(
            &root.join("config.toml"),
            "upstream = \"socks5://h:1\"\n[plugins.text_replace]\nenabled = true\nrules = \"mine\"\n",
        );
        write(
            &root.join("crashes/Discord-1.ips"),
            "libphoecord_loader.dylib",
        );
        write(&root.join("crashes/Discord-2.ips"), "a plain Discord crash");
        write(&root.join("crashes/Safari-1.ips"), "phoecord");
        let out = root.join("out");
        stage(&sources(root), &out, SystemTime::now()).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "bypass-status.json",
                "config-summary.txt",
                "crash-Discord-1.ips",
                "info.txt",
                "loader.log",
                "loader.log.old",
                "questmaster.log"
            ]
        );
        let read = |n: &str| std::fs::read_to_string(out.join(n)).unwrap();
        assert_eq!(read("loader.log"), "mail <email>\n");
        let config = read("config-summary.txt");
        assert!(config.contains("text_replace") && config.contains("upstream proxy set: true"));
        assert!(!config.contains("mine") && !config.contains("socks5"));
    }

    const PHOENIX_LINE: &str = r#"{"v":1,"timestamp":"2026-12-18T10:00:00Z","level":"INFO","target":"net","message":"connect from 8.8.4.4 for me@example.com","fields":{"token":"abc","user":{"Authorization":"Bearer x","phone":"+4912345678"},"channel_id":"123456789012345678"}}"#;

    #[test]
    fn phoenix_logs_are_picked_up_newest_first_and_masked() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let logs = root.join("phoenix/logs");
        write(&logs.join("discord-desktop.log.1"), "old line\n");
        std::thread::sleep(Duration::from_millis(30));
        write(
            &logs.join("discord-desktop.log"),
            &format!("{PHOENIX_LINE}\nnot json\n"),
        );
        write(&logs.join("other.txt"), "no");
        let out = root.join("out");
        stage(&sources(root), &out, SystemTime::now()).unwrap();
        let text = std::fs::read_to_string(out.join("phoenix-discord-desktop.log")).unwrap();
        assert!(text.contains("not json") && text.contains("\"level\":\"INFO\""));
        for secret in [
            "abc",
            "Bearer",
            "+4912345678",
            "me@example.com",
            "8.8.4.4",
            "123456789012345678",
        ] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        assert!(out.join("phoenix-discord-desktop.log.1").exists());
        assert!(!out.join("phoenix-other.txt").exists());
        let info = std::fs::read_to_string(out.join("info.txt")).unwrap();
        assert!(!info.contains("not found"));
    }

    #[test]
    fn a_missing_phoenix_folder_is_skipped_and_noted() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("out");
        stage(&sources(t.path()), &out, SystemTime::now()).unwrap();
        let info = std::fs::read_to_string(out.join("info.txt")).unwrap();
        assert!(info.contains("Discord Phoenix log: not found"));
        assert!(!std::fs::read_dir(&out).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("phoenix-")
        }));
    }

    #[test]
    fn a_long_log_keeps_its_end_from_a_whole_line() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("l");
        write(&p, "first\nsecond\nthird\n");
        assert_eq!(tail(&p, 9).unwrap(), "third\n");
        assert_eq!(tail(&p, 100).unwrap(), "first\nsecond\nthird\n");
    }

    #[test]
    fn a_zip_comes_out() {
        let t = tempfile::tempdir().unwrap();
        write(&t.path().join("data/loader.log"), "x\n");
        let zip = collect(&sources(t.path()), &t.path().join("Downloads")).unwrap();
        let mut a = zip::ZipArchive::new(std::fs::File::open(&zip).unwrap()).unwrap();
        let names: Vec<String> = (0..a.len())
            .map(|i| a.by_index(i).unwrap().name().unwrap().to_string())
            .collect();
        assert!(
            names.iter().any(|n| n.ends_with("/loader.log")),
            "{names:?}"
        );
    }

    #[test]
    fn phoenix_rotations_and_libdiscord_go_in_but_not_lock_or_clips() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let logs = root.join("phoenix/logs");
        for n in [
            "discord-desktop.lock",
            "discord-desktop.log.2",
            "discord-desktop.log.1",
            "discord-desktop.log",
            "libdiscord.1.log",
            "libdiscord.2.log",
            "discord_clips.log",
        ] {
            write(&logs.join(n), &format!("{n}\n"));
            std::thread::sleep(Duration::from_millis(20));
        }
        let got = phoenix_logs(&logs).unwrap();
        let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "discord-desktop.log",
                "discord-desktop.log.1",
                "discord-desktop.log.2",
                "libdiscord.2.log"
            ]
        );
    }
}
