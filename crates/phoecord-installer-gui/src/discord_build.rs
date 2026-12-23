//! Phoenix Stable and Canary in the window (task 2.4.31): which build "Open Discord" starts and
//! the one-click download of the release's newest build, run off the UI thread. The rules are
//! `phoecord_installer::phoenix_release`'s; this module keeps the row's state and starts the jobs.
//!
//! `--dry-run` never reaches the network: nothing is found, the newest build is made up and its
//! download simulated (a few seconds of progress), so the row can be looked at anywhere.

use crate::backend::{Backend, Msg};
use phoecord_installer::discord_build::{self, Error, HttpRange, Progress};
use phoecord_installer::discover::Client;
use phoecord_installer::phoenix_release::{self as rules, PhoenixRelease, Pick, Update};
use phoecord_loader::supported::Distro;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Pause between tries of one range.
const RETRY_WAIT: Duration = Duration::from_secs(2);

/// What is on this PC and what Discord offers, for one release.
#[derive(Clone, Debug)]
pub struct Found {
    pub release: PhoenixRelease,
    /// The newest build Discord offers, or why it was not read.
    pub latest: Result<Distro, String>,
    /// The builds of the release on this PC, newest first, by version.
    pub here: Vec<String>,
    /// The build a launch that follows the release starts.
    pub pick: Option<Pick>,
    /// Every build kept beside the installed one, `(version, executable)`.
    pub beside: Vec<(String, PathBuf)>,
    /// The versions on this PC that start gate-only: no table names them and the structural
    /// locators do not find what a full start rests on.
    pub gate_only: Vec<String>,
}

impl Found {
    /// Whether the build of `version` on this PC starts with no plugins.
    pub fn starts_gate_only(&self, version: &str) -> bool {
        self.gate_only.iter().any(|v| v == version)
    }

    /// Discord's newest build, when this PC does not have it.
    pub fn newer(&self) -> Option<&Distro> {
        let latest = self.latest.as_ref().ok()?;
        (!self
            .here
            .iter()
            .any(|v| discord_build::same_build(v, &latest.version)))
        .then_some(latest)
    }
}

/// What a job reports.
#[derive(Debug)]
pub enum Event {
    Found(Box<Found>),
    Progress(Progress),
    /// The download ended: the version now here, or why not.
    Updated(Result<Update, Fail>),
    /// Installing Phoenix on a PC without it ended: the version, or why not.
    Installed(Result<String, Fail>),
    /// A kept build was removed, or why not.
    Removed(Option<String>),
}

/// Why a download stopped, as the row words it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    Cancelled,
    Network,
    Hash,
    DiskFull,
    Server,
    Refused,
    Other(String),
}

impl From<Error> for Fail {
    fn from(e: Error) -> Fail {
        match e {
            Error::Cancelled => Fail::Cancelled,
            Error::Network(_) => Fail::Network,
            Error::HashMismatch => Fail::Hash,
            Error::DiskFull => Fail::DiskFull,
            Error::Server(_) => Fail::Server,
            Error::Refused(_) => Fail::Refused,
            e @ (Error::Unpack(_) | Error::Io(_)) => Fail::Other(e.to_string()),
        }
    }
}

/// Where the row is.
#[derive(Clone, Debug, Default)]
pub enum Step {
    /// Not looked yet (no Phoenix found so far).
    #[default]
    Unchecked,
    Checking,
    /// Nothing running.
    Idle,
    Downloading {
        done: u64,
        total: u64,
        /// Window time of the first byte of this run and the bytes there were then (a resumed
        /// download starts above zero), for the speed.
        started: Option<(f64, u64)>,
    },
    Unpacking,
    Failed(Fail),
}

/// The row's state, kept by the window.
#[derive(Default)]
pub struct State {
    pub step: Step,
    pub found: Option<Box<Found>>,
    /// Why the last removal failed.
    pub remove_error: Option<String>,
    /// Look again at the next frame (a build was downloaded or removed).
    pub stale: bool,
    cancel: Arc<AtomicBool>,
}

pub(crate) fn signatures_dir() -> PathBuf {
    signatures()
}

fn signatures() -> PathBuf {
    phoecord_loader::signatures::default_dir(phoecord_core::portable::local_app_data())
        .unwrap_or_default()
}

/// A made-up newest build for `--dry-run`.
fn dry_distro() -> Distro {
    Distro {
        version: "2.0.101321".into(),
        url: "https://stable.dl2.discordapp.net/full.distro".into(),
        sha256: "0".repeat(64),
        size: 230 << 20,
    }
}

impl State {
    /// Something runs that must not be started twice.
    pub fn busy(&self) -> bool {
        matches!(
            self.step,
            Step::Checking | Step::Downloading { .. } | Step::Unpacking
        )
    }

    /// Looks again when nothing was looked at yet, the release changed or a change was made.
    pub fn refresh(&mut self, backend: &Backend, phoenix: &Client, release: PhoenixRelease) {
        let current = self.found.as_ref().is_some_and(|f| f.release == release);
        if self.busy() || (current && !self.stale && !matches!(self.step, Step::Unchecked)) {
            return;
        }
        self.stale = false;
        self.step = match &self.step {
            Step::Failed(f) if current => Step::Failed(f.clone()),
            _ => Step::Checking,
        };
        let mode = backend.mode.clone();
        let client = phoenix.clone();
        backend.spawn_job("discord-build-check", move || {
            let dry = mode.is_dry();
            // Discord publishes Phoenix for Windows, Linux and macOS (`platform=osx`, arm64 and
            // x64); elsewhere there is nothing to read.
            let latest = if dry || !cfg!(any(windows, target_os = "linux", target_os = "macos")) {
                Ok(dry_distro())
            } else {
                discord_build::latest(&HttpRange, rules::channel(release))
                    .map_err(|e| format!("{e:#}"))
            };
            let installed = client.version.as_deref().map(|v| (client.exe.as_path(), v));
            let builds = rules::builds_of(release, installed, &client.root);
            let (data, signatures) = (mode.paths().data, signatures());
            let pick = rules::pick(&builds, |b| {
                dry || rules::cached_check(&data, &signatures, b, |exe| {
                    rules::passes_check(exe, &signatures)
                })
            });
            let beside = discord_build::beside_builds(&client.root);
            let here = installed.map(|(exe, v)| (v.to_string(), exe.to_path_buf()));
            let gate_only = here
                .iter()
                .chain(&beside)
                .filter(|(_, exe)| {
                    !dry && phoecord_installer::phoenix::gate_only::unchecked_build(
                        exe,
                        Some(&signatures),
                    )
                    .is_some()
                })
                .map(|(v, _)| v.clone())
                .collect();
            Some(Msg::DiscordBuild(Event::Found(Box::new(Found {
                release,
                latest,
                here: builds.into_iter().map(|b| b.version).collect(),
                pick,
                beside,
                gate_only,
            }))))
        });
    }

    /// Downloads the newest build of `release` beside the installed Phoenix: nothing is replaced.
    pub fn update(&mut self, backend: &Backend, phoenix: &Client, release: PhoenixRelease) {
        if self.busy() {
            return;
        }
        let Some(distro) = self.found.as_ref().and_then(|f| f.newer()).cloned() else {
            return;
        };
        self.cancel = Arc::new(AtomicBool::new(false));
        self.step = Step::Downloading {
            done: 0,
            total: distro.size,
            started: None,
        };
        let cancel = self.cancel.clone();
        let mode = backend.mode.clone();
        let client = phoenix.clone();
        let b = backend.clone();
        backend.spawn_job("discord-build-download", move || {
            let mut report = |p: Progress| b.send(Msg::DiscordBuild(Event::Progress(p)));
            let r = if mode.is_dry() {
                simulate(&distro, &cancel, &mut report)
            } else {
                let installed = client.version.as_deref().map(|v| (client.exe.as_path(), v));
                rules::update(
                    &HttpRange,
                    release,
                    &mode.paths().data,
                    &client.root,
                    installed,
                    &cancel,
                    RETRY_WAIT,
                    &mut report,
                )
                .map_err(|e| match e.downcast::<Error>() {
                    Ok(e) => Fail::from(e),
                    Err(e) => Fail::Other(format!("{e:#}")),
                })
            };
            Some(Msg::DiscordBuild(Event::Updated(r)))
        });
    }

    /// Installs the newest build of `release` on a PC without Phoenix, into Discord's own
    /// folder, with shortcuts through PhoeCord.
    pub fn install(&mut self, backend: &Backend, release: PhoenixRelease) {
        if self.busy() {
            return;
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.step = Step::Downloading {
            done: 0,
            total: 0,
            started: None,
        };
        let cancel = self.cancel.clone();
        let mode = backend.mode.clone();
        let b = backend.clone();
        backend.spawn_job("discord-phoenix-install", move || {
            let mut report = |p: Progress| b.send(Msg::DiscordBuild(Event::Progress(p)));
            let r = if mode.is_dry() {
                simulate(&dry_distro(), &cancel, &mut report).map(|_| dry_distro().version)
            } else {
                install_phoenix(&mode, release, &cancel, &mut report)
            };
            Some(Msg::DiscordBuild(Event::Installed(r)))
        });
    }

    /// Removes the build `version` kept beside `app`.
    pub fn remove_beside(&self, backend: &Backend, app: PathBuf, version: String) {
        backend.spawn_job("discord-build-remove", move || {
            let error = discord_build::remove_beside(&app, &version)
                .err()
                .map(|e| format!("{e:#}"));
            Some(Msg::DiscordBuild(Event::Removed(error)))
        });
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Fold a job's event in; returns the version just downloaded, for a toast.
    pub fn handle(&mut self, e: Event, now: f64) -> Option<String> {
        match e {
            Event::Found(found) => {
                self.found = Some(found);
                if matches!(self.step, Step::Checking | Step::Unchecked) {
                    self.step = Step::Idle;
                }
            }
            Event::Progress(Progress::Downloading { done, total }) => {
                if let Step::Downloading { started, .. } = &self.step {
                    let started = started.or(Some((now, done)));
                    self.step = Step::Downloading {
                        done,
                        total,
                        started,
                    };
                }
            }
            Event::Progress(Progress::Unpacking) => self.step = Step::Unpacking,
            Event::Updated(Ok(update)) => {
                self.step = Step::Idle;
                self.stale = true;
                if let Update::Downloaded(version) = update {
                    return Some(version);
                }
            }
            Event::Installed(Ok(version)) => {
                self.step = Step::Idle;
                self.stale = true;
                return Some(version);
            }
            Event::Updated(Err(Fail::Cancelled)) | Event::Installed(Err(Fail::Cancelled)) => {
                self.step = Step::Idle;
            }
            Event::Updated(Err(f)) | Event::Installed(Err(f)) => self.step = Step::Failed(f),
            Event::Removed(error) => {
                self.remove_error = error;
                self.stale = true;
            }
        }
        None
    }
}

fn install_phoenix(
    mode: &crate::backend::Mode,
    release: PhoenixRelease,
    cancel: &AtomicBool,
    report: &mut dyn FnMut(Progress),
) -> Result<String, Fail> {
    let local = if cfg!(windows) {
        phoecord_core::portable::phoenix_local_app_data().map(PathBuf::from)
    } else {
        dirs::data_local_dir()
    }
    .ok_or_else(|| {
        Fail::Other("the data folder is not set (LOCALAPPDATA, XDG_DATA_HOME)".into())
    })?;
    let app = phoecord_installer::discover::own_phoenix_dir(&local);
    install_phoenix_in(&HttpRange, mode, &app, release, cancel, report)
}

fn install_phoenix_in(
    http: &dyn discord_build::Http,
    mode: &crate::backend::Mode,
    app: &Path,
    release: PhoenixRelease,
    cancel: &AtomicBool,
    report: &mut dyn FnMut(Progress),
) -> Result<String, Fail> {
    let other = |e: anyhow::Error| match e.downcast::<Error>() {
        Ok(e) => Fail::from(e),
        Err(e) => Fail::Other(format!("{e:#}")),
    };
    let version = match discord_build::client(app) {
        // An install that stopped after its files were in place (`config.toml` with a typo in it, a
        // shortcut that was refused) goes on from there.
        Some(exe) => rules::version_of(&exe).unwrap_or_else(|| release.name().to_string()),
        None => rules::install_fresh(
            http,
            release,
            &mode.paths().data,
            app,
            cancel,
            RETRY_WAIT,
            report,
        )
        .map_err(other)?,
    };
    // PhoeCord's own install is no longer found by itself (the early-access Phoenix in
    // `Discord\phoenix-*` is the default): list it among the config's clients, as the CLI does.
    let config = mode.paths().config;
    let mut cfg = phoecord_proxy::config::Config::load_or_init(&config).map_err(other)?;
    if phoecord_installer::early_access::list_phoecord_install(app, &mut cfg.clients) {
        cfg.save(&config).map_err(other)?;
    }
    let env = mode.env().map_err(other)?;
    if cfg!(windows) || mode.is_dry() {
        let desktop = phoecord_installer::early_access::desktop_dir_if_enabled(&cfg.extra);
        rules::create_shortcuts(&env, mode.system().as_ref(), desktop.as_deref()).map_err(other)?;
    } else {
        // Linux: the `.desktop` entries for every Phoenix found, ours included.
        let clients = phoecord_installer::discover::discover_with(&cfg.clients);
        phoecord_installer::early_access::linux_shortcuts(&env, &clients).map_err(other)?;
    }
    Ok(version)
}

/// `--dry-run`: progress over about three seconds, nothing written and nothing downloaded.
fn simulate(
    distro: &Distro,
    cancel: &AtomicBool,
    report: &mut dyn FnMut(Progress),
) -> Result<Update, Fail> {
    let steps = 60;
    for i in 1..=steps {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(50));
        report(Progress::Downloading {
            done: distro.size * i / steps,
            total: distro.size,
        });
    }
    report(Progress::Unpacking);
    std::thread::sleep(Duration::from_millis(700));
    Ok(Update::Downloaded(distro.version.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(here: &[&str]) -> Found {
        Found {
            release: PhoenixRelease::Stable,
            latest: Ok(dry_distro()),
            here: here.iter().map(|v| v.to_string()).collect(),
            pick: None,
            beside: Vec::new(),
            gate_only: Vec::new(),
        }
    }

    #[test]
    fn a_phoenix_install_that_stopped_after_its_files_goes_on() {
        struct Offline;
        impl discord_build::Http for Offline {
            fn get(&self, _: &str, _: u64) -> anyhow::Result<Vec<u8>> {
                anyhow::bail!("offline")
            }
            fn range(&self, _: &str, _: u64, _: u64) -> anyhow::Result<Vec<u8>> {
                anyhow::bail!("offline")
            }
        }
        let t = tempfile::tempdir().unwrap();
        let mode = crate::backend::Mode {
            sandbox: Some(t.path().to_path_buf()),
            ..Default::default()
        };
        // The files are there, and `config.toml` could not be read the first time.
        let app = t.path().join("app");
        let exe = if cfg!(target_os = "linux") {
            app.join(discord_build::LINUX_CLIENT)
        } else {
            app.join("Discord.exe")
        };
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"exe").unwrap();
        let config = mode.paths().config;
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        std::fs::write(&config, "clients = [").unwrap();
        let run = || {
            install_phoenix_in(
                &Offline,
                &mode,
                &app,
                PhoenixRelease::Stable,
                &AtomicBool::new(false),
                &mut |_| {},
            )
        };
        assert!(matches!(run(), Err(Fail::Other(_))));
        std::fs::write(&config, "").unwrap();
        assert!(run().is_ok(), "{:?}", run());
        let cfg = phoecord_proxy::config::Config::load(&config).unwrap();
        assert_eq!(cfg.clients, std::slice::from_ref(&app));
    }

    /// Whether PhoeCord has a signature table for `version` (2.4.30): a build without one starts
    /// gate-only (`[phoenix] gate_only = "auto"`).
    fn has_table(version: &str) -> bool {
        // Signature tables are for Windows builds; elsewhere no build is "gate-only".
        if !cfg!(windows) {
            return true;
        }
        static SET: std::sync::OnceLock<phoecord_loader::signatures::SignatureSet> =
            std::sync::OnceLock::new();
        let set = SET.get_or_init(|| {
            phoecord_loader::signatures::SignatureSet::parse(phoecord_loader::signatures::BUILTIN)
                .unwrap_or_default()
        });
        set.builds().any(|(key, count)| {
            count > 0
                && key
                    .split('+')
                    .next()
                    .is_some_and(|k| discord_build::same_build(k, version))
        })
    }

    /// The build `signatures/discord.json` lists (the loader warns against it, the build watch
    /// moves it) must have a table at all.
    #[test]
    fn the_listed_build_has_a_signature_table() {
        let m = phoecord_loader::supported::Manifest::builtin();
        assert!(!m.desktop.is_empty());
        for v in m.desktop.values() {
            assert!(has_table(v), "no table for the listed build {v}");
        }
    }

    #[test]
    fn an_update_is_offered_only_for_a_build_not_here() {
        assert!(found(&["2.0.101300"]).newer().is_some());
        assert!(found(&["2.0.101321.0"]).newer().is_none());
        let mut f = found(&[]);
        f.latest = Err("offline".into());
        assert!(f.newer().is_none());
    }

    #[test]
    fn a_download_ends_with_a_rescan_a_failure_or_idle() {
        let mut s = State::default();
        let downloading = || Step::Downloading {
            done: 0,
            total: 100,
            started: None,
        };
        s.step = downloading();
        s.handle(
            Event::Progress(Progress::Downloading {
                done: 40,
                total: 100,
            }),
            5.0,
        );
        assert!(matches!(
            s.step,
            Step::Downloading {
                done: 40,
                started: Some((5.0, 40)),
                ..
            }
        ));
        s.handle(Event::Updated(Err(Fail::Cancelled)), 6.0);
        assert!(matches!(s.step, Step::Idle));
        s.step = downloading();
        s.handle(Event::Updated(Err(Fail::Hash)), 7.0);
        assert!(matches!(s.step, Step::Failed(Fail::Hash)));
        s.step = downloading();
        let v = s.handle(Event::Updated(Ok(Update::Downloaded("2.0.1".into()))), 8.0);
        assert_eq!(v.as_deref(), Some("2.0.1"));
        assert!(s.stale && !s.busy());
    }
}
