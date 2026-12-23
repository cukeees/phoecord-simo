//! Read-only access to Phoenix's own message cache, `<data>/store/<account>/cache.sqlite`, as
//! other Phoenix mods read it (third-party code, EUPL-1.2: see LICENSES/): MessageLogger takes a message deleted before PhoeCord saw it (one Phoenix
//! drew from its cache at start, which never crossed the network) from there
//! (`Host::phoenix_message`).
//!
//! Every Phoenix table has the schema `(k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL) WITHOUT
//! ROWID`, a message under `k = <channel>:<message>`, both zero-padded to 20 digits, `v` its JSON.
//! The loader inside Phoenix knows the data folder and says it ([`set_data_dir`]; over the pipe
//! on the proxy transport). The database is opened read-only per query, beside Phoenix's own
//! connection; on Windows SQLite's file locks are per handle, so a second reader is safe (the reference mod
//! does the same in Phoenix's process). Nothing is ever written.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The folders said so far, the last one first: one proxy can serve Stable and Canary at once, and
/// each has its own.
static DATA_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// More folders than one PC has clients; the one said longest ago goes.
const MAX_DATA_DIRS: usize = 8;

/// Phoenix's data folder (the parent of `store`), as a loader found it. The folders other clients
/// said are kept.
pub fn set_data_dir(dir: PathBuf) {
    let mut dirs = DATA_DIRS.lock().unwrap_or_else(PoisonError::into_inner);
    dirs.retain(|d| *d != dir);
    dirs.insert(0, dir);
    dirs.truncate(MAX_DATA_DIRS);
}

/// The one folder said so far; `None` with several, where it is not known which client's it is.
pub fn only_data_dir() -> Option<PathBuf> {
    match &DATA_DIRS.lock().unwrap_or_else(PoisonError::into_inner)[..] {
        [one] => Some(one.clone()),
        _ => None,
    }
}

/// Phoenix's data folder for the client at `exe` (the reference mod `channel::data_dir` and `home`):
/// `LIBDISCORD_DATA_DIR` when set (PhoeCord sets it for a kept build and in portable mode);
/// else `<root>\phoenix` for a build Discord's updater unpacked into `<root>\phoenix-<version>`
/// beside `<root>\Update.exe`; else `local\DiscordPhoenix` (`local` is `%LOCALAPPDATA%`).
pub fn data_dir_for(
    exe: &Path,
    env_dir: Option<PathBuf>,
    local: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = env_dir.filter(|d| !d.as_os_str().is_empty()) {
        return Some(dir);
    }
    let build = exe.parent()?;
    if is_versioned(build)
        && let Some(root) = build.parent()
        && root.join("Update.exe").is_file()
    {
        return Some(root.join("phoenix"));
    }
    local.map(|l| l.join("DiscordPhoenix"))
}

/// Whether `build` is a folder of Discord's updater, `phoenix-<version>`.
fn is_versioned(build: &Path) -> bool {
    build
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("phoenix-"))
        .is_some_and(|v| !v.is_empty() && v.split('.').all(|p| p.parse::<u32>().is_ok()))
}

/// [`data_dir_for`] on Linux: `LIBDISCORD_DATA_DIR`; else `phoenix` beside the
/// `phoenix-<version>` that holds `exe` (`bin/discord-phoenix`), where Discord's own Phoenix keeps
/// it (`~/.config/discord/phoenix`, seen on Stable 2.0.101321); else `discord-phoenix` in
/// `data` (`$XDG_DATA_HOME`), as for a build installed elsewhere.
pub fn linux_data_dir_for(
    exe: &Path,
    env_dir: Option<PathBuf>,
    data: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(dir) = env_dir.filter(|d| !d.as_os_str().is_empty()) {
        return Some(dir);
    }
    exe.ancestors()
        .skip(1)
        .take(2)
        .find(|build| is_versioned(build))
        .and_then(|build| Some(build.parent()?.join("phoenix")))
        .filter(|dir| dir.is_dir())
        .or_else(|| data.map(|d| d.join("discord-phoenix")))
}

/// Phoenix's data folder for the process this runs in (the loader inside Phoenix), as the reference mod's
/// `home` finds it: Windows by [`data_dir_for`]; Linux by [`linux_data_dir_for`]; macOS `LIBDISCORD_DATA_DIR`, else
/// `~/Library/Application Support/libdiscord`.
pub fn data_dir_here() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        data_dir_for(
            &std::env::current_exe().ok()?,
            env("LIBDISCORD_DATA_DIR"),
            env("LOCALAPPDATA"),
        )
    } else if cfg!(target_os = "macos") {
        env("LIBDISCORD_DATA_DIR")
            .or_else(|| env("HOME").map(|h| h.join("Library/Application Support/libdiscord")))
    } else {
        linux_data_dir_for(
            &std::env::current_exe().ok()?,
            env("LIBDISCORD_DATA_DIR"),
            env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local/share"))),
        )
    }
}

/// The cache of the account Phoenix shows: `desktop.main_account` of
/// `device_prefs.json`, else the cache written to last.
pub fn database(files: &Path) -> Option<PathBuf> {
    let dir = files.join("store");
    if let Some(path) = main_account(files)
        .map(|id| dir.join(id).join("cache.sqlite"))
        .filter(|path| path.is_file())
    {
        return Some(path);
    }
    std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("cache.sqlite"))
        .filter_map(|path| Some((std::fs::metadata(&path).ok()?.modified().ok()?, path)))
        .max()
        .map(|(_, path)| path)
}

/// Desktop's `desktop.main_account`, the account switched to last; an id, never a path.
pub fn main_account(files: &Path) -> Option<String> {
    let prefs: serde_json::Value =
        serde_json::from_slice(&std::fs::read(files.join("device_prefs.json")).ok()?).ok()?;
    let id = prefs.get("desktop.main_account")?.as_str()?;
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_string())
}

/// The JSON of `key` in `table` of the database at `path`.
fn value(path: &Path, table: &str, key: &str) -> Option<String> {
    use rusqlite::{Connection, OpenFlags};
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(500));
    let sql = format!("SELECT CAST(v AS TEXT) FROM {table} WHERE k = ?1 LIMIT 1");
    conn.query_row(&sql, [key], |row| row.get::<_, String>(0))
        .ok()
        .filter(|text| !text.is_empty())
}

/// Message `id` of `channel` as Phoenix keeps it in its cache under `files`, if it does and it
/// is that message.
pub fn message_in(files: &Path, channel: u64, id: u64) -> Option<serde_json::Value> {
    let db = database(files)?;
    let text = value(&db, "messages", &format!("{channel:020}:{id:020}"))?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let same = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.parse::<u64>().ok(),
        other => other.as_u64(),
    };
    (json.get("id").and_then(same) == Some(id)
        && json.get("timestamp").is_some()
        && json.get("author").and_then(|a| a.get("id")).is_some())
    .then_some(json)
}

/// [`message_in`] in the data folders the loaders said, the first that has the message.
pub fn message(channel: u64, id: u64) -> Option<serde_json::Value> {
    let dirs = DATA_DIRS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    dirs.iter().find_map(|dir| message_in(dir, channel, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("phoecord-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn cache(files: &Path, account: &str, rows: &[(&str, &str)]) {
        let dir = files.join("store").join(account);
        std::fs::create_dir_all(&dir).unwrap();
        let conn = rusqlite::Connection::open(dir.join("cache.sqlite")).unwrap();
        conn.execute_batch(
            "CREATE TABLE messages (k TEXT PRIMARY KEY NOT NULL, v BLOB NOT NULL) WITHOUT ROWID;",
        )
        .unwrap();
        for (k, v) in rows {
            conn.execute(
                "INSERT INTO messages (k, v) VALUES (?1, ?2)",
                rusqlite::params![k, v.as_bytes()],
            )
            .unwrap();
        }
    }

    #[test]
    fn a_message_is_read_from_the_main_accounts_cache() {
        let files = folder("read");
        let key = format!("{:020}:{:020}", 9, 50);
        cache(
            &files,
            "1",
            &[(
                &key,
                r#"{"id":"50","channel_id":"9","content":"from the cache","timestamp":"2026-12-13T10:00:00+00:00","author":{"id":"2"}}"#,
            )],
        );
        cache(&files, "7", &[]);
        std::fs::write(
            files.join("device_prefs.json"),
            br#"{"desktop.main_account":"1"}"#,
        )
        .unwrap();
        let m = message_in(&files, 9, 50).unwrap();
        assert_eq!(m["content"], "from the cache");
        assert!(message_in(&files, 9, 51).is_none());
        assert!(message_in(&files, 8, 50).is_none());
        // Another account in front: its own cache.
        std::fs::write(
            files.join("device_prefs.json"),
            br#"{"desktop.main_account":"7"}"#,
        )
        .unwrap();
        assert!(message_in(&files, 9, 50).is_none());
        // A path is never taken for an account.
        std::fs::write(
            files.join("device_prefs.json"),
            br#"{"desktop.main_account":"..\\1"}"#,
        )
        .unwrap();
        assert_eq!(main_account(&files), None);
        let _ = std::fs::remove_dir_all(&files);
    }

    #[test]
    fn a_second_client_s_folder_does_not_hide_the_first_s() {
        let row = |id: u64, text: &str| {
            (
                format!("{:020}:{id:020}", 9),
                format!(
                    r#"{{"id":"{id}","channel_id":"9","content":"{text}","timestamp":"2026-12-13T10:00:00+00:00","author":{{"id":"2"}}}}"#
                ),
            )
        };
        let (stable, canary) = (folder("stable"), folder("canary"));
        let (k, v) = row(60, "stable");
        cache(&stable, "1", &[(&k, &v)]);
        let (k, v) = row(61, "canary");
        cache(&canary, "1", &[(&k, &v)]);
        set_data_dir(stable.clone());
        set_data_dir(canary.clone());
        assert_eq!(message(9, 60).unwrap()["content"], "stable");
        assert_eq!(message(9, 61).unwrap()["content"], "canary");
        assert!(message(9, 62).is_none());
        // Said again after each reconnect: still one entry each.
        for _ in 0..MAX_DATA_DIRS {
            set_data_dir(canary.clone());
        }
        assert_eq!(message(9, 60).unwrap()["content"], "stable");
        for dir in [stable, canary] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn the_data_folder_follows_the_client() {
        let root = folder("root");
        let build = root.join("phoenix-2.0.101321");
        std::fs::create_dir_all(&build).unwrap();
        let exe = build.join("Discord.exe");
        let local = Some(PathBuf::from("L"));
        assert_eq!(
            data_dir_for(&exe, None, local.clone()),
            Some(PathBuf::from("L").join("DiscordPhoenix")),
            "no updater beside it"
        );
        std::fs::write(root.join("Update.exe"), b"").unwrap();
        assert_eq!(
            data_dir_for(&exe, None, local.clone()),
            Some(root.join("phoenix"))
        );
        assert_eq!(
            data_dir_for(&exe, Some(PathBuf::from("D")), local),
            Some(PathBuf::from("D"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn on_linux_the_data_is_beside_discords_own_builds() {
        let discord = folder("linux").join("discord");
        let exe = discord.join("phoenix-2.0.101989/bin/discord-phoenix");
        let share = Some(PathBuf::from("share"));
        let elsewhere = Some(PathBuf::from("share").join("discord-phoenix"));
        assert_eq!(linux_data_dir_for(&exe, None, share.clone()), elsewhere);
        std::fs::create_dir_all(discord.join("phoenix")).unwrap();
        assert_eq!(
            linux_data_dir_for(&exe, None, share.clone()),
            Some(discord.join("phoenix"))
        );
        // PhoeCord's own install is no updater folder.
        let own = discord.join("app/bin/discord-phoenix");
        assert_eq!(linux_data_dir_for(&own, None, share.clone()), elsewhere);
        assert_eq!(
            linux_data_dir_for(&exe, Some(PathBuf::from("D")), share),
            Some(PathBuf::from("D"))
        );
        let _ = std::fs::remove_dir_all(discord.parent().unwrap());
    }
}
