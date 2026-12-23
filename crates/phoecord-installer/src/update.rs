//! Automatic updates from this repository's GitHub Releases (task 2.4.5, ruling Q4).
//!
//! Three moments, never in the middle of a session:
//!
//! 1. **Check** ([`Updater::check`], at most once an hour, in the background of the installer window
//!    and of `phoecord run`): read the release list, take the newest release that is not a draft,
//!    not marked prerelease and has no `-` in its tag; if it is newer than this build, download the
//!    installer that matches how PhoeCord was installed ([`Kind`]), the release's `SHA256SUMS` and
//!    its minisign signature `SHA256SUMS.minisig`; the signature must verify with the public key
//!    compiled into this build ([`UPDATE_KEY`]) and its trusted comment must name the release's
//!    version ([`trusted_comment`]); the installer is kept in `<data>/updates/` only when its hash
//!    is the one listed. A build without a key, a missing or bad signature, a missing asset, a
//!    missing sums file, a file that is not listed in it or any mismatch is refused.
//! 2. **Apply** ([`Updater::ready`] then [`plan`], at the next start of the window or of
//!    `phoecord run`): the downloaded file is hashed again, then handed to the OS's own installer
//!    (Windows: the NSIS setup, silent; macOS: the `.app` is replaced from the `.dmg`; Linux: `dpkg`
//!    or `rpm` through `pkexec`, from the window only, since `phoecord run` has nobody to ask for the
//!    password).
//! 3. **Tell** ([`Updater::settle`], at every start): once the running build is the pending
//!    version, the update is recorded as applied, its file removed, and the window shows it once.
//!
//! The binaries have no publisher certificate, but `SHA256SUMS` is signed by the owner with an
//! offline minisign key (`scripts/sign-release.ps1`, audit finding A1 of 2.4.6): a compromised
//! GitHub account or release cannot ship an update without that key.
//!
//! Network access goes through [`Fetch`], so tests use a fake and never touch the network.

use crate::apply_lock::{self, ApplyLock};
use crate::system::Os;
use anyhow::{Context, Result, anyhow, bail};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The release list of this repository (`[workspace.package] repository` in `Cargo.toml`).
/// `PHOECORD_UPDATE_URL` replaces it (a local mirror for manual tests; `http://` only to this
/// computer).
pub fn releases_url() -> String {
    if let Some(u) = std::env::var_os("PHOECORD_UPDATE_URL") {
        return u.to_string_lossy().into_owned();
    }
    let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    let path = repo
        .strip_prefix("https://github.com/")
        .unwrap_or("nanda070/phoecord");
    format!("https://api.github.com/repos/{path}/releases?per_page=20")
}

/// The repository's own pages (`https://github.com/<owner>/<repo>`), the fallback when the API
/// refuses the release list (GitHub's 60 requests an hour per IP without a token answer 403, often
/// on a shared or VPN address): `releases/latest/download/…` is not rate-limited. `None` when
/// `PHOECORD_UPDATE_URL` points at a local mirror.
pub fn site_url() -> Option<String> {
    if std::env::var_os("PHOECORD_UPDATE_URL").is_some() {
        return None;
    }
    let repo = env!("CARGO_PKG_REPOSITORY").trim_end_matches('/');
    Some(if repo.starts_with("https://github.com/") {
        repo.to_string()
    } else {
        "https://github.com/nanda070/phoecord".to_string()
    })
}

/// This fork: PhoeCord's self-update is compiled out. `false` puts every [`Updater`] made by
/// [`Updater::system`] in the "never asks, downloads or installs" mode and makes
/// [`auto_enabled`] ignore `[update] auto` in `config.toml`, so no setting can turn it back on.
/// To update: merge a newer upstream tag and build again (see FORK.md).
pub const SELF_UPDATE: bool = false;

/// The version of this build.
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate version is semver")
}

/// The checksum file every release carries (`release.yml`, job `checksums`).
pub const SUMS: &str = "SHA256SUMS";
/// The owner's minisign signature of [`SUMS`], added to the draft release by
/// `scripts/sign-release.ps1` before it is published.
pub const SUMS_SIG: &str = "SHA256SUMS.minisig";
/// The minisign public key updates are checked with (`minisign.pub` format: a comment line, then
/// the key). A file with no key line makes every update refused ([`Refused::NoKey`]);
/// `release.yml` refuses to build a release from such a tree.
pub const UPDATE_KEY: &str = include_str!("../update-key.pub");
/// A second release key: a release signed with either key is accepted (only for [`UPDATE_KEY`]
/// builds, not for a test key).
pub const UPDATE_KEY_2: &str = include_str!("../update-key-2.pub");
/// The trusted comment the owner signs `SHA256SUMS` of `version` with (`minisign -t`). Tied to the
/// version, so a signed list of one release cannot be reused under another tag.
pub fn trusted_comment(version: &Version) -> String {
    format!("phoecord {version}")
}
/// Folder in the data folder for downloads and [`State`].
pub const DIR: &str = "updates";
const STATE_FILE: &str = "state.json";
/// Seconds between two automatic checks (owner, 2026-12-12: was a day, which let a release
/// miss a restart that came hours after the install). One request an hour per install; the
/// time is written before the request, so a failing network is not asked again on every start,
/// and the API list falls back to the unlimited `releases/latest/download/` files, so the
/// unauthenticated 60-per-hour API limit cannot stop a check.
pub const CHECK_EVERY: u64 = 60 * 60;
/// Size caps: the release list, the sums file, an installer.
const LIST_LIMIT: u64 = 4 << 20;
const SUMS_LIMIT: u64 = 1 << 20;
const SIG_LIMIT: u64 = 4 << 10;
const ASSET_LIMIT: u64 = 400 << 20;

/// A published release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub tag: String,
    /// The release page, for "what changed".
    pub page: String,
    pub assets: Vec<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
}

/// The releases in a GitHub `releases` API answer that may be offered: no drafts, nothing marked
/// prerelease, no tag with `-` (GOVERNANCE.md: such tags are prereleases), only `v<semver>` tags.
pub fn parse_releases(json: &[u8]) -> Result<Vec<Release>> {
    let list: Vec<ApiRelease> =
        serde_json::from_slice(json).context("the release list is not what GitHub sends")?;
    Ok(list
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease && !r.tag_name.contains('-'))
        .filter_map(|r| {
            let version = Version::parse(r.tag_name.strip_prefix('v')?).ok()?;
            Some(Release {
                version,
                tag: r.tag_name,
                page: r.html_url,
                assets: r
                    .assets
                    .into_iter()
                    .map(|a| Asset {
                        name: a.name,
                        url: a.browser_download_url,
                    })
                    .collect(),
            })
        })
        .collect())
}

/// The newest release newer than `current`, if any.
pub fn newest_after<'a>(releases: &'a [Release], current: &Version) -> Option<&'a Release> {
    releases
        .iter()
        .filter(|r| r.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// Said once in the log when portable mode skips the self-update.
pub const PORTABLE_NOTE: &str =
    "PhoeCord's self-update (updates come from the PhoeCord Portable launcher)";

/// How this copy of PhoeCord was installed, which decides the file an update needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Windows, from the NSIS setup: `uninstall.exe` next to the binaries.
    Nsis,
    /// macOS, the binaries inside `app` (`…/PhoeCord.app`).
    MacApp { app: PathBuf },
    /// Linux, from the `.deb` (dpkg knows the package `phoecord`).
    Deb,
    /// Linux, from the `.rpm` (in `/usr`, not known to dpkg).
    Rpm,
    /// A CLI archive, a build from source or anything else: told about updates, never updated.
    Portable,
}

/// The Debian and RPM package name (`Cargo.toml`, `[package.metadata.packager.deb]` and
/// `[package.metadata.generate-rpm]`).
pub const PACKAGE: &str = "phoecord";

/// Which [`Kind`] the binary at `exe` is. `exists` is the file system (a parameter for tests).
pub fn detect(os: Os, exe: &Path, exists: &dyn Fn(&Path) -> bool) -> Kind {
    let Some(dir) = exe.parent() else {
        return Kind::Portable;
    };
    match os {
        Os::Windows if exists(&dir.join("uninstall.exe")) => Kind::Nsis,
        Os::MacOs => {
            // `<app>/Contents/MacOS/<binary>`
            let app = dir.parent().and_then(Path::parent);
            match app {
                Some(a)
                    if dir.file_name().is_some_and(|n| n == "MacOS")
                        && a.extension().is_some_and(|e| e == "app") =>
                {
                    Kind::MacApp {
                        app: a.to_path_buf(),
                    }
                }
                _ => Kind::Portable,
            }
        }
        Os::Linux if dir == Path::new("/usr/bin") => {
            if exists(Path::new(&format!("/var/lib/dpkg/info/{PACKAGE}.list"))) {
                Kind::Deb
            } else {
                Kind::Rpm
            }
        }
        _ => Kind::Portable,
    }
}

/// The release file `kind` updates from (names from `scripts/package/name-files.sh`); `arch` is
/// `std::env::consts::ARCH`. `None`: this kind is not updated automatically.
pub fn asset_name(kind: &Kind, version: &Version, arch: &str) -> Option<String> {
    Some(match kind {
        Kind::Nsis => format!("PhoeCord_{version}_x64-setup.exe"),
        Kind::MacApp { .. } => {
            let a = if arch == "aarch64" { "aarch64" } else { "x64" };
            format!("PhoeCord_{version}_{a}.dmg")
        }
        Kind::Deb => format!("PhoeCord_{version}_amd64.deb"),
        Kind::Rpm => format!("PhoeCord_{version}_x86_64.rpm"),
        Kind::Portable => return None,
    })
}

/// `name → lower-case hex` from a `sha256sum` listing (`<hex>  <name>` or `<hex> *<name>`).
pub fn parse_sums(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| {
            let (hash, name) = l.trim().split_once(char::is_whitespace)?;
            let name = name.trim_start().trim_start_matches('*');
            let ok = hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit());
            (ok && !name.is_empty()).then(|| (name.to_string(), hash.to_ascii_lowercase()))
        })
        .collect()
}

/// Checks the owner's signature `sig` (a `.minisig` file) of `sums` with `key`, and that its trusted
/// comment is [`trusted_comment`] of `version`. Only prehashed (current minisign) signatures count.
pub fn verify_sums(
    key: &minisign_verify::PublicKey,
    sums: &[u8],
    sig: &[u8],
    version: &Version,
) -> Result<(), Refused> {
    let sig = std::str::from_utf8(sig).map_err(|_| Refused::BadSignature)?;
    let sig = minisign_verify::Signature::decode(sig).map_err(|_| Refused::BadSignature)?;
    key.verify(sums, &sig, false)
        .map_err(|_| Refused::BadSignature)?;
    let comment = sig.trusted_comment().trim_end();
    if comment != trusted_comment(version) {
        return Err(Refused::WrongRelease(comment.to_string()));
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    phoecord_proxy::trust::sha256_hex(bytes)
}

/// One HTTP GET of at most `limit` bytes.
pub trait Fetch {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>>;
}

/// The real network: HTTPS only (plain `http://` only to this computer, for a local mirror).
pub struct HttpFetch;

impl Fetch for HttpFetch {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        if limit >= ASSET_LIMIT {
            http_download(url, limit)
        } else {
            http_get(url, limit, std::time::Duration::from_secs(300))
        }
    }
}

/// The network for the check `phoecord launch` makes before the client starts: looking for a
/// release (the list, `SHA256SUMS` and its signature) shares one short budget, so a slow or dead
/// network cannot hold Discord's start; the installer itself is downloaded as by [`HttpFetch`] (it runs on a thread of its own).
pub struct LaunchFetch {
    started: std::time::Instant,
}

impl LaunchFetch {
    /// All the lookups of one check together.
    pub const LOOKUP: std::time::Duration = std::time::Duration::from_secs(5);
    pub fn new() -> Self {
        LaunchFetch {
            started: std::time::Instant::now(),
        }
    }
}

impl Default for LaunchFetch {
    fn default() -> Self {
        Self::new()
    }
}

impl Fetch for LaunchFetch {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>> {
        if limit >= ASSET_LIMIT {
            return http_download(url, limit);
        }
        // What is left of the budget, but never so little that a request cannot start.
        let timeout = Self::LOOKUP
            .saturating_sub(self.started.elapsed())
            .max(std::time::Duration::from_secs(1));
        http_get(url, limit, timeout)
    }
}

pub(crate) fn http_get(url: &str, limit: u64, timeout: std::time::Duration) -> Result<Vec<u8>> {
    http_get_told(url, limit, timeout, &|_, _| {})
}

fn small_agent(url: &str, timeout: std::time::Duration) -> Result<ureq::Agent> {
    let local = is_loopback_http(url);
    if !local && !url.starts_with("https://") {
        bail!("not an https:// link: {url}");
    }
    let agent = ureq::Agent::config_builder()
        .https_only(!local)
        .max_redirects(if local { 0 } else { 5 })
        .timeout_global(Some(timeout))
        .user_agent(concat!("PhoeCord/", env!("CARGO_PKG_VERSION")))
        .build();
    Ok(agent.into())
}

/// [`http_get`] that tells how many bytes are there, and of how many if the server says.
pub(crate) fn http_get_told(
    url: &str,
    limit: u64,
    timeout: std::time::Duration,
    told: &dyn Fn(u64, Option<u64>),
) -> Result<Vec<u8>> {
    use std::io::Read as _;
    let resp = small_agent(url, timeout)?
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| anyhow!("{url}: {}", describe(&e)))?;
    let total = resp.body().content_length();
    let mut from = resp.into_body().into_with_config().limit(limit).reader();
    let (mut bytes, mut buf) = (Vec::new(), vec![0; 32 << 10]);
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(bytes),
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(anyhow!("{url}: {e}")),
        }
        told(bytes.len() as u64, total);
    }
}

/// How big the file at `url` is, without fetching it.
pub(crate) fn http_size(url: &str, timeout: std::time::Duration) -> Result<u64> {
    let resp = small_agent(url, timeout)?
        .head(url)
        .call()
        .map_err(|e| anyhow!("{url}: {}", describe(&e)))?;
    resp.headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse().ok())
        .with_context(|| format!("{url}: the server does not say how big it is"))
}

/// No byte for this long fails a big download (it is then tried once more, from where it was).
pub const STALL: std::time::Duration = std::time::Duration::from_secs(30);
/// Requests made for one big download.
const DOWNLOAD_ATTEMPTS: u32 = 2;

/// Text for a failed request: a timeout says which one, other errors say themselves.
pub(crate) fn describe(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Timeout(ureq::Timeout::Connect | ureq::Timeout::Resolve) => {
            "timed out connecting (no answer from the server)".into()
        }
        ureq::Error::Timeout(ureq::Timeout::RecvResponse) => {
            "timed out waiting for the server's answer".into()
        }
        ureq::Error::Timeout(ureq::Timeout::Global | ureq::Timeout::PerCall) => {
            "timed out (the transfer was too slow)".into()
        }
        ureq::Error::Timeout(t) => format!("timed out: {t}"),
        other => other.to_string(),
    }
}

/// A big file (the installer): no whole-request timeout. The connection and the answer have
/// their own short limits, then the body may take as long as bytes keep coming (no byte for
/// [`STALL`] fails it), with one more try that continues from the bytes already received.
fn http_download(url: &str, limit: u64) -> Result<Vec<u8>> {
    http_download_with(url, limit, STALL, std::time::Duration::from_secs(2))
}

fn http_download_with(
    url: &str,
    limit: u64,
    stall: std::time::Duration,
    pause: std::time::Duration,
) -> Result<Vec<u8>> {
    use phoecord_core::stall::{self, Opened};
    let local = is_loopback_http(url);
    if !local && !url.starts_with("https://") {
        bail!("not an https:// link: {url}");
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(!local)
        .max_redirects(if local { 0 } else { 5 })
        .timeout_resolve(Some(std::time::Duration::from_secs(10)))
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(30)))
        // Only so a connection left behind by a stall ends some day.
        .timeout_global(Some(std::time::Duration::from_secs(2 * 60 * 60)))
        .user_agent(concat!("PhoeCord/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut bytes = Vec::new();
    stall::download(
        |from| {
            let mut req = agent.get(url).header("Accept", "application/octet-stream");
            if from > 0 {
                req = req.header("Range", format!("bytes={from}-"));
            }
            let resp = req.call().map_err(|e| describe(&e))?;
            let resumed = resp.status().as_u16() == 206;
            Ok(Opened {
                reader: Box::new(resp.into_body().into_with_config().limit(limit).reader()),
                resumed,
            })
        },
        limit,
        stall,
        DOWNLOAD_ATTEMPTS,
        |_| std::thread::sleep(pause),
        |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(())
        },
    )
    .map_err(|e| anyhow!("{url}: {e}"))?;
    Ok(bytes)
}

fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.contains('@')
        && (host.starts_with("127.0.0.1")
            || host.starts_with("[::1]")
            || host == "localhost"
            || host.starts_with("localhost:"))
}

/// What [`Updater`] remembers between runs (`<data>/updates/state.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// Unix seconds of the last check that reached GitHub (or tried to).
    #[serde(default)]
    pub last_check: Option<u64>,
    /// A verified installer waiting for the next start.
    #[serde(default)]
    pub pending: Option<Pending>,
    /// The last update that was installed; `shown` once the window told the user.
    #[serde(default)]
    pub applied: Option<Applied>,
    /// Why the last check or install failed, for the window and `phoecord upgrade`.
    #[serde(default)]
    pub error: Option<String>,
    /// The pending version Discord's "ready, installs at the next start" toast was shown for
    /// (the loader writes it, once per version).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_toast: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub version: String,
    /// The version that downloaded it.
    #[serde(default)]
    pub from: String,
    /// File name inside `<data>/updates/`.
    pub file: String,
    pub sha256: String,
    pub page: String,
    /// Starts that tried to install it. After [`MAX_ATTEMPTS`] it is no longer tried on its own,
    /// so a setup that keeps failing cannot keep the window from opening; `phoecord upgrade`
    /// resets it.
    #[serde(default)]
    pub attempts: u32,
}

/// How often one downloaded update is tried before it waits for `phoecord upgrade`.
pub const MAX_ATTEMPTS: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    pub from: String,
    pub to: String,
    pub page: String,
    #[serde(default)]
    pub shown: bool,
    /// Discord's "PhoeCord updated" toast was shown (the loader writes it); apart from `shown`,
    /// which is the window's.
    #[serde(default)]
    pub toast_shown: bool,
}

/// The result of [`Updater::check`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    /// Checked less than [`CHECK_EVERY`] ago.
    NotDue,
    UpToDate,
    /// Downloaded and verified; installed at the next start.
    Ready(Pending),
    /// Portable mode: PhoeCord never updates itself (and asks nobody); the PhoeCord Portable
    /// launcher does ([`PORTABLE_NOTE`]).
    Portable,
    /// A newer release exists, but this kind of install is not updated automatically.
    Manual {
        version: String,
        page: String,
    },
}

/// Why a release was refused. Kept apart from network errors so the text can say "refused".
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// This build carries no usable [`UPDATE_KEY`].
    NoKey,
    NoAsset(String),
    /// An Intel Mac and the release has no `_x64.dmg`: releases since 0.10.1 are Apple Silicon only.
    NoIntelMac,
    NoSums,
    NoSignature,
    /// The signature is malformed, made with another key, or does not match `SHA256SUMS`.
    BadSignature,
    /// The signature is valid but its trusted comment names another release.
    WrongRelease(String),
    NotListed(String),
    Mismatch(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::NoKey => write!(f, "this build has no update signing key"),
            Refused::NoSignature => write!(f, "the release has no {SUMS_SIG}"),
            Refused::BadSignature => write!(f, "{SUMS_SIG} does not verify with PhoeCord's key"),
            Refused::WrongRelease(c) => {
                write!(f, "{SUMS_SIG} was made for another release ({c:?})")
            }
            Refused::NoAsset(n) => write!(f, "the release has no {n}"),
            Refused::NoIntelMac => write!(
                f,
                "macOS Intel builds are no longer published (Apple Silicon only); \
                 build PhoeCord from source to keep up to date"
            ),
            Refused::NoSums => write!(f, "the release has no {SUMS}"),
            Refused::NotListed(n) => write!(f, "{n} is not listed in {SUMS}"),
            Refused::Mismatch(n) => write!(f, "{n} does not match its line in {SUMS}"),
        }
    }
}

impl std::error::Error for Refused {}

/// Checks, downloads and remembers updates for one install.
pub struct Updater<'a> {
    /// `<data>/updates`.
    pub dir: PathBuf,
    pub current: Version,
    pub kind: Kind,
    /// `std::env::consts::ARCH`.
    pub arch: String,
    pub url: String,
    /// [`site_url`]: where to find the latest release when the API list fails.
    pub site: Option<String>,
    /// `minisign.pub` text; [`UPDATE_KEY`] outside tests.
    pub key: String,
    pub fetch: &'a dyn Fetch,
    /// Portable mode (`phoecord_core::portable`): never asks for, downloads or runs a setup.
    pub portable: bool,
}

impl<'a> Updater<'a> {
    /// The updater of this build, with its data in `data_dir`.
    pub fn system(data_dir: &Path, exe: &Path, fetch: &'a dyn Fetch) -> Updater<'a> {
        Updater {
            dir: data_dir.join(DIR),
            current: current_version(),
            kind: detect(Os::current(), exe, &|p| p.exists()),
            arch: std::env::consts::ARCH.to_string(),
            url: releases_url(),
            site: site_url(),
            key: UPDATE_KEY.to_string(),
            fetch,
            portable: !SELF_UPDATE || phoecord_core::portable::current().is_some(),
        }
    }

    pub fn state(&self) -> State {
        std::fs::read(self.dir.join(STATE_FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self, s: &State) -> Result<()> {
        std::fs::create_dir_all(&self.dir)
            .with_context(|| format!("creating {}", self.dir.display()))?;
        let tmp = self.dir.join(format!("{STATE_FILE}.tmp"));
        std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
        std::fs::rename(&tmp, self.dir.join(STATE_FILE))?;
        Ok(())
    }

    /// Look for a newer release and download it. `now` is Unix seconds; `force` ignores
    /// [`CHECK_EVERY`]. The error text is also kept in [`State::error`].
    pub fn check(&self, now: u64, force: bool) -> Result<Checked> {
        if self.skip_portable() {
            return Ok(Checked::Portable);
        }
        let mut s = self.state();
        if !force && s.last_check.is_some_and(|t| !check_is_old(t, now)) {
            return Ok(match s.pending {
                Some(p) if self.is_newer(&p.version) => Checked::Ready(p),
                _ => Checked::NotDue,
            });
        }
        // Recorded before the request, so a failing network is not asked again on every start.
        s.last_check = Some(now);
        self.save(&s)?;
        if force && let Some(p) = &mut s.pending {
            // Asked for by hand: a download that failed to install gets its tries back.
            p.attempts = 0;
        }
        let r = self.check_now(&mut s);
        s.error = match &r {
            Err(e) => Some(format!("{e:#}")),
            // "did not install after N tries" stays until `phoecord upgrade` resets the tries.
            Ok(_)
                if s.pending
                    .as_ref()
                    .is_some_and(|p| p.attempts >= MAX_ATTEMPTS) =>
            {
                s.error.take()
            }
            Ok(_) => None,
        };
        self.save(&s)?;
        r
    }

    /// Portable mode: `true`, and the skip said once in the log. No request, no download, no setup.
    pub fn skip_portable(&self) -> bool {
        if self.portable
            && let Some(line) = phoecord_core::portable::note_skipped(PORTABLE_NOTE)
        {
            tracing::info!("{line}");
        }
        self.portable
    }

    fn check_now(&self, s: &mut State) -> Result<Checked> {
        let releases = match self
            .fetch
            .get(&self.url, LIST_LIMIT)
            .and_then(|list| parse_releases(&list))
        {
            Ok(r) => r,
            Err(api) => match &self.site {
                Some(site) => vec![
                    self.latest_from_site(site)
                        .map_err(|e| anyhow!("{api:#}; the releases page: {e:#}"))?,
                ],
                None => return Err(api),
            },
        };
        let Some(rel) = newest_after(&releases, &self.current) else {
            return Ok(Checked::UpToDate);
        };
        let version = rel.version.to_string();
        let Some(name) = asset_name(&self.kind, &rel.version, &self.arch) else {
            return Ok(Checked::Manual {
                version,
                page: rel.page.clone(),
            });
        };
        if let Some(p) = &s.pending
            && p.version == version
            // One that failed to install is not downloaded again on its own, whatever became of
            // its file: only a newer release replaces it.
            && (p.attempts >= MAX_ATTEMPTS || self.file_ok(p))
        {
            return Ok(Checked::Ready(p.clone()));
        }
        let Some(asset) = rel.assets.iter().find(|a| a.name == name) else {
            let intel_mac = matches!(self.kind, Kind::MacApp { .. }) && self.arch != "aarch64";
            return Err(if intel_mac {
                Refused::NoIntelMac
            } else {
                Refused::NoAsset(name.clone())
            }
            .into());
        };
        let sums = rel
            .assets
            .iter()
            .find(|a| a.name == SUMS)
            .ok_or(Refused::NoSums)?;
        let sig = rel
            .assets
            .iter()
            .find(|a| a.name == SUMS_SIG)
            .ok_or(Refused::NoSignature)?;
        let key = minisign_verify::PublicKey::decode(&self.key).map_err(|_| Refused::NoKey)?;
        let sums = self.fetch.get(&sums.url, SUMS_LIMIT)?;
        let sig = self.fetch.get(&sig.url, SIG_LIMIT)?;
        match verify_sums(&key, &sums, &sig, &rel.version) {
            // The build's own key set: the second release key is accepted too.
            Err(Refused::BadSignature) if self.key == UPDATE_KEY => {
                let second =
                    minisign_verify::PublicKey::decode(UPDATE_KEY_2).map_err(|_| Refused::NoKey)?;
                verify_sums(&second, &sums, &sig, &rel.version)?;
            }
            other => other?,
        }
        let sums = String::from_utf8_lossy(&sums).into_owned();
        let expected = parse_sums(&sums)
            .remove(&name)
            .ok_or_else(|| Refused::NotListed(name.clone()))?;
        let bytes = self.fetch.get(&asset.url, ASSET_LIMIT)?;
        if sha256_hex(&bytes) != expected {
            return Err(Refused::Mismatch(name).into());
        }
        // An older download is replaced by this one.
        if let Some(old) = s.pending.take() {
            let _ = std::fs::remove_file(self.dir.join(&old.file));
        }
        let tmp = self.dir.join(format!("{name}.part"));
        std::fs::write(&tmp, &bytes).with_context(|| format!("writing {}", tmp.display()))?;
        crate::discord_build::rename_held(&tmp, &self.dir.join(&name))?;
        let p = Pending {
            version,
            from: self.current.to_string(),
            file: name,
            sha256: expected,
            page: rel.page.clone(),
            attempts: 0,
        };
        s.pending = Some(p.clone());
        Ok(Checked::Ready(p))
    }

    /// The latest published release, read from the repository's pages instead of the API: its
    /// version is the trusted comment of `releases/latest/download/SHA256SUMS.minisig`, and the
    /// files are named from it. Nothing here is trusted yet: [`Self::check_now`] checks the
    /// signature (and that its comment is this version) before any file is used, as for the API.
    fn latest_from_site(&self, site: &str) -> Result<Release> {
        let sig = self.fetch.get(
            &format!("{site}/releases/latest/download/{SUMS_SIG}"),
            SIG_LIMIT,
        )?;
        let sig = std::str::from_utf8(&sig).map_err(|_| Refused::BadSignature)?;
        let sig = minisign_verify::Signature::decode(sig).map_err(|_| Refused::BadSignature)?;
        let comment = sig.trusted_comment().trim_end();
        let version = comment
            .strip_prefix("phoecord ")
            .filter(|v| !v.contains('-'))
            .and_then(|v| Version::parse(v).ok())
            .ok_or_else(|| Refused::WrongRelease(comment.to_string()))?;
        let tag = format!("v{version}");
        let file = |name: &str| Asset {
            name: name.to_string(),
            url: format!("{site}/releases/download/{tag}/{name}"),
        };
        let mut assets = vec![file(SUMS), file(SUMS_SIG)];
        if let Some(name) = asset_name(&self.kind, &version, &self.arch) {
            assets.push(file(&name));
        }
        Ok(Release {
            page: format!("{site}/releases/tag/{tag}"),
            tag,
            version,
            assets,
        })
    }

    fn is_newer(&self, version: &str) -> bool {
        Version::parse(version).is_ok_and(|v| v > self.current)
    }

    fn file_ok(&self, p: &Pending) -> bool {
        std::fs::read(self.dir.join(&p.file)).is_ok_and(|b| sha256_hex(&b) == p.sha256)
    }

    /// The downloaded installer to apply now, hashed again; a file that changed on disk is
    /// deleted and forgotten.
    pub fn ready(&self) -> Result<Option<(Pending, PathBuf)>> {
        if self.skip_portable() {
            return Ok(None);
        }
        let mut s = self.state();
        let Some(p) = s.pending.clone() else {
            return Ok(None);
        };
        if !self.is_newer(&p.version) || p.attempts >= MAX_ATTEMPTS {
            return Ok(None); // settled by [`Self::settle`], or waiting for `phoecord upgrade`
        }
        if self.file_ok(&p) {
            let path = self.dir.join(&p.file);
            return Ok(Some((p, path)));
        }
        let _ = std::fs::remove_file(self.dir.join(&p.file));
        s.pending = None;
        s.error = Some(Refused::Mismatch(p.file).to_string());
        self.save(&s)?;
        Ok(None)
    }

    /// At every start: when this build is (at least) the pending version, the update went in:
    /// remember it as applied and remove the installer. Returns an applied update not yet shown.
    pub fn settle(&self) -> Result<Option<Applied>> {
        let mut s = self.state();
        if let Some(p) = s.pending.clone()
            && !self.is_newer(&p.version)
        {
            let _ = std::fs::remove_file(self.dir.join(&p.file));
            s.pending = None;
            s.error = None;
            s.applied = Some(Applied {
                from: p.from.clone(),
                to: p.version.clone(),
                page: p.page,
                shown: false,
                toast_shown: false,
            });
            self.save(&s)?;
        }
        self.sweep(s.pending.as_ref().map(|p| p.file.as_str()));
        Ok(s.applied.filter(|a| !a.shown))
    }

    /// Deletes the installers an earlier update left in `<data>/updates/` (`PhoeCord_*` setups,
    /// disk images, packages and their `.part` files), except `keep`, the download still waiting
    /// to be applied. `state.json` and the relaunch file stay. Best effort.
    pub fn sweep(&self, keep: Option<&str>) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("PhoeCord_") && Some(name.as_str()) != keep && e.path().is_file() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// The lock to install `p`, the download [`Self::ready`] gave; `None` when another process is
    /// installing it, or did so since. Hand it to [`execute`].
    pub fn lock(&self, p: &Pending) -> Option<ApplyLock> {
        let lock = ApplyLock::take(&self.dir)
            .inspect_err(|e| tracing::warn!("cannot lock the update: {e}"))
            .ok()
            .flatten()?;
        (self.state().pending.as_ref() == Some(p)).then_some(lock)
    }

    /// Whether another process is installing a newer PhoeCord than this one right now. The new
    /// build, started by the setup while it still runs, is not newer than itself: `false`.
    pub fn being_applied(&self) -> bool {
        !self.portable
            && self
                .state()
                .pending
                .is_some_and(|p| self.is_newer(&p.version))
            && ApplyLock::is_held(&self.dir)
    }

    /// Waits for that install, at most [`apply_lock::WAIT`]. `false`: it still runs.
    pub fn wait_applied(&self) -> bool {
        ApplyLock::wait(&self.dir, apply_lock::WAIT)
    }

    /// Count one try to install the pending update; call it right before [`execute`].
    pub fn begin_apply(&self) -> Result<()> {
        let mut s = self.state();
        if let Some(p) = &mut s.pending {
            p.attempts += 1;
            if p.attempts >= MAX_ATTEMPTS {
                s.error = Some(format!(
                    "PhoeCord {} did not install after {} tries; run `phoecord upgrade` to try again, or install it by hand",
                    p.version, p.attempts
                ));
            }
        }
        self.save(&s)
    }

    /// The window told the user about the applied update.
    pub fn mark_shown(&self) -> Result<()> {
        let mut s = self.state();
        if let Some(a) = &mut s.applied {
            a.shown = true;
        }
        self.save(&s)
    }

    /// Keep why an install did not go through, for the window and `phoecord upgrade`.
    pub fn record_error(&self, why: &str) -> Result<()> {
        let mut s = self.state();
        s.error = Some(why.to_string());
        self.save(&s)
    }
}

/// Who applies the update: the installer window, `phoecord run` (autostart), or `phoecord launch`
/// (the "Discord Phoenix (PhoeCord)" shortcut) before it starts the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    Window,
    Proxy,
    /// Like `Proxy`, and the new build then starts the client the click asked for
    /// ([`NSIS_RUN_CLIENT`], [`save_relaunch`]).
    Launch,
}

/// One step of applying an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start `program` and let it run on after this process exits; the caller exits next.
    Spawn { program: PathBuf, args: Vec<String> },
    /// Run `program` and wait; a non-zero exit fails the update.
    Run { program: PathBuf, args: Vec<String> },
    /// macOS: replace the bundle `app` by the one in `dmg`.
    ReplaceApp { dmg: PathBuf, app: PathBuf },
    /// Stop PhoeCord's proxies so the autostart service starts the new binary.
    RestartProxy,
    /// Start this window again (the new build) and exit.
    Relaunch { program: PathBuf },
}

/// The NSIS switches PhoeCord's template understands (`assets/installer/nsis/installer.nsi`):
/// `/S` silent, `/R` start the window afterwards, `/LAUNCHPROXY` start `phoecord run` afterwards
/// (no flag of its own may start with `P`, `R` or `S`: NSIS `GetOptions` matches prefixes).
pub const NSIS_SILENT: &str = "/S";
pub const NSIS_RELAUNCH: &str = "/R";
pub const NSIS_RUN_PROXY: &str = "/LAUNCHPROXY";
/// Start `phoecord resume-launch` afterwards (and after a failed install too): the launch that
/// handed over to the setup, with the arguments [`save_relaunch`] kept.
pub const NSIS_RUN_CLIENT: &str = "/LAUNCHCLIENT";
/// Do not create the desktop shortcut (#1137): an update never puts back one the user removed.
pub const NSIS_NO_DESKTOP: &str = "/NODESKTOP";

/// The `/D=<folder>` switch of the setup: the folder of the running install, which `window` (the
/// installer window binary) sits in, next to `phoecord`. `None` when it has no folder.
pub fn nsis_install_dir(window: &Path) -> Option<String> {
    let dir = window.parent().filter(|d| !d.as_os_str().is_empty())?;
    Some(format!("/D={}", dir.display()))
}

/// How to install `file` from `who`. `window` is the installer window binary; `autostart` says
/// whether the proxy starts at login (so it is started again after the update). `None`: this
/// install cannot be updated from here (Linux packages from `phoecord run`: no one to type the
/// password), the window does it.
pub fn plan(
    kind: &Kind,
    file: &Path,
    who: Who,
    window: &Path,
    autostart: bool,
) -> Option<Vec<Action>> {
    // NSIS `/D=` must be the last argument and is not quoted ([`add_args`]). It pins the setup to the folder
    // of the running install: without it the setup takes the folder from the registry, and a
    // stale entry (an install that was moved or removed) sends the update to the wrong place.
    let spawn = |args: &[&str]| Action::Spawn {
        program: file.to_path_buf(),
        args: args
            .iter()
            .map(|a| a.to_string())
            .chain(std::iter::once(NSIS_NO_DESKTOP.to_string()))
            .chain(nsis_install_dir(window))
            .collect(),
    };
    Some(match (kind, who) {
        // The setup stops PhoeCord's proxies (`phoecord stop`) and the window before it copies
        // anything (ruling Q7): the files of a running program are locked on Windows.
        (Kind::Nsis, Who::Window) if autostart => {
            vec![spawn(&[NSIS_SILENT, NSIS_RELAUNCH, NSIS_RUN_PROXY])]
        }
        (Kind::Nsis, Who::Window) => vec![spawn(&[NSIS_SILENT, NSIS_RELAUNCH])],
        (Kind::Nsis, Who::Proxy) => vec![spawn(&[NSIS_SILENT, NSIS_RUN_PROXY])],
        // The proxy first (when it starts at login), so the client's launch finds it.
        (Kind::Nsis, Who::Launch) if autostart => {
            vec![spawn(&[NSIS_SILENT, NSIS_RUN_PROXY, NSIS_RUN_CLIENT])]
        }
        (Kind::Nsis, Who::Launch) => vec![spawn(&[NSIS_SILENT, NSIS_RUN_CLIENT])],
        // macOS and Linux replace the files of a running program without trouble; the proxy is
        // stopped after the new files are in place, so launchd / systemd start the new binary.
        (Kind::MacApp { app }, Who::Window) => vec![
            Action::ReplaceApp {
                dmg: file.to_path_buf(),
                app: app.clone(),
            },
            Action::RestartProxy,
            Action::Relaunch {
                program: window.to_path_buf(),
            },
        ],
        // `phoecord run` is the LaunchAgent with KeepAlive: it exits after this and launchd
        // starts the new binary.
        (Kind::MacApp { app }, Who::Proxy) => vec![Action::ReplaceApp {
            dmg: file.to_path_buf(),
            app: app.clone(),
        }],
        (Kind::Deb | Kind::Rpm, Who::Window) => {
            let file = file.display().to_string();
            let args = if *kind == Kind::Deb {
                vec!["dpkg".to_string(), "-i".into(), file]
            } else {
                vec!["rpm".to_string(), "-U".into(), "--replacepkgs".into(), file]
            };
            vec![
                Action::Run {
                    program: PathBuf::from("pkexec"),
                    args,
                },
                Action::RestartProxy,
                Action::Relaunch {
                    program: window.to_path_buf(),
                },
            ]
        }
        // A launch on macOS and Linux leaves it to the proxy (launchd / systemd restart it) and
        // the window: the client starts at once instead.
        (Kind::Deb | Kind::Rpm | Kind::MacApp { .. }, Who::Launch)
        | (Kind::Deb | Kind::Rpm, Who::Proxy)
        | (Kind::Portable, _) => return None,
    })
}

/// Adds `args` to `cmd`, `/D=<folder>` as it stands. NSIS takes that switch only right after a space
/// and reads it to the end of the line, "must not contain any quotes, even if the path contains
/// spaces" (its manual, 3.2.1; `exehead/Main.c`); `Command::args` puts an argument with a space in
/// quotes, and the setup then went to the folder in the registry instead.
fn add_args(cmd: &mut Command, args: &[String]) {
    for a in args {
        #[cfg(windows)]
        if a.starts_with("/D=") {
            std::os::windows::process::CommandExt::raw_arg(cmd, a);
            continue;
        }
        cmd.arg(a);
    }
}

/// Carry out [`plan`]'s actions, holding `lock` ([`Updater::lock`]); a spawned setup keeps it until
/// it is done. `restart_proxy` stops PhoeCord's proxies (the autostart service
/// starts them again). Returns `true` when the caller must exit now (a spawned installer or a
/// relaunched window takes over).
pub fn execute(
    actions: &[Action],
    lock: ApplyLock,
    restart_proxy: &dyn Fn() -> Result<()>,
) -> Result<bool> {
    let mut exit = false;
    let mut lock = Some(lock);
    for a in actions {
        match a {
            Action::Spawn { program, args } => {
                // The setup must not inherit the "this is the copy without a window" mark of a
                // `phoecord launch` that started it: what it starts has to decide for itself
                // (`phoecord-cli`'s `detach`).
                let mut setup = Command::new(program);
                add_args(&mut setup, args);
                #[cfg(windows)]
                if let Some(lock) = lock.take() {
                    setup.stdin(lock.into_stdin());
                }
                setup
                    .env_remove("PHOECORD_DETACHED")
                    .spawn()
                    .with_context(|| format!("starting {}", program.display()))?;
                exit = true;
            }
            Action::Run { program, args } => {
                let st = Command::new(program)
                    .args(args)
                    .status()
                    .with_context(|| format!("starting {}", program.display()))?;
                if !st.success() {
                    bail!("{} {} failed: {st}", program.display(), args.join(" "));
                }
            }
            Action::ReplaceApp { dmg, app } => replace_app(dmg, app)?,
            Action::RestartProxy => {
                if let Err(e) = restart_proxy() {
                    tracing::warn!("the proxy was not restarted after the update: {e:#}");
                }
            }
            Action::Relaunch { program } => {
                lock = None;
                Command::new(program)
                    .spawn()
                    .with_context(|| format!("starting {}", program.display()))?;
                exit = true;
            }
        }
    }
    drop(lock);
    Ok(exit)
}

/// macOS: mount `dmg` read-only, copy its `.app` next to `app`, swap the two, unmount.
fn replace_app(dmg: &Path, app: &Path) -> Result<()> {
    let parent = app.parent().context("the app has no parent folder")?;
    let name = app.file_name().context("the app has no name")?;
    let mount = std::env::temp_dir().join(format!("phoecord-update-{}", std::process::id()));
    std::fs::create_dir_all(&mount)?;
    let ok = |c: &mut Command| -> Result<()> {
        let st = c.status().context("running a macOS tool")?;
        if !st.success() {
            bail!("{c:?} failed: {st}");
        }
        Ok(())
    };
    ok(Command::new("hdiutil")
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount)
        .arg(dmg))?;
    let new = parent.join(format!("{}.new", name.to_string_lossy()));
    let old = parent.join(format!("{}.old", name.to_string_lossy()));
    let _ = std::fs::remove_dir_all(&new);
    let _ = std::fs::remove_dir_all(&old);
    let copied = ok(Command::new("ditto").arg(mount.join(name)).arg(&new));
    let _ = Command::new("hdiutil")
        .args(["detach", "-quiet"])
        .arg(&mount)
        .status();
    let _ = std::fs::remove_dir(&mount);
    copied?;
    std::fs::rename(app, &old).with_context(|| format!("moving {} aside", app.display()))?;
    if let Err(e) = std::fs::rename(&new, app) {
        let _ = std::fs::rename(&old, app);
        return Err(e).with_context(|| format!("putting the new {} in place", app.display()));
    }
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// Is automatic updating on? `[update] auto` in `config.toml`, default on (ruling Q5).
pub fn auto_enabled(extra: &toml::Table) -> bool {
    SELF_UPDATE && auto_setting(extra)
}

/// What `[update] auto` says, whether or not this build can update itself.
fn auto_setting(extra: &toml::Table) -> bool {
    extra
        .get("update")
        .and_then(|u| u.get("auto"))
        .and_then(toml::Value::as_bool)
        .unwrap_or(true)
}

/// Set `[update] auto` in the config's extra keys.
pub fn set_auto(extra: &mut toml::Table, on: bool) {
    let t = extra
        .entry("update")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    if let Some(t) = t.as_table_mut() {
        t.insert("auto".into(), on.into());
    }
}

/// Unix seconds now.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// How often a running `phoecord run` looks again (owner, 2026-12-12: every hour, like
/// [`CHECK_EVERY`]): a found download is installed if no Discord runs.
pub const RECHECK_EVERY: u64 = CHECK_EVERY;

/// Whether `phoecord launch` looks for a release before it starts the client (owner,
/// 2026-12-12): automatic updates on, no download waiting to be installed (that is done by
/// [`apply_at_launch`] without a lookup; one that failed [`MAX_ATTEMPTS`] times is not waiting,
/// and a newer release may be out), and the last check at least [`CHECK_EVERY`] ago or
/// never. `now` and `State::last_check` are Unix seconds.
pub fn launch_check_due(auto: bool, state: &State, now: u64) -> bool {
    auto && state
        .pending
        .as_ref()
        .is_none_or(|p| p.attempts >= MAX_ATTEMPTS)
        && state.last_check.is_none_or(|t| check_is_old(t, now))
}

/// Whether the check at `last` is [`CHECK_EVERY`] away from `now`, in either direction: a check
/// far in the future was made while the clock was wrong, and would stop every later one until
/// the clock gets there.
fn check_is_old(last: u64, now: u64) -> bool {
    now.abs_diff(last) >= CHECK_EVERY
}

/// The file in `<data>/updates/` with the arguments of the launch that handed over to the setup.
pub const RELAUNCH_FILE: &str = "relaunch.json";
/// A [`RELAUNCH_FILE`] older than this is not followed: that click is long forgotten.
pub const RELAUNCH_MAX_AGE: u64 = 15 * 60;

/// What [`save_relaunch`] keeps: the arguments of `phoecord launch` (after the program) and the
/// environment that picked its client.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relaunch {
    pub args: Vec<String>,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    /// Unix seconds when it was written.
    pub at: u64,
}

/// Keep how to start the client again after the setup ([`NSIS_RUN_CLIENT`]).
pub fn save_relaunch(data_dir: &Path, r: &Relaunch) -> Result<()> {
    let dir = data_dir.join(DIR);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let file = dir.join(RELAUNCH_FILE);
    phoecord_core::atomic::write(&file, &serde_json::to_vec_pretty(r)?)
        .with_context(|| format!("writing {}", file.display()))
}

/// The launch to start again, read once (the file is removed): `None` when there is none, it
/// cannot be read, or it is older than [`RELAUNCH_MAX_AGE`] at `now`.
pub fn take_relaunch(data_dir: &Path, now: u64) -> Option<Relaunch> {
    let file = data_dir.join(DIR).join(RELAUNCH_FILE);
    let bytes = std::fs::read(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let r: Relaunch = serde_json::from_slice(&bytes).ok()?;
    (now.saturating_sub(r.at) <= RELAUNCH_MAX_AGE).then_some(r)
}

/// Why `phoecord launch` does not install the downloaded update before it starts the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchSkip {
    /// `[update] auto = false`.
    AutoOff,
    /// No verified download waits ([`Updater::ready`] said none).
    NothingReady,
    /// A Discord client already runs: the setup would stop the proxy under it, and the click
    /// only brings that client forward.
    ClientRunning,
}

/// Whether `phoecord launch` installs the update before it starts the client (owner,
/// 2026-12-11): only with automatic updates on, a verified download, and no Discord running.
pub fn apply_at_launch(auto: bool, ready: bool, client_running: bool) -> Result<(), LaunchSkip> {
    if !auto {
        Err(LaunchSkip::AutoOff)
    } else if !ready {
        Err(LaunchSkip::NothingReady)
    } else if client_running {
        Err(LaunchSkip::ClientRunning)
    } else {
        Ok(())
    }
}

/// Whether a running `phoecord run` may install a download now: nobody uses it. `loaders` is the
/// loader IPC connections it serves (one per Phoenix through PhoeCord), `client_running` whether
/// any Discord client runs (an Electron client through the proxy has no loader).
pub fn proxy_may_apply(auto: bool, loaders: usize, client_running: bool) -> bool {
    auto && loaders == 0 && !client_running
}

/// Whether the process names in `listing` include a Discord client: one name per line, as
/// `tasklist /FO CSV /NH` (first field, quoted) or `ps -A -o comm=` (a path or a name) prints it.
pub fn discord_in(listing: &str) -> bool {
    listing.lines().any(|line| {
        let first = match line.trim().strip_prefix('"') {
            Some(rest) => rest.split('"').next().unwrap_or_default(),
            None => line.trim(),
        };
        let name = first.rsplit(['/', '\\']).next().unwrap_or_default();
        let name = name.to_ascii_lowercase();
        // macOS names the others with a space: `Discord Canary`.
        let name = name.strip_suffix(".exe").unwrap_or(&name).replace(' ', "");
        matches!(
            name.as_str(),
            "discord" | "discordptb" | "discordcanary" | "discorddevelopment"
        )
    })
}

/// Whether a Discord client runs on this computer now. A listing that fails says yes: when in
/// doubt, nothing is installed under a client.
pub fn discord_running() -> bool {
    let out = if cfg!(windows) {
        phoecord_proxy::process::command("tasklist")
            .args(["/FO", "CSV", "/NH"])
            .output()
    } else {
        phoecord_proxy::process::command("ps")
            .args(["-A", "-o", "comm="])
            .output()
    };
    match out {
        Ok(o) if o.status.success() => discord_in(&String::from_utf8_lossy(&o.stdout)),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    /// One local server: `parts` of `body` with `pause` between them, then `tail` of silence.
    /// A request with `Range: bytes=N-` gets the rest as a 206. Returns the URL.
    fn serve(
        body: Vec<u8>,
        parts: usize,
        pause: std::time::Duration,
        tail: std::time::Duration,
        first_only: bool,
    ) -> String {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a.zip", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut n = 0;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                n += 1;
                let mut head = Vec::new();
                let mut buf = [0u8; 1024];
                while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(k) = stream.read(&mut buf) else { break };
                    if k == 0 {
                        break;
                    }
                    head.extend_from_slice(&buf[..k]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let from = head
                    .split("range: bytes=")
                    .nth(1)
                    .and_then(|r| r.split('-').next())
                    .and_then(|r| r.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                let rest = &body[from..];
                let status = if from > 0 {
                    "206 Partial Content"
                } else {
                    "200 OK"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    rest.len()
                );
                // The first request of a flaky server stops half way and hangs.
                let cut = if first_only && n == 1 {
                    rest.len() / 2
                } else {
                    rest.len()
                };
                for piece in rest[..cut].chunks(rest.len().div_ceil(parts).max(1)) {
                    std::thread::sleep(pause);
                    if stream.write_all(piece).is_err() {
                        break;
                    }
                }
                std::thread::sleep(tail);
            }
        });
        url
    }

    #[test]
    fn a_slow_download_that_keeps_moving_is_never_cut_by_the_clock() {
        let body: Vec<u8> = (0..600_000u32).map(|i| (i % 251) as u8).collect();
        // Eight pauses of 200 ms outlast the 1 s a whole-request limit would have given.
        let url = serve(
            body.clone(),
            8,
            std::time::Duration::from_millis(200),
            std::time::Duration::ZERO,
            false,
        );
        let got = http_download_with(
            &url,
            1 << 20,
            std::time::Duration::from_millis(900),
            std::time::Duration::ZERO,
        )
        .unwrap();
        assert_eq!(got, body);
    }

    #[test]
    fn a_download_that_hangs_half_way_continues_from_there() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let url = serve(
            body.clone(),
            4,
            std::time::Duration::ZERO,
            std::time::Duration::from_secs(3),
            true,
        );
        let got = http_download_with(
            &url,
            1 << 20,
            std::time::Duration::from_millis(400),
            std::time::Duration::ZERO,
        )
        .unwrap();
        assert_eq!(got, body);
    }

    #[test]
    fn a_dead_server_says_stalled_not_timeout_global() {
        let url = serve(
            vec![1; 1000],
            1,
            std::time::Duration::from_secs(5),
            std::time::Duration::ZERO,
            false,
        );
        let e = http_download_with(
            &url,
            1 << 20,
            std::time::Duration::from_millis(300),
            std::time::Duration::ZERO,
        )
        .unwrap_err();
        let text = format!("{e:#}");
        assert!(text.contains("stalled: no data for"), "{text}");
        assert!(!text.contains("global"), "{text}");
    }

    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Answers from a map of URL → body; records every URL asked for.
    #[derive(Default)]
    struct FakeFetch {
        bodies: HashMap<String, Vec<u8>>,
        asked: RefCell<Vec<String>>,
    }

    impl Fetch for FakeFetch {
        fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>> {
            self.asked.borrow_mut().push(url.to_string());
            self.bodies
                .get(url)
                .cloned()
                .ok_or_else(|| anyhow!("no route to {url}"))
        }
    }

    const LIST: &str = "https://api.test/releases";

    fn release(tag: &str, draft: bool, pre: bool, assets: &[&str]) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "draft": draft,
            "prerelease": pre,
            "html_url": format!("https://example.test/releases/{tag}"),
            "assets": assets.iter().map(|a| serde_json::json!({
                "name": a,
                "browser_download_url": format!("https://dl.test/{tag}/{a}"),
            })).collect::<Vec<_>>(),
        })
    }

    /// A minisign key made the way `minisign -G` makes one, from a fixed seed.
    struct TestKey {
        sk: ed25519_dalek::SigningKey,
        id: [u8; 8],
    }

    impl TestKey {
        fn new(seed: u8) -> TestKey {
            TestKey {
                sk: ed25519_dalek::SigningKey::from_bytes(&[seed; 32]),
                id: [seed; 8],
            }
        }

        fn b64(bytes: &[u8]) -> String {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.encode(bytes)
        }

        /// `minisign.pub`.
        fn public(&self) -> String {
            let mut bin = b"Ed".to_vec();
            bin.extend_from_slice(&self.id);
            bin.extend_from_slice(self.sk.verifying_key().as_bytes());
            format!(
                "untrusted comment: minisign public key\n{}\n",
                Self::b64(&bin)
            )
        }

        /// `minisign -S -m <file> -t <comment>`: a prehashed signature (BLAKE2b-512 of the file).
        fn sign(&self, data: &[u8], comment: &str) -> Vec<u8> {
            use blake2::Digest as _;
            use ed25519_dalek::Signer as _;
            let hash = blake2::Blake2b512::digest(data);
            let sig = self.sk.sign(&hash).to_bytes();
            let mut bin = b"ED".to_vec();
            bin.extend_from_slice(&self.id);
            bin.extend_from_slice(&sig);
            let mut global = sig.to_vec();
            global.extend_from_slice(comment.as_bytes());
            let global = self.sk.sign(&global).to_bytes();
            format!(
                "untrusted comment: signature from minisign secret key\n{}\ntrusted comment: {comment}\n{}\n",
                Self::b64(&bin),
                Self::b64(&global)
            )
            .into_bytes()
        }
    }

    /// The key the fake releases are signed with.
    fn owner() -> TestKey {
        TestKey::new(7)
    }

    /// Puts `text` as release 0.6.0's SHA256SUMS, signed by `owner()` for 0.6.0.
    fn put_sums(f: &mut FakeFetch, text: &str) {
        let sig = owner().sign(text.as_bytes(), "phoecord 0.6.0");
        f.bodies
            .insert(format!("https://dl.test/v0.6.0/{SUMS}"), text.into());
        f.bodies
            .insert(format!("https://dl.test/v0.6.0/{SUMS_SIG}"), sig);
    }

    /// A fake GitHub with release 0.6.0 carrying the Windows setup, SHA256SUMS and its signature.
    fn github(setup: &[u8], listed: Option<&[u8]>) -> FakeFetch {
        let name = "PhoeCord_0.6.0_x64-setup.exe";
        let list = serde_json::json!([
            release("v0.7.0-rc.1", false, true, &[name]),
            release("v0.6.0", false, false, &[name, SUMS, SUMS_SIG]),
            release("v0.5.0", false, false, &[]),
        ]);
        let mut f = FakeFetch::default();
        f.bodies.insert(LIST.into(), list.to_string().into_bytes());
        f.bodies
            .insert(format!("https://dl.test/v0.6.0/{name}"), setup.to_vec());
        let sums = format!(
            "{}  {name}\n{}  PhoeCord_0.6.0_amd64.deb\n",
            sha256_hex(listed.unwrap_or(setup)),
            "0".repeat(64)
        );
        put_sums(&mut f, &sums);
        f
    }

    fn updater<'a>(dir: &Path, kind: Kind, fetch: &'a FakeFetch) -> Updater<'a> {
        Updater {
            dir: dir.join(DIR),
            current: Version::new(0, 5, 0),
            kind,
            arch: "x86_64".into(),
            url: LIST.into(),
            site: None,
            key: owner().public(),
            fetch,
            portable: false,
        }
    }

    fn refused(e: anyhow::Error) -> Refused {
        e.downcast::<Refused>().expect("a refusal")
    }

    #[test]
    fn only_a_release_signed_with_the_compiled_key_is_downloaded() {
        let t = tempfile::tempdir().unwrap();
        let setup_url = "https://dl.test/v0.6.0/PhoeCord_0.6.0_x64-setup.exe";

        // No signature file in the release.
        let mut f = github(b"setup", None);
        let name = "PhoeCord_0.6.0_x64-setup.exe";
        let list = serde_json::json!([release("v0.6.0", false, false, &[name, SUMS])]);
        f.bodies.insert(LIST.into(), list.to_string().into_bytes());
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert_eq!(refused(e), Refused::NoSignature);

        // Signed with another key (a stolen GitHub account with its own key).
        let mut f = github(b"setup", None);
        let sums = f.bodies[&format!("https://dl.test/v0.6.0/{SUMS}")].clone();
        f.bodies.insert(
            format!("https://dl.test/v0.6.0/{SUMS_SIG}"),
            TestKey::new(9).sign(&sums, "phoecord 0.6.0"),
        );
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert_eq!(refused(e), Refused::BadSignature);
        assert!(!f.asked.borrow().iter().any(|u| u == setup_url));

        // SHA256SUMS changed after signing (an installer swapped together with its line).
        let mut f = github(b"evil", None);
        let good = format!("{}  {name}\n", sha256_hex(b"setup"));
        let sig = owner().sign(good.as_bytes(), "phoecord 0.6.0");
        f.bodies
            .insert(format!("https://dl.test/v0.6.0/{SUMS_SIG}"), sig);
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert_eq!(refused(e), Refused::BadSignature);

        // A valid signature of another release's list.
        let mut f = github(b"setup", None);
        let sums = f.bodies[&format!("https://dl.test/v0.6.0/{SUMS}")].clone();
        f.bodies.insert(
            format!("https://dl.test/v0.6.0/{SUMS_SIG}"),
            owner().sign(&sums, "phoecord 0.5.0"),
        );
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert_eq!(refused(e), Refused::WrongRelease("phoecord 0.5.0".into()));

        // Garbage in place of the signature.
        let mut f = github(b"setup", None);
        f.bodies.insert(
            format!("https://dl.test/v0.6.0/{SUMS_SIG}"),
            b"not a signature".to_vec(),
        );
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert_eq!(refused(e), Refused::BadSignature);

        // A build without a key refuses every update.
        let f = github(b"setup", None);
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.key = UPDATE_KEY.lines().next().unwrap_or_default().to_string();
        let e = u.check(1, true).unwrap_err();
        assert_eq!(refused(e), Refused::NoKey);

        // Nothing was kept by any of them.
        assert!(updater(t.path(), Kind::Nsis, &f).state().pending.is_none());
        assert!(!t.path().join(DIR).join(name).exists());

        // The owner's signature for this release passes.
        let f = github(b"setup", None);
        assert!(matches!(
            updater(t.path(), Kind::Nsis, &f).check(1, true).unwrap(),
            Checked::Ready(_)
        ));
    }

    #[test]
    fn the_second_release_key_is_a_valid_minisign_key_and_not_the_first() {
        let second = minisign_verify::PublicKey::decode(UPDATE_KEY_2).unwrap();
        let first = minisign_verify::PublicKey::decode(UPDATE_KEY).unwrap();
        assert_ne!(
            UPDATE_KEY_2.lines().nth(1),
            UPDATE_KEY.lines().nth(1),
            "two different keys"
        );
        drop((first, second));
    }

    #[test]
    fn a_signature_made_by_the_minisign_tool_verifies() {
        // Made with minisign 0.12 and a throwaway key (`minisign -S -t "phoecord 0.6.0"`), so the
        // updater reads what scripts/sign-release.ps1 produces.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/minisign/");
        let read = |n: &str| std::fs::read(format!("{dir}{n}")).unwrap();
        let key = minisign_verify::PublicKey::decode(&String::from_utf8(read("test.pub")).unwrap())
            .unwrap();
        let sums = read("SHA256SUMS");
        let sig = read("SHA256SUMS.minisig");
        verify_sums(&key, &sums, &sig, &Version::new(0, 6, 0)).unwrap();
        assert_eq!(
            verify_sums(&key, &sums, &sig, &Version::new(0, 6, 1)),
            Err(Refused::WrongRelease("phoecord 0.6.0".into()))
        );
        let mut changed = sums.clone();
        changed[0] = b'b';
        assert_eq!(
            verify_sums(&key, &changed, &sig, &Version::new(0, 6, 0)),
            Err(Refused::BadSignature)
        );
        // The release key does not accept the throwaway key's signature.
        let release = minisign_verify::PublicKey::decode(UPDATE_KEY).unwrap();
        assert_eq!(
            verify_sums(&release, &sums, &sig, &Version::new(0, 6, 0)),
            Err(Refused::BadSignature)
        );
    }

    #[test]
    fn the_compiled_key_file_is_a_key_or_a_comment_only() {
        // `release.yml` refuses to release with the comment-only file; until then it must parse
        // as "no key", not panic.
        let mut lines = UPDATE_KEY.lines().filter(|l| !l.trim().is_empty());
        assert!(lines.next().unwrap().starts_with("untrusted comment:"));
        if lines.next().is_some() {
            minisign_verify::PublicKey::decode(UPDATE_KEY)
                .expect("update-key.pub is a minisign key");
        }
    }

    const SITE: &str = "https://gh.test/o/r";

    /// GitHub's pages without its API: release 0.6.0 signed with `key` under `comment`.
    fn pages_only(key: &TestKey, comment: &str) -> FakeFetch {
        let name = "PhoeCord_0.6.0_x64-setup.exe";
        let sums = format!("{}  {name}\n", sha256_hex(b"setup"));
        let sig = key.sign(sums.as_bytes(), comment);
        let mut f = FakeFetch::default();
        f.bodies.insert(
            format!("{SITE}/releases/latest/download/{SUMS_SIG}"),
            sig.clone(),
        );
        let dl = format!("{SITE}/releases/download/v0.6.0");
        f.bodies.insert(format!("{dl}/{SUMS}"), sums.into_bytes());
        f.bodies.insert(format!("{dl}/{SUMS_SIG}"), sig);
        f.bodies.insert(format!("{dl}/{name}"), b"setup".to_vec());
        f
    }

    #[test]
    fn a_refused_release_list_falls_back_to_the_releases_page() {
        let t = tempfile::tempdir().unwrap();
        let f = pages_only(&owner(), "phoecord 0.6.0");
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.site = Some(SITE.into());
        match u.check(1, true).unwrap() {
            Checked::Ready(p) => {
                assert_eq!(p.version, "0.6.0");
                assert_eq!(p.file, "PhoeCord_0.6.0_x64-setup.exe");
                assert_eq!(p.page, format!("{SITE}/releases/tag/v0.6.0"));
            }
            other => panic!("expected a download, got {other:?}"),
        }
        assert_eq!(f.asked.borrow()[0], LIST, "the API is still asked first");
        assert!(u.state().error.is_none());
    }

    #[test]
    fn the_releases_page_is_checked_like_the_api() {
        let t = tempfile::tempdir().unwrap();
        // Signed with another key: refused before the setup is downloaded.
        let f = pages_only(&TestKey::new(9), "phoecord 0.6.0");
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.site = Some(SITE.into());
        assert_eq!(
            refused(u.check(1, true).unwrap_err()),
            Refused::BadSignature
        );
        assert!(!f.asked.borrow().iter().any(|a| a.ends_with(".exe")));

        // A prerelease is never taken from the page either.
        let f = pages_only(&owner(), "phoecord 0.7.0-rc.1");
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.site = Some(SITE.into());
        let e = format!("{:#}", u.check(1, true).unwrap_err());
        assert!(e.contains("no route to https://api.test/releases"), "{e}");
        assert!(e.contains("the releases page"), "{e}");

        // An older release on the page is no update.
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.site = Some(SITE.into());
        u.current = Version::new(0, 6, 0);
        let f = pages_only(&owner(), "phoecord 0.6.0");
        u.fetch = &f;
        assert!(matches!(u.check(1, true).unwrap(), Checked::UpToDate));

        // With no page to fall back on (a local mirror), the API's error is the answer.
        let f = FakeFetch::default();
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert_eq!(format!("{e:#}"), "no route to https://api.test/releases");
    }

    #[test]
    fn drafts_prereleases_and_dash_tags_are_never_offered() {
        let list = serde_json::json!([
            release("v9.0.0", true, false, &[]),
            release("v8.0.0", false, true, &[]),
            release("v7.0.0-beta", false, false, &[]),
            release("not-a-version", false, false, &[]),
            release("v0.6.0", false, false, &[]),
        ]);
        let r = parse_releases(list.to_string().as_bytes()).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].version, Version::new(0, 6, 0));
        assert_eq!(
            newest_after(&r, &Version::new(0, 5, 0)).unwrap().tag,
            "v0.6.0"
        );
        assert!(newest_after(&r, &Version::new(0, 6, 0)).is_none());
    }

    #[test]
    fn the_install_kind_follows_where_the_binary_is() {
        let none = |_: &Path| false;
        let all = |_: &Path| true;
        let w = Path::new(r"C:\Users\u\AppData\Local\PhoeCord\phoecord.exe");
        assert_eq!(detect(Os::Windows, w, &all), Kind::Nsis);
        assert_eq!(detect(Os::Windows, w, &none), Kind::Portable);
        let m = Path::new("/Applications/PhoeCord.app/Contents/MacOS/phoecord");
        assert_eq!(
            detect(Os::MacOs, m, &none),
            Kind::MacApp {
                app: PathBuf::from("/Applications/PhoeCord.app")
            }
        );
        assert_eq!(
            detect(Os::MacOs, Path::new("/usr/local/bin/phoecord"), &none),
            Kind::Portable
        );
        let l = Path::new("/usr/bin/phoecord");
        let dpkg = |p: &Path| p == Path::new("/var/lib/dpkg/info/phoecord.list");
        assert_eq!(detect(Os::Linux, l, &dpkg), Kind::Deb);
        assert_eq!(detect(Os::Linux, l, &none), Kind::Rpm);
        assert_eq!(
            detect(Os::Linux, Path::new("/home/u/phoecord/phoecord"), &all),
            Kind::Portable
        );
    }

    #[test]
    fn asset_names_match_the_release_files() {
        let v = Version::new(1, 0, 0);
        let app = Kind::MacApp {
            app: PathBuf::from("/Applications/PhoeCord.app"),
        };
        assert_eq!(
            asset_name(&Kind::Nsis, &v, "x86_64").unwrap(),
            "PhoeCord_1.0.0_x64-setup.exe"
        );
        assert_eq!(
            asset_name(&app, &v, "aarch64").unwrap(),
            "PhoeCord_1.0.0_aarch64.dmg"
        );
        assert_eq!(
            asset_name(&app, &v, "x86_64").unwrap(),
            "PhoeCord_1.0.0_x64.dmg"
        );
        assert_eq!(
            asset_name(&Kind::Deb, &v, "x86_64").unwrap(),
            "PhoeCord_1.0.0_amd64.deb"
        );
        assert_eq!(
            asset_name(&Kind::Rpm, &v, "x86_64").unwrap(),
            "PhoeCord_1.0.0_x86_64.rpm"
        );
        assert_eq!(asset_name(&Kind::Portable, &v, "x86_64"), None);
    }

    #[test]
    fn sums_are_read_in_both_sha256sum_styles() {
        let h = "A".repeat(64);
        let s = parse_sums(&format!(
            "{h}  one.exe\n{h} *two.dmg\nbroken line\nabc  short\n"
        ));
        assert_eq!(s.len(), 2);
        assert_eq!(s["one.exe"], "a".repeat(64));
        assert!(s.contains_key("two.dmg"));
    }

    #[test]
    fn a_verified_download_is_kept_and_offered_at_the_next_start() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"new setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        let Checked::Ready(p) = u.check(1_000, false).unwrap() else {
            panic!("expected a ready update")
        };
        assert_eq!(p.version, "0.6.0");
        let (again, path) = u.ready().unwrap().unwrap();
        assert_eq!(again, p);
        assert_eq!(std::fs::read(path).unwrap(), b"new setup");
        // The prerelease 0.7.0-rc.1 was never downloaded.
        assert!(f.asked.borrow().iter().all(|u| !u.contains("rc")));
    }

    #[test]
    fn settling_sweeps_old_installers_but_keeps_state_and_the_pending_one() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"new setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        u.check(1_000, false).unwrap();
        let dir = t.path().join(DIR);
        for old in [
            "PhoeCord_0.4.0_x64-setup.exe",
            "PhoeCord_0.4.1_x64-setup.exe.part",
            "PhoeCord_0.4.2_aarch64.dmg",
        ] {
            std::fs::write(dir.join(old), b"old").unwrap();
        }
        u.settle().unwrap();
        assert!(
            dir.join("PhoeCord_0.6.0_x64-setup.exe").exists(),
            "pending kept"
        );
        assert!(dir.join(STATE_FILE).exists());
        assert!(!dir.join("PhoeCord_0.4.0_x64-setup.exe").exists());
        assert!(!dir.join("PhoeCord_0.4.1_x64-setup.exe.part").exists());
        assert!(!dir.join("PhoeCord_0.4.2_aarch64.dmg").exists());
    }

    #[test]
    fn a_mismatch_is_refused_and_nothing_is_kept() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"tampered", Some(b"what was published"));
        let u = updater(t.path(), Kind::Nsis, &f);
        let e = u.check(1_000, false).unwrap_err();
        assert_eq!(
            e.downcast_ref::<Refused>(),
            Some(&Refused::Mismatch("PhoeCord_0.6.0_x64-setup.exe".into()))
        );
        assert!(u.ready().unwrap().is_none());
        assert!(
            !t.path()
                .join(DIR)
                .join("PhoeCord_0.6.0_x64-setup.exe")
                .exists()
        );
        assert!(u.state().error.unwrap().contains("does not match"));
    }

    #[test]
    fn a_release_without_the_asset_or_the_sums_is_refused() {
        let t = tempfile::tempdir().unwrap();
        // The .dmg is not in the release.
        let f = github(b"x", None);
        let mac = Kind::MacApp {
            app: PathBuf::from("/Applications/PhoeCord.app"),
        };
        let mut u = updater(t.path(), mac, &f);
        u.arch = "aarch64".into();
        let e = u.check(1, true).unwrap_err();
        assert!(matches!(
            e.downcast_ref::<Refused>(),
            Some(Refused::NoAsset(_))
        ));
        // The .deb is listed in SHA256SUMS but not attached.
        let e = updater(t.path(), Kind::Deb, &f).check(1, true).unwrap_err();
        assert!(matches!(
            e.downcast_ref::<Refused>(),
            Some(Refused::NoAsset(_))
        ));

        // No SHA256SUMS at all.
        let mut f = github(b"x", None);
        let list = serde_json::json!([release(
            "v0.6.0",
            false,
            false,
            &["PhoeCord_0.6.0_x64-setup.exe"]
        )]);
        f.bodies.insert(LIST.into(), list.to_string().into_bytes());
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert_eq!(e.downcast_ref::<Refused>(), Some(&Refused::NoSums));

        // SHA256SUMS that does not list the file.
        let mut f = github(b"x", None);
        put_sums(&mut f, &format!("{}  other.exe\n", "0".repeat(64)));
        let e = updater(t.path(), Kind::Nsis, &f)
            .check(1, true)
            .unwrap_err();
        assert!(matches!(
            e.downcast_ref::<Refused>(),
            Some(Refused::NotListed(_))
        ));
    }

    #[test]
    fn an_intel_mac_is_told_that_intel_builds_stopped() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"x", None);
        let mac = Kind::MacApp {
            app: PathBuf::from("/Applications/PhoeCord.app"),
        };
        let mut u = updater(t.path(), mac, &f);
        u.arch = "x86_64".into();
        let e = u.check(1, true).unwrap_err();
        assert_eq!(e.downcast_ref::<Refused>(), Some(&Refused::NoIntelMac));
        let text = format!("{e:#}");
        assert!(text.contains("Intel") && text.contains("from source"));
        // Kept for the Settings line, and not asked again before the next hourly check.
        assert_eq!(u.state().error.as_deref(), Some(text.as_str()));
        assert!(matches!(u.check(2, false), Ok(Checked::NotDue)));
    }

    #[test]
    fn checks_run_once_an_hour_unless_forced() {
        let t = tempfile::tempdir().unwrap();
        let f = FakeFetch::default(); // every request fails
        let u = updater(t.path(), Kind::Nsis, &f);
        assert!(u.check(10_000, false).is_err());
        assert_eq!(
            u.check(10_000 + CHECK_EVERY - 1, false).unwrap(),
            Checked::NotDue
        );
        assert_eq!(f.asked.borrow().len(), 1);
        assert!(u.check(10_000 + CHECK_EVERY, false).is_err());
        assert!(u.check(10_000 + CHECK_EVERY, true).is_err());
        assert_eq!(f.asked.borrow().len(), 3);
    }

    fn state_at(last_check: Option<u64>, pending: bool) -> State {
        State {
            last_check,
            pending: pending.then(|| Pending {
                version: "1.0.0".into(),
                from: "0.9.0".into(),
                file: "x".into(),
                sha256: "00".into(),
                page: "p".into(),
                attempts: 0,
            }),
            ..State::default()
        }
    }

    #[test]
    fn launch_looks_for_a_release_when_the_last_check_is_old() {
        let now = 1_000_000;
        // Never checked, or an hour ago: look.
        assert!(launch_check_due(true, &state_at(None, false), now));
        assert!(launch_check_due(
            true,
            &state_at(Some(now - CHECK_EVERY), false),
            now
        ));
        // The five hours of the owner's report.
        assert!(launch_check_due(
            true,
            &state_at(Some(now - 5 * 3600), false),
            now
        ));
        // Checked a moment ago: not again (also what keeps the GitHub API calls to one an hour).
        assert!(!launch_check_due(
            true,
            &state_at(Some(now - CHECK_EVERY + 1), false),
            now
        ));
        // A clock that went back is not "old".
        assert!(!launch_check_due(
            true,
            &state_at(Some(now + 100), false),
            now
        ));
        // One that was a year ahead at the last check does not stop updates for a year.
        let ahead = now + 365 * 86400;
        assert!(launch_check_due(true, &state_at(Some(ahead), false), now));
    }

    #[test]
    fn a_check_made_while_the_clock_was_ahead_does_not_stop_the_next_ones() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        let now = 1_000_000;
        u.save(&state_at(Some(now + 365 * 86400), false)).unwrap();
        assert!(matches!(u.check(now, false), Ok(Checked::Ready(_))));
        assert_eq!(u.state().last_check, Some(now));
    }

    #[test]
    fn launch_does_not_look_with_auto_off_or_a_download_waiting() {
        let now = 1_000_000;
        assert!(!launch_check_due(false, &state_at(None, false), now));
        assert!(!launch_check_due(
            false,
            &state_at(Some(now - 10 * 3600), false),
            now
        ));
        // A download waits: `apply_at_launch` installs it, no lookup first.
        assert!(!launch_check_due(
            true,
            &state_at(Some(now - 10 * 3600), true),
            now
        ));
        assert!(!launch_check_due(true, &state_at(None, true), now));
    }

    #[test]
    fn a_launch_looks_again_after_an_update_that_kept_failing() {
        let now = 1_000_000;
        let failed = |last_check, attempts| {
            let mut s = state_at(Some(last_check), true);
            s.pending.as_mut().unwrap().attempts = attempts;
            s
        };
        let old = now - CHECK_EVERY;
        assert!(launch_check_due(true, &failed(old, MAX_ATTEMPTS), now));
        assert!(!launch_check_due(true, &failed(old, MAX_ATTEMPTS - 1), now));
        assert!(!launch_check_due(true, &failed(old + 1, MAX_ATTEMPTS), now));
        assert!(!launch_check_due(false, &failed(old, MAX_ATTEMPTS), now));
    }

    #[test]
    fn a_version_that_kept_failing_is_not_downloaded_again_but_a_newer_one_is() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        u.check(1, false).unwrap();
        for _ in 0..MAX_ATTEMPTS {
            u.begin_apply().unwrap();
        }
        // Even with its file gone (an antivirus took it): only the list is asked for.
        let file = t.path().join(DIR).join("PhoeCord_0.6.0_x64-setup.exe");
        std::fs::remove_file(&file).unwrap();
        let before = f.asked.borrow().len();
        u.check(1 + CHECK_EVERY, false).unwrap();
        assert_eq!(f.asked.borrow().len(), before + 1);
        assert!(!file.exists());
        assert!(u.ready().unwrap().is_none(), "not offered again");
        assert!(u.state().error.unwrap().contains("phoecord upgrade"));
        // The failed one is an older version now: 0.6.0 is the newer one, with fresh tries.
        let mut s = u.state();
        s.pending.as_mut().unwrap().version = "0.5.1".into();
        u.save(&s).unwrap();
        u.check(1 + 2 * CHECK_EVERY, false).unwrap();
        let (p, _) = u.ready().unwrap().expect("the newer release installs");
        assert_eq!((p.version.as_str(), p.attempts), ("0.6.0", 0));
        assert_eq!(u.state().error, None);
        // `phoecord upgrade` downloads a failed one again when its file is gone.
        for _ in 0..MAX_ATTEMPTS {
            u.begin_apply().unwrap();
        }
        std::fs::remove_file(&file).unwrap();
        u.check(2 + 2 * CHECK_EVERY, true).unwrap();
        assert!(u.ready().unwrap().is_some());
    }

    #[test]
    fn a_launch_check_downloads_so_the_same_start_can_install() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"x", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        // Checked 5 hours ago, nothing pending: due, and the check leaves a verified download.
        let now = 1_000_000;
        u.save(&state_at(Some(now - 5 * 3600), false)).unwrap();
        assert!(launch_check_due(true, &u.state(), now));
        assert!(matches!(u.check(now, false).unwrap(), Checked::Ready(_)));
        let (p, _) = u.ready().unwrap().expect("ready at the same start");
        assert!(!p.version.is_empty());
        assert!(!launch_check_due(true, &u.state(), now + 1));
    }

    #[test]
    fn up_to_date_and_manual_installs() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"x", None);
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.current = Version::new(0, 6, 0);
        assert_eq!(u.check(1, true).unwrap(), Checked::UpToDate);
        let u = updater(t.path(), Kind::Portable, &f);
        assert_eq!(
            u.check(1, true).unwrap(),
            Checked::Manual {
                version: "0.6.0".into(),
                page: "https://example.test/releases/v0.6.0".into()
            }
        );
        // Nothing but the list was fetched for a portable copy.
        assert_eq!(f.asked.borrow().len(), 2);
    }

    #[test]
    fn this_fork_never_updates_itself() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        // An official install may have left a verified download waiting: it must not go in.
        let mut official = updater(t.path(), Kind::Nsis, &f);
        assert!(matches!(official.check(1, true).unwrap(), Checked::Ready(_)));
        assert!(official.ready().unwrap().is_some());
        let asked = f.asked.borrow().len();
        official.portable = Updater::system(t.path(), Path::new("phoecord.exe"), &f).portable;
        assert!(official.portable);
        assert_eq!(official.check(2, true).unwrap(), Checked::Portable);
        assert!(official.ready().unwrap().is_none());
        assert_eq!(f.asked.borrow().len(), asked, "no request was made");
        // config.toml cannot switch it back on.
        let on: toml::Table = toml::from_str("[update]\nauto = true").unwrap();
        assert!(!auto_enabled(&on));
    }

    #[test]
    fn portable_mode_never_asks_downloads_or_applies() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.portable = true;
        assert_eq!(u.check(1, true).unwrap(), Checked::Portable);
        assert_eq!(u.check(2, false).unwrap(), Checked::Portable);
        assert!(u.ready().unwrap().is_none());
        // No request, no state, no download in the data folder.
        assert!(f.asked.borrow().is_empty());
        assert!(!t.path().join(DIR).exists());
    }

    #[test]
    fn a_file_changed_on_disk_is_not_applied() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        u.check(1, false).unwrap();
        std::fs::write(
            t.path().join(DIR).join("PhoeCord_0.6.0_x64-setup.exe"),
            b"evil",
        )
        .unwrap();
        assert!(u.ready().unwrap().is_none());
        assert!(u.state().pending.is_none());
        assert!(
            !t.path()
                .join(DIR)
                .join("PhoeCord_0.6.0_x64-setup.exe")
                .exists()
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_install_folder_reaches_the_setup_without_quotes() {
        // `echo` prints the rest of its command line as it is.
        let line = |dir: &str| {
            let mut c = Command::new("cmd");
            let args = ["/C", "echo", NSIS_SILENT, NSIS_NO_DESKTOP].map(String::from);
            add_args(&mut c, &args);
            add_args(&mut c, &[format!("/D={dir}")]);
            let out = c.output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim_end().to_string()
        };
        let spaced = r"C:\Users\John Smith\AppData\Local\PhoeCord";
        assert_eq!(line(spaced), format!("/S /NODESKTOP /D={spaced}"));
        let plain = r"C:\Users\john\AppData\Local\PhoeCord";
        assert_eq!(line(plain), format!("/S /NODESKTOP /D={plain}"));
    }

    #[test]
    fn a_second_start_sees_the_install_and_does_not_start_another() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let first = updater(t.path(), Kind::Nsis, &f);
        first.check(1, false).unwrap();
        let second = updater(t.path(), Kind::Nsis, &f);
        // Both found the download ready.
        let (p, _) = first.ready().unwrap().unwrap();
        let (q, _) = second.ready().unwrap().unwrap();
        assert!(!second.being_applied());
        let lock = first.lock(&p).unwrap();
        first.begin_apply().unwrap();
        assert!(second.being_applied());
        assert!(second.lock(&q).is_none());
        // What the setup starts is the new build: nothing to wait for.
        let mut new = updater(t.path(), Kind::Nsis, &f);
        new.current = Version::new(0, 6, 0);
        assert!(!new.being_applied());
        // Over, and it did not go in: what was ready before that try is not installed blindly.
        drop(lock);
        assert!(second.lock(&q).is_none(), "a try was counted since");
        let (q, _) = second.ready().unwrap().unwrap();
        assert!(second.lock(&q).is_some());
    }

    #[test]
    fn a_failing_install_is_tried_twice_then_waits_for_upgrade() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        u.check(1, false).unwrap();
        for _ in 0..MAX_ATTEMPTS {
            assert!(u.ready().unwrap().is_some());
            u.begin_apply().unwrap(); // ...and the setup did not install it
        }
        assert!(u.ready().unwrap().is_none(), "the window must open");
        assert!(u.state().error.unwrap().contains("phoecord upgrade"));
        // `phoecord upgrade` (a forced check) gives it its tries back, without a new download.
        assert!(matches!(u.check(2, true).unwrap(), Checked::Ready(_)));
        assert!(u.ready().unwrap().is_some());
    }

    #[test]
    fn after_the_update_the_user_is_told_once() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        u.check(1, false).unwrap();
        assert_eq!(
            u.settle().unwrap(),
            None,
            "0.5.0 still runs: nothing applied yet"
        );
        // The next start runs 0.6.0.
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.current = Version::new(0, 6, 0);
        assert!(u.ready().unwrap().is_none());
        let a = u.settle().unwrap().unwrap();
        assert_eq!((a.from.as_str(), a.to.as_str()), ("0.5.0", "0.6.0"));
        assert!(
            !t.path()
                .join(DIR)
                .join("PhoeCord_0.6.0_x64-setup.exe")
                .exists()
        );
        assert_eq!(u.settle().unwrap(), Some(a), "still unshown");
        u.mark_shown().unwrap();
        assert_eq!(u.settle().unwrap(), None);
    }

    #[test]
    fn plans_per_os_and_caller() {
        let file = Path::new("/d/updates/f");
        let win = Path::new("/app/phoecord-installer");
        let args = |a: &[Action]| match &a[0] {
            Action::Spawn { args, .. } => args.clone(),
            other => panic!("{other:?}"),
        };
        let w = plan(&Kind::Nsis, file, Who::Window, win, true).unwrap();
        assert_eq!(
            args(&w),
            ["/S", "/R", "/LAUNCHPROXY", "/NODESKTOP", "/D=/app"]
        );
        let w = plan(&Kind::Nsis, file, Who::Window, win, false).unwrap();
        assert_eq!(args(&w), ["/S", "/R", "/NODESKTOP", "/D=/app"]);
        let p = plan(&Kind::Nsis, file, Who::Proxy, win, true).unwrap();
        assert_eq!(args(&p), ["/S", "/LAUNCHPROXY", "/NODESKTOP", "/D=/app"]);

        let app = Kind::MacApp {
            app: PathBuf::from("/Applications/PhoeCord.app"),
        };
        let m = plan(&app, file, Who::Window, win, true).unwrap();
        assert!(matches!(m[0], Action::ReplaceApp { .. }));
        assert_eq!(
            m[1],
            Action::RestartProxy,
            "after the files, so launchd starts the new one"
        );
        let m = plan(&app, file, Who::Proxy, win, true).unwrap();
        assert_eq!(m.len(), 1);

        let d = plan(&Kind::Deb, file, Who::Window, win, true).unwrap();
        assert_eq!(
            d[0],
            Action::Run {
                program: "pkexec".into(),
                args: vec!["dpkg".into(), "-i".into(), file.display().to_string()]
            }
        );
        let r = plan(&Kind::Rpm, file, Who::Window, win, true).unwrap();
        assert!(matches!(&r[0], Action::Run { args, .. } if args[0] == "rpm"));
        assert_eq!(plan(&Kind::Deb, file, Who::Proxy, win, true), None);
        assert_eq!(plan(&Kind::Portable, file, Who::Window, win, true), None);

        // A launch: the setup starts the proxy (login autostart) first, then the client again.
        let l = plan(&Kind::Nsis, file, Who::Launch, win, true).unwrap();
        assert_eq!(
            args(&l),
            [
                "/S",
                "/LAUNCHPROXY",
                "/LAUNCHCLIENT",
                "/NODESKTOP",
                "/D=/app"
            ]
        );
        let l = plan(&Kind::Nsis, file, Who::Launch, win, false).unwrap();
        assert_eq!(args(&l), ["/S", "/LAUNCHCLIENT", "/NODESKTOP", "/D=/app"]);
        // /D= is last, and the folder is not quoted (a space stays inside the one argument).
        let spaced = Path::new("/My Apps/PhoeCord/phoecord-installer");
        let l = plan(&Kind::Nsis, file, Who::Launch, spaced, false).unwrap();
        assert_eq!(args(&l).last().unwrap(), "/D=/My Apps/PhoeCord");
        assert_eq!(nsis_install_dir(Path::new("phoecord-installer")), None);
        assert_eq!(plan(&app, file, Who::Launch, win, true), None);
        assert_eq!(plan(&Kind::Deb, file, Who::Launch, win, true), None);
        assert_eq!(plan(&Kind::Portable, file, Who::Launch, win, true), None);
    }

    #[test]
    fn no_nsis_switch_is_a_prefix_of_another() {
        // NSIS `GetOptions` matches the start of a switch.
        let all = [
            NSIS_SILENT,
            NSIS_RELAUNCH,
            NSIS_RUN_PROXY,
            NSIS_RUN_CLIENT,
            NSIS_NO_DESKTOP,
        ];
        for a in all {
            for b in all {
                assert!(a == b || !b.starts_with(a), "{a} matches {b}");
            }
        }
    }

    #[test]
    fn the_setup_template_reads_every_switch() {
        let nsi = include_str!("../../phoecord-installer-gui/assets/installer/nsis/installer.nsi");
        for switch in [
            NSIS_RELAUNCH,
            NSIS_RUN_PROXY,
            NSIS_RUN_CLIENT,
            NSIS_NO_DESKTOP,
        ] {
            assert!(
                nsi.contains(&format!("${{GetOptions}} $CMDLINE \"{switch}\"")),
                "{switch}"
            );
        }
        // The console programs are started hidden (a plain `Exec` opens a visible console).
        assert!(nsi.contains("phoecord.exe' 'resume-launch' SW_HIDE"));
        assert!(nsi.contains("phoecord.exe' 'run' SW_HIDE"));
        assert!(nsi.contains("Function .onInstFailed"));
    }

    #[test]
    fn a_launch_installs_only_with_auto_a_download_and_no_client() {
        assert_eq!(apply_at_launch(true, true, false), Ok(()));
        assert_eq!(
            apply_at_launch(false, true, false),
            Err(LaunchSkip::AutoOff)
        );
        assert_eq!(
            apply_at_launch(true, false, false),
            Err(LaunchSkip::NothingReady)
        );
        assert_eq!(
            apply_at_launch(true, true, true),
            Err(LaunchSkip::ClientRunning)
        );
    }

    #[test]
    fn the_running_proxy_installs_only_when_nobody_uses_it() {
        assert!(proxy_may_apply(true, 0, false));
        assert!(!proxy_may_apply(false, 0, false), "auto off");
        assert!(
            !proxy_may_apply(true, 1, false),
            "a Phoenix through PhoeCord"
        );
        assert!(
            !proxy_may_apply(true, 0, true),
            "a client without the loader"
        );
    }

    #[test]
    fn discord_clients_are_found_in_process_listings() {
        let tasklist = "\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\n\
                        \"DiscordCanary.exe\",\"4242\",\"Console\",\"1\",\"90,000 K\"\n";
        assert!(discord_in(tasklist));
        assert!(discord_in("\"discord.EXE\",\"1\"\n"));
        assert!(!discord_in(
            "\"phoecord.exe\",\"1\"\n\"Update.exe\",\"2\"\n\"DiscordSetup.exe\",\"3\"\n"
        ));
        let ps = "/sbin/launchd\n/Applications/Discord.app/Contents/MacOS/Discord\n";
        assert!(discord_in(ps));
        assert!(discord_in("DiscordPTB\n"));
        assert!(discord_in(
            "/Applications/Discord Canary.app/Contents/MacOS/Discord Canary\n"
        ));
        assert!(!discord_in(
            "/Applications/Discord Canary.app/Contents/Frameworks/Discord Canary Helper\n"
        ));
        assert!(!discord_in("bash\n/usr/bin/phoecord\n"));
        assert!(!discord_in(""));
    }

    #[test]
    fn the_launch_to_resume_is_read_once_and_only_while_fresh() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(take_relaunch(t.path(), 100), None);
        let r = Relaunch {
            args: vec!["launch".into(), "--channel".into(), "phoenix".into()],
            env: vec![("PHOECORD_CLIENT".into(), "C:\\p".into())],
            at: 100,
        };
        save_relaunch(t.path(), &r).unwrap();
        assert_eq!(take_relaunch(t.path(), 100 + 60), Some(r.clone()));
        assert_eq!(take_relaunch(t.path(), 100 + 60), None, "read once");
        save_relaunch(t.path(), &r).unwrap();
        assert_eq!(take_relaunch(t.path(), 100 + RELAUNCH_MAX_AGE + 1), None);
        assert!(!t.path().join(DIR).join(RELAUNCH_FILE).exists());
    }

    #[test]
    fn the_loaders_toast_marks_survive_the_updater() {
        let t = tempfile::tempdir().unwrap();
        let f = github(b"setup", None);
        let u = updater(t.path(), Kind::Nsis, &f);
        u.check(1, false).unwrap();
        // The loader marks the "ready" toast as shown for 0.6.0.
        let file = t.path().join(DIR).join(STATE_FILE);
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        v["ready_toast"] = "0.6.0".into();
        std::fs::write(&file, serde_json::to_vec(&v).unwrap()).unwrap();
        u.record_error("x").unwrap();
        assert_eq!(u.state().ready_toast.as_deref(), Some("0.6.0"));
        let mut u = updater(t.path(), Kind::Nsis, &f);
        u.current = Version::new(0, 6, 0);
        let a = u.settle().unwrap().unwrap();
        assert!(!a.toast_shown, "a new update is toasted once");
    }

    #[test]
    fn the_setting_defaults_to_on() {
        let mut t = toml::Table::new();
        assert!(auto_setting(&t));
        set_auto(&mut t, false);
        assert!(!auto_setting(&t));
        assert_eq!(t.to_string().trim(), "[update]\nauto = false");
        set_auto(&mut t, true);
        assert!(auto_setting(&t));
    }

    #[test]
    fn the_default_list_is_this_repository() {
        if std::env::var_os("PHOECORD_UPDATE_URL").is_none() {
            assert_eq!(
                releases_url(),
                "https://api.github.com/repos/nanda070/phoecord/releases?per_page=20"
            );
        }
        assert!(is_loopback_http("http://127.0.0.1:8080/x"));
        assert!(!is_loopback_http("http://127.0.0.1@evil.test/"));
        assert!(!is_loopback_http("http://example.test/"));
    }
}
