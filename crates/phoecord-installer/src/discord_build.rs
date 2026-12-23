//! The supported Discord Phoenix build (task 2.4.22): download Discord's own package of the build
//! `signatures/discord.json` names ([`phoecord_loader::supported`]), check it, stage it, and move it
//! into Phoenix's folder while Discord is closed.
//!
//! - **Download** ([`download`]): Discord's `full.distro` in 4 MB ranges, with retries, progress and
//!   a cancel flag. The bytes go to `<data>/discord/<version>.distro.part`; a cancelled or broken
//!   download keeps that file and the next one resumes from its end (the bytes already there are
//!   hashed again). The size may never pass the manifest's, and the SHA-256 of the whole file must
//!   be the manifest's before anything is unpacked: a mismatch deletes the file.
//! - **Stage** ([`stage`]): the package is a brotli-compressed tar; its `files/` are unpacked into
//!   `<data>/discord/<version>`, regular files only, with every path checked to stay inside (an
//!   entry with `..`, a root or a drive refuses the whole package) and a cap on the unpacked size.
//! - **Apply** ([`apply`]): while Discord is closed, the staged files replace the installed ones,
//!   each old file moved aside first and every file put back if one move fails. A newer installed
//!   build is never replaced, and its staged download is removed, nothing more to do with it. An
//!   unreadable installed build could be a newer Discord, so it is not replaced either, but this
//!   is an error, not a quiet no-op: the staged download (hundreds of MB) is kept on disk for the
//!   next try instead of being thrown away over what may be a transient read failure. `phoecord
//!   launch` applies it before it starts Phoenix, and the app applies it at once when Discord is
//!   not running.
//!
//! The Discord build itself is never changed: PhoeCord installs exactly the package Discord's
//! servers sent, after its hash matched. Nothing downloaded is ever run here. The network is
//! behind [`Http`], so tests use a fake and never touch it.

use crate::pe_version;
use anyhow::{Context, Result, anyhow, bail};
use phoecord_loader::supported::{self, Distro, Manifest};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// One range request.
pub const CHUNK: u64 = 4 << 20;
/// Tries per range before the download fails.
pub const RETRIES: u32 = 3;
/// The most the unpacked files may add up to (build 0.1.0.2498 unpacks to about 700 MB).
pub const MAX_UNPACKED: u64 = 4 << 30;
/// The most files a package may hold (0.1.0.2498 has 24).
pub const MAX_FILES: usize = 10_000;
/// The folder under PhoeCord's data folder that holds staged builds.
pub const DIR: &str = "discord";
/// Where a package names its executable (2.0.x packages; 0.1.0.2498's has none).
const PACKAGING: &str = "discord-packaging.json";
/// What an old file is renamed to while the new one is moved in.
const OLD_SUFFIX: &str = ".phoecord-old";

/// Phoenix's executable names: build 2498's package 2.0.1 ships `Discord.exe`; later packages
/// name it after their channel (`DiscordDevelopment.exe`, `DiscordPTB.exe`, `DiscordCanary.exe`)
/// and say so in `discord-packaging.json`, which is read first.
const CLIENTS: [&str; 4] = [
    "Discord.exe",
    "DiscordDevelopment.exe",
    "DiscordPTB.exe",
    "DiscordCanary.exe",
];

/// The network: a small GET and a byte range. HTTPS only in the real one.
pub trait Http: Sync {
    /// The whole body, at most `limit` bytes.
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>>;
    /// Bytes `start..=end` of `url`.
    fn range(&self, url: &str, start: u64, end: u64) -> Result<Vec<u8>>;
    /// The length of `url`'s body, without its bytes (Discord's channel manifests name no size).
    fn size(&self, url: &str) -> Result<u64> {
        bail!("{url}: no size");
    }
}

/// A failed request of [`HttpRange`] (connection, TLS, HTTP status, a body cut short). It is only
/// a marker for callers that sort errors (`phoecord phoenix install` exit code 10); the text is
/// the one the request failed with.
#[derive(Debug)]
pub struct NetworkError(pub String);

impl std::fmt::Display for NetworkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NetworkError {}

fn net(text: String) -> anyhow::Error {
    anyhow::Error::new(NetworkError(text))
}

/// The real network, through the same client as PhoeCord's own updates: `https://` only, no
/// redirects (Discord's download host answers ranges itself).
pub struct HttpRange;

impl HttpRange {
    fn agent(redirects: u32) -> ureq::Agent {
        ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(redirects)
            .timeout_resolve(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            // One range is 4 MB (`CHUNK`): that long without finishing is a stall, and the
            // range is asked again (`RETRIES`) from where it began, progress kept.
            .timeout_global(Some(Duration::from_secs(120)))
            .user_agent(concat!("PhoeCord/", env!("CARGO_PKG_VERSION")))
            .build()
            .into()
    }
}

impl Http for HttpRange {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        let mut resp = HttpRange::agent(3)
            .get(url)
            .call()
            .map_err(|e| net(format!("{url}: {}", crate::update::describe(&e))))?;
        resp.body_mut()
            .with_config()
            .limit(limit)
            .read_to_vec()
            .map_err(|e| net(format!("{url}: {}", crate::update::describe(&e))))
    }

    fn range(&self, url: &str, start: u64, end: u64) -> Result<Vec<u8>> {
        if !supported::url_allowed(url) {
            bail!("not Discord's download host: {url}");
        }
        let mut resp = HttpRange::agent(0)
            .get(url)
            .header("Range", format!("bytes={start}-{end}"))
            .call()
            .map_err(|e| net(crate::update::describe(&e)))?;
        // A server that ignores the range would send the whole file.
        if resp.status().as_u16() != 206 {
            bail!("the server answered {} to a range request", resp.status());
        }
        resp.body_mut()
            .with_config()
            .limit(end - start + 1)
            .read_to_vec()
            .map_err(|e| net(e.to_string()))
    }

    fn size(&self, url: &str) -> Result<u64> {
        if !supported::url_allowed(url) {
            bail!("not Discord's download host: {url}");
        }
        let resp = HttpRange::agent(0)
            .head(url)
            .call()
            .map_err(|e| net(format!("{url}: {}", crate::update::describe(&e))))?;
        resp.headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok())
            .ok_or_else(|| anyhow!("{url}: no Content-Length"))
    }
}

/// One of Discord's release channels, as its Phoenix manifest API names them (2.4.30).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Release {
    Stable,
    Ptb,
    Canary,
    Development,
}

impl Release {
    /// In the order the app lists them.
    pub const ALL: [Release; 4] = [
        Release::Stable,
        Release::Ptb,
        Release::Canary,
        Release::Development,
    ];

    /// The `channel` parameter of the manifest API.
    #[must_use]
    pub const fn api_name(self) -> &'static str {
        match self {
            Release::Stable => "stable",
            Release::Ptb => "ptb",
            Release::Canary => "canary",
            Release::Development => "development",
        }
    }
}

/// The `platform` parameter of Discord's manifest API: its name for an operating system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Win,
    Linux,
    Osx,
}

impl Platform {
    /// The OS PhoeCord runs on.
    #[must_use]
    pub const fn current() -> Platform {
        if cfg!(windows) {
            Platform::Win
        } else if cfg!(target_os = "macos") {
            Platform::Osx
        } else {
            Platform::Linux
        }
    }

    /// The `platform` value of the manifest API.
    #[must_use]
    pub const fn api_name(self) -> &'static str {
        match self {
            Platform::Win => "win",
            Platform::Linux => "linux",
            Platform::Osx => "osx",
        }
    }
}

/// Discord's own manifest of the newest Phoenix on `release` for this system's OS and CPU, the one
/// its installer reads (the reference mod installer reads it too).
#[must_use]
pub fn latest_url(release: Release) -> String {
    latest_url_for(release, Platform::current())
}

/// [`latest_url`] for another `platform` (the CPU is this system's).
#[must_use]
pub fn latest_url_for(release: Release, platform: Platform) -> String {
    let arch = if std::env::consts::ARCH == "aarch64" {
        "arm64"
    } else {
        "x64"
    };
    format!(
        "https://discord.com/api/updates/distributions/phoenix/manifests/latest?channel={}&platform={}&arch={arch}",
        release.api_name(),
        platform.api_name()
    )
}

/// The newest Phoenix package on `release`, checked like a `discord.json` entry. Its version is
/// the host version (`2.0.101081`), which the client's file version repeats.
pub fn latest(http: &dyn Http, release: Release) -> Result<Distro> {
    #[derive(serde::Deserialize)]
    struct Full {
        host_version: Vec<u32>,
        url: String,
        package_sha256: String,
    }
    #[derive(serde::Deserialize)]
    struct Latest {
        full: Full,
    }
    let url = latest_url(release);
    let body = http.get(&url, supported::MAX_MANIFEST)?;
    let latest: Latest = serde_json::from_slice(&body).map_err(|e| anyhow!("{url}: {e}"))?;
    let version = latest
        .full
        .host_version
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(".");
    let size = http.size(&latest.full.url)?;
    let distro = Distro {
        version,
        url: latest.full.url,
        sha256: latest.full.package_sha256.to_ascii_lowercase(),
        size,
    };
    distro.check().map_err(|e| anyhow!("{e}"))?;
    Ok(distro)
}

/// Whether two dotted versions name one build: `2.0.101081` and `2.0.101081.0` do.
#[must_use]
pub fn same_build(a: &str, b: &str) -> bool {
    let trim = |v: &str| {
        let mut p = supported::parts(v)?;
        while p.len() > 1 && p.last() == Some(&0) {
            p.pop();
        }
        Some(p)
    };
    matches!((trim(a), trim(b)), (Some(a), Some(b)) if a == b)
}

/// Marks the staged `version` as picked by the user (2.4.30): [`apply`] then installs it even
/// over a newer build, so the supported build can be gone back to.
pub fn mark_chosen(data_dir: &Path, version: &str) -> io::Result<()> {
    fs::write(chosen_marker(data_dir, version), b"")
}

fn chosen_marker(data_dir: &Path, version: &str) -> PathBuf {
    staging_dir(data_dir).join(format!("{version}.chosen"))
}

/// The files Phoenix 0.1.0.x reads from `%LOCALAPPDATA%\DiscordPhoenix` that 2.0.x moves to
/// `%APPDATA%\DiscordPhoenix` on its first start.
const MOVED_FILES: [&str; 2] = ["accounts.json", "session.json"];
/// What 2.0.x leaves in the local folder once it moved them.
const MOVED_MARK: &str = ".roaming-moved";
/// 0.1.0.x's UI and voice preferences (zoom, sidebar width, volume, …) in the local folder, and
/// where 2.0.x moves the keys it takes (live, 2026-12-09).
const LOCAL_PREFS: &str = "device_prefs.json";
const ROAMING_PREFS: &str = "roaming_prefs.json";

/// Puts back what a Discord 2.0.x build moved out of Phoenix's local data folder (2.4.30).
///
/// On its first start 2.0.x moves `accounts.json` and `session.json` from
/// `%LOCALAPPDATA%\DiscordPhoenix` (`local`) to `%APPDATA%\DiscordPhoenix` (`roaming`) and marks
/// `local` with `.roaming-moved`; 0.1.0.2498 then finds no account and starts signed out (live,
/// 2026-12-09). Before an older build starts, each moved file missing in `local` is copied back
/// from `roaming` (the roaming copy stays, for 2.0.x). Returns the files put back.
pub fn restore_moved_data(local: &Path, roaming: &Path) -> io::Result<Vec<String>> {
    let moved = local.join(MOVED_MARK).is_file();
    let mut restored = Vec::new();
    for name in MOVED_FILES {
        let (here, there) = (local.join(name), roaming.join(name));
        if here.is_file() || !there.is_file() {
            continue;
        }
        // Without the mark only the accounts file says it was moved; a lone session file is
        // left alone.
        if !moved && name != MOVED_FILES[0] {
            continue;
        }
        fs::create_dir_all(local)?;
        fs::copy(&there, &here)?;
        restored.push(name.to_string());
    }
    let keys = merge_moved_prefs(&local.join(LOCAL_PREFS), &roaming.join(ROAMING_PREFS))?;
    if keys > 0 {
        restored.push(format!("{LOCAL_PREFS} ({keys} settings)"));
    }
    Ok(restored)
}

/// Copies each top-level key of the roaming preferences that the local ones lack back into the
/// local file, never overwriting a key the local file has: the zoom, sidebar width and voice
/// settings 2.0.x moved out. Returns how many keys went back; a file that is not a JSON object is
/// left alone.
fn merge_moved_prefs(local: &Path, roaming: &Path) -> io::Result<usize> {
    let Ok(bytes) = fs::read(roaming) else {
        return Ok(0);
    };
    let Ok(serde_json::Value::Object(moved)) = serde_json::from_slice(&bytes) else {
        return Ok(0);
    };
    let mut prefs = match fs::read(local) {
        Ok(b) => match serde_json::from_slice(&b) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => return Ok(0),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => serde_json::Map::new(),
        Err(e) => return Err(e),
    };
    let mut added = 0;
    for (key, value) in moved {
        if !prefs.contains_key(&key) {
            prefs.insert(key, value);
            added += 1;
        }
    }
    if added > 0 {
        let text = serde_json::to_vec_pretty(&serde_json::Value::Object(prefs))
            .map_err(io::Error::other)?;
        let tmp = local.with_extension("json.phoecord-tmp");
        fs::write(&tmp, text)?;
        fs::rename(&tmp, local)?;
    }
    Ok(added)
}

/// Whether `version` is a Phoenix 0.x build, which keeps its account in the local data folder.
#[must_use]
pub fn keeps_local_data(version: &str) -> bool {
    supported::parts(version).is_some_and(|p| p.first() == Some(&0))
}

/// Where builds kept beside the installed one live (2.4.30), under Phoenix's own folder:
/// `%LOCALAPPDATA%\DiscordPhoenix\phoecord-builds\<version>`. The path keeps the
/// `DiscordPhoenix` component, by which the loader knows a Phoenix client.
pub const BESIDE_DIR: &str = "phoecord-builds";

/// The folder of builds beside `app` (`…\DiscordPhoenixpp`).
#[must_use]
pub fn beside_root(app: &Path) -> PathBuf {
    app.parent().unwrap_or(app).join(BESIDE_DIR)
}

/// Moves the staged build next to `app` instead of into it (2.4.30): the installed build stays
/// as it is, and the launcher starts either. Returns the build's version and folder.
pub fn install_beside(data_dir: &Path, app: &Path) -> Result<Option<(String, PathBuf)>> {
    let Some((version, staged)) = staged(data_dir) else {
        return Ok(None);
    };
    let root = beside_root(app);
    fs::create_dir_all(&root)?;
    let dest = root.join(&version);
    if dest.exists() && client(&dest).as_deref().is_some_and(in_use) {
        bail!("Discord {version} is running from {}", dest.display());
    }
    // On the target's drive before anything there is touched: a copy that fails changes nothing.
    let near = near(&staged, &root)?;
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    rename_held(&near, &dest)
        .with_context(|| format!("moving {} to {}", near.display(), dest.display()))?;
    forget_staged(data_dir, &version);
    Ok(Some((version, dest)))
}

/// The folder beside `phoecord-builds` a staged build is copied to when it was staged on another
/// drive. Not in `phoecord-builds`: everything there with a client in it is a build to start.
const INCOMING: &str = "phoecord-incoming";

/// `staged` in a place from which a rename reaches `target`: itself on the same drive (the usual
/// case), else a copy in [`INCOMING`] beside `target`. `target`'s parent must exist. A copy that
/// fails (a full disk) is removed again, and `staged` stays for the next try.
pub(crate) fn near(staged: &Path, target: &Path) -> Result<PathBuf> {
    let parent = target.parent().unwrap_or(target);
    if same_drive(staged, parent) {
        return Ok(staged.to_path_buf());
    }
    copy_near(staged, parent)
}

fn copy_near(staged: &Path, parent: &Path) -> Result<PathBuf> {
    let copy = parent.join(INCOMING);
    let _ = fs::remove_dir_all(&copy);
    if let Err(e) = copy_tree(staged, &copy) {
        let _ = fs::remove_dir_all(&copy);
        return Err(e)
            .with_context(|| format!("copying {} to {}", staged.display(), parent.display()));
    }
    Ok(copy)
}

/// Whether a rename works from beside `staged` to `dir`, tried with an empty file. `true` when it
/// cannot be tried: the real rename then says what is wrong.
fn same_drive(staged: &Path, dir: &Path) -> bool {
    let name = format!(".phoecord-probe-{}", std::process::id());
    let (from, to) = (staged.with_file_name(&name), dir.join(&name));
    if fs::write(&from, b"").is_err() {
        return true;
    }
    let r = fs::rename(&from, &to);
    let _ = fs::remove_file(&from);
    let _ = fs::remove_file(&to);
    !r.is_err_and(|e| e.kind() == io::ErrorKind::CrossesDevices)
}

/// Copies the folder `from` to the new folder `to`, links as links.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (src, dest) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&src, &dest)?;
            continue;
        }
        #[cfg(unix)]
        if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&src)?, &dest)?;
            continue;
        }
        fs::copy(&src, &dest)?;
    }
    Ok(())
}

/// Next to a staged build: the hash of the package it was unpacked from, written once it is whole.
fn verified_marker(data_dir: &Path, version: &str) -> PathBuf {
    staging_dir(data_dir).join(format!("{version}.sha256"))
}

/// The staged build of `distro`, when an earlier [`stage`] finished it.
fn staged_before(data_dir: &Path, distro: &Distro) -> Option<PathBuf> {
    let ready = staging_dir(data_dir).join(&distro.version);
    let hash = fs::read_to_string(verified_marker(data_dir, &distro.version)).ok()?;
    (hash.trim().eq_ignore_ascii_case(&distro.sha256) && client(&ready).is_some()).then_some(ready)
}

/// The staged `version` went in (or is not wanted): removes what is left of it.
pub(crate) fn forget_staged(data_dir: &Path, version: &str) {
    let _ = fs::remove_dir_all(staging_dir(data_dir).join(version));
    let _ = fs::remove_file(chosen_marker(data_dir, version));
    let _ = fs::remove_file(verified_marker(data_dir, version));
}

/// The builds beside `app`, `(version, executable)`, newest first; a folder without a client is
/// left out.
#[must_use]
pub fn beside_builds(app: &Path) -> Vec<(String, PathBuf)> {
    let mut found = fs::read_dir(beside_root(app))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let exe = client(&e.path())?;
            let version = pe_version::file_version(&exe)
                .or_else(|| e.file_name().to_str().map(str::to_string))?;
            Some((version, exe))
        })
        .collect::<Vec<_>>();
    found.sort_by_key(|(v, _)| std::cmp::Reverse(supported::parts(v)));
    found
}

/// The build beside `app` that is `version` (`2.0.101081` matches `2.0.101081.0`).
#[must_use]
pub fn beside_build(app: &Path, version: &str) -> Option<PathBuf> {
    beside_builds(app)
        .into_iter()
        .find(|(v, _)| same_build(v, version))
        .map(|(_, exe)| exe)
}

/// Removes the build beside `app` that is `version`; refused while it runs.
pub fn remove_beside(app: &Path, version: &str) -> Result<()> {
    let Some(exe) = beside_build(app, version) else {
        return Ok(());
    };
    if in_use(&exe) {
        bail!("Discord {version} is running");
    }
    let dir = exe.parent().context("the build has no folder")?;
    // Data a build kept in its own folder stays: it moves to the release's (2.4.31).
    if dir.join("data").is_dir() {
        let release = crate::phoenix_release::release_of(&exe, version);
        let _ = crate::phoenix_release::data_for(app, release, None, false);
    }
    fs::remove_dir_all(dir).with_context(|| format!("removing {}", dir.display()))
}

/// The manifest from [`supported::MANIFEST_URL`], else the compiled-in one with why.
pub fn manifest(http: &dyn Http) -> (Manifest, Option<String>) {
    let fetched = http
        .get(supported::MANIFEST_URL, supported::MAX_MANIFEST)
        .and_then(|b| Manifest::parse(&b).map_err(Into::into));
    match fetched {
        Ok(m) => (m, None),
        Err(e) => (Manifest::builtin(), Some(format!("{e:#}"))),
    }
}

/// Why a download, a stage or an install stopped.
#[derive(Debug)]
pub enum Error {
    /// The cancel flag was set; the bytes so far are kept for the next try.
    Cancelled,
    /// The manifest's entry was refused.
    Refused(supported::Refused),
    /// The network failed after [`RETRIES`] tries.
    Network(String),
    /// The server sent something else than asked (an empty or too long answer).
    Server(String),
    /// The file is not the package the manifest names. It was deleted.
    HashMismatch,
    /// The disk is full.
    DiskFull,
    /// The package is not a readable brotli tar, or an entry would leave the folder.
    Unpack(String),
    Io(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Cancelled => f.write_str("cancelled"),
            Error::Refused(r) => r.fmt(f),
            Error::Network(e) => write!(f, "network: {e}"),
            Error::Server(e) => write!(f, "server: {e}"),
            Error::HashMismatch => f.write_str("the package's SHA-256 is not the manifest's"),
            Error::DiskFull => f.write_str("the disk is full"),
            Error::Unpack(e) => write!(f, "unpacking: {e}"),
            Error::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        if e.kind() == io::ErrorKind::StorageFull {
            Error::DiskFull
        } else {
            Error::Io(e.to_string())
        }
    }
}

/// Where a staged build goes: `<data>/discord`.
pub fn staging_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR)
}

/// What a running [`stage`] reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Downloading {
        done: u64,
        total: u64,
    },
    /// Downloaded and the hash matched.
    Unpacking,
}

/// Downloads `distro` into `dir` (resuming a `.part` file there), checks its size and SHA-256 and
/// returns the finished package's path. `retry_wait` is the pause between tries of one range.
pub fn download(
    http: &dyn Http,
    distro: &Distro,
    dir: &Path,
    cancel: &AtomicBool,
    retry_wait: Duration,
    progress: &mut dyn FnMut(u64),
) -> Result<PathBuf, Error> {
    distro.check().map_err(Error::Refused)?;
    fs::create_dir_all(dir)?;
    let part = dir.join(format!("{}.distro.part", distro.version));
    let done_path = dir.join(format!("{}.distro", distro.version));
    // A whole package an earlier run had no room to unpack: checked again below, not fetched again.
    if done_path.is_file() {
        fs::rename(&done_path, &part)?;
    }
    let mut hash = Sha256::new();
    let mut done = 0u64;
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&part)?;
    let have = file.metadata()?.len();
    if have > distro.size {
        file.set_len(0)?;
    } else if have > 0 {
        // Resume: the bytes already there count towards the hash.
        let mut buf = vec![0u8; 1 << 20];
        let mut r = BufReader::new(&mut file);
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            done += n as u64;
        }
    }
    file.seek(SeekFrom::Start(done))?;
    progress(done);
    while done < distro.size {
        if cancel.load(Ordering::Relaxed) {
            file.flush()?;
            return Err(Error::Cancelled);
        }
        let end = (done + CHUNK).min(distro.size) - 1;
        let mut tries = 0;
        let chunk = loop {
            tries += 1;
            match http.range(&distro.url, done, end) {
                Ok(c) => break c,
                Err(e) if tries >= RETRIES => return Err(Error::Network(format!("{e:#}"))),
                Err(_) => {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::Cancelled);
                    }
                    std::thread::sleep(retry_wait);
                }
            }
        };
        let len = chunk.len() as u64;
        if len == 0 || done + len > end + 1 {
            return Err(Error::Server(format!("{len} bytes at {done}")));
        }
        hash.update(&chunk);
        file.write_all(&chunk)?;
        done += len;
        progress(done);
    }
    file.flush()?;
    file.sync_all()?;
    drop(file);
    if !hex(&hash.finalize()).eq_ignore_ascii_case(&distro.sha256) {
        let _ = fs::remove_file(&part);
        return Err(Error::HashMismatch);
    }
    fs::rename(&part, &done_path)?;
    Ok(done_path)
}

/// Unpacks the `files/` of `package` (a brotli-compressed tar) into `to`. Only regular files are
/// written; an entry under `files/` whose path is not plain names inside the folder refuses the
/// package. Entries outside `files/` (`delta_manifest.json`) are skipped.
pub fn unpack(package: &Path, to: &Path, cancel: &AtomicBool) -> Result<(), Error> {
    let reader =
        brotli_decompressor::Decompressor::new(BufReader::new(File::open(package)?), 1 << 16);
    let mut archive = tar::Archive::new(reader);
    fs::create_dir_all(to)?;
    let mut total = 0u64;
    let mut count = 0usize;
    let bad = |e: io::Error| match Error::from(e) {
        Error::Io(e) => Error::Unpack(e),
        other => other,
    };
    for entry in archive.entries().map_err(bad)? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let mut entry = entry.map_err(bad)?;
        let path = entry.path().map_err(bad)?.into_owned();
        let Some(rel) = under_files(&path)? else {
            continue;
        };
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        if kind.is_symlink() && cfg!(unix) {
            // A Linux package may link a library to its versioned name. Only a link that stays
            // inside the build is made.
            count += 1;
            if count > MAX_FILES {
                return Err(Error::Unpack("the package unpacks too large".into()));
            }
            let target = entry
                .link_name()
                .map_err(bad)?
                .ok_or_else(|| Error::Unpack(format!("{} links nowhere", path.display())))?;
            if !link_stays_inside(&rel, &target) {
                return Err(Error::Unpack(format!(
                    "{} links outside the package",
                    path.display()
                )));
            }
            let dest = to.join(&rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)?;
            }
            make_symlink(&target, &dest)?;
            continue;
        }
        if !kind.is_file() {
            return Err(Error::Unpack(format!(
                "{} is not a regular file",
                path.display()
            )));
        }
        count += 1;
        let size = entry.header().size().map_err(bad)?;
        total = total.saturating_add(size);
        if count > MAX_FILES || total > MAX_UNPACKED {
            return Err(Error::Unpack("the package unpacks too large".into()));
        }
        let dest = to.join(&rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&dest)?;
        let copied = io::copy(&mut (&mut entry).take(size), &mut out).map_err(bad)?;
        if copied != size {
            return Err(Error::Unpack(format!("{} is cut short", path.display())));
        }
        // A Linux build runs `bin/discord-phoenix` and its helpers: the package's permission bits
        // are kept (without setuid, setgid and the sticky bit).
        #[cfg(unix)]
        if let Ok(mode) = entry.header().mode() {
            use std::os::unix::fs::PermissionsExt;
            out.set_permissions(fs::Permissions::from_mode(mode & 0o777))?;
        }
    }
    Ok(())
}

/// Whether a symlink at `rel` (inside the build) pointing at `target` stays inside the build: a
/// relative target without a root or drive whose `..` never climbs above the build's folder.
fn link_stays_inside(rel: &Path, target: &Path) -> bool {
    // The link's own folder, in the build.
    let mut depth = rel.components().count().saturating_sub(1) as i64;
    for c in target.components() {
        match c {
            Component::Normal(n) => {
                if n.to_string_lossy().contains(['\\', ':']) {
                    return false;
                }
                depth += 1;
            }
            Component::CurDir => {}
            Component::ParentDir => depth -= 1,
            Component::RootDir | Component::Prefix(_) => return false,
        }
        if depth < 0 {
            return false;
        }
    }
    true
}

#[cfg(unix)]
fn make_symlink(target: &Path, dest: &Path) -> io::Result<()> {
    let _ = fs::remove_file(dest);
    std::os::unix::fs::symlink(target, dest)
}

#[cfg(not(unix))]
fn make_symlink(_target: &Path, _dest: &Path) -> io::Result<()> {
    Err(io::Error::other("symbolic links are not made here"))
}

/// The part of a tar path under `files/`: `None` for other entries, an error for a path under
/// `files/` that is not plain names (`..`, a root, a drive).
fn under_files(path: &Path) -> Result<Option<PathBuf>, Error> {
    let mut parts = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir));
    if parts.next() != Some(Component::Normal("files".as_ref())) {
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(Error::Unpack(format!("unsafe path {}", path.display())));
        }
        return Ok(None);
    }
    let mut rel = PathBuf::new();
    for c in parts {
        match c {
            Component::Normal(n) => {
                // A Windows path inside the name (`a\..\b`, `C:x`) would be split later.
                let s = n.to_string_lossy();
                if s.contains(['\\', ':']) {
                    return Err(Error::Unpack(format!("unsafe path {}", path.display())));
                }
                rel.push(n);
            }
            _ => return Err(Error::Unpack(format!("unsafe path {}", path.display()))),
        }
    }
    Ok((!rel.as_os_str().is_empty()).then_some(rel))
}

/// How long [`rename_held`] waits for a virus scanner to let go.
const HELD_FOR: Duration = Duration::from_secs(5);

/// Renames what was written a moment ago. A virus scanner opens each new file for a moment, and
/// Windows refuses to rename a file, or a folder with a file in it, that is open: tried again for
/// [`HELD_FOR`].
pub(crate) fn rename_held(from: &Path, to: &Path) -> io::Result<()> {
    /// `ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION`, `ERROR_LOCK_VIOLATION`.
    const HELD: [i32; 3] = [5, 32, 33];
    let start = std::time::Instant::now();
    loop {
        match fs::rename(from, to) {
            Err(e)
                if cfg!(windows)
                    && e.raw_os_error().is_some_and(|c| HELD.contains(&c))
                    && start.elapsed() < HELD_FOR =>
            {
                std::thread::sleep(Duration::from_millis(100));
            }
            r => return r,
        }
    }
}

/// Downloads, checks and unpacks `distro` into `<data>/discord/<version>`, then removes the package
/// and any other staged build. A cancel keeps the partial download (and the build staged before).
/// A build of the same package staged before (it could not be installed then) is used as it is.
pub fn stage(
    http: &dyn Http,
    distro: &Distro,
    data_dir: &Path,
    cancel: &AtomicBool,
    retry_wait: Duration,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf, Error> {
    distro.check().map_err(Error::Refused)?;
    if let Some(ready) = staged_before(data_dir, distro) {
        return Ok(ready);
    }
    let dir = staging_dir(data_dir);
    let total = distro.size;
    let package = download(http, distro, &dir, cancel, retry_wait, &mut |done| {
        progress(Progress::Downloading { done, total })
    })?;
    progress(Progress::Unpacking);
    let partial = dir.join(format!("{}.unpacking", distro.version));
    let ready = dir.join(&distro.version);
    let marker = verified_marker(data_dir, &distro.version);
    let _ = fs::remove_file(&marker);
    let _ = fs::remove_dir_all(&partial);
    let unpacked = unpack(&package, &partial, cancel).and_then(|()| {
        let _ = fs::remove_dir_all(&ready);
        rename_held(&partial, &ready).map_err(Error::from)
    });
    // Only a package that is unpacked or no good goes: with no room to unpack it, a cancel or a
    // file someone holds, it waits for the next try.
    if matches!(unpacked, Ok(()) | Err(Error::Unpack(_))) {
        let _ = fs::remove_file(&package);
    }
    if let Err(e) = unpacked {
        let _ = fs::remove_dir_all(&partial);
        return Err(e);
    }
    // Older staged builds and leftovers of other versions.
    for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path != ready {
            let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
        }
    }
    let _ = fs::write(&marker, &distro.sha256);
    Ok(ready)
}

/// The newest complete staged build: `(version, folder)`.
pub fn staged(data_dir: &Path) -> Option<(String, PathBuf)> {
    fs::read_dir(staging_dir(data_dir))
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            Some((supported::parts(&name)?, name, e.path()))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, v, p)| (v, p))
}

/// How far a download got: the bytes of a `.part` for `version`, for "resume" in the app.
pub fn partial_bytes(data_dir: &Path, version: &str) -> u64 {
    fs::metadata(staging_dir(data_dir).join(format!("{version}.distro.part")))
        .map(|m| m.len())
        .unwrap_or(0)
}

/// Removes everything staged or half-downloaded.
pub fn discard(data_dir: &Path) {
    let _ = fs::remove_dir_all(staging_dir(data_dir));
}

/// Phoenix's executable in a Linux build, relative to the build's folder: Discord's `Discord`
/// script (a shell script that starts it) sits beside the `bin` folder.
pub const LINUX_CLIENT: &str = "bin/discord-phoenix";

/// Phoenix's executable in `app`: the Linux `bin/discord-phoenix`, else the one
/// `discord-packaging.json` names, else the higher version of the known names.
pub fn client(app: &Path) -> Option<PathBuf> {
    let linux = app.join(LINUX_CLIENT);
    if linux.is_file() {
        return Some(linux);
    }
    if let Some(exe) = mac_bundle_client(app) {
        return Some(exe);
    }
    packaged(app).or_else(|| {
        CLIENTS
            .iter()
            .map(|name| app.join(name))
            .filter(|exe| exe.is_file())
            .max_by_key(|exe| pe_version::file_version(exe).and_then(|v| supported::parts(&v)))
    })
}

/// macOS Phoenix (P.89): a `phoenix-<version>` folder holds one app bundle (`Discord.app`), whose
/// `Info.plist` names the executable. Only Phoenix is taken: its bundle id is `com.hnc.Discord*`
/// (since 2.0.x, the ids Electron Discord also uses) or `com.discord.DesktopGpui` (0.1.0.x), and
/// it has no `Electron Framework.framework` nor the updater's `updater_bootstrap`.
pub fn mac_bundle_client(app: &Path) -> Option<PathBuf> {
    let mut bundles: Vec<PathBuf> = fs::read_dir(app)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "app"))
        .collect();
    bundles.sort();
    bundles
        .into_iter()
        .find_map(|bundle| mac_phoenix_exe(&bundle))
}

/// The executable of `bundle` (a `Discord.app`, `Discord Canary.app`, …) when it is a Phoenix
/// build ([`mac_bundle_client`] says how one is told from Electron Discord).
pub fn mac_phoenix_exe(bundle: &Path) -> Option<PathBuf> {
    let contents = bundle.join("Contents");
    let plist = fs::read_to_string(contents.join("Info.plist")).ok()?;
    let id = plist_string(&plist, "CFBundleIdentifier")?;
    let phoenix = id == "com.discord.DesktopGpui" || id.starts_with("com.hnc.Discord");
    if !phoenix
        || contents
            .join("Frameworks/Electron Framework.framework")
            .exists()
        || contents.join("Helpers/updater_bootstrap").exists()
    {
        return None;
    }
    let name = plist_string(&plist, "CFBundleExecutable")?;
    let exe = contents.join("MacOS").join(&name);
    (Path::new(&name).file_name() == Some(name.as_ref()) && exe.is_file()).then_some(exe)
}

/// `CFBundleVersion` of the app bundle that holds `exe` (`…/Discord.app/Contents/MacOS/Discord`):
/// a macOS Phoenix's build number (`2.0.101321`), which its `phoenix-<version>` folder repeats.
#[must_use]
pub fn mac_bundle_version(exe: &Path) -> Option<String> {
    let contents = exe.parent()?.parent()?;
    let plist = fs::read_to_string(contents.join("Info.plist")).ok()?;
    plist_string(&plist, "CFBundleVersion").filter(|v| !v.is_empty())
}

/// A `<string>` value of `key` in an XML `Info.plist`.
pub fn plist_string(text: &str, key: &str) -> Option<String> {
    let after = text.split(&format!("<key>{key}</key>")).nth(1)?;
    let start = after.find("<string>")? + "<string>".len();
    // The value must be the key's own: no other key between them.
    if after[..start].contains("<key>") {
        return None;
    }
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim().to_string())
}

/// The executable `discord-packaging.json` names, when it is a bare file name in `app`.
fn packaged(app: &Path) -> Option<PathBuf> {
    let json: serde_json::Value =
        serde_json::from_slice(&fs::read(app.join(PACKAGING)).ok()?).ok()?;
    let name = json.get("runtime_executable")?.as_str()?;
    let exe = app.join(name);
    (Path::new(name).file_name() == Some(name.as_ref()) && exe.is_file()).then_some(exe)
}

/// Whether `exe` is running: Windows refuses to open a running image for writing. Nothing is
/// written. Elsewhere always `false`.
pub fn in_use(exe: &Path) -> bool {
    if !cfg!(windows) {
        return false;
    }
    match OpenOptions::new().append(true).open(exe) {
        Ok(_) => false,
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        Err(e) => matches!(e.raw_os_error(), Some(32 | 33)),
    }
}

/// What [`apply`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Applied {
    /// Nothing staged.
    Nothing,
    /// The staged build went in.
    Installed(String),
    /// Discord is running; the staged build waits for the next start.
    Running(String),
    /// The installed build is the same or newer: left alone, the staged one removed.
    Kept(String),
}

/// Moves the newest staged build into `app` when it is newer than the installed Phoenix, which
/// must be closed. A failed move puts every file back.
pub fn apply(data_dir: &Path, app: &Path) -> Result<Applied> {
    let Some((version, staged)) = staged(data_dir) else {
        return Ok(Applied::Nothing);
    };
    let wanted = supported::parts(&version).unwrap_or_default();
    let old = client(app);
    if old.as_deref().is_some_and(in_use) {
        return Ok(Applied::Running(version));
    }
    // An unreadable version could be a newer Discord, so it is never replaced; but that is an
    // error the caller must see, not silent success, and the staged download (hundreds of MB)
    // stays on disk for the next try instead of being thrown away over what may be a transient
    // read failure.
    // A build the user picked (2.4.30) goes in over any other one, older too.
    let chosen = chosen_marker(data_dir, &version).is_file();
    let newer = match &old {
        None => true,
        Some(exe) => {
            let text = pe_version::file_version(exe);
            let installed = text.as_deref().and_then(supported::parts).ok_or_else(|| {
                anyhow!(
                    "the installed Discord build's version could not be read; kept the \
                     staged {version} build to try again"
                )
            })?;
            if chosen {
                !text.is_some_and(|t| same_build(&t, &version))
            } else {
                installed < wanted
            }
        }
    };
    if !newer {
        forget_staged(data_dir, &version);
        return Ok(Applied::Kept(version));
    }
    // The build's own executable, read before its files move: a package without
    // `discord-packaging.json` (0.1.0.2498's) must not leave a newer build's naming another exe.
    let new_name = client(&staged).and_then(|exe| exe.file_name().map(ToOwned::to_owned));
    let stale_packaging = !staged.join(PACKAGING).is_file();
    if let Some(parent) = app.parent() {
        fs::create_dir_all(parent)?;
    }
    let near = near(&staged, app)?;
    let swapped = swap(&near, app);
    if near != staged {
        let _ = fs::remove_dir_all(&near);
    }
    swapped?;
    if stale_packaging {
        let _ = fs::remove_file(app.join(PACKAGING));
    }
    // A renamed executable leaves the old one, which nothing updates.
    if let Some(old) = old
        && new_name.is_some_and(|name| app.join(name) != old)
    {
        let _ = fs::remove_file(old);
    }
    forget_staged(data_dir, &version);
    Ok(Applied::Installed(version))
}

fn swap(staged: &Path, app: &Path) -> Result<()> {
    let mut files = Vec::new();
    walk(staged, Path::new(""), &mut files)?;
    // Each moved file, where it went, and the copy it moved aside.
    let mut moved = Vec::<(PathBuf, PathBuf, Option<PathBuf>)>::new();
    let result = files.iter().try_for_each(|rel| -> io::Result<()> {
        let from = staged.join(rel);
        let dest = app.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let old = if dest.is_file() {
            let mut old = dest.clone().into_os_string();
            old.push(OLD_SUFFIX);
            let old = PathBuf::from(old);
            let _ = fs::remove_file(&old);
            fs::rename(&dest, &old)?;
            Some(old)
        } else {
            None
        };
        if let Err(err) = fs::rename(&from, &dest) {
            if let Some(old) = &old {
                let _ = fs::rename(old, &dest);
            }
            return Err(err);
        }
        moved.push((from, dest, old));
        Ok(())
    });
    if let Err(err) = result {
        let mut stuck = Vec::new();
        for (from, dest, old) in moved.into_iter().rev() {
            let restored = fs::rename(&dest, &from)
                .and_then(|()| old.map_or(Ok(()), |old| fs::rename(old, &dest)));
            if restored.is_err() {
                stuck.push(dest.display().to_string());
            }
        }
        if !stuck.is_empty() {
            bail!(
                "the Discord build could not be installed ({err}) and these files could not be \
                 put back, so reinstall Discord: {}",
                stuck.join(", ")
            );
        }
        bail!("the Discord build could not be installed: {err}");
    }
    // A helper Discord left running keeps its old copy until it exits.
    for old in moved.into_iter().filter_map(|(_, _, old)| old) {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// The files under `dir`, relative to it.
fn walk(dir: &Path, rel: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir.join(rel))? {
        let entry = entry?;
        let path = rel.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            walk(dir, &path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serves `body` by ranges; can fail the first `fail` range calls, stop serving after
    /// `stop_after` calls (sets the cancel flag), and logs every range asked for.
    struct Fake {
        body: Vec<u8>,
        fail: Mutex<u32>,
        calls: Mutex<Vec<(u64, u64)>>,
        cancel_after: Option<(usize, &'static AtomicBool)>,
        short: bool,
    }

    impl Fake {
        fn new(body: Vec<u8>) -> Fake {
            Fake {
                body,
                fail: Mutex::new(0),
                calls: Mutex::new(Vec::new()),
                cancel_after: None,
                short: false,
            }
        }
    }

    impl Http for Fake {
        fn get(&self, _: &str, _: u64) -> Result<Vec<u8>> {
            bail!("offline")
        }
        fn range(&self, _: &str, start: u64, end: u64) -> Result<Vec<u8>> {
            let mut calls = self.calls.lock().unwrap();
            calls.push((start, end));
            if let Some((n, flag)) = self.cancel_after
                && calls.len() >= n
            {
                flag.store(true, Ordering::Relaxed);
            }
            let mut fail = self.fail.lock().unwrap();
            if *fail > 0 {
                *fail -= 1;
                bail!("connection reset");
            }
            if self.short {
                return Ok(self.body[start as usize..].to_vec());
            }
            let end = (end as usize).min(self.body.len() - 1);
            Ok(self.body[start as usize..=end].to_vec())
        }
    }

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    fn distro(body: &[u8]) -> Distro {
        Distro {
            version: "0.1.0.2498".into(),
            url: "https://development.dl2.discordapp.net/distro/full.distro".into(),
            sha256: sha(body),
            size: body.len() as u64,
        }
    }

    fn body(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 % 251) as u8).collect()
    }

    #[test]
    fn downloads_in_ranges_and_checks_the_hash() {
        let t = tempfile::tempdir().unwrap();
        let b = body((CHUNK * 2 + 10) as usize);
        let http = Fake::new(b.clone());
        let mut seen = Vec::new();
        let no = AtomicBool::new(false);
        let p = download(
            &http,
            &distro(&b),
            t.path(),
            &no,
            Duration::ZERO,
            &mut |d| seen.push(d),
        )
        .unwrap();
        assert_eq!(fs::read(&p).unwrap(), b);
        assert_eq!(
            *http.calls.lock().unwrap(),
            vec![
                (0, CHUNK - 1),
                (CHUNK, 2 * CHUNK - 1),
                (2 * CHUNK, 2 * CHUNK + 9)
            ]
        );
        assert_eq!(seen, vec![0, CHUNK, 2 * CHUNK, 2 * CHUNK + 10]);
        assert!(!t.path().join("0.1.0.2498.distro.part").exists());
    }

    #[test]
    fn retries_a_range_then_gives_up() {
        let t = tempfile::tempdir().unwrap();
        let b = body(100);
        let no = AtomicBool::new(false);
        let http = Fake::new(b.clone());
        *http.fail.lock().unwrap() = RETRIES - 1;
        download(
            &http,
            &distro(&b),
            t.path(),
            &no,
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();
        // The finished package would be used again.
        fs::remove_file(t.path().join("0.1.0.2498.distro")).unwrap();
        let http = Fake::new(b.clone());
        *http.fail.lock().unwrap() = RETRIES;
        let e = download(
            &http,
            &distro(&b),
            t.path(),
            &no,
            Duration::ZERO,
            &mut |_| {},
        );
        assert!(matches!(e, Err(Error::Network(_))), "{e:?}");
    }

    #[test]
    fn a_wrong_hash_deletes_the_file() {
        let t = tempfile::tempdir().unwrap();
        let b = body(100);
        let mut d = distro(&b);
        d.sha256 = sha(b"something else");
        let no = AtomicBool::new(false);
        let e = download(
            &Fake::new(b),
            &d,
            t.path(),
            &no,
            Duration::ZERO,
            &mut |_| {},
        );
        assert!(matches!(e, Err(Error::HashMismatch)));
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_server_sending_too_much_is_refused() {
        let t = tempfile::tempdir().unwrap();
        let b = body((CHUNK + 5) as usize);
        let mut http = Fake::new(b.clone());
        http.short = true; // ignores the range end: sends everything from `start`
        let no = AtomicBool::new(false);
        let e = download(
            &http,
            &distro(&b),
            t.path(),
            &no,
            Duration::ZERO,
            &mut |_| {},
        );
        assert!(matches!(e, Err(Error::Server(_))), "{e:?}");
    }

    #[test]
    fn an_unsafe_entry_is_refused_before_any_request() {
        let t = tempfile::tempdir().unwrap();
        let b = body(10);
        let mut d = distro(&b);
        d.url = "https://example.com/full.distro".into();
        let http = Fake::new(b);
        let no = AtomicBool::new(false);
        let e = download(&http, &d, t.path(), &no, Duration::ZERO, &mut |_| {});
        assert!(matches!(e, Err(Error::Refused(_))));
        assert!(http.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn a_cancelled_download_resumes_where_it_stopped() {
        static CANCEL: AtomicBool = AtomicBool::new(false);
        let t = tempfile::tempdir().unwrap();
        let b = body((CHUNK * 3) as usize);
        let mut http = Fake::new(b.clone());
        http.cancel_after = Some((2, &CANCEL));
        let e = download(
            &http,
            &distro(&b),
            t.path(),
            &CANCEL,
            Duration::ZERO,
            &mut |_| {},
        );
        assert!(matches!(e, Err(Error::Cancelled)));
        let part = t.path().join("0.1.0.2498.distro.part");
        assert_eq!(fs::metadata(&part).unwrap().len(), 2 * CHUNK);
        CANCEL.store(false, Ordering::Relaxed);
        let http = Fake::new(b.clone());
        let mut first = None;
        let p = download(
            &http,
            &distro(&b),
            t.path(),
            &CANCEL,
            Duration::ZERO,
            &mut |d| {
                first.get_or_insert(d);
            },
        )
        .unwrap();
        assert_eq!(first, Some(2 * CHUNK));
        assert_eq!(
            *http.calls.lock().unwrap(),
            vec![(2 * CHUNK, 3 * CHUNK - 1)]
        );
        assert_eq!(fs::read(p).unwrap(), b);
    }

    #[test]
    fn a_corrupt_partial_download_fails_the_hash_and_starts_over_next_time() {
        let t = tempfile::tempdir().unwrap();
        let b = body(100);
        let part = t.path().join("0.1.0.2498.distro.part");
        fs::write(&part, vec![0u8; 40]).unwrap();
        let no = AtomicBool::new(false);
        let e = download(
            &Fake::new(b.clone()),
            &distro(&b),
            t.path(),
            &no,
            Duration::ZERO,
            &mut |_| {},
        );
        assert!(matches!(e, Err(Error::HashMismatch)));
        assert!(!part.exists());
        // Longer than the package: thrown away at once.
        fs::write(&part, vec![0u8; 200]).unwrap();
        download(
            &Fake::new(b.clone()),
            &distro(&b),
            t.path(),
            &no,
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();
    }

    /// A brotli-compressed tar with `entries` (path, bytes); paths are written raw into the
    /// header so unsafe ones can be built.
    fn package(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (path, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            let name = &mut h.as_old_mut().name;
            name[..path.len()].copy_from_slice(path.as_bytes());
            h.set_cksum();
            tar.append(&h, *data).unwrap();
        }
        let raw = tar.into_inner().unwrap();
        let mut out = Vec::new();
        brotli::BrotliCompress(&mut &raw[..], &mut out, &Default::default()).unwrap();
        out
    }

    #[test]
    fn unpacks_only_the_files_folder() {
        let t = tempfile::tempdir().unwrap();
        let pkg = t.path().join("p.distro");
        fs::write(
            &pkg,
            package(&[
                ("delta_manifest.json", b"{}"),
                ("files/Discord.exe", b"exe"),
                ("files/modules/a/b.dll", b"dll"),
            ]),
        )
        .unwrap();
        let out = t.path().join("out");
        unpack(&pkg, &out, &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read(out.join("Discord.exe")).unwrap(), b"exe");
        assert_eq!(fs::read(out.join("modules/a/b.dll")).unwrap(), b"dll");
        assert!(!out.join("delta_manifest.json").exists());
    }

    #[test]
    fn unpack_refuses_path_traversal() {
        for bad in [
            "files/../evil.exe",
            "files/a/../../evil.exe",
            "/files/evil.exe",
            "../files/evil.exe",
            "files/a\\..\\..\\evil.exe",
            "files/C:evil.exe",
        ] {
            let t = tempfile::tempdir().unwrap();
            let pkg = t.path().join("p.distro");
            fs::write(&pkg, package(&[("files/ok", b"1"), (bad, b"x")])).unwrap();
            let out = t.path().join("out");
            let e = unpack(&pkg, &out, &AtomicBool::new(false));
            assert!(matches!(e, Err(Error::Unpack(_))), "{bad}: {e:?}");
            assert!(!t.path().join("evil.exe").exists(), "{bad}");
        }
    }

    #[test]
    fn unpack_refuses_links_and_garbage() {
        let t = tempfile::tempdir().unwrap();
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        tar.append_link(&mut h, "files/link", "/etc/passwd")
            .unwrap();
        let raw = tar.into_inner().unwrap();
        let mut out = Vec::new();
        brotli::BrotliCompress(&mut &raw[..], &mut out, &Default::default()).unwrap();
        let pkg = t.path().join("p.distro");
        fs::write(&pkg, out).unwrap();
        assert!(matches!(
            unpack(&pkg, &t.path().join("o"), &AtomicBool::new(false)),
            Err(Error::Unpack(_))
        ));
        fs::write(&pkg, b"not brotli at all").unwrap();
        assert!(unpack(&pkg, &t.path().join("o2"), &AtomicBool::new(false)).is_err());
    }

    /// Discord's channel manifest, then the package's size from a `HEAD`.
    struct Channels;

    impl Http for Channels {
        fn get(&self, url: &str, _: u64) -> Result<Vec<u8>> {
            assert!(url.contains("channel=ptb"), "{url}");
            Ok(br#"{"modules": {}, "full": {"host_version": [2, 0, 101230], "package_sha256": "B3C4C723AE8AF2EE2953B791CA6095632BD11C987277C5092A2F986667AE2499", "url": "https://ptb.dl2.discordapp.net/distro/phoenix/ptb/win/x64/2.0.101230/full.distro"}, "deltas": [], "required_modules": []}"#.to_vec())
        }
        fn range(&self, _: &str, _: u64, _: u64) -> Result<Vec<u8>> {
            bail!("not used")
        }
        fn size(&self, url: &str) -> Result<u64> {
            assert!(url.ends_with("/2.0.101230/full.distro"));
            Ok(211_075_734)
        }
    }

    #[test]
    fn the_latest_build_of_a_channel_is_read_from_discords_manifest() {
        let d = latest(&Channels, Release::Ptb).unwrap();
        assert_eq!(d.version, "2.0.101230");
        assert_eq!(d.size, 211_075_734);
        assert_eq!(
            d.sha256,
            "b3c4c723ae8af2ee2953b791ca6095632bd11c987277c5092a2f986667ae2499"
        );
        assert!(
            latest_url_for(Release::Development, Platform::Win)
                .contains("channel=development&platform=win")
        );
    }

    #[test]
    fn one_build_with_or_without_a_trailing_zero() {
        assert!(same_build("2.0.101081", "2.0.101081.0"));
        assert!(same_build("0.1.0.2498", "0.1.0.2498"));
        assert!(!same_build("2.0.101081", "2.0.101230"));
        assert!(!same_build("x", "x"));
    }

    #[test]
    fn a_chosen_older_build_goes_in_over_a_newer_one() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let app = t.path().join("app");
        fs::create_dir_all(&app).unwrap();
        let old_exe = pe_version::fake_pe(Some((0, 1, 0, 2498)));
        let pkg = package(&[("files/Discord.exe", &old_exe)]);
        let d = distro(&pkg);
        let no = AtomicBool::new(false);
        let newer = pe_version::fake_pe(Some((2, 0, 3, 0)));
        fs::write(app.join("Discord.exe"), &newer).unwrap();
        stage(&Fake::new(pkg), &d, &data, &no, Duration::ZERO, &mut |_| {}).unwrap();
        mark_chosen(&data, "0.1.0.2498").unwrap();
        assert_eq!(
            apply(&data, &app).unwrap(),
            Applied::Installed("0.1.0.2498".into())
        );
        assert_eq!(fs::read(app.join("Discord.exe")).unwrap(), old_exe);
        assert!(!chosen_marker(&data, "0.1.0.2498").exists());
    }

    #[test]
    fn going_back_to_a_build_without_packaging_drops_the_newer_exe_and_its_packaging() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let app = t.path().join("app");
        fs::create_dir_all(&app).unwrap();
        fs::write(
            app.join("DiscordDevelopment.exe"),
            pe_version::fake_pe(Some((2, 0, 3, 0))),
        )
        .unwrap();
        fs::write(
            app.join(PACKAGING),
            r#"{"runtime_executable": "DiscordDevelopment.exe"}"#,
        )
        .unwrap();
        let old_exe = pe_version::fake_pe(Some((0, 1, 0, 2498)));
        let pkg = package(&[("files/Discord.exe", &old_exe)]);
        let no = AtomicBool::new(false);
        stage(
            &Fake::new(pkg.clone()),
            &distro(&pkg),
            &data,
            &no,
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();
        mark_chosen(&data, "0.1.0.2498").unwrap();
        assert_eq!(
            apply(&data, &app).unwrap(),
            Applied::Installed("0.1.0.2498".into())
        );
        assert!(!app.join("DiscordDevelopment.exe").exists());
        assert!(!app.join(PACKAGING).exists());
        assert_eq!(client(&app), Some(app.join("Discord.exe")));
    }

    #[test]
    fn what_2_0_moved_to_roaming_is_put_back_for_an_older_build() {
        let t = tempfile::tempdir().unwrap();
        let (local, roaming) = (t.path().join("local"), t.path().join("roaming"));
        fs::create_dir_all(&local).unwrap();
        fs::create_dir_all(&roaming).unwrap();
        // Nothing moved: nothing to do.
        assert!(restore_moved_data(&local, &roaming).unwrap().is_empty());
        // 2.0.x moved both and left its mark.
        fs::write(roaming.join("accounts.json"), b"{\"a\":1}").unwrap();
        fs::write(roaming.join("session.json"), b"{\"s\":1}").unwrap();
        fs::write(local.join(MOVED_MARK), b"1").unwrap();
        assert_eq!(
            restore_moved_data(&local, &roaming).unwrap(),
            ["accounts.json", "session.json"]
        );
        assert_eq!(fs::read(local.join("accounts.json")).unwrap(), b"{\"a\":1}");
        assert!(
            roaming.join("accounts.json").is_file(),
            "the roaming copy stays"
        );
        // Already back: left alone, never overwritten.
        fs::write(local.join("accounts.json"), b"local").unwrap();
        assert!(restore_moved_data(&local, &roaming).unwrap().is_empty());
        assert_eq!(fs::read(local.join("accounts.json")).unwrap(), b"local");
        // No mark: only a missing accounts file is taken back.
        let local2 = t.path().join("local2");
        fs::create_dir_all(&local2).unwrap();
        assert_eq!(
            restore_moved_data(&local2, &roaming).unwrap(),
            ["accounts.json"]
        );
        // The moved preferences: missing keys back, kept ones untouched.
        fs::write(local.join(LOCAL_PREFS), br#"{"desktop.chat_bar": true}"#).unwrap();
        fs::write(
            roaming.join(ROAMING_PREFS),
            br#"{"desktop.appearance.zoom": 0.8, "desktop.chat_bar": false}"#,
        )
        .unwrap();
        assert_eq!(
            restore_moved_data(&local, &roaming).unwrap(),
            ["device_prefs.json (1 settings)"]
        );
        let prefs: serde_json::Value =
            serde_json::from_slice(&fs::read(local.join(LOCAL_PREFS)).unwrap()).unwrap();
        assert_eq!(prefs["desktop.appearance.zoom"], 0.8);
        assert_eq!(prefs["desktop.chat_bar"], true);
        assert!(restore_moved_data(&local, &roaming).unwrap().is_empty());
        assert!(keeps_local_data("0.1.0.2498"));
        assert!(!keeps_local_data("2.0.101081"));
    }

    #[test]
    fn a_build_beside_leaves_the_installed_one_alone() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let app = t.path().join("DiscordPhoenix/app");
        fs::create_dir_all(&app).unwrap();
        let installed = pe_version::fake_pe(Some((0, 1, 0, 2498)));
        fs::write(app.join("Discord.exe"), &installed).unwrap();
        let newer = pe_version::fake_pe(Some((2, 0, 3, 0)));
        let pkg = package(&[
            ("files/DiscordDevelopment.exe", &newer),
            (
                "files/discord-packaging.json",
                br#"{"runtime_executable": "DiscordDevelopment.exe"}"#,
            ),
        ]);
        let mut d = distro(&pkg);
        d.version = "2.0.3".into();
        let no = AtomicBool::new(false);
        stage(&Fake::new(pkg), &d, &data, &no, Duration::ZERO, &mut |_| {}).unwrap();
        let (v, dir) = install_beside(&data, &app).unwrap().unwrap();
        assert_eq!(v, "2.0.3");
        assert_eq!(dir, t.path().join("DiscordPhoenix/phoecord-builds/2.0.3"));
        assert_eq!(fs::read(app.join("Discord.exe")).unwrap(), installed);
        assert_eq!(staged(&data), None);
        let exe = beside_build(&app, "2.0.3.0").unwrap();
        assert_eq!(exe, dir.join("DiscordDevelopment.exe"));
        assert_eq!(beside_builds(&app).len(), 1);
        remove_beside(&app, "2.0.3").unwrap();
        assert!(beside_builds(&app).is_empty());
        assert!(app.join("Discord.exe").is_file());
    }

    #[test]
    fn a_build_that_could_not_be_installed_is_not_downloaded_again() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let exe = pe_version::fake_pe(Some((0, 1, 0, 2498)));
        let pkg = package(&[("files/Discord.exe", &exe)]);
        let d = distro(&pkg);
        let no = AtomicBool::new(false);
        let get = |http: &Fake, d: &Distro| stage(http, d, &data, &no, Duration::ZERO, &mut |_| {});
        let ready = get(&Fake::new(pkg.clone()), &d).unwrap();
        // No server: a download would fail.
        let offline = || {
            let http = Fake::new(Vec::new());
            *http.fail.lock().unwrap() = RETRIES;
            http
        };
        assert_eq!(get(&offline(), &d).unwrap(), ready);
        // Not without the mark (unpacked by an older PhoeCord), nor for another package.
        let mut other = d.clone();
        other.sha256 = "0".repeat(64);
        assert!(get(&offline(), &other).is_err());
        assert!(get(&Fake::new(pkg.clone()), &d).is_ok());
        fs::remove_file(verified_marker(&data, &d.version)).unwrap();
        assert!(get(&offline(), &d).is_err());
        // A whole package that could not be unpacked for lack of room is used too.
        forget_staged(&data, &d.version);
        fs::write(
            staging_dir(&data).join(format!("{}.distro", d.version)),
            &pkg,
        )
        .unwrap();
        assert!(get(&offline(), &d).is_ok());
        // Installed: nothing of it is left behind.
        get(&Fake::new(pkg), &d).unwrap();
        install_beside(&data, &t.path().join("DiscordPhoenix/app"))
            .unwrap()
            .unwrap();
        assert_eq!(fs::read_dir(staging_dir(&data)).unwrap().count(), 0);
    }

    #[test]
    fn a_copy_to_another_drive_is_whole_or_not_there() {
        let t = tempfile::tempdir().unwrap();
        let staged = t.path().join("staged");
        fs::create_dir_all(staged.join("modules/deep")).unwrap();
        fs::write(staged.join("Discord.exe"), b"exe").unwrap();
        fs::write(staged.join("modules/deep/m.dll"), b"m").unwrap();
        let parent = t.path().join("DiscordPhoenix");
        // Leftovers of a copy that was cut off do not get into the next one.
        fs::create_dir_all(parent.join(INCOMING)).unwrap();
        fs::write(parent.join(INCOMING).join("old"), b"x").unwrap();
        let copy = copy_near(&staged, &parent).unwrap();
        assert_eq!(fs::read(copy.join("modules/deep/m.dll")).unwrap(), b"m");
        assert!(!copy.join("old").exists());
        assert!(
            staged.join("Discord.exe").is_file(),
            "kept for the next try"
        );
        // The copy is no build to start.
        assert!(beside_builds(&parent.join("app")).is_empty());
        // A failed copy leaves nothing.
        assert!(copy_near(&t.path().join("missing"), &parent).is_err());
        assert!(!parent.join(INCOMING).exists());
        // One drive: no copy.
        assert_eq!(near(&staged, &parent.join("app")).unwrap(), staged);
    }

    #[test]
    fn a_cancel_while_unpacking_keeps_the_downloaded_package() {
        let t = tempfile::tempdir().unwrap();
        let exe = pe_version::fake_pe(Some((0, 1, 0, 2498)));
        let pkg = package(&[("files/Discord.exe", &exe)]);
        let cancel = AtomicBool::new(false);
        let run = |cancel_at_unpack: bool| {
            cancel.store(false, Ordering::Relaxed);
            let http = Fake::new(pkg.clone());
            let r = stage(
                &http,
                &distro(&pkg),
                t.path(),
                &cancel,
                Duration::ZERO,
                &mut |p| {
                    if cancel_at_unpack && p == Progress::Unpacking {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
            );
            (r, http.calls.into_inner().unwrap().len())
        };
        assert!(matches!(run(true), (Err(Error::Cancelled), 1)));
        let (r, asked) = run(false);
        assert!(client(&r.unwrap()).is_some());
        assert_eq!(asked, 0, "nothing is downloaded again");
    }

    /// A virus scanner reads a file of the build that was just unpacked.
    #[cfg(windows)]
    #[test]
    fn a_file_held_for_a_moment_does_not_fail_the_rename() {
        let t = tempfile::tempdir().unwrap();
        let (from, to) = (t.path().join("a"), t.path().join("b"));
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("Discord.exe"), b"x").unwrap();
        let held = File::open(from.join("Discord.exe")).unwrap();
        assert!(fs::rename(&from, &to).is_err(), "Windows refuses it");
        let scanner = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            drop(held);
        });
        rename_held(&from, &to).unwrap();
        scanner.join().unwrap();
        assert!(to.join("Discord.exe").is_file());
    }

    #[test]
    fn stage_then_apply_installs_a_newer_build_only() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        let app = t.path().join("app");
        fs::create_dir_all(&app).unwrap();
        let new_exe = pe_version::fake_pe(Some((0, 1, 0, 2498)));
        let pkg = package(&[
            ("files/Discord.exe", &new_exe),
            ("files/modules/m.dll", b"new module"),
        ]);
        let d = distro(&pkg);
        let no = AtomicBool::new(false);
        let mut events = Vec::new();
        let ready = stage(
            &Fake::new(pkg.clone()),
            &d,
            &data,
            &no,
            Duration::ZERO,
            &mut |p| events.push(p),
        )
        .unwrap();
        assert_eq!(ready, staging_dir(&data).join("0.1.0.2498"));
        assert_eq!(events.last(), Some(&Progress::Unpacking));
        // Only the staged folder and its mark are left: no package, no `.part`.
        assert_eq!(fs::read_dir(staging_dir(&data)).unwrap().count(), 2);
        assert_eq!(staged(&data).map(|s| s.0).as_deref(), Some("0.1.0.2498"));

        // An older installed build is replaced; files the package lacks stay.
        fs::write(
            app.join("Discord.exe"),
            pe_version::fake_pe(Some((0, 1, 0, 2208))),
        )
        .unwrap();
        fs::write(app.join("version.dll"), b"phoecord loader").unwrap();
        assert_eq!(
            apply(&data, &app).unwrap(),
            Applied::Installed("0.1.0.2498".into())
        );
        assert_eq!(fs::read(app.join("Discord.exe")).unwrap(), new_exe);
        assert_eq!(fs::read(app.join("modules/m.dll")).unwrap(), b"new module");
        assert_eq!(
            fs::read(app.join("version.dll")).unwrap(),
            b"phoecord loader"
        );
        assert!(!app.join("Discord.exe.phoecord-old").exists());
        assert_eq!(staged(&data), None);
        assert_eq!(apply(&data, &app).unwrap(), Applied::Nothing);

        // A newer installed build is never downgraded, and its staged download is removed: there
        // is nothing more to do with it.
        stage(
            &Fake::new(pkg.clone()),
            &d,
            &data,
            &no,
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();
        let exe = pe_version::fake_pe(Some((0, 1, 0, 3000)));
        fs::write(app.join("Discord.exe"), &exe).unwrap();
        assert_eq!(
            apply(&data, &app).unwrap(),
            Applied::Kept("0.1.0.2498".into())
        );
        assert_eq!(fs::read(app.join("Discord.exe")).unwrap(), exe);
        assert_eq!(staged(&data), None);

        // An unreadable installed build is never downgraded either, but unlike a confirmed newer
        // one, this is an error: the hundreds of MB just staged must not be thrown away over
        // what may be a transient read failure (follow-up of PR #295, ruling 2026-12-05).
        stage(
            &Fake::new(pkg.clone()),
            &d,
            &data,
            &no,
            Duration::ZERO,
            &mut |_| {},
        )
        .unwrap();
        let exe = pe_version::fake_pe(None);
        fs::write(app.join("Discord.exe"), &exe).unwrap();
        assert!(apply(&data, &app).is_err());
        assert_eq!(fs::read(app.join("Discord.exe")).unwrap(), exe);
        assert_eq!(staged(&data).map(|s| s.0).as_deref(), Some("0.1.0.2498"));
        // Retrying once the installed exe is readable again picks the staged build right back up.
        fs::write(
            app.join("Discord.exe"),
            pe_version::fake_pe(Some((0, 1, 0, 2208))),
        )
        .unwrap();
        assert_eq!(
            apply(&data, &app).unwrap(),
            Applied::Installed("0.1.0.2498".into())
        );
        assert_eq!(staged(&data), None);
    }

    #[test]
    fn a_failed_swap_puts_every_file_back() {
        let t = tempfile::tempdir().unwrap();
        let (staged_dir, app) = (t.path().join("staged"), t.path().join("app"));
        fs::create_dir_all(staged_dir.join("sub")).unwrap();
        fs::create_dir_all(&app).unwrap();
        fs::write(staged_dir.join("a.dll"), "new a").unwrap();
        fs::write(staged_dir.join("sub").join("b.dll"), "new b").unwrap();
        fs::write(app.join("a.dll"), "old a").unwrap();
        // `sub` is a file in the app folder, so `sub/b.dll` cannot be moved in.
        fs::write(app.join("sub"), "a file").unwrap();
        assert!(swap(&staged_dir, &app).is_err());
        assert_eq!(fs::read_to_string(app.join("a.dll")).unwrap(), "old a");
        assert_eq!(
            fs::read_to_string(staged_dir.join("a.dll")).unwrap(),
            "new a"
        );
        assert!(!app.join("a.dll.phoecord-old").exists());
    }

    #[test]
    fn finds_the_client_by_its_packaging_file() {
        let t = tempfile::tempdir().unwrap();
        let app = t.path();
        assert_eq!(client(app), None);
        fs::write(
            app.join("Discord.exe"),
            pe_version::fake_pe(Some((0, 1, 0, 1))),
        )
        .unwrap();
        fs::write(
            app.join("DiscordDevelopment.exe"),
            pe_version::fake_pe(Some((0, 1, 0, 2))),
        )
        .unwrap();
        assert_eq!(client(app), Some(app.join("DiscordDevelopment.exe")));
        fs::write(
            app.join("discord-packaging.json"),
            r#"{"runtime_executable": "Discord.exe"}"#,
        )
        .unwrap();
        assert_eq!(client(app), Some(app.join("Discord.exe")));
        fs::write(
            app.join("discord-packaging.json"),
            r#"{"runtime_executable": "..\\x.exe"}"#,
        )
        .unwrap();
        assert_eq!(client(app), Some(app.join("DiscordDevelopment.exe")));
    }

    #[test]
    fn the_manifest_falls_back_to_the_compiled_in_one() {
        let (m, why) = manifest(&Fake::new(Vec::new()));
        assert_eq!(m, Manifest::builtin());
        assert!(why.unwrap().contains("offline"));
        struct Bad;
        impl Http for Bad {
            fn get(&self, _: &str, _: u64) -> Result<Vec<u8>> {
                Ok(br#"{"desktop":{"windows":"x"}}"#.to_vec())
            }
            fn range(&self, _: &str, _: u64, _: u64) -> Result<Vec<u8>> {
                unreachable!()
            }
        }
        let (m, why) = manifest(&Bad);
        assert_eq!(m, Manifest::builtin());
        assert!(why.is_some());
    }
}

#[cfg(test)]
mod linux_tests {
    use super::*;

    #[test]
    fn the_manifest_url_names_the_platform() {
        let url = latest_url_for(Release::Stable, Platform::Linux);
        assert!(url.contains("channel=stable&platform=linux&arch="), "{url}");
        assert!(latest_url_for(Release::Canary, Platform::Osx).contains("platform=osx"));
        assert!(latest_url_for(Release::Ptb, Platform::Win).contains("platform=win"));
        assert_eq!(
            latest_url(Release::Stable),
            latest_url_for(Release::Stable, Platform::current())
        );
    }

    #[test]
    fn linux_build_has_its_client_in_bin() {
        let t = tempfile::tempdir().unwrap();
        assert!(client(t.path()).is_none());
        fs::create_dir_all(t.path().join("bin")).unwrap();
        fs::write(t.path().join(LINUX_CLIENT), b"\x7fELF").unwrap();
        assert_eq!(client(t.path()), Some(t.path().join("bin/discord-phoenix")));
    }

    #[test]
    fn links_must_stay_inside_the_build() {
        let at = |link: &str, target: &str| link_stays_inside(Path::new(link), Path::new(target));
        assert!(at("lib/libx.so", "libx.so.1"));
        assert!(at("lib/libx.so", "./libx.so.1"));
        assert!(at("bin/x", "../lib/libx.so.1"));
        assert!(at("x", "bin/discord-phoenix"));
        assert!(!at("x", "../outside"));
        assert!(!at("bin/x", "../../outside"));
        assert!(!at("x", "/etc/passwd"));
        assert!(!at("bin/x", "a/../../../b"));
    }

    #[cfg(unix)]
    #[test]
    fn unpack_keeps_modes_and_safe_links() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(3);
        h.set_mode(0o755);
        h.set_entry_type(tar::EntryType::Regular);
        tar.append_data(&mut h, "files/bin/discord-phoenix", &b"elf"[..])
            .unwrap();
        let mut l = tar::Header::new_gnu();
        l.set_entry_type(tar::EntryType::Symlink);
        l.set_size(0);
        tar.append_link(&mut l, "files/libx.so", "bin/discord-phoenix")
            .unwrap();
        let raw = tar.into_inner().unwrap();
        let mut packed = Vec::new();
        brotli::BrotliCompress(&mut &raw[..], &mut packed, &Default::default()).unwrap();
        let pkg = t.path().join("p.distro");
        fs::write(&pkg, packed).unwrap();
        let out = t.path().join("out");
        unpack(&pkg, &out, &AtomicBool::new(false)).unwrap();
        let mode = fs::metadata(out.join("bin/discord-phoenix"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
        assert_eq!(
            fs::read_link(out.join("libx.so")).unwrap(),
            Path::new("bin/discord-phoenix")
        );
        assert!(client(&out).is_some());
    }
}
