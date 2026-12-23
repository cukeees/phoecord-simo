//! Following Discord Phoenix's **Stable** or **Canary** release (2.4.31): which build a launch
//! starts, downloading the newest one, and falling back when PhoeCord cannot run it.
//!
//! The candidates of a release are the installed build, when it is that release, and the builds
//! kept beside it (`discord_build::beside_root`). The newest one that passes `phoecord check`
//! with a signature table is started ([`pick`]); a newer one that does not is held back. When
//! none passes, the newest starts, gate-only if PhoeCord downloaded it.
//!
//! The builds of one release share one data folder ([`data_for`]), so an update keeps the
//! sign-in and settings. Development is not supported: [`development_pinned`] finds a config
//! that still points at it.

use crate::Channel;
use crate::discord_build::{self, Error, Http, Progress, Release};
use crate::log::{InstallLog, Step};
use crate::pe_version;
use crate::shortcut;
use crate::system::{Env, Os, System};
use phoecord_loader::supported;
pub use phoecord_proxy::config::PhoenixRelease;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// The folder under PhoeCord's data folder an update is downloaded into: its own, so it never
/// removes what the app staged to install in place.
pub(crate) const UPDATE_DIR: &str = "phoenix-update";
/// Marks a build kept beside the installed one that PhoeCord downloaded by itself: only those
/// are ever removed without being asked.
const AUTO_MARK: &str = ".phoecord-auto";
/// Where check results are remembered, under PhoeCord's data folder.
pub(crate) const CHECKS_DIR: &str = "phoenix-checks";
/// The lock of a download; the file stays on Linux and macOS.
pub(crate) const LOCK_FILE: &str = "phoenix-update.lock";
/// The folder beside the builds that holds the data folder of each release.
const DATA_DIR: &str = "data";

/// The manifest channel of a followed release.
#[must_use]
pub const fn channel(release: PhoenixRelease) -> Release {
    match release {
        PhoenixRelease::Stable => Release::Stable,
        PhoenixRelease::Canary => Release::Canary,
    }
}

/// The release of a Phoenix build, from its executable's name (Windows or macOS) and version. 0.x builds are
/// Development whatever the name (0.1.0.2498 ships `Discord.exe`).
#[must_use]
pub fn release_of(exe: &Path, version: &str) -> Release {
    if discord_build::keeps_local_data(version) {
        return Release::Development;
    }
    let name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Windows names the executable `DiscordCanary.exe`, macOS `Discord Canary` (in
    // `Discord Canary.app`).
    match name.trim_end_matches(".exe").replace(' ', "").as_str() {
        "discordcanary" => Release::Canary,
        "discordptb" => Release::Ptb,
        "discorddevelopment" => Release::Development,
        _ => Release::Stable,
    }
}

/// What a launch was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// The installed build.
    Installed,
    /// One build, by version.
    Version(String),
    /// The release's newest usable build. `now`: download a newer one before starting
    /// (`--build latest`), else in the background for the next start.
    Follow { now: bool },
}

/// `--build`, else the build a restarted client ran, else (unless `--release` was given)
/// `[phoenix] build`, else follow the release.
#[must_use]
pub fn wanted(
    flag: Option<&str>,
    restarted: Option<&str>,
    release_given: bool,
    configured: Option<&str>,
) -> Wanted {
    let configured = configured.filter(|_| !release_given);
    let named = [flag, restarted, configured]
        .into_iter()
        .flatten()
        .find(|v| !v.is_empty());
    match named {
        None => Wanted::Follow { now: false },
        Some("latest") => Wanted::Follow { now: true },
        Some("installed") => Wanted::Installed,
        Some(v) => Wanted::Version(v.to_string()),
    }
}

/// One build a release can start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Build {
    pub version: String,
    pub exe: PathBuf,
    /// Discord's own install, not one kept beside it.
    pub installed: bool,
}

/// The builds of `release` on this PC, newest first. `installed` is the installed client's
/// executable and version.
#[must_use]
pub fn builds_of(
    release: PhoenixRelease,
    installed: Option<(&Path, &str)>,
    app: &Path,
) -> Vec<Build> {
    let mut found: Vec<Build> = discord_build::beside_builds(app)
        .into_iter()
        .filter(|(v, exe)| release_of(exe, v) == channel(release))
        .map(|(version, exe)| Build {
            version,
            exe,
            installed: false,
        })
        .collect();
    if let Some((exe, version)) = installed
        && release_of(exe, version) == channel(release)
    {
        // The installed copy of a build also kept beside it stands for both.
        found.retain(|b| !discord_build::same_build(&b.version, version));
        found.push(Build {
            version: version.to_string(),
            exe: exe.to_path_buf(),
            installed: true,
        });
    }
    found.sort_by_key(|b| std::cmp::Reverse(supported::parts(&b.version)));
    found
}

/// The build [`pick`] chose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub build: Build,
    /// No build passed and this one PhoeCord downloaded: start it gate-only.
    pub gate_only: bool,
    /// The newer version left aside because it did not pass.
    pub held_back: Option<String>,
}

/// The newest of `builds` (newest first) that `passes`, else the newest. `passes` is asked only
/// until one does.
pub fn pick(builds: &[Build], mut passes: impl FnMut(&Build) -> bool) -> Option<Pick> {
    let newest = builds.first()?;
    match builds.iter().find(|b| passes(b)) {
        Some(good) => Some(Pick {
            build: good.clone(),
            gate_only: false,
            held_back: (good != newest).then(|| newest.version.clone()),
        }),
        None => Some(Pick {
            build: newest.clone(),
            gate_only: !newest.installed,
            held_back: None,
        }),
    }
}

/// Whether `exe` gets a full start: `phoecord check` passes with a signature table, or, for a build
/// no table names (every 2.0.x one), the structural locators find what a full start rests on. The
/// same question as [`crate::phoenix::gate_only::unchecked_build`].
#[must_use]
pub fn passes_check(exe: &Path, signatures: &Path) -> bool {
    // The check reads the Windows build; elsewhere nothing is held back or gate-only.
    if !cfg!(windows) {
        return true;
    }
    let checked = fs::read(exe)
        .ok()
        .and_then(|bytes| phoecord_loader::check::check(&bytes, signatures).ok());
    match checked {
        Some(r) if r.table.is_some() => r.passed() && r.locators_passed(),
        _ => phoecord_loader::check::structurally_ready(exe),
    }
}

/// [`passes_check`], remembered in `data_dir` until PhoeCord, the signature folder or the exe
/// changes.
pub fn cached_check(
    data_dir: &Path,
    signatures: &Path,
    build: &Build,
    run: impl FnOnce(&Path) -> bool,
) -> bool {
    let meta = fs::metadata(&build.exe).ok();
    let key = format!(
        "{} {} {} {:?}",
        env!("CARGO_PKG_VERSION"),
        phoecord_loader::signatures::folder_hash(signatures).unwrap_or_default(),
        meta.as_ref().map_or(0, fs::Metadata::len),
        meta.and_then(|m| m.modified().ok()),
    );
    let file = data_dir.join(CHECKS_DIR).join(&build.version);
    if let Ok(text) = fs::read_to_string(&file)
        && let Some((known, result)) = text.split_once('\n')
        && known == key
    {
        return result == "passed";
    }
    let passed = run(&build.exe);
    let result = if passed { "passed" } else { "failed" };
    let _ = fs::create_dir_all(data_dir.join(CHECKS_DIR))
        .and_then(|()| fs::write(&file, format!("{key}\n{result}")));
    passed
}

/// What [`update`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// This PC already has the newest build.
    Current(String),
    /// The newest build is now kept beside the installed one.
    Downloaded(String),
    /// Another process is downloading.
    Busy,
}

/// Downloads the newest build of `release` beside `app` when this PC does not have it. The
/// package must match the SHA-256 of Discord's manifest.
#[allow(clippy::too_many_arguments)]
pub fn update(
    http: &dyn Http,
    release: PhoenixRelease,
    data_dir: &Path,
    app: &Path,
    installed: Option<(&Path, &str)>,
    cancel: &AtomicBool,
    retry_wait: Duration,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<Update> {
    let distro = discord_build::latest(http, channel(release))?;
    let here = builds_of(release, installed, app)
        .iter()
        .any(|b| discord_build::same_build(&b.version, &distro.version));
    if here {
        return Ok(Update::Current(distro.version));
    }
    let Some(_lock) = Lock::take(data_dir)? else {
        return Ok(Update::Busy);
    };
    let staging = data_dir.join(UPDATE_DIR);
    discord_build::stage(http, &distro, &staging, cancel, retry_wait, progress)
        .map_err(|e: Error| anyhow::Error::new(e))?;
    let Some((version, dir)) = discord_build::install_beside(&staging, app)? else {
        anyhow::bail!("the downloaded build {} is gone", distro.version);
    };
    fs::write(dir.join(AUTO_MARK), b"")?;
    Ok(Update::Downloaded(version))
}

/// Installs the newest build of `release` into `app` (Discord's own folder,
/// `discover::phoenix_app_dir`) for a PC that has no Phoenix. The package must match the SHA-256
/// of Discord's manifest. A folder already there without a client is kept under another name.
pub fn install_fresh(
    http: &dyn Http,
    release: PhoenixRelease,
    data_dir: &Path,
    app: &Path,
    cancel: &AtomicBool,
    retry_wait: Duration,
    progress: &mut dyn FnMut(Progress),
) -> anyhow::Result<String> {
    if discord_build::client(app).is_some() {
        anyhow::bail!("Discord Phoenix is already installed in {}", app.display());
    }
    let Some(_lock) = Lock::take(data_dir)? else {
        anyhow::bail!("another Phoenix download is running");
    };
    let distro = discord_build::latest(http, channel(release))?;
    let staging = data_dir.join(UPDATE_DIR);
    let staged = discord_build::stage(http, &distro, &staging, cancel, retry_wait, progress)
        .map_err(anyhow::Error::new)?;
    if discord_build::client(&staged).is_none() {
        anyhow::bail!("Discord {} has no client in its package", distro.version);
    }
    if app.exists() && fs::remove_dir(app).is_err() {
        let mut aside = app.with_extension("old");
        let mut n = 1;
        while aside.exists() {
            n += 1;
            aside = app.with_extension(format!("old{n}"));
        }
        fs::rename(app, &aside)?;
    }
    if let Some(parent) = app.parent() {
        fs::create_dir_all(parent)?;
    }
    discord_build::rename_held(&discord_build::near(&staged, app)?, app)?;
    discord_build::forget_staged(&staging, &distro.version);
    Ok(distro.version)
}

/// The Start menu and desktop shortcuts that start Phoenix through PhoeCord, logged so
/// `uninstall` removes them.
pub fn create_shortcuts(
    env: &Env,
    sys: &dyn System,
    desktop: Option<&Path>,
) -> anyhow::Result<Vec<PathBuf>> {
    if env.skip_host_write("shortcuts (Start menu, desktop, .desktop entries)") {
        return Ok(Vec::new());
    }
    fs::create_dir_all(&env.data_dir)?;
    let log = InstallLog::in_dir(&env.data_dir);
    let mut made = Vec::new();
    if let shortcut::Outcome::Created { path, .. } =
        shortcut::install_shortcut(env, sys, &log, Channel::Phoenix)?
    {
        made.push(path);
    }
    if env.os == Os::Windows
        && let Some(desktop) = desktop
    {
        let name = shortcut::name(Channel::Phoenix);
        let file = desktop.join(format!("{name}.lnk"));
        let existed = file.exists();
        sys.shortcut_create(
            &file,
            &env.proxy_exe,
            &shortcut::arguments(Channel::Phoenix),
            &format!("Start {name} through PhoeCord"),
        )?;
        shortcut::brand(sys, &file, Some(&env.proxy_exe));
        if !existed {
            log.record(Step::File { path: file.clone() })?;
        }
        made.push(file);
    }
    Ok(made)
}

/// One download at a time. The system holds the lock ([`crate::apply_lock`]: an open file without
/// sharing on Windows, `flock` elsewhere) and lets it go when the process ends however it ends, so
/// a download that was killed or crashed leaves no lock behind (it used to block every install for
/// an hour with "another Phoenix download is running").
struct Lock {
    #[cfg(windows)]
    path: PathBuf,
    held: Option<fs::File>,
}

impl Lock {
    fn take(data_dir: &Path) -> io::Result<Option<Lock>> {
        fs::create_dir_all(data_dir)?;
        let path = data_dir.join(LOCK_FILE);
        Ok(crate::apply_lock::open(&path)?.map(|file| Lock {
            #[cfg(windows)]
            path,
            held: Some(file),
        }))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Closed first: Windows cannot remove a file that is open without sharing. Elsewhere the
        // file stays: another download may have it open already, about to lock it.
        drop(self.held.take());
        #[cfg(windows)]
        let _ = fs::remove_file(&self.path);
    }
}

/// Removes the builds PhoeCord downloaded itself that are older than `used`, except `pinned`.
/// Their data stays: it is the release's, not the build's. A running build is left.
pub fn prune(release: PhoenixRelease, app: &Path, used: &str, pinned: Option<&str>) {
    let older = supported::parts(used);
    for (version, exe) in discord_build::beside_builds(app) {
        let auto = exe.parent().is_some_and(|d| d.join(AUTO_MARK).is_file());
        if auto
            && release_of(&exe, &version) == channel(release)
            && supported::parts(&version) < older
            && !pinned.is_some_and(|p| discord_build::same_build(p, &version))
        {
            let _ = discord_build::remove_beside(app, &version);
        }
    }
}

/// The data folder shared by the builds of `release` kept beside `app`.
#[must_use]
pub fn data_root(app: &Path, release: Release) -> PathBuf {
    discord_build::beside_root(app)
        .join(DATA_DIR)
        .join(release.api_name())
}

/// The data folder a build of `release` kept beside `app` runs with; `None`: the installed
/// build's own. Data a build kept in its own folder (before 2.4.31) moves to the release's.
/// Without either, the installed build of the same release already has the user's sign-in.
#[must_use]
pub fn data_for(
    app: &Path,
    release: Release,
    installed: Option<(&Path, &str)>,
    share: bool,
) -> Option<PathBuf> {
    if share {
        return None;
    }
    let root = data_root(app, release);
    if root.is_dir() {
        return Some(root);
    }
    // Newest first, so the most recently used builds' data wins.
    let own = discord_build::beside_builds(app)
        .into_iter()
        .filter(|(v, exe)| release_of(exe, v) == release)
        .filter_map(|(_, exe)| Some(exe.parent()?.join(DATA_DIR)))
        .find(|d| d.is_dir());
    if let Some(own) = own {
        let moved = root
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::rename(&own, &root));
        // A running build holds its folder: keep using it where it is.
        return Some(if moved.is_ok() { root } else { own });
    }
    match installed {
        Some((exe, version))
            if release_of(exe, version) == release && !discord_build::keeps_local_data(version) =>
        {
            None
        }
        _ => Some(root),
    }
}

/// Whether `[phoenix] build` names a Development build.
#[must_use]
pub fn development_pinned(
    configured: Option<&str>,
    installed: Option<(&Path, &str)>,
    app: &Path,
) -> bool {
    match configured {
        None | Some("" | "latest") => false,
        Some("installed") => {
            installed.is_some_and(|(exe, v)| release_of(exe, v) == Release::Development)
        }
        Some(v) => match discord_build::beside_build(app, v) {
            Some(exe) => release_of(&exe, v) == Release::Development,
            None => discord_build::keeps_local_data(v),
        },
    }
}

/// Its mark in PhoeCord's data folder.
pub(crate) const DEVELOPMENT_NOTICE: &str = "phoenix-development-notice";

/// `true` the first time it is asked on this PC: the notice that Development is not supported
/// is shown once.
pub fn first_development_notice(data_dir: &Path) -> bool {
    let mark = data_dir.join(DEVELOPMENT_NOTICE);
    if mark.is_file() {
        return false;
    }
    let _ = fs::create_dir_all(data_dir).and_then(|()| fs::write(&mark, b""));
    true
}

/// The version of the client at `exe`.
#[must_use]
pub fn version_of(exe: &Path) -> Option<String> {
    pe_version::file_version(exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// `<t>/DiscordPhoenix/app` with `builds` kept beside it, `(version, exe name)`.
    fn phoenix(builds: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let app = t.path().join("DiscordPhoenix").join("app");
        fs::create_dir_all(&app).unwrap();
        for (version, exe) in builds {
            keep(&app, version, exe);
        }
        (t, app)
    }

    fn keep(app: &Path, version: &str, exe: &str) -> PathBuf {
        let dir = discord_build::beside_root(app).join(version);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(exe), b"x").unwrap();
        dir
    }

    fn versions(builds: &[Build]) -> Vec<&str> {
        builds.iter().map(|b| b.version.as_str()).collect()
    }

    #[test]
    fn a_builds_release_comes_from_its_exe_and_version() {
        let r = |exe: &str, v: &str| release_of(Path::new(exe), v);
        assert_eq!(r("Discord.exe", "2.0.101321"), Release::Stable);
        assert_eq!(r("DiscordCanary.exe", "2.0.101329"), Release::Canary);
        assert_eq!(r("DiscordPTB.exe", "2.0.1"), Release::Ptb);
        assert_eq!(
            r("DiscordDevelopment.exe", "2.0.101081"),
            Release::Development
        );
        assert_eq!(r("Discord.exe", "0.1.0.2498"), Release::Development);
        // macOS: the bundle's executable (`Discord Canary.app/Contents/MacOS/Discord Canary`).
        assert_eq!(r("Discord", "2.0.101321"), Release::Stable);
        assert_eq!(r("Discord Canary", "2.0.101586"), Release::Canary);
        assert_eq!(r("Discord PTB", "2.0.101505"), Release::Ptb);
    }

    #[test]
    fn what_a_launch_wants() {
        let follow = Wanted::Follow { now: false };
        assert_eq!(wanted(None, None, false, None), follow);
        assert_eq!(
            wanted(Some("latest"), None, false, Some("installed")),
            Wanted::Follow { now: true }
        );
        assert_eq!(
            wanted(None, None, false, Some("installed")),
            Wanted::Installed
        );
        assert_eq!(
            wanted(None, None, true, Some("2.0.1")),
            follow,
            "--release unpins"
        );
        assert_eq!(
            wanted(None, Some("2.0.2"), false, Some("2.0.1")),
            Wanted::Version("2.0.2".into()),
            "a restart starts the same build"
        );
        assert_eq!(
            wanted(Some("installed"), Some("2.0.2"), false, None),
            Wanted::Installed
        );
    }

    #[test]
    fn a_releases_builds_include_the_installed_one() {
        let (_t, app) = phoenix(&[
            ("2.0.101300", "Discord.exe"),
            ("2.0.101329", "DiscordCanary.exe"),
            ("0.1.0.2498", "Discord.exe"),
        ]);
        let exe = app.join("Discord.exe");
        let found = builds_of(PhoenixRelease::Stable, Some((&exe, "2.0.101321")), &app);
        assert_eq!(versions(&found), ["2.0.101321", "2.0.101300"]);
        assert!(found[0].installed);
        // An installed Development build is no candidate.
        let found = builds_of(PhoenixRelease::Canary, Some((&exe, "0.1.0.2498")), &app);
        assert_eq!(versions(&found), ["2.0.101329"]);
    }

    fn build(version: &str, installed: bool) -> Build {
        Build {
            version: version.into(),
            exe: PathBuf::from(version),
            installed,
        }
    }

    #[test]
    fn a_new_build_that_fails_the_check_is_held_back() {
        let builds = [
            build("2.0.3", false),
            build("2.0.2", false),
            build("2.0.1", true),
        ];
        let mut asked = Vec::new();
        let p = pick(&builds, |b| {
            asked.push(b.version.clone());
            b.version == "2.0.2"
        })
        .unwrap();
        assert_eq!(p.build.version, "2.0.2");
        assert_eq!(p.held_back.as_deref(), Some("2.0.3"));
        assert!(!p.gate_only);
        assert_eq!(
            asked,
            ["2.0.3", "2.0.2"],
            "no further than the first that passes"
        );
        let p = pick(&builds, |_| true).unwrap();
        assert_eq!((p.build.version.as_str(), p.held_back), ("2.0.3", None));
    }

    #[test]
    fn with_nothing_passing_the_newest_starts_gate_only() {
        let builds = [build("2.0.3", false), build("2.0.2", true)];
        let p = pick(&builds, |_| false).unwrap();
        assert_eq!(p.build.version, "2.0.3");
        assert!(p.gate_only);
        // The installed build keeps `[phoenix] gate_only` as it is.
        assert!(!pick(&[build("2.0.2", true)], |_| false).unwrap().gate_only);
        assert!(pick(&[], |_| true).is_none());
    }

    #[test]
    fn a_check_result_is_remembered_until_the_exe_changes() {
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("Discord.exe");
        fs::write(&exe, b"one").unwrap();
        let b = Build {
            version: "2.0.1".into(),
            exe: exe.clone(),
            installed: false,
        };
        let sigs = t.path().join("signatures");
        assert!(cached_check(t.path(), &sigs, &b, |_| true));
        assert!(cached_check(t.path(), &sigs, &b, |_| panic!("cached")));
        fs::write(&exe, b"another").unwrap();
        assert!(!cached_check(t.path(), &sigs, &b, |_| false));
    }

    /// Discord's manifest and download host with one canary package.
    struct Fake {
        package: Vec<u8>,
        sha256: String,
    }

    impl Fake {
        fn new() -> Fake {
            let mut tar = tar::Builder::new(Vec::new());
            let mut header = tar::Header::new_gnu();
            header.set_size(1);
            header.set_mode(0o644);
            tar.append_data(&mut header, "files/DiscordCanary.exe", &b"x"[..])
                .unwrap();
            let mut package = Vec::new();
            brotli::BrotliCompress(
                &mut &tar.into_inner().unwrap()[..],
                &mut package,
                &Default::default(),
            )
            .unwrap();
            let sha256 = Sha256::digest(&package)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            Fake { package, sha256 }
        }
    }

    impl Http for Fake {
        fn get(&self, url: &str, _: u64) -> anyhow::Result<Vec<u8>> {
            assert!(url.contains("channel=canary"), "{url}");
            Ok(format!(
                r#"{{"full":{{"host_version":[2,0,101329],"package_sha256":"{}",
                "url":"https://canary.dl2.discordapp.net/full.distro"}}}}"#,
                self.sha256
            )
            .into_bytes())
        }
        fn range(&self, _: &str, start: u64, end: u64) -> anyhow::Result<Vec<u8>> {
            Ok(self.package[start as usize..=end as usize].to_vec())
        }
        fn size(&self, _: &str) -> anyhow::Result<u64> {
            Ok(self.package.len() as u64)
        }
    }

    fn run_update(http: &Fake, data: &Path, app: &Path) -> anyhow::Result<Update> {
        update(
            http,
            PhoenixRelease::Canary,
            data,
            app,
            None,
            &AtomicBool::new(false),
            Duration::ZERO,
            &mut |_| {},
        )
    }

    #[test]
    fn an_update_is_downloaded_once_and_checked_by_hash() {
        let (t, app) = phoenix(&[]);
        let data = t.path().join("data");
        let mut http = Fake::new();
        let good = http.sha256.clone();
        http.sha256 = "0".repeat(64);
        assert!(run_update(&http, &data, &app).is_err());
        assert!(builds_of(PhoenixRelease::Canary, None, &app).is_empty());
        http.sha256 = good;
        let version = "2.0.101329".to_string();
        assert_eq!(
            run_update(&http, &data, &app).unwrap(),
            Update::Downloaded(version.clone())
        );
        assert_eq!(
            run_update(&http, &data, &app).unwrap(),
            Update::Current(version)
        );
    }

    #[test]
    fn a_pc_without_phoenix_gets_it_where_it_is_found() {
        let t = tempfile::tempdir().unwrap();
        let local = t.path().join("local");
        let app = crate::discover::phoenix_app_dir(&local);
        let data = t.path().join("data");
        // PhoeCord's install is one of the user's `clients` (`early_access::list_phoecord_install`).
        let find = || crate::discover::merge(Vec::new(), std::slice::from_ref(&app));
        assert!(find().is_empty());
        let mut http = Fake::new();
        let good = http.sha256.clone();
        let run = |http: &Fake| {
            install_fresh(
                http,
                PhoenixRelease::Canary,
                &data,
                &app,
                &AtomicBool::new(false),
                Duration::ZERO,
                &mut |_| {},
            )
        };
        http.sha256 = "0".repeat(64);
        assert!(run(&http).is_err());
        assert!(!app.exists(), "a bad download installs nothing");
        // A leftover folder without a client is kept, under another name.
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("keep.txt"), b"x").unwrap();
        http.sha256 = good;
        assert_eq!(run(&http).unwrap(), "2.0.101329");
        assert_eq!(find()[0].channel, Channel::Phoenix);
        assert!(app.with_extension("old").join("keep.txt").is_file());
        assert!(run(&http).is_err(), "never over an installed Phoenix");
    }

    #[test]
    fn the_new_phoenix_gets_shortcuts_through_phoecord() {
        use crate::system::fake::{FakeSystem, env};
        let t = tempfile::tempdir().unwrap();
        let e = env(Os::Windows, t.path());
        let sys = FakeSystem::default();
        let desktop = t.path().join("desktop");
        fs::create_dir_all(&desktop).unwrap();
        let made = create_shortcuts(&e, &sys, Some(&desktop)).unwrap();
        assert_eq!(made.len(), 2);
        assert!(made[1].starts_with(&desktop));
        let u = crate::uninstall::uninstall_all(&e, &sys).unwrap();
        assert!(
            u.is_clean() && made.iter().all(|p| !p.exists()),
            "{:?}",
            u.failed
        );
    }

    #[test]
    fn a_second_download_waits() {
        let (t, app) = phoenix(&[]);
        let data = t.path().join("data");
        let _held = Lock::take(&data).unwrap().unwrap();
        assert_eq!(run_update(&Fake::new(), &data, &app).unwrap(), Update::Busy);
    }

    #[test]
    fn a_lock_left_by_a_killed_download_does_not_block() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        fs::create_dir_all(&data).unwrap();
        // What a download that was killed leaves: the file, and no process holding it.
        fs::write(data.join(LOCK_FILE), b"").unwrap();
        let taken = Lock::take(&data).unwrap();
        assert!(taken.is_some(), "a lock nobody holds is free");
        drop(taken);
        let again = Lock::take(&data).unwrap().unwrap();
        assert!(Lock::take(&data).unwrap().is_none(), "held while taken");
        drop(again);
        assert!(Lock::take(&data).unwrap().is_some(), "free when let go");
    }

    #[test]
    fn only_old_automatic_builds_are_pruned() {
        let (_t, app) = phoenix(&[("2.0.1", "Discord.exe")]);
        for v in ["2.0.2", "2.0.3", "2.0.4"] {
            fs::write(keep(&app, v, "Discord.exe").join(AUTO_MARK), b"").unwrap();
        }
        prune(PhoenixRelease::Stable, &app, "2.0.4", Some("2.0.3"));
        let left = builds_of(PhoenixRelease::Stable, None, &app);
        assert_eq!(versions(&left), ["2.0.4", "2.0.3", "2.0.1"]);
    }

    #[test]
    fn a_release_keeps_one_data_folder_across_updates() {
        let (_t, app) = phoenix(&[("2.0.1", "Discord.exe")]);
        let old = discord_build::beside_root(&app).join("2.0.1").join("data");
        fs::create_dir_all(old.join("local")).unwrap();
        let root = data_for(&app, Release::Stable, None, false).unwrap();
        assert_eq!(root, data_root(&app, Release::Stable));
        assert!(root.join("local").is_dir(), "the old build's data moved");
        assert!(!old.exists());
        assert_eq!(data_for(&app, Release::Stable, None, false), Some(root));
        assert_eq!(data_for(&app, Release::Stable, None, true), None);
    }

    #[test]
    fn a_first_build_of_the_installed_release_uses_its_data() {
        let (_t, app) = phoenix(&[]);
        let exe = app.join("Discord.exe");
        let stable = Some((exe.as_path(), "2.0.101300"));
        assert_eq!(data_for(&app, Release::Stable, stable, false), None);
        assert!(data_for(&app, Release::Canary, stable, false).is_some());
        let dev = Some((exe.as_path(), "0.1.0.2498"));
        assert!(data_for(&app, Release::Stable, dev, false).is_some());
    }

    #[test]
    fn a_development_pin_is_found_and_told_once() {
        let (t, app) = phoenix(&[
            ("2.0.101081", "DiscordDevelopment.exe"),
            ("2.0.101321", "Discord.exe"),
        ]);
        let exe = app.join("Discord.exe");
        let dev = Some((exe.as_path(), "0.1.0.2498"));
        assert!(development_pinned(Some("2.0.101081"), None, &app));
        assert!(development_pinned(Some("installed"), dev, &app));
        assert!(
            development_pinned(Some("0.1.0.2000"), None, &app),
            "removed 0.x"
        );
        assert!(!development_pinned(Some("2.0.101321"), dev, &app));
        assert!(!development_pinned(None, dev, &app));
        assert!(first_development_notice(t.path()));
        assert!(!first_development_notice(t.path()));
    }
}
