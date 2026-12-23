//! `launch`'s side of following Phoenix Stable or Canary (2.4.31): the migration off Development,
//! the build to start, the download of a newer one. The rules are
//! [`phoecord_installer::phoenix_release`]'s.

use crate::{Launch, tf};
use anyhow::{Context, Result};
use phoecord_i18n::Localizer;
use phoecord_installer::discord_build::{self, HttpRange, Progress};
use phoecord_installer::discover::Client;
use phoecord_installer::phoenix_release::{self as rules, PhoenixRelease, Update, Wanted};
use phoecord_proxy::config::{Config, GateOnly, Paths};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// The output of the background download, in PhoeCord's data folder.
const LOG: &str = "phoenix-update.log";
/// Pause between tries of one range.
const RETRY_WAIT: Duration = Duration::from_secs(2);

/// What [`pick_build`] decided.
#[derive(Default)]
pub(crate) struct Picked {
    /// A build kept beside the installed one, by version; `None`: the installed build.
    pub build: Option<String>,
    /// Start it gate-only: it did not pass and nothing earlier did.
    pub gate_only: bool,
}

fn signatures() -> PathBuf {
    phoecord_loader::signatures::default_dir(phoecord_core::portable::local_app_data())
        .unwrap_or_default()
}

fn installed(client: &Client) -> Option<(&Path, &str)> {
    Some((client.exe.as_path(), client.version.as_deref()?))
}

/// Moves a config that still points at a Development build to Stable and says so once. Returns
/// the config to launch with when it changed.
pub(crate) fn migrate(
    cfg: &Config,
    client: &Client,
    paths: &Paths,
    l10n: &Localizer,
) -> Option<Config> {
    let configured = cfg.phoenix.build.as_deref();
    if rules::development_pinned(configured, installed(client), &client.root) {
        println!("{}", l10n.t("cli-phoenix-development"));
        let mut moved = cfg.clone();
        moved.phoenix.build = None;
        moved.phoenix.release = PhoenixRelease::Stable;
        if let Err(e) = moved.save(&paths.config) {
            tracing::warn!("{}: {e:#}", paths.config.display());
        }
        return Some(moved);
    }
    // Nothing pinned, but the installed build is Development: following the release leaves it.
    if configured.is_none()
        && rules::development_pinned(Some("installed"), installed(client), &client.root)
        && rules::first_development_notice(&paths.data)
    {
        println!("{}", l10n.t("cli-phoenix-development"));
    }
    None
}

/// The Phoenix build to start. A build kept beside the installed one replaces `client`'s
/// executable. `build` is `--build`, or the version of the kept build `--client` named.
pub(crate) fn pick_build(
    l: &Launch,
    build: Option<&str>,
    cfg: &Config,
    client: &mut Client,
    paths: &Paths,
    l10n: &Localizer,
) -> Picked {
    let restarted = std::env::var(phoecord_loader::choice::ENV_BUILD).ok();
    let wanted = rules::wanted(
        build,
        restarted.as_deref(),
        l.release.is_some(),
        cfg.phoenix.build.as_deref(),
    );
    let now = match wanted {
        Wanted::Installed => return Picked::default(),
        Wanted::Version(v) => {
            if let Some(exe) = discord_build::beside_build(&client.root, &v) {
                println!("{}", tf(l10n, "cli-phoenix-build", &[("version", &v)]));
                use_build(client, exe);
                return Picked {
                    build: Some(v),
                    gate_only: false,
                };
            }
            eprintln!(
                "{}",
                tf(l10n, "cli-phoenix-build-missing", &[("version", &v)])
            );
            // The installed build itself, by its version.
            if client
                .version
                .as_deref()
                .is_some_and(|i| discord_build::same_build(i, &v))
            {
                return Picked::default();
            }
            false
        }
        Wanted::Follow { now } => now,
    };
    follow(l, cfg, client, paths, now, l10n)
}

fn follow(
    l: &Launch,
    cfg: &Config,
    client: &mut Client,
    paths: &Paths,
    now: bool,
    l10n: &Localizer,
) -> Picked {
    let release = l.release.unwrap_or(cfg.phoenix.release);
    let app = client.root.clone();
    let mut builds = rules::builds_of(release, installed(client), &app);
    // Nothing of the release here yet: it has to be downloaded before anything can start.
    // Portable mode: the launcher owns Phoenix. A launch never sits in a download of a build of
    // another release in front of a window nobody sees; it starts what the folder has.
    let portable = phoecord_core::portable::current().is_some();
    let download_now = (now || builds.is_empty()) && !portable;
    if portable && (now || builds.is_empty()) {
        tracing::info!(
            "portable: no {} build to download before the start; the folder's own Phoenix starts",
            release.name()
        );
    }
    if download_now && cfg!(windows) {
        tracing::info!(
            "downloading the newest {} build before the start (the client starts when it is done)",
            release.name()
        );
        report(l10n, release, &download(release, client, paths, l10n));
        builds = rules::builds_of(release, installed(client), &app);
    }
    let signatures = signatures();
    let passes = |b: &rules::Build| {
        // `--gate-only` needs no hook: the newest will do. Linux has no gate-only start (no access
        // screen) and its check reads PE files: the newest will do there too.
        l.gate_only == Some(true)
            || cfg!(target_os = "linux")
            || rules::cached_check(&paths.data, &signatures, b, |exe| {
                rules::passes_check(exe, &signatures)
            })
    };
    let Some(pick) = rules::pick(&builds, passes) else {
        eprintln!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-none-of-release",
                &[("release", release.name())]
            )
        );
        return Picked::default();
    };
    if !download_now && cfg!(windows) {
        download_in_background(release, &paths.data);
    }
    rules::prune(
        release,
        &app,
        &pick.build.version,
        cfg.phoenix.build.as_deref(),
    );
    let version = pick.build.version.clone();
    if let Some(new) = &pick.held_back {
        println!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-held-back",
                &[("new", new), ("version", &version)]
            )
        );
    }
    let gate_only = pick.gate_only && cfg.phoenix.gate_only != GateOnly::Off;
    if gate_only && l.gate_only.is_none() {
        println!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-newest-gate-only",
                &[("version", &version)]
            )
        );
    }
    if pick.build.installed {
        return Picked {
            build: None,
            gate_only,
        };
    }
    println!(
        "{}",
        tf(l10n, "cli-phoenix-build", &[("version", &version)])
    );
    use_build(client, pick.build.exe);
    Picked {
        build: Some(version),
        gate_only,
    }
}

fn use_build(client: &mut Client, exe: PathBuf) {
    client.version = rules::version_of(&exe);
    client.root = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    client.exe = exe;
}

/// The data folder of the build `client` kept beside `installed`; `None`: the installed one's.
pub(crate) fn data_dir(
    cfg: &Config,
    installed_client: &Client,
    client: &Client,
) -> Option<PathBuf> {
    // A build whose version cannot be read counts as Stable.
    let release = rules::release_of(&client.exe, client.version.as_deref().unwrap_or_default());
    rules::data_for(
        &installed_client.root,
        release,
        installed(installed_client),
        cfg.phoenix.share_data,
    )
}

fn download(
    release: PhoenixRelease,
    client: &Client,
    paths: &Paths,
    l10n: &Localizer,
) -> Result<Update> {
    let mut said = None;
    rules::update(
        &HttpRange,
        release,
        &paths.data,
        &client.root,
        installed(client),
        &AtomicBool::new(false),
        RETRY_WAIT,
        &mut |p| say_progress(l10n, release, p, &mut said),
    )
}

fn report(l10n: &Localizer, release: PhoenixRelease, result: &Result<Update>) {
    let name = release.name();
    match result {
        Ok(Update::Downloaded(v)) => println!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-update-done",
                &[("release", name), ("version", v)]
            )
        ),
        Ok(Update::Current(v)) => println!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-update-current",
                &[("release", name), ("version", v)]
            )
        ),
        Ok(Update::Busy) => println!("{}", l10n.t("cli-phoenix-update-busy")),
        Err(e) => eprintln!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-update-failed",
                &[("release", name), ("why", &format!("{e:#}"))]
            )
        ),
    }
}

/// Starts `phoecord phoenix-update` with no window, so this launch does not wait for it.
fn download_in_background(release: PhoenixRelease, data: &Path) {
    let started = std::env::current_exe().and_then(|exe| {
        std::fs::create_dir_all(data)?;
        let out = std::fs::File::create(data.join(LOG))?;
        let err = out.try_clone()?;
        phoecord_proxy::process::command(exe)
            .args(["phoenix-update", "--release", release.name()])
            .env("NO_COLOR", "1")
            .stdin(std::process::Stdio::null())
            .stdout(out)
            .stderr(err)
            .spawn()
    });
    if let Err(e) = started {
        tracing::debug!("no Phoenix update check: {e}");
    }
}

/// `phoecord phoenix install`: the newest build of the release into Discord's own folder, and
/// the shortcuts that start it through PhoeCord. On Linux the build goes to
/// `~/.local/share/phoecord-phoenix/app` and the shortcut is a `.desktop` entry.
pub(crate) fn install_command(
    paths: &Paths,
    release: Option<PhoenixRelease>,
    l10n: &Localizer,
    machine: bool,
) -> Result<()> {
    let cfg = Config::load_or_init(&paths.config)?;
    let release = release.unwrap_or(cfg.phoenix.release);
    let windows = cfg!(windows);
    let local = if windows {
        PathBuf::from(
            phoecord_core::portable::phoenix_local_app_data().context("LOCALAPPDATA is not set")?,
        )
    } else if cfg!(target_os = "linux") {
        dirs::data_local_dir().context("cannot find the data folder (XDG_DATA_HOME)")?
    } else {
        anyhow::bail!(l10n.t("cli-err-in-process-windows-only"));
    };
    // Windows: Discord's own early access folder; Linux: any Phoenix discovery already finds
    // (`~/.config/discord*/phoenix-*`, the Flatpak's, or one picked in `clients`).
    let existing = if windows {
        let discord = phoecord_installer::discover::early_access_dir(&local);
        phoecord_installer::discover::early_access_in(&discord)
    } else {
        phoecord_installer::discover::discover_with(&cfg.clients)
            .into_iter()
            .find(|c| c.channel == phoecord_installer::Channel::Phoenix)
    };
    if let Some(early) =
        existing.filter(|c| windows || phoecord_installer::discover::is_early_access(c))
    {
        // Ordinary Discord already has Phoenix (early access): nothing to install.
        println!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-install-early-access",
                &[("path", &early.root.display().to_string())]
            )
        );
        if !windows {
            linux_shortcuts(paths, &cfg);
        }
        if machine {
            print_lines(&[done_line()]);
        }
        return Ok(());
    }
    let app = phoecord_installer::discover::own_phoenix_dir(&local);
    if discord_build::client(&app).is_some() {
        println!(
            "{}",
            tf(
                l10n,
                "cli-phoenix-install-there",
                &[("path", &app.display().to_string())]
            )
        );
        // One that stopped after its files were in place was never listed: it is finished here.
        let (chosen, listed) = list_install(&paths.config, &app, None)?;
        if listed {
            install_shortcuts(paths, &chosen)?;
        }
        if machine {
            print_lines(&[done_line()]);
        }
        return Ok(());
    }
    let mut said = None;
    let mut lines = ProgressLines::default();
    let version = rules::install_fresh(
        &HttpRange,
        release,
        &paths.data,
        &app,
        &AtomicBool::new(false),
        RETRY_WAIT,
        &mut |p| {
            if machine {
                print_lines(&lines.feed(p));
            } else {
                say_progress(l10n, release, p, &mut said);
            }
        },
    )?;
    if machine {
        print_lines(&lines.unpacked());
    }
    let (chosen, _) = list_install(&paths.config, &app, Some(release))?;
    install_shortcuts(paths, &chosen)?;
    println!(
        "{}",
        tf(
            l10n,
            "cli-phoenix-installed",
            &[("version", &version), ("path", &app.display().to_string())]
        )
    );
    if machine {
        print_lines(&[done_line()]);
    }
    Ok(())
}

/// Puts PhoeCord's own install in `app` among the config's `clients` ("installed somewhere else"
/// for discovery) and follows `release` when given. The config is read here, not before the
/// download: what was changed in those minutes stays. Returns it, and whether `app` is new in it.
fn list_install(
    config: &Path,
    app: &Path,
    release: Option<PhoenixRelease>,
) -> Result<(Config, bool)> {
    let mut cfg = Config::load_or_init(config)?;
    let listed = phoecord_installer::early_access::list_phoecord_install(app, &mut cfg.clients);
    let release = release.unwrap_or(cfg.phoenix.release);
    if listed || release != cfg.phoenix.release {
        cfg.phoenix.release = release;
        cfg.save(config)?;
    }
    Ok((cfg, listed))
}

fn install_shortcuts(paths: &Paths, cfg: &Config) -> Result<()> {
    if cfg!(windows) {
        let env = phoecord_installer::system::Env::system()?;
        rules::create_shortcuts(
            &env,
            &phoecord_installer::system::RealSystem,
            phoecord_installer::early_access::desktop_dir_if_enabled(&cfg.extra).as_deref(),
        )?;
    } else {
        linux_shortcuts(paths, cfg);
    }
    Ok(())
}

/// `progress: <stage> <percent>`: the machine lines of `phoenix install --progress` (PhoeCord
/// Portable's launcher reads them). Stage and format are not localized.
fn progress_line(stage: &str, percent: u64) -> String {
    format!("progress: {stage} {percent}")
}

fn done_line() -> String {
    progress_line("done", 100)
}

/// Prints and flushes each line at once, so a reader of the pipe sees it now.
fn print_lines(lines: &[String]) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    for l in lines {
        let _ = writeln!(out, "{l}");
    }
    let _ = out.flush();
}

/// Turns [`Progress`] into `progress:` lines, one per change of a stage's whole percent.
#[derive(Default)]
struct ProgressLines {
    last: Option<(&'static str, u64)>,
}

impl ProgressLines {
    fn push(&mut self, out: &mut Vec<String>, stage: &'static str, percent: u64) {
        let percent = percent.min(100);
        if self.last != Some((stage, percent)) {
            self.last = Some((stage, percent));
            out.push(progress_line(stage, percent));
        }
    }

    /// The lines `progress` earns; empty when the percent did not change.
    fn feed(&mut self, progress: Progress) -> Vec<String> {
        let mut out = Vec::new();
        match progress {
            Progress::Downloading { done, total } => {
                self.push(
                    &mut out,
                    "download",
                    done.saturating_mul(100) / total.max(1),
                );
            }
            // The SHA-256 is checked as the last bytes arrive: the download has ended well.
            Progress::Unpacking if matches!(self.last, Some(("verify" | "unpack", _))) => {}
            Progress::Unpacking => {
                self.push(&mut out, "download", 100);
                self.push(&mut out, "verify", 100);
                self.push(&mut out, "unpack", 0);
            }
        }
        out
    }

    /// The unpacking has no percent of its own: it is 0 until it is over.
    fn unpacked(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        self.push(&mut out, "unpack", 100);
        out
    }
}

/// The exit code of a failed `phoecord phoenix install` (the contract of PhoeCord Portable's
/// launcher): 10 network, 11 hash mismatch or a package that is not one, 12 disk (full, not
/// writable), 1 anything else.
pub(crate) fn install_exit_code(e: &anyhow::Error) -> i32 {
    use phoecord_installer::discord_build::{Error, NetworkError};
    for cause in e.chain() {
        if let Some(err) = cause.downcast_ref::<Error>() {
            return match err {
                Error::Network(_) | Error::Server(_) => 10,
                Error::HashMismatch | Error::Unpack(_) | Error::Refused(_) => 11,
                Error::DiskFull | Error::Io(_) => 12,
                Error::Cancelled => 1,
            };
        }
        if cause.downcast_ref::<NetworkError>().is_some() {
            return 10;
        }
        if let Some(io) = cause.downcast_ref::<std::io::Error>() {
            return match io.kind() {
                std::io::ErrorKind::StorageFull
                | std::io::ErrorKind::PermissionDenied
                | std::io::ErrorKind::ReadOnlyFilesystem
                | std::io::ErrorKind::QuotaExceeded => 12,
                _ => 1,
            };
        }
    }
    1
}

fn say_progress(
    l10n: &Localizer,
    release: PhoenixRelease,
    progress: Progress,
    said: &mut Option<u64>,
) {
    if let Progress::Downloading { done, total } = progress {
        let step = done * 10 / total.max(1);
        if *said != Some(step) {
            *said = Some(step);
            println!(
                "{}",
                tf(
                    l10n,
                    "cli-phoenix-update-downloading",
                    &[
                        ("release", release.name()),
                        ("pct", &(step * 10).to_string())
                    ]
                )
            );
        }
    }
}

/// `phoecord phoenix-update`: downloads the newest build of the release and checks it, so the
/// next launch has the answer at once.
pub(crate) fn update_command(
    paths: &Paths,
    release: Option<PhoenixRelease>,
    l10n: &Localizer,
) -> Result<()> {
    let cfg = Config::load_or_init(&paths.config)?;
    let release = release.unwrap_or(cfg.phoenix.release);
    // Builds are downloaded for PhoeCord's own Phoenix installs only: Discord updates the
    // early-access one in its own folder, and nothing of PhoeCord's goes in there.
    let clients = phoecord_installer::discover::discover_with(&cfg.clients);
    let Some(client) = clients.into_iter().find(|c| {
        c.channel == phoecord_installer::Channel::Phoenix
            && !phoecord_installer::discover::is_early_access(c)
    }) else {
        println!("{}", l10n.t("cli-phoenix-update-early-access"));
        return Ok(());
    };
    let result = download(release, &client, paths, l10n);
    report(l10n, release, &result);
    let signatures = signatures();
    for build in rules::builds_of(release, installed(&client), &client.root)
        .iter()
        .take(1)
    {
        rules::cached_check(&paths.data, &signatures, build, |exe| {
            rules::passes_check(exe, &signatures)
        });
    }
    result.map(drop).context("phoenix-update")
}

/// The Linux `.desktop` entries for the Phoenix clients `cfg` lists, best effort.
fn linux_shortcuts(_paths: &Paths, cfg: &Config) {
    let clients = phoecord_installer::discover::discover_with(&cfg.clients);
    match phoecord_installer::system::Env::system()
        .and_then(|env| phoecord_installer::early_access::linux_shortcuts(&env, &clients))
    {
        Ok(files) if !files.is_empty() => tracing::info!("Phoenix entries: {files:?}"),
        Ok(_) => {}
        Err(e) => tracing::warn!("Phoenix .desktop entries: {e:#}"),
    }
}

#[cfg(test)]
mod install_tests {
    use super::*;
    use anyhow::anyhow;
    use phoecord_installer::discord_build::{Error, NetworkError};

    fn lines(steps: &[Progress]) -> Vec<String> {
        let mut p = ProgressLines::default();
        steps.iter().flat_map(|s| p.feed(*s)).collect()
    }

    #[test]
    fn a_finished_install_is_listed_and_keeps_what_changed_during_the_download() {
        let t = tempfile::tempdir().unwrap();
        let config = t.path().join("config.toml");
        let app = t.path().join("app");
        // Switched on in Discord while Phoenix was downloading.
        let mut other = Config::default();
        other.set_enabled("translate", true).unwrap();
        other.save(&config).unwrap();
        let (_, listed) = list_install(&config, &app, Some(PhoenixRelease::Canary)).unwrap();
        assert!(listed);
        let cfg = Config::load(&config).unwrap();
        assert_eq!(cfg.clients, std::slice::from_ref(&app));
        assert_eq!(cfg.phoenix.release, PhoenixRelease::Canary);
        assert!(cfg.is_enabled("translate"));
        let (cfg, listed) = list_install(&config, &app, None).unwrap();
        assert!(!listed);
        assert_eq!(cfg.phoenix.release, PhoenixRelease::Canary);
    }

    #[test]
    fn a_line_has_the_stage_and_a_whole_percent() {
        assert_eq!(progress_line("download", 7), "progress: download 7");
        assert_eq!(done_line(), "progress: done 100");
    }

    #[test]
    fn only_a_changed_percent_prints() {
        let d = |done| Progress::Downloading { done, total: 1000 };
        let got = lines(&[
            d(0),
            d(1),
            d(9),
            d(10),
            d(11),
            d(19),
            d(20),
            d(1000),
            d(1000),
        ]);
        assert_eq!(
            got,
            [
                "progress: download 0",
                "progress: download 1",
                "progress: download 2",
                "progress: download 100",
            ]
        );
    }

    #[test]
    fn a_zero_total_does_not_divide_by_zero_and_percent_is_capped() {
        let got = lines(&[Progress::Downloading { done: 5, total: 0 }]);
        assert_eq!(got, ["progress: download 100"]);
    }

    #[test]
    fn unpacking_closes_the_download_and_names_verify_and_unpack() {
        let mut p = ProgressLines::default();
        let mut got = p.feed(Progress::Downloading {
            done: 500,
            total: 1000,
        });
        got.extend(p.feed(Progress::Unpacking));
        got.extend(p.feed(Progress::Unpacking));
        got.extend(p.unpacked());
        assert_eq!(
            got,
            [
                "progress: download 50",
                "progress: download 100",
                "progress: verify 100",
                "progress: unpack 0",
                "progress: unpack 100",
            ]
        );
    }

    #[test]
    fn errors_map_to_the_documented_exit_codes() {
        let code = |e: Error| install_exit_code(&anyhow::Error::new(e));
        assert_eq!(code(Error::Network("x".into())), 10);
        assert_eq!(code(Error::Server("x".into())), 10);
        assert_eq!(code(Error::HashMismatch), 11);
        assert_eq!(code(Error::Unpack("x".into())), 11);
        assert_eq!(code(Error::DiskFull), 12);
        assert_eq!(code(Error::Io("x".into())), 12);
        assert_eq!(code(Error::Cancelled), 1);
        let manifest = anyhow::Error::new(NetworkError("https://x: timed out".into()));
        assert_eq!(install_exit_code(&manifest), 10);
        let io = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(install_exit_code(&io.context("moving the build")), 12);
        let other = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(install_exit_code(&other), 1);
        assert_eq!(
            install_exit_code(&anyhow!("another Phoenix download is running")),
            1
        );
    }
}
