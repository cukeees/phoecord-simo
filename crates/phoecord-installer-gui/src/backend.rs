//! Everything the window does to the machine, run off the UI thread. All of it goes through
//! `phoecord-installer` (the same functions `phoecord setup` / `uninstall` call); this module only
//! adds threads, progress messages and a sandbox for dry runs.

use anyhow::{Context as _, Result, bail};
use phoecord_installer::Channel;
use phoecord_installer::discover::{Client, Source};
use phoecord_installer::install::{Phase, PhaseState};
use phoecord_installer::launch::Occupant;
use phoecord_installer::log::{InstallLog, Step};
use phoecord_installer::shortcut::Target;
use phoecord_installer::system::{Env, Os, RealSystem, System};
use phoecord_installer::uninstall::UninstallReport;
use phoecord_proxy::config::{Config, Paths};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

/// How the window was started.
#[derive(Clone, Debug, Default)]
pub struct Mode {
    /// `--dry-run`: every folder lives under `sandbox`, and the trust store, registry, launchd
    /// and systemd are simulated. Nothing outside `sandbox` changes.
    pub sandbox: Option<PathBuf>,
    /// `--demo`: show two made-up Discord installs (with `--dry-run`, for screenshots).
    pub demo: bool,
    /// `--demo-empty`: like `--demo`, but no Discord is found (the empty state, for screenshots).
    pub demo_empty: bool,
    /// `--open <path>`: offer this plugin package for install on start (a file or folder
    /// association can use it too).
    pub open: Option<PathBuf>,
}

impl Mode {
    pub fn from_args(args: &[String]) -> Mode {
        let has = |f: &str| args.iter().any(|a| a == f);
        let sandbox = has("--dry-run").then(|| {
            std::env::var_os("PHOECORD_GUI_SANDBOX")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("phoecord-gui-dry-run"))
        });
        let open = args
            .iter()
            .position(|a| a == "--open")
            .and_then(|i| args.get(i + 1))
            .map(PathBuf::from);
        Mode {
            demo: (has("--demo") || has("--demo-empty")) && sandbox.is_some(),
            demo_empty: has("--demo-empty") && sandbox.is_some(),
            sandbox,
            open,
        }
    }

    pub fn is_dry(&self) -> bool {
        self.sandbox.is_some()
    }

    /// Portable mode (`portable.txt` beside the exe, `phoecord_core::portable`). Never in a dry
    /// run: its sandbox is its own set of folders.
    pub fn portable(&self) -> bool {
        !self.is_dry() && phoecord_core::portable::current().is_some()
    }

    /// Config and data paths: the real ones, or inside the sandbox.
    pub fn paths(&self) -> Paths {
        match &self.sandbox {
            Some(s) => Paths {
                config: s.join("config/phoecord/config.toml"),
                data: s.join("data/phoecord"),
            },
            None => Paths::resolve(),
        }
    }

    /// Where the installer works. `proxy_exe` is the `phoecord` binary next to this window's
    /// binary (autostart and the shortcut run it), not the window itself.
    pub fn env(&self) -> Result<Env> {
        let mut env = match &self.sandbox {
            Some(s) => Env {
                os: Os::current(),
                data_dir: self.paths().data,
                home: s.join("home"),
                config_home: s.join("config"),
                proxy_exe: PathBuf::new(),
                start_menu: s.join("start-menu"),
                applications_dir: s.join("applications"),
                portable: false,
            },
            None => Env::system()?,
        };
        env.proxy_exe = proxy_exe();
        Ok(env)
    }

    /// Stands for the Flow driver in a dry run, where nothing real is installed.
    fn flow_sandbox(&self) -> Option<PathBuf> {
        self.sandbox.as_ref().map(|s| s.join("flow-driver.txt"))
    }

    /// The installed Flow service's version.
    pub fn flow_driver(&self) -> Option<String> {
        match self.flow_sandbox() {
            Some(f) => std::fs::read_to_string(f).ok(),
            None => phoecord_installer::flow::installed(),
        }
    }

    pub fn system(&self) -> Box<dyn System> {
        match &self.sandbox {
            Some(s) => Box::new(DrySystem {
                store: s.join("trust-store.txt"),
            }),
            None => Box::new(RealSystem),
        }
    }

    pub fn clients(&self) -> Vec<Client> {
        if self.demo_empty {
            return Vec::new();
        }
        if self.demo {
            return demo_clients();
        }
        let extra = Config::load(&self.paths().config)
            .map(|c| c.clients)
            .unwrap_or_default();
        phoecord_installer::discover::discover_with(&extra)
    }
}

/// The `phoecord` binary: `PHOECORD_BIN`, else next to this executable.
pub fn proxy_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("PHOECORD_BIN") {
        return PathBuf::from(p);
    }
    let name = format!("phoecord{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(&name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

fn demo_clients() -> Vec<Client> {
    let c = |channel, version: &str, root: &str| Client {
        channel,
        source: Source::Native,
        root: PathBuf::from(root),
        exe: PathBuf::from(root).join("Discord"),
        version: Some(version.into()),
    };
    vec![
        c(Channel::Stable, "1.0.9172", "/demo/Discord"),
        c(Channel::Canary, "1.0.1355", "/demo/Discord Canary"),
        c(Channel::Phoenix, "0.1.0.2208", "/demo/DiscordPhoenix/app"),
    ]
}

/// Simulated trust store and services for `--dry-run`: the trusted fingerprint lives in a file in
/// the sandbox, everything else succeeds without doing anything.
struct DrySystem {
    store: PathBuf,
}

impl System for DrySystem {
    fn trust_ca(&self, ca_pem: &Path) -> Result<()> {
        std::thread::sleep(Duration::from_millis(700)); // what a system prompt costs, roughly
        let fp = phoecord_proxy::trust::fingerprint(ca_pem)?;
        std::fs::write(&self.store, fp)?;
        Ok(())
    }
    fn untrust_ca(&self) -> Result<()> {
        let _ = std::fs::remove_file(&self.store);
        Ok(())
    }
    fn is_trusted(&self, ca_pem: &Path) -> Result<bool> {
        let fp = phoecord_proxy::trust::fingerprint(ca_pem)?;
        Ok(std::fs::read_to_string(&self.store).is_ok_and(|s| s.trim() == fp))
    }
    fn run_key_set(&self, _: &str, _: &str) -> Result<()> {
        Ok(())
    }
    fn run_key_delete(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn run_key_list(&self) -> Result<Vec<(String, String)>> {
        Ok(Vec::new())
    }
    fn startup_approved_list(&self) -> Result<Vec<(String, Vec<u8>)>> {
        Ok(Vec::new())
    }
    fn startup_approved_set(&self, _: &str, _: &[u8]) -> Result<()> {
        Ok(())
    }
    fn startup_approved_delete(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn launchctl_load(&self, _: &Path) -> Result<()> {
        Ok(())
    }
    fn launchctl_unload(&self, _: &Path) -> Result<()> {
        Ok(())
    }
    fn systemd_enable(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn systemd_disable(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn systemd_restart(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn stop_proxies(&self, _: &[PathBuf]) -> Result<Vec<u32>> {
        Ok(Vec::new())
    }
    fn shortcut_create(&self, lnk: &Path, _: &Path, _: &str, _: &str) -> Result<()> {
        std::fs::write(lnk, b"dry-run shortcut")?;
        Ok(())
    }
    fn shortcut_brand(&self, _: &Path, _: Option<&Path>, _: &str) -> Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proxy {
    Running(String),
    Stopped,
    /// Another program holds the port.
    PortTaken,
}

/// One Discord install and what PhoeCord has done for it.
#[derive(Clone, Debug)]
pub struct ClientStatus {
    pub client: Client,
    /// The PhoeCord shortcut for this channel exists (always true on macOS, which has none).
    pub shortcut: bool,
    /// A Phoenix build PhoeCord has no hooks for (no signature table and the structural locators
    /// do not find the core targets): it starts gate-only, with no plugins.
    pub gate_only: bool,
}

/// [`ClientStatus::gate_only`] of `client`, worked out once per build (reading the exe takes
/// seconds the first time), not for a missing file or in a dry run.
fn gate_only_build(client: &Client, dry: bool) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    type Seen = Mutex<HashMap<(PathBuf, Option<String>), bool>>;
    static SEEN: OnceLock<Seen> = OnceLock::new();
    if dry || client.channel != Channel::Phoenix || !client.exe.is_file() {
        return false;
    }
    let key = (client.exe.clone(), client.version.clone());
    let seen = SEEN.get_or_init(Mutex::default);
    if let Some(v) = seen.lock().ok().and_then(|m| m.get(&key).copied()) {
        return v;
    }
    let dir = crate::discord_build::signatures_dir();
    let v =
        phoecord_installer::phoenix::gate_only::unchecked_build(&client.exe, Some(&dir)).is_some();
    if let Ok(mut m) = seen.lock() {
        m.insert(key, v);
    }
    v
}

/// The card the user picked: one exact install, not a channel (two Phoenix installs share one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    pub channel: Channel,
    pub root: PathBuf,
}

impl Pick {
    pub fn of(c: &Client) -> Pick {
        Pick {
            channel: c.channel,
            root: c.root.clone(),
        }
    }
}

/// What the window shows; refreshed every few seconds and after every job.
#[derive(Clone, Debug)]
pub struct Status {
    pub clients: Vec<ClientStatus>,
    /// The CA was trusted by an install (the log says so).
    pub installed: bool,
    /// `Some(false)`: installed, but the CA in the data folder is not trusted now (Repair).
    pub trusted: Option<bool>,
    pub proxy: Proxy,
    pub listen: String,
    pub proxy_exe: PathBuf,
    pub proxy_exe_found: bool,
    /// PhoeCord's Run value that opens Discord at sign-in is in place (Windows).
    pub discord_autostart: bool,
    /// Portable mode: nothing is installed on the PC, so every listed client is ready to open
    /// and there is nothing to repair or remove.
    pub portable: bool,
    /// macOS hides Discord's data folder from this program, so a Phoenix in it is not listed.
    pub phoenix_blocked: bool,
    /// The version of the installed Flow service (Windows, `phoecord_installer::flow`).
    pub flow_driver: Option<String>,
}

impl Status {
    pub fn client(&self, ch: Channel) -> Option<&ClientStatus> {
        self.clients.iter().find(|c| c.client.channel == ch)
    }

    /// The card a pick stands for (its own folder, not the first of its channel).
    pub fn client_of(&self, p: &Pick) -> Option<&ClientStatus> {
        self.clients
            .iter()
            .find(|c| c.client.channel == p.channel && c.client.root == p.root)
    }

    /// PhoeCord is set up for exactly this card: its own shortcut exists.
    pub fn is_client_on(&self, c: &ClientStatus) -> bool {
        self.portable || (self.installed && c.shortcut)
    }

    /// [`Status::is_client_on`] of a pick.
    pub fn is_pick_on(&self, p: &Pick) -> bool {
        self.client_of(p).is_some_and(|c| self.is_client_on(c))
    }

    /// What the install makes a shortcut for when `p` is picked: its channel, and its folder when
    /// it is not the first install of that channel.
    pub fn target_of(&self, p: &Pick) -> Option<Target> {
        let listed: Vec<Client> = self.clients.iter().map(|c| c.client.clone()).collect();
        self.client_of(p).map(|c| Target::of(&listed, &c.client))
    }

    pub fn needs_repair(&self) -> bool {
        !self.portable && self.installed && self.trusted == Some(false)
    }
}

pub fn read_status(mode: &Mode) -> Status {
    let paths = mode.paths();
    let listen = Config::load(&paths.config)
        .map(|c| c.listen)
        .unwrap_or_else(|_| Config::default().listen);
    let proxy = match phoecord_installer::launch::probe_proxy(&listen) {
        Occupant::PhoeCord(v) => Proxy::Running(v),
        Occupant::Nobody => Proxy::Stopped,
        Occupant::Other => Proxy::PortTaken,
    };
    let env = mode.env().ok();
    let log = InstallLog::in_dir(&paths.data).read().unwrap_or_default();
    let portable = mode.portable();
    let installed = portable || log.iter().any(|e| matches!(e.step, Step::CaTrusted { .. }));
    let trusted = match (&env, installed) {
        // Portable mode never asks the PC's trust store (the launcher trusts the CA per session).
        _ if portable => None,
        (Some(env), true) => {
            let pem = env.data_dir.join("ca.pem");
            let sys = mode.system();
            Some(!phoecord_installer::ca::is_untrusted(sys.as_ref(), &pem))
        }
        _ => None,
    };
    let listed = mode.clients();
    let mut clients: Vec<ClientStatus> = listed
        .iter()
        .map(|client| {
            let shortcut = match &env {
                // This very install's shortcut, never another install of the same channel's.
                Some(env) => phoecord_installer::shortcut::is_set_up(env, &listed, client)
                    .unwrap_or(installed),
                None => false,
            };
            ClientStatus {
                client: client.clone(),
                shortcut,
                gate_only: gate_only_build(client, mode.is_dry()),
            }
        })
        .collect();
    clients.sort_by_key(|c| channel_rank(c.client.channel));
    let phoenix_blocked = cfg!(target_os = "macos")
        && !mode.is_dry()
        && !clients.iter().any(|c| c.client.channel == Channel::Phoenix)
        && phoecord_installer::discover::mac_phoenix_blocked();
    let proxy_exe = proxy_exe();
    Status {
        clients,
        installed,
        trusted,
        proxy,
        listen,
        proxy_exe_found: mode.is_dry() || proxy_exe.is_file(),
        proxy_exe,
        // Off too when the user switched PhoeCord's entry off in Task Manager (StartupApproved).
        discord_autostart: !portable
            && log
                .iter()
                .any(|e| matches!(e.step, Step::DiscordRunKey { .. }))
            && !env.as_ref().is_some_and(|env| {
                phoecord_installer::discord_autostart::disabled_in_task_manager(
                    env,
                    mode.system().as_ref(),
                )
            }),
        portable,
        phoenix_blocked,
        flow_driver: mode.flow_driver(),
    }
}

pub fn channel_rank(c: Channel) -> u8 {
    match c {
        Channel::Stable => 0,
        Channel::Ptb => 1,
        Channel::Canary => 2,
        Channel::Phoenix => 3,
    }
}

// ---------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------

/// What a job reports back to the window.
#[derive(Debug)]
pub enum Msg {
    Status(Box<Status>),
    /// `None` phase: preparing the config (before the first [`Phase`]).
    Install(Phase, PhaseState),
    InstallDone(Result<(), String>),
    UninstallDone(Result<Box<UninstallReport>, String>),
    /// [`Backend::set_discord_autostart`] finished.
    DiscordAutostart(Result<(), String>),
    Launched(Result<(), Box<LaunchFailure>>),
    Plugin(crate::packages::Msg),
    /// PhoeCord's own update (`crate::update`).
    Update(crate::update::Note),
    /// The "Check for updates" button finished.
    UpdateChecked(crate::update::CheckState),
    /// The supported Discord build (`crate::discord_build`).
    DiscordBuild(crate::discord_build::Event),
    /// "Collect logs" finished: the zip, or why there is none.
    LogsCollected(Result<std::path::PathBuf, String>),
    /// The Flow driver is being installed or removed (`tabs/bypass.rs`).
    FlowDriver(FlowEvent),
}

/// How the job on the Flow driver goes.
#[derive(Debug)]
pub enum FlowEvent {
    /// 0 to 100.
    Progress(u8),
    /// The size of the download in bytes, when it is known.
    Size(Option<u64>),
    /// How it went, and the version installed now.
    Installed(Result<(), crate::bypass::Failure>, Option<String>),
    Removed(Result<(), String>, Option<String>),
}

/// The window's handle on background work. Every job is a thread that ends by sending a message
/// and asking for a repaint; a status poller runs for the life of the window.
#[derive(Clone)]
pub struct Backend {
    pub mode: Mode,
    tx: Sender<Msg>,
    poke: Sender<()>,
    ctx: eframe::egui::Context,
}

impl Backend {
    pub fn start(mode: Mode, ctx: eframe::egui::Context) -> (Backend, Receiver<Msg>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (poke, poked) = std::sync::mpsc::channel::<()>();
        {
            let (tx, mode, ctx) = (tx.clone(), mode.clone(), ctx.clone());
            std::thread::Builder::new()
                .name("status".into())
                .spawn(move || {
                    loop {
                        if tx.send(Msg::Status(Box::new(read_status(&mode)))).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                        match poked.recv_timeout(Duration::from_secs(3)) {
                            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            Err(_) => return,
                        }
                        // Several pokes in a row: one refresh.
                        while poked.try_recv().is_ok() {}
                    }
                })
                .expect("cannot start a thread");
        }
        (
            Backend {
                mode,
                tx,
                poke,
                ctx,
            },
            rx,
        )
    }

    pub fn ctx_clone(&self) -> eframe::egui::Context {
        self.ctx.clone()
    }

    /// Run `job` on its own thread and send what it returns.
    pub fn spawn_job(&self, name: &str, job: impl FnOnce() -> Option<Msg> + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let _ = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if let Some(m) = job() {
                    let _ = tx.send(m);
                    ctx.request_repaint();
                }
            });
    }

    /// Read the status again now.
    pub fn refresh(&self) {
        let _ = self.poke.send(());
    }

    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }

    pub(crate) fn spawn(&self, name: &str, f: impl FnOnce(&Backend) + Send + 'static) {
        let me = self.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                f(&me);
                me.refresh();
            })
            .expect("cannot start a thread");
    }

    /// Install (or repair) PhoeCord, with a shortcut for `target` (one exact install).
    pub fn install(&self, target: Option<Target>) {
        self.spawn("install", move |b| {
            let r = (|| -> Result<()> {
                let paths = b.mode.paths();
                Config::load_or_init(&paths.config)?;
                let env = b.mode.env()?;
                if !b.mode.is_dry() && !env.proxy_exe.is_file() {
                    bail!("missing-binary");
                }
                let sys = b.mode.system();
                phoecord_installer::install::install_target_with_progress(
                    &env,
                    sys.as_ref(),
                    target.as_ref(),
                    &mut |p, s| b.send(Msg::Install(p, s)),
                )?;
                Ok(())
            })();
            b.send(Msg::InstallDone(r.map_err(|e| format!("{e:#}"))));
        });
    }

    /// Turn "open Discord with PhoeCord at sign-in" on (for `target`) or off, and say how it went.
    pub fn set_discord_autostart(&self, on: bool, target: Option<Target>) {
        self.spawn("discord-autostart", move |b| {
            let r = (|| -> Result<()> {
                use phoecord_installer::discord_autostart as da;
                let env = b.mode.env()?;
                let sys = b.mode.system();
                std::fs::create_dir_all(&env.data_dir)?;
                let log = InstallLog::in_dir(&env.data_dir);
                if on {
                    da::set_opted_out(&env, false)?;
                    if let Some(t) = &target {
                        // The user asked for it just now: no "disabled" state is carried over.
                        da::enable_explicit(&env, sys.as_ref(), &log, t)?;
                    }
                    Ok(())
                } else {
                    da::disable(&env, sys.as_ref(), &log)
                }
            })();
            b.send(Msg::DiscordAutostart(r.map_err(|e| format!("{e:#}"))));
        });
    }

    /// Ask how big the Flow download is ([`FlowEvent::Size`]).
    pub fn flow_size(&self) {
        let dry = self.mode.is_dry();
        self.spawn_job("flow-size", move || {
            let size = if dry {
                Some(2_100_000)
            } else {
                phoecord_installer::flow::package_size()
            };
            Some(Msg::FlowDriver(FlowEvent::Size(size)))
        });
    }

    /// Download and install Flow: one administrator question, then [`FlowEvent`]s.
    pub fn flow_install(&self) {
        self.spawn("flow-install", move |b| {
            let progress = |p: u8| b.send(Msg::FlowDriver(FlowEvent::Progress(p)));
            let r = match b.mode.flow_sandbox() {
                Some(f) => {
                    for p in (0..=100).step_by(5) {
                        progress(p);
                        std::thread::sleep(Duration::from_millis(150));
                    }
                    std::fs::write(f, "0.0.0").map_err(Into::into)
                }
                None => phoecord_installer::flow::install(&progress),
            };
            b.send(Msg::FlowDriver(FlowEvent::Installed(
                r.map_err(|e| crate::bypass::install_failure(&e)),
                b.mode.flow_driver(),
            )));
        });
    }

    /// Take the Flow service, its driver and its folder off this PC.
    pub fn flow_remove(&self) {
        self.spawn("flow-remove", move |b| {
            let r = match b.mode.flow_sandbox() {
                Some(f) => std::fs::remove_file(f).map_err(Into::into),
                None => phoecord_installer::flow::uninstall(),
            };
            b.send(Msg::FlowDriver(FlowEvent::Removed(
                r.map_err(|e| format!("{e:#}")),
                b.mode.flow_driver(),
            )));
        });
    }

    pub fn uninstall(&self) {
        self.spawn("uninstall", move |b| {
            let r = (|| -> Result<UninstallReport> {
                let env = b.mode.env()?;
                if env.skip_host_write("uninstall (nothing was installed on this PC)") {
                    anyhow::bail!(
                        "portable mode: nothing was installed on this PC; delete the PhoeCord Portable folder to remove it"
                    );
                }
                let sys = b.mode.system();
                phoecord_installer::uninstall::uninstall_all(&env, sys.as_ref())
            })();
            b.send(Msg::UninstallDone(
                r.map(Box::new).map_err(|e| format!("{e:#}")),
            ));
        });
    }

    /// Start `channel` through PhoeCord (`phoecord launch --channel <c>`, detached) and watch the
    /// first seconds: [`Msg::Launched`] carries what `phoecord` said if it stopped.
    pub fn launch(&self, channel: Channel, client: Option<PathBuf>) {
        self.launch_client(channel, client, None);
    }

    /// [`Backend::launch`] of one Phoenix build (2.4.30): `installed` or a version kept beside it
    /// (`phoecord launch --build`); `None` leaves `[phoenix] build` to choose.
    pub fn launch_build(&self, channel: Channel, build: Option<String>) {
        self.launch_client(channel, None, build);
    }

    /// [`Backend::launch`] of the install in folder `client` (`--client`), `None` for the first.
    pub fn launch_client(&self, channel: Channel, client: Option<PathBuf>, build: Option<String>) {
        self.spawn("launch", move |b| {
            let r = if b.mode.is_dry() {
                Ok(())
            } else {
                start_client(
                    &b.mode.paths(),
                    &proxy_exe(),
                    channel,
                    client.as_deref(),
                    build.as_deref(),
                )
                .map_err(Box::new)
            };
            b.send(Msg::Launched(r));
        });
    }

    pub fn plugin_job(
        &self,
        name: &str,
        f: impl FnOnce() -> crate::packages::Msg + Send + 'static,
    ) {
        self.spawn(name, move |b| b.send(Msg::Plugin(f())));
    }
}

/// Why "Open Discord" failed.
#[derive(Debug)]
pub struct LaunchFailure {
    /// The last lines `phoecord launch` wrote (already localized by it), or why it could not start.
    /// Empty: it stopped without a word.
    pub said: String,
    /// Its whole output, when it got that far.
    pub log: Option<PathBuf>,
}

/// How long the window watches `phoecord launch` at most before calling the start a success.
const LAUNCH_WATCH: Duration = Duration::from_secs(8);
/// Once the proxy answers, this long alive is enough.
const LAUNCH_SETTLE: Duration = Duration::from_secs(2);
/// Once `launch` has already exited cleanly (so there is nothing left to watch but the proxy),
/// this long without it answering is a failure: shorter than [`LAUNCH_WATCH`], since by then the
/// hidden process it handed off to (`detach::relaunch_hidden`) has had the usual antivirus- or
/// disk-caused first-run delay to get there, and no longer.
const EXIT_GRACE: Duration = Duration::from_secs(3);
/// Lines of `launch.log` shown in the window.
const LAUNCH_TAIL_LINES: usize = 4;

/// Run `exe launch --channel <c>` with no console window, its output in `<data>/launch.log`, and
/// watch it until the proxy answers or [`LAUNCH_WATCH`] passes. A `launch` that exits on its own is a
/// failure, unless it only handed the client to a proxy that already runs (it exits 0 then), or it
/// started Phoenix in-process, with no proxy at all (2.2.8; it exits 0 then too).
///
/// Started from this window (no console of its own), `launch` itself re-execs hidden and exits at
/// once (`detach::relaunch_hidden`), writing nothing to `log` either way: the real work, and
/// whatever it has to say, is the hidden copy's. For every channel but Phoenix that leaves a few
/// hundred milliseconds in which the exit is already seen but the proxy is not up yet, which this
/// loop used to call a silent failure on the spot. It instead keeps watching for the proxy the same
/// way it would a `launch` that stayed alive, for the same [`LAUNCH_WATCH`]: the only thing a clean
/// exit decides right away is Phoenix's own fast path, unaffected by the proxy at all.
fn start_client(
    paths: &Paths,
    exe: &Path,
    channel: Channel,
    client: Option<&Path>,
    build: Option<&str>,
) -> Result<(), LaunchFailure> {
    let early = |e: anyhow::Error| LaunchFailure {
        said: format!("{e:#}"),
        log: None,
    };
    let listen = Config::load_or_init(&paths.config).map_err(early)?.listen;
    let log = paths.data.join("launch.log");
    let out = std::fs::create_dir_all(&paths.data)
        .and_then(|()| std::fs::File::create(&log))
        .with_context(|| format!("creating {}", log.display()))
        .map_err(early)?;
    let err = out
        .try_clone()
        .with_context(|| format!("opening {}", log.display()))
        .map_err(early)?;
    let mut args = vec!["launch", "--channel", channel.name()];
    if let Some(client) = client {
        args.extend(["--client", client.to_str().unwrap_or_default()]);
    }
    if let Some(build) = build {
        args.extend(["--build", build]);
    }
    let mut child = phoecord_proxy::process::command(exe)
        .args(args)
        .env("NO_COLOR", "1")
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err)
        .spawn()
        .with_context(|| format!("starting {}", exe.display()))
        .map_err(early)?;
    let up = || {
        matches!(
            phoecord_installer::launch::probe_proxy(&listen),
            Occupant::PhoeCord(_)
        )
    };
    let started = Instant::now();
    // Once `child` has exited cleanly, it has nothing left to say or wait on: `exited` is when
    // that happened, so a repeat `try_wait` on it (not something `Child` promises to answer the
    // same way twice) is never made, and the proxy gets its own [`EXIT_GRACE`] window instead of
    // this loop's usual [`LAUNCH_WATCH`] — the module doc's race, fixed by not deciding anything
    // off the single check `up()` happens to get right when the exit is first seen.
    let mut exited: Option<Instant> = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        if exited.is_none() {
            match child.try_wait() {
                Ok(Some(status)) if status.success() && channel == Channel::Phoenix => {
                    return Ok(());
                }
                Ok(Some(status)) if status.success() => exited = Some(Instant::now()),
                Ok(Some(status)) => {
                    let said = std::fs::read_to_string(&log)
                        .map(|t| log_tail(&t, LAUNCH_TAIL_LINES))
                        .unwrap_or_default();
                    let said = if said.is_empty() && !status.success() {
                        status.to_string()
                    } else {
                        said
                    };
                    return Err(LaunchFailure {
                        said,
                        log: Some(log),
                    });
                }
                Ok(None) => {}
                Err(e) => {
                    return Err(LaunchFailure {
                        said: e.to_string(),
                        log: Some(log),
                    });
                }
            }
        }
        if let Some(exited) = exited {
            if up() {
                return Ok(());
            }
            if exited.elapsed() >= EXIT_GRACE {
                let said = std::fs::read_to_string(&log)
                    .map(|t| log_tail(&t, LAUNCH_TAIL_LINES))
                    .unwrap_or_default();
                return Err(LaunchFailure {
                    said,
                    log: Some(log),
                });
            }
            continue;
        }
        let t = started.elapsed();
        if t >= LAUNCH_WATCH || (t >= LAUNCH_SETTLE && up()) {
            return Ok(());
        }
    }
}

/// The last `n` non-empty lines of `text`, without terminal colour codes.
fn log_tail(text: &str, n: usize) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(strip_ansi)
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// `s` without ANSI escape sequences (`ESC [ … letter`).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.next() == Some('[') {
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Open a folder or file in the system's file manager / default app.
pub fn open_path(p: &Path) -> Result<()> {
    let (exe, args): (&str, Vec<&std::ffi::OsStr>) = if cfg!(windows) {
        ("explorer", vec![p.as_os_str()])
    } else if cfg!(target_os = "macos") {
        ("open", vec![p.as_os_str()])
    } else {
        ("xdg-open", vec![p.as_os_str()])
    };
    std::process::Command::new(exe)
        .args(args)
        .spawn()
        .with_context(|| format!("opening {}", p.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_tail_keeps_the_last_lines_without_colours() {
        let log = "\u{1b}[2m2026-11-25\u{1b}[0m \u{1b}[32m INFO\u{1b}[0m listening on 127.0.0.1:18463\n\n\
                   starting \"Update.exe\"\n   \nerror: Discord canary is not installed\n";
        assert_eq!(
            log_tail(log, 2),
            "starting \"Update.exe\"\nerror: Discord canary is not installed"
        );
        assert_eq!(
            log_tail(log, 10),
            "2026-11-25  INFO listening on 127.0.0.1:18463\nstarting \"Update.exe\"\nerror: Discord canary is not installed"
        );
        assert_eq!(log_tail("", 3), "");
        assert_eq!(log_tail("\n  \n", 3), "");
    }

    #[test]
    fn strip_ansi_leaves_plain_text_alone() {
        assert_eq!(strip_ansi("Ошибка: порт занят"), "Ошибка: порт занят");
        assert_eq!(strip_ansi("\u{1b}[1;31mred\u{1b}[0m!"), "red!");
    }

    /// A fake `phoecord` (a shell script) that runs `body`, with the proxy address on a port nobody
    /// listens on.
    #[cfg(unix)]
    fn fake_launch(dir: &Path, body: &str) -> (Paths, PathBuf) {
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        std::fs::write(&paths.config, "listen = \"127.0.0.1:1\"\n").unwrap();
        let exe = dir.join("phoecord");
        write_script(&exe, &format!("#!/bin/sh\n{body}\n"));
        (paths, exe)
    }

    /// Writes an executable script from a child `sh`, never through a descriptor of this
    /// process: another test's `fork` would inherit an open one until its `exec`, and running the
    /// script then fails with "Text file busy" (ETXTBSY), as it did on Linux CI.
    #[cfg(unix)]
    fn write_script(path: &Path, text: &str) {
        use std::io::Write;
        let mut sh = std::process::Command::new("/bin/sh")
            .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
            .arg(path)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
        assert!(sh.wait().unwrap().success());
    }

    #[cfg(unix)]
    #[test]
    fn a_launch_that_fails_reports_what_it_said() {
        let t = tempfile::tempdir().unwrap();
        let (paths, exe) = fake_launch(
            t.path(),
            "echo \"listening\"; echo \"phoecord: error: Discord canary is not installed ($*)\" >&2; exit 1",
        );
        let f = start_client(&paths, &exe, Channel::Canary, None, None).unwrap_err();
        assert_eq!(
            f.said,
            "listening\nphoecord: error: Discord canary is not installed (launch --channel canary)"
        );
        assert_eq!(f.log, Some(paths.data.join("launch.log")));
    }

    #[cfg(unix)]
    #[test]
    fn a_launch_that_quits_without_a_proxy_is_a_failure() {
        let t = tempfile::tempdir().unwrap();
        let (paths, exe) = fake_launch(t.path(), "exit 0");
        let f = start_client(&paths, &exe, Channel::Stable, None, None).unwrap_err();
        assert_eq!(f.said, "");
        let (paths, exe) = fake_launch(t.path(), "exit 3");
        let f = start_client(&paths, &exe, Channel::Stable, None, None).unwrap_err();
        assert!(f.said.contains('3'), "{}", f.said);
    }

    /// The race the module doc describes: `launch` re-execs hidden and exits at once
    /// (`detach::relaunch_hidden`), and the proxy it handed off to only answers a moment later —
    /// still well inside [`EXIT_GRACE`], so this is not the silent failure it used to be.
    #[cfg(unix)]
    #[test]
    fn a_clean_exit_whose_proxy_shows_up_during_the_grace_is_not_a_failure() {
        use std::io::{Read, Write};
        let t = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let paths = Paths {
            config: t.path().join("config.toml"),
            data: t.path().join("data"),
        };
        std::fs::write(&paths.config, format!("listen = \"{addr}\"\n")).unwrap();
        let exe = t.path().join("phoecord");
        write_script(&exe, "#!/bin/sh\nexit 0\n");
        std::thread::spawn(move || {
            // After `launch` has already exited (the loop polls every 200ms) but well before
            // `EXIT_GRACE` runs out.
            std::thread::sleep(Duration::from_millis(500));
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nphoecord test");
            }
        });
        start_client(&paths, &exe, Channel::Stable, None, None).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn phoenix_started_in_process_quits_without_a_proxy_and_that_is_fine() {
        let t = tempfile::tempdir().unwrap();
        let (paths, exe) = fake_launch(t.path(), "exit 0");
        start_client(&paths, &exe, Channel::Phoenix, None, None).unwrap();
        let (paths, exe) = fake_launch(t.path(), "exit 1");
        assert!(start_client(&paths, &exe, Channel::Phoenix, None, None).is_err());
    }

    #[test]
    fn a_launch_that_cannot_start_says_why() {
        let t = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: t.path().join("config.toml"),
            data: t.path().join("data"),
        };
        let f = start_client(
            &paths,
            &t.path().join("missing"),
            Channel::Stable,
            None,
            None,
        )
        .unwrap_err();
        assert!(f.said.starts_with("starting "), "{}", f.said);
        assert_eq!(f.log, None);
    }

    fn dry(dir: &Path) -> Mode {
        Mode {
            sandbox: Some(dir.to_path_buf()),
            demo: true,
            demo_empty: false,
            open: None,
        }
    }

    #[test]
    fn dry_run_keeps_every_path_in_the_sandbox() {
        let t = tempfile::tempdir().unwrap();
        let m = dry(t.path());
        let env = m.env().unwrap();
        for p in [
            &env.data_dir,
            &env.home,
            &env.config_home,
            &env.start_menu,
            &env.applications_dir,
        ] {
            assert!(p.starts_with(t.path()), "{}", p.display());
        }
        assert!(m.paths().config.starts_with(t.path()));
    }

    #[test]
    fn dry_install_then_uninstall_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let m = dry(t.path());
        let env = m.env().unwrap();
        let sys = m.system();
        assert!(!read_status(&m).installed);
        phoecord_installer::install::install_with(&env, sys.as_ref(), Some(Channel::Canary))
            .unwrap();
        let s = read_status(&m);
        assert!(s.installed);
        assert_eq!(s.trusted, Some(true));
        // Every OS: only the install made for Canary has its shortcut.
        assert!(
            s.clients
                .iter()
                .all(|c| !s.is_client_on(c) || c.client.channel == Channel::Canary)
        );
        assert!(
            s.clients
                .iter()
                .any(|c| c.client.channel == Channel::Canary && s.is_client_on(c))
                || !s
                    .clients
                    .iter()
                    .any(|c| c.client.channel == Channel::Canary)
        );
        assert!(!s.needs_repair());
        let r = phoecord_installer::uninstall::uninstall_all(&env, sys.as_ref()).unwrap();
        assert!(r.is_clean());
        assert!(!read_status(&m).installed);
    }

    #[test]
    fn a_portable_status_opens_everything_and_repairs_nothing() {
        let t = tempfile::tempdir().unwrap();
        let mut s = read_status(&dry(t.path()));
        assert!(!s.portable && !s.installed);
        // A dry run is never portable, whatever the exe sits beside.
        assert!(!dry(t.path()).portable());
        s.portable = true;
        s.trusted = Some(false);
        s.installed = true;
        assert!(!s.needs_repair());
        let c = ClientStatus {
            client: Client {
                channel: Channel::Phoenix,
                source: Source::Native,
                root: PathBuf::from("R"),
                exe: PathBuf::from("R/Discord.exe"),
                version: None,
            },
            shortcut: false,
            gate_only: false,
        };
        assert!(s.is_client_on(&c));
        s.portable = false;
        assert!(!s.is_client_on(&c) && s.needs_repair());
    }

    #[test]
    fn demo_needs_dry_run() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!Mode::from_args(&args(&["x", "--demo"])).demo);
        assert!(Mode::from_args(&args(&["x", "--dry-run", "--demo"])).demo);
    }
}
