//! PhoeCord network layer: the local MITM proxy between the client and Discord.
//!
//! [`Proxy`] is one transport of the plugin chain: it owns the TLS setup and the sockets and hands
//! every event to the transport-neutral [`Engine`] (`phoecord-transport`), which owns the config,
//! the account state and the plugin [`phoecord_plugin_runtime::Chain`]. [`server`] accepts
//! `CONNECT`, [`rest`] and [`gateway`] run Discord's traffic through the engine.

pub mod bypass;
pub mod bypass_voice;
pub mod ca;
pub mod codec;
pub mod dev;
pub mod egress;
pub mod gateway;
pub mod hostnet;
pub mod ipc;
pub mod live;
#[cfg(windows)]
mod media;
pub mod message_relay;
pub mod mic_relay;
pub mod modal_relay;
pub mod multipart;
pub mod peer;
pub mod pool;
pub mod process;
pub mod profile_cache;
pub mod record;
pub mod rest;
pub mod server;
pub mod timers;
pub mod timing;
pub mod trust;

pub use phoecord_transport::{DispatchResult, Effects, Engine, RequestOutcome, SendResult};
pub use phoecord_transport::{account, config, host, queued_frame};

use anyhow::Result;
use ca::Authority;
use config::{Config, Paths};
use host::Shared;
use hostnet::Net;
use live::LiveGateways;
use phoecord_core::Val;
use phoecord_plugin_runtime::Chain;
use phoecord_plugin_runtime::package::PackageSet;
use phoecord_plugin_runtime::watch::{DebouncedWatcher, is_package_file};
use std::ops::Deref;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};
use tokio::sync::{broadcast, watch};

/// Quiet time after the last file change before a package is reloaded.
const PACKAGE_DEBOUNCE: Duration = Duration::from_millis(50);
/// With notifications on, scan `plugins/` anyway every this many 2 s ticks (30 s).
const PACKAGE_SAFETY_SCAN: u32 = 15;

#[derive(Default)]
pub struct Stats {
    pub decoded: AtomicU64,
    pub undecodable: AtomicU64,
}

/// Local payloads kept for a gateway connection that is busy. A plugin may make a hundred at once
/// (ReadAllNotificationsButton's acks, MessageLogger after a bulk deletion).
const LOCALS: usize = 1024;

/// A server → client payload made here, for the gateway connections.
#[derive(Clone, Debug)]
pub struct Local {
    /// The account whose connections alone get it; `None`: every connection does.
    pub account: Option<u64>,
    pub payload: Val,
}

/// Whether a local payload may go to every account's connection. A changed or deleted message is
/// the same one for all of them, and [`phoecord_plugins::late`] looks a message two accounts got up
/// only once; anything else (a read mark, a DM, an answer to a command) is of the one account.
fn for_every_account(payload: &Val) -> bool {
    matches!(
        payload.str_at(&["t"]),
        Some("MESSAGE_UPDATE" | "MESSAGE_DELETE" | "MESSAGE_DELETE_BULK")
    )
}

/// What Discord answered about a server, by the account that asked and the server.
type Completed = std::collections::HashMap<(Option<u64>, u64), Option<Val>>;

pub struct Proxy {
    pub paths: Paths,
    /// The transport boundary: config, account state, host state and the plugin chain. The proxy
    /// reaches all of it through this; `Proxy` derefs to it.
    pub engine: Engine,
    /// The client's Discord session and HTTPS for `Host::rest` / `Host::fetch`: what this
    /// transport supplies to the engine.
    pub net: Arc<Net>,
    pub ca: Arc<Authority>,
    pub server_tls: Arc<rustls::ServerConfig>,
    pub upstream_tls: Arc<rustls::ClientConfig>,
    /// Kept-alive connections to Discord's API hosts, shared by every
    /// client connection.
    pub pool: pool::Pool,
    /// Bumped on every config reload.
    pub reloads: watch::Sender<u64>,
    /// Server → client payloads made locally (`Host::emit_dispatch` from a REST event); every
    /// gateway connection sends what it receives, and is for its account, to its client.
    pub locals: broadcast::Sender<Local>,
    /// Bridged gateway connections, for payloads plugins queue outside a gateway frame.
    pub live: LiveGateways,
    /// Client gateway connections open now, decoded or passed through ([`Proxy::gateways_open`]).
    gateways: Arc<AtomicUsize>,
    /// Whether the timer driver runs (it is started once, by [`Proxy::spawn_timers`]).
    timers_started: AtomicBool,
    /// Woken by file-system notifications when `data/plugins/` changes (see [`Proxy::watch_packages`]).
    package_wake: Arc<tokio::sync::Notify>,
    /// The notification watcher on `data/plugins/`; `None` until started or when the system
    /// refuses (the slow scan of [`Proxy::spawn_reloader`] then covers the folder).
    package_watcher: std::sync::Mutex<Option<DebouncedWatcher>>,
    /// Decode (and re-encode) the gateway even when no plugin needs it (self-test).
    pub force_decode: bool,
    /// Set by `phoecord dev record-fixtures` only (see [`Proxy::record_into`]).
    recorder: std::sync::OnceLock<record::Recorder>,
    /// Servers the gateway never carried that were fetched over REST ([`Proxy::complete_guild`]):
    /// each is asked once per account, and the answer (`None` when it failed) is kept.
    completed: std::sync::Mutex<Completed>,
    pub stats: Stats,
    /// The dev console's token for this start (also in `dev-token` in the data folder).
    pub dev_token: String,
}

impl Deref for Proxy {
    type Target = Engine;
    fn deref(&self) -> &Engine {
        &self.engine
    }
}

pub fn upstream_tls(
    extra_root: Option<rustls::pki_types::CertificateDer<'static>>,
) -> Arc<rustls::ClientConfig> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(r) = extra_root {
        let _ = roots.add(r);
    }
    let mut c = rustls::ClientConfig::builder_with_provider(Arc::new(ca::crypto_provider()))
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    c.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(c)
}

impl Proxy {
    pub fn new(paths: Paths, cfg: Config, chain: Chain, force_decode: bool) -> Result<Arc<Proxy>> {
        let ca_dir = paths.data.clone();
        Proxy::with_ca_dir(paths, cfg, chain, force_decode, &ca_dir)
    }

    /// [`Proxy::new`] with the CA (`ca.pem` + `ca.key`) taken from `ca_dir` instead of the data
    /// folder: portable mode signs with the one PhoeCord CA of the PC (`phoecord_installer::portable_ca`).
    pub fn with_ca_dir(
        paths: Paths,
        cfg: Config,
        chain: Chain,
        force_decode: bool,
        ca_dir: &Path,
    ) -> Result<Arc<Proxy>> {
        let ca = Arc::new(Authority::load_or_create(ca_dir)?);
        let server_tls = ca.server_config();
        let net = Arc::new(Net::new());
        let mut shared = Shared::with_network(paths.data.join("plugins"), net.clone());
        shared.config_path = paths.config.clone();
        shared.modals = modal_relay::shared();
        phoecord_plugins::outside::set_toaster(modal_relay::toast);
        // Only Windows' clients were read for how they take a link.
        if cfg!(windows) {
            shared.client_links = modal_relay::shared();
        }
        shared.messages = phoecord_plugins::late::saw_frame;
        // MessageClickActions' reply and edit go back to the loader that asked (`message.click`).
        shared.message_commands = message_relay::shared();
        let dev_token = dev::new_token()?;
        Ok(Arc::new(Proxy {
            paths,
            engine: Engine::new(chain, shared, cfg),
            net,
            ca,
            server_tls,
            upstream_tls: upstream_tls(None),
            pool: pool::Pool::default(),
            reloads: watch::channel(0).0,
            locals: broadcast::channel(LOCALS).0,
            live: LiveGateways::default(),
            gateways: Arc::default(),
            timers_started: AtomicBool::new(false),
            package_wake: Arc::new(tokio::sync::Notify::new()),
            package_watcher: std::sync::Mutex::new(None),
            force_decode,
            recorder: std::sync::OnceLock::new(),
            completed: std::sync::Mutex::new(std::collections::HashMap::new()),
            stats: Stats::default(),
            dev_token,
        }))
    }

    /// Write this proxy's dev console token to `dev-token` in the data folder, so
    /// `phoecord dev console` can attach. Call it for the proxy that serves the client only.
    pub fn publish_dev_token(&self) -> Result<()> {
        dev::write_token(&self.paths.data, &self.dev_token)
    }

    /// The `upstream` proxy from the live config; `None` means connect directly.
    pub fn upstream_route(&self) -> anyhow::Result<Option<egress::Upstream>> {
        self.cfg()
            .upstream
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(egress::Upstream::parse)
            .transpose()
    }

    /// The connection pool of `host` through the configured `upstream` route.
    pub fn host_pool(&self, host: &str) -> anyhow::Result<Arc<pool::HostPool>> {
        Ok(self
            .pool
            .host(host, &self.upstream_tls, self.upstream_route()?))
    }

    /// Follow `data/plugins/` with `packages`: load what is new now and on every later
    /// [`Proxy::sync_packages`].
    pub fn watch_packages(&self, packages: PackageSet) {
        self.start_package_watcher(packages.root());
        if self.engine.watch_packages(packages) {
            self.reloads.send_modify(|n| *n += 1);
        }
    }

    /// Watch `root` with file-system notifications: a change to a package wakes the reloader at
    /// once. If that fails the reloader scans the folder every 2 s instead.
    fn start_package_watcher(&self, root: &std::path::Path) {
        let _ = std::fs::create_dir_all(root);
        let wake = self.package_wake.clone();
        let base = root.to_path_buf();
        let started = DebouncedWatcher::start(
            root,
            PACKAGE_DEBOUNCE,
            move |p| is_package_file(&base, p),
            move |_| wake.notify_one(),
        );
        match started {
            Ok(w) => *self.package_watcher.lock().unwrap() = Some(w),
            Err(e) => tracing::warn!("plugin folder notifications are off, scanning instead: {e}"),
        }
    }

    fn package_watcher_healthy(&self) -> bool {
        self.package_watcher
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(DebouncedWatcher::is_healthy)
    }

    /// Load new packages and unload removed ones, then switch the chain to what the config
    /// enables. Compiling a WASM package takes a while, so call this off the async executor's
    /// threads.
    pub fn sync_packages(&self) {
        if self.engine.sync_packages() {
            // Gateway tasks replay their state through the chain when this changes.
            self.reloads.send_modify(|n| *n += 1);
        }
    }

    /// Re-read config.toml whenever it changes (checked every 2 s; `plugins/` is followed by file-system notifications, with a scan as fallback). A broken file keeps the old config. Also starts the bypass, which follows the config (`bypass`).
    pub fn spawn_reloader(self: &Arc<Self>) {
        bypass::spawn(self);
        let proxy = self.clone();
        tokio::spawn(async move {
            let mtime = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            let mut last: Option<SystemTime> = mtime(&proxy.paths.config);
            let mut since_scan = 0u32;
            loop {
                let woken = tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(2)) => false,
                    _ = proxy.package_wake.notified() => true,
                };
                since_scan += 1;
                // With working notifications the folder scan is only a safety net.
                if woken || !proxy.package_watcher_healthy() || since_scan >= PACKAGE_SAFETY_SCAN {
                    since_scan = 0;
                    let p = proxy.clone();
                    let _ = tokio::task::spawn_blocking(move || p.sync_packages()).await;
                }
                let now = mtime(&proxy.paths.config);
                if now == last {
                    continue;
                }
                last = now;
                match Config::load(&proxy.paths.config) {
                    Ok(c) => {
                        proxy.apply(c);
                        proxy.reloads.send_modify(|n| *n += 1);
                        tracing::info!("config reloaded");
                    }
                    Err(e) => tracing::warn!("config not reloaded: {e:#}"),
                }
            }
        });
    }

    /// Start the task that fires plugin timers (`Host::schedule`). Only the first call starts
    /// it; [`server::serve`] calls this. The task ends when the proxy is dropped.
    pub fn spawn_timers(self: &Arc<Self>) {
        if self.timers_started.swap(true, Ordering::SeqCst) {
            return;
        }
        tokio::spawn(timers::drive(
            Arc::downgrade(self),
            self.shared.timers.clone(),
        ));
    }

    /// A due timer: what the plugin queues goes out at once (see [`Engine::fire_timer`]).
    pub fn fire_timer(&self, plugin: &str, tag: &str) {
        self.fire_timer_as(None, plugin, tag);
    }

    /// [`Proxy::fire_timer`] for a timer set by something the user did as `account`.
    pub fn fire_timer_as(&self, account: Option<u64>, plugin: &str, tag: &str) {
        let effects = self.engine.fire_timer_as(account, plugin, tag);
        self.deliver(effects);
    }

    /// Run sends plugins queued with `Host::emit_send` through the Send chain once and return
    /// the frames to send, in order (see [`Engine::chain_queued`]).
    pub fn chain_queued(&self, sends: Vec<(i64, Val)>) -> Vec<Val> {
        self.chain_queued_as(None, sends)
    }

    /// [`Proxy::chain_queued`] for the gateway connection of one account.
    pub fn chain_queued_as(&self, account: Option<u64>, sends: Vec<(i64, Val)>) -> Vec<Val> {
        let effects = self.engine.chain_queued_as(account, sends);
        self.publish(account, effects.locals);
        effects.frames
    }

    /// A click on a plugin's entry in the client's message menu (2.3.5, from the loader IPC):
    /// what the plugin queues goes out at once.
    pub fn menu_action(
        &self,
        plugin: &str,
        entry: &str,
        click: phoecord_transport::menu::MenuClick,
    ) -> std::result::Result<(), String> {
        let effects = self.engine.menu_action(plugin, entry, click)?;
        self.deliver(effects);
        Ok(())
    }

    /// Hand what plugins queued outside a gateway frame to the connections: payloads to the
    /// client, frames to the live gateway connection of the event's account (none: dropped with a
    /// log line).
    fn deliver(&self, effects: Effects) {
        self.publish(effects.account, effects.locals);
        self.live.push(effects.account, effects.frames);
    }

    /// How many gateway connections clients hold through this proxy now: every signed-in Discord
    /// has one, and it closes the moment its process ends.
    pub fn gateways_open(&self) -> usize {
        self.gateways.load(Ordering::SeqCst)
    }

    pub fn gateway_active(&self) -> bool {
        self.force_decode || self.recorder.get().is_some() || self.engine.wants_gateway()
    }

    /// Record the decoded server → client payloads of every gateway connection from now on, before
    /// any plugin sees them (task 2.1.10). `false` when a recorder is already set.
    pub fn record_into(&self, recorder: record::Recorder) -> bool {
        self.recorder.set(recorder).is_ok()
    }

    /// Give one decoded server → client payload to the recorder, if there is one.
    pub(crate) fn record(&self, codec: codec::Codec, payload: &Val) {
        let Some(recorder) = self.recorder.get() else {
            return;
        };
        match recorder.offer(codec, payload) {
            Ok(Some(name)) => tracing::info!(
                "recorded {name}; still missing: {}",
                recorder.missing().join(", ")
            ),
            Ok(None) => {}
            Err(e) => tracing::warn!("not recorded: {e:#}"),
        }
    }

    pub fn on_request(&self, method: &str, route: &str, body: &mut Option<Val>) -> RequestOutcome {
        self.on_request_with_query(method, route, None, body)
    }

    /// [`Proxy::on_request`] for a call with a query string (no leading `?`).
    pub fn on_request_with_query(
        &self,
        method: &str,
        route: &str,
        query: Option<&str>,
        body: &mut Option<Val>,
    ) -> RequestOutcome {
        self.on_request_as(None, method, route, query, body)
    }

    /// [`Proxy::on_request_with_query`] for the request of one account (its token's owner).
    pub fn on_request_as(
        &self,
        session: Option<u64>,
        method: &str,
        route: &str,
        query: Option<&str>,
        body: &mut Option<Val>,
    ) -> RequestOutcome {
        let (outcome, effects) = self
            .engine
            .on_request_as(session, method, route, query, body);
        self.deliver(effects);
        outcome
    }

    /// A REST answer: plugins may rewrite `body`; returns whether they did.
    pub fn on_response(&self, method: &str, route: &str, status: u16, body: &mut Val) -> bool {
        self.on_response_with_query(method, route, None, status, body)
    }

    /// [`Proxy::on_response`] for a call with a query string (no leading `?`).
    pub fn on_response_with_query(
        &self,
        method: &str,
        route: &str,
        query: Option<&str>,
        status: u16,
        body: &mut Val,
    ) -> bool {
        self.on_response_as(None, method, route, query, status, body)
    }

    /// [`Proxy::on_response_with_query`] for the answer to one account's request.
    pub fn on_response_as(
        &self,
        session: Option<u64>,
        method: &str,
        route: &str,
        query: Option<&str>,
        status: u16,
        body: &mut Val,
    ) -> bool {
        let (changed, effects) = self
            .engine
            .on_response_as(session, method, route, query, status, body);
        self.deliver(effects);
        changed
    }

    /// Hand local server → client payloads, queued by an event of `account`, to the gateway
    /// connections (none open: dropped): to that account's, or to all of them where the account is
    /// unknown, has none, or the payload is [`for_every_account`].
    fn publish(&self, account: Option<u64>, locals: Vec<Val>) {
        let account = account.filter(|a| !locals.is_empty() && self.live.has(*a));
        for payload in locals {
            let account = account.filter(|_| !for_every_account(&payload));
            let _ = self.locals.send(Local { account, payload });
        }
    }

    /// A server → client payload: learn from it, then let plugins change it.
    pub fn on_dispatch(&self, payload: Val) -> DispatchResult {
        self.engine.on_dispatch(payload)
    }

    /// [`Proxy::on_dispatch`] for the gateway connection of one account.
    pub fn on_dispatch_as(&self, session: Option<u64>, payload: Val) -> DispatchResult {
        self.engine.on_dispatch_as(session, payload)
    }

    /// A client → server payload.
    pub fn on_send(&self, payload: &mut Val) -> SendResult {
        self.on_send_as(None, payload)
    }

    /// [`Proxy::on_send`] for the gateway connection of one account.
    pub fn on_send_as(&self, session: Option<u64>, payload: &mut Val) -> SendResult {
        let mut result = self.engine.on_send_as(session, payload);
        self.publish(session, std::mem::take(&mut result.locals));
        result
    }
}

/// Asks Discord for `route` as the client's own session of `account`; the JSON body of a 2xx
/// answer. Like every connection it goes through `upstream` when one is set, or not at all.
fn rest_body(proxy: &Proxy, account: Option<u64>, guild: u64, route: &str) -> Option<Val> {
    let answer = match proxy.upstream_route() {
        Ok(upstream) => proxy.net.rest(account, "GET", route, None, upstream),
        Err(e) => Err(format!("{e:#}")),
    };
    match answer {
        Ok(answer) if (200..300).contains(&answer.status) => answer.body,
        Ok(answer) => {
            tracing::info!(
                "server {guild}: GET {route} answered {} (nothing learnt from it)",
                answer.status
            );
            None
        }
        Err(e) => {
            tracing::info!("server {guild}: GET {route} failed: {e}");
            None
        }
    }
}

impl Proxy {
    /// A server the gateway never carried (the client holds it in its cache, but `READY` left it
    /// out and no `GUILD_CREATE` came): fetches it over REST (`/guilds/{id}`, `/guilds/{id}/channels`,
    /// and the account's own member) and lets the plugins learn it as a `GUILD_CREATE`, so
    /// PermissionsViewer, the menu gate (channel types) and the names model know it like any other.
    /// Asked once per server and account, as the account that misses the server; the answer is what the loader's names model needs (`id`,
    /// `owner_id`, `roles`), `None` when Discord did not give the server.
    pub fn complete_guild(&self, guild: u64) -> Option<Val> {
        self.complete_guild_as(self.engine.account_of_guild(guild), guild)
    }

    fn complete_guild_as(&self, account: Option<u64>, guild: u64) -> Option<Val> {
        let key = (account, guild);
        if let Some(done) = self.completed.lock().ok()?.get(&key) {
            return done.clone();
        }
        let done = self.fetch_guild(account, guild);
        if let Ok(mut all) = self.completed.lock() {
            all.insert(key, done.clone());
        }
        done
    }

    fn fetch_guild(&self, account: Option<u64>, guild: u64) -> Option<Val> {
        let mut d = rest_body(self, account, guild, &format!("/guilds/{guild}"))?;
        d.get("id")?;
        let channels = rest_body(self, account, guild, &format!("/guilds/{guild}/channels"));
        let me = rest_body(
            self,
            account,
            guild,
            &format!("/users/@me/guilds/{guild}/member"),
        );
        let channel_count = channels.as_ref().map_or(0, |c| c.as_list().len());
        if let Some(channels) = channels {
            d.set("channels", channels);
        }
        d.set("members", Val::List(me.clone().into_iter().collect()));
        let (owner, roles) = (
            d.id_at(&["owner_id"]),
            d.get("roles").map(|r| r.as_list().len()),
        );
        let mut short = Val::map();
        short.set("id", Val::Str(guild.to_string()));
        if let Some(owner) = owner {
            short.set("owner_id", Val::Str(owner.to_string()));
        }
        if let Some(roles) = d.get("roles") {
            short.set("roles", roles.clone());
        }
        self.engine.learn(account, "GUILD_CREATE", d);
        tracing::info!(
            "server {guild}: not in the gateway, fetched over REST: owner {}, {} role(s), \
             {channel_count} channel(s), own member {}; the plugins learnt it",
            if owner.is_some() { "yes" } else { "NO" },
            roles.unwrap_or(0),
            if me.is_some() { "yes" } else { "NO" },
        );
        Some(short)
    }

    /// After `account`'s `READY`: the servers the client's cache held for it that neither it nor a `GUILD_CREATE`
    /// within a few seconds carried are fetched ([`Proxy::complete_guild`]).
    pub fn complete_missing_guilds(self: &Arc<Proxy>, account: Option<u64>) {
        let proxy = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(6)).await;
            // A `GUILD_CREATE` after `READY` is the gateway's own answer: asked again here.
            for guild in proxy.engine.missing_guilds(account) {
                // A new `READY` reset the plugins' models: learn the server again.
                if let Ok(mut done) = proxy.completed.lock() {
                    done.remove(&(account, guild));
                }
                let p = proxy.clone();
                let _ =
                    tokio::task::spawn_blocking(move || p.complete_guild_as(account, guild)).await;
            }
        });
    }
}

/// Whether a chat bar switch is on: its plugin runs here, so the loader can only be told.
fn switch_state(plugin: &str, entry: &str) -> Option<bool> {
    use phoecord_plugins::{
        fake_deafen as deafen, silent_message_toggle as silent, silent_typing as typing,
        spoiler_mode as spoiler,
    };
    let armed = match (plugin, entry) {
        ("silent_message_toggle", silent::BUTTON) => silent::shared_armed(),
        ("spoiler_mode", spoiler::BUTTON) => spoiler::shared_armed(),
        ("fake_deafen", deafen::BUTTON) => deafen::shared_on(),
        ("silent_typing", typing::BUTTON) => typing::shared_on(),
        _ => return None,
    };
    Some(armed.load(std::sync::atomic::Ordering::Relaxed))
}

/// Your account in the call, with FakeDeafen's button: the loader marks that account's voice row.
fn call_state(plugin: &str, entry: &str) -> Option<phoecord_loader::ipc::OwnVoice> {
    use phoecord_plugins::fake_deafen;
    ((plugin, entry) == (fake_deafen::PLUGIN_ID, fake_deafen::BUTTON))
        .then(fake_deafen::own_voice)?
        .map(|own| phoecord_loader::ipc::OwnVoice {
            user: own.user,
            mute: own.mute,
            deaf: own.deaf,
        })
}

impl Proxy {
    /// The client this thread serves clicked in `channel` or `guild`: the account that has it is
    /// signed in there, which tells where a window goes that no click asked for.
    fn learn_client(&self, channel: Option<u64>, guild: Option<u64>) {
        let client = phoecord_loader::ipc::served_client();
        if let (Some(client), Some(account)) =
            (client, self.engine.account_of_place(channel, guild))
        {
            modal_relay::shared().signed_in(client, account);
        }
    }

    /// Whether plugin `id` is on and has not crashed: what it keeps is then current.
    fn runs(&self, id: &str) -> bool {
        self.cfg().is_enabled(id) && !self.engine.chain.is_crashed(id)
    }
}

impl ipc::UiHost for Proxy {
    fn account_id(&self) -> Option<u64> {
        self.engine.shared.account.lock().ok()?.user_id
    }

    fn accounts(&self) -> phoecord_transport::account::Told {
        let account = self.engine.shared.account.lock();
        account.map(|a| a.told_of()).unwrap_or_default()
    }

    fn guild_owner(&self, guild: u64) -> Option<u64> {
        let names = phoecord_plugins::names::shared_names();
        if let Some(owner) = names.owner(guild) {
            return Some(owner);
        }
        // The gateway never told: fetch the whole server as the client's own session.
        let short = self.complete_guild(guild)?;
        let owner = short.id_at(&["owner_id"]);
        if owner.is_some() {
            names.set_owner(guild, owner?);
        }
        owner
    }

    fn guild_data(&self, guild: u64) -> Option<Val> {
        self.complete_guild(guild)
    }

    fn reactions(&self, message: u64) -> Option<(Vec<phoecord_plugins::who_reacted::Shown>, bool)> {
        use phoecord_plugins::who_reacted::{PLUGIN_ID, shared_reactors};
        self.runs(PLUGIN_ID)
            .then(|| shared_reactors().show(message))?
    }

    fn rickroll(&self, message: u64) -> Option<phoecord_plugins::anti_rickroll::Rickroll> {
        use phoecord_plugins::anti_rickroll::{PLUGIN_ID, rickroll_of};
        self.runs(PLUGIN_ID).then(|| rickroll_of(message))?
    }

    fn zone(&self, message: u64) -> Option<phoecord_plugins::timezone_db::Clock> {
        use phoecord_plugins::timezone_db::{PLUGIN_ID, shared_zones};
        self.runs(PLUGIN_ID)
            .then(|| shared_zones().clock_of(message))
    }

    fn user_zone(&self, user: u64) -> Option<phoecord_plugins::timezone_db::Clock> {
        use phoecord_plugins::timezone_db::{PLUGIN_ID, shared_zones};
        self.runs(PLUGIN_ID)
            .then(|| shared_zones().clock_of_user(user))
    }

    fn fake_nitro(&self) -> Option<phoecord_plugins::fake_nitro_view::Rules> {
        self.runs("fake_nitro").then(|| {
            let config = self.cfg();
            let settings = config.plugins.get("fake_nitro");
            phoecord_plugins::fake_nitro_view::Rules::from_settings(|key| {
                settings.and_then(|t| t.get(key))?.as_bool()
            })
        })
    }

    fn menu_items(&self) -> Vec<phoecord_loader::ipc::MenuItem> {
        self.engine
            .menu_items()
            .into_iter()
            .map(|m| phoecord_loader::ipc::MenuItem {
                on: switch_state(&m.plugin, &m.entry),
                voice: call_state(&m.plugin, &m.entry),
                plugin: m.plugin,
                entry: m.entry,
                label: m.label,
                menu: m.menu,
                icon: m.icon,
                when: m.when,
            })
            .collect()
    }

    fn menu_action(
        &self,
        plugin: &str,
        entry: &str,
        click: &phoecord_loader::ipc::Click,
    ) -> std::result::Result<(), String> {
        self.learn_client(click.channel_id, click.guild_id);
        Proxy::menu_action(self, plugin, entry, menu_click(click)?)
    }

    fn modal_event(
        &self,
        plugin: &str,
        event: phoecord_core::UiEvent<'_>,
    ) -> std::result::Result<(), String> {
        let effects = match event {
            phoecord_core::UiEvent::MessageClick { message_id, .. } => {
                let channel = phoecord_plugins::message_click_actions::channel_of(message_id);
                self.learn_client(channel, None);
                self.engine.message_click(plugin, channel, event)?
            }
            _ => self.engine.modal_event(plugin, event)?,
        };
        self.deliver(effects);
        Ok(())
    }

    fn plugins(&self) -> Vec<phoecord_loader::ipc::PluginInfo> {
        let chain = &self.engine.chain;
        chain
            .manifests()
            .into_iter()
            .map(|m| {
                let package = chain.is_dynamic(&m.id);
                phoecord_loader::ipc::PluginInfo {
                    rights: if package {
                        package_rights(&self.paths.plugin_dir(&m.id))
                    } else {
                        Vec::new()
                    },
                    crashed: chain.is_crashed(&m.id),
                    stopped: chain.stopped(&m.id).map(|s| s.kind.name().to_string()),
                    layers: m
                        .layers
                        .iter()
                        .filter_map(|l| phoecord_loader::ipc::layer_name(*l))
                        .map(str::to_owned)
                        .collect(),
                    vencord: m.vencord.clone(),
                    settings: m
                        .settings
                        .iter()
                        .filter(|s| s.problem().is_none())
                        .map(|s| phoecord_loader::ipc::SettingInfo {
                            key: s.key.clone(),
                            kind: s.kind.name().to_string(),
                            default: s.default.to_json(),
                            options: s.options.iter().map(|o| o.to_json()).collect(),
                            label: self.engine.plugin_text(&m.id, &s.label),
                            min: s.min,
                            max: s.max,
                            option_labels: s
                                .options
                                .iter()
                                .map(|o| {
                                    let t = |key: &str| self.engine.plugin_text(&m.id, key);
                                    let value = match o {
                                        phoecord_core::Val::Str(v) => v.clone(),
                                        other => other.to_json().to_string(),
                                    };
                                    phoecord_loader::ipc::option_text(&t, &s.label, &value)
                                })
                                .collect(),
                        })
                        .collect(),
                    package,
                    id: m.id,
                    name: m.name,
                    version: m.version,
                    description: m.description,
                    authors: m.authors,
                }
            })
            .collect()
    }
}

/// The rights in a package's `plugin.toml`; none when it is missing or broken (the runtime
/// refused such a package already).
fn package_rights(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("plugin.toml"))
        .ok()
        .and_then(|t| phoecord_plugin_runtime::package::PackageManifest::parse(&t).ok())
        .map(|m| m.rights)
        .unwrap_or_default()
}

/// A click from the loader IPC as the engine's `MenuClick`; an id its menu needs is required.
pub fn menu_click(
    c: &phoecord_loader::ipc::Click,
) -> std::result::Result<phoecord_transport::menu::MenuClick, String> {
    use phoecord_transport::menu::MenuClick;
    let need = |v: Option<u64>, what: &str| {
        v.ok_or_else(|| format!("{} menu click without {what}", c.menu))
    };
    Ok(match c.menu.as_str() {
        "message" => MenuClick::Message {
            channel_id: need(c.channel_id, "channel_id")?,
            message_id: need(c.message_id, "message_id")?,
        },
        "user" => MenuClick::User {
            user_id: need(c.user_id, "user_id")?,
            guild_id: c.guild_id,
            channel_id: c.channel_id,
        },
        "channel" => MenuClick::Channel {
            channel_id: need(c.channel_id, "channel_id")?,
            guild_id: c.guild_id,
        },
        "server" => MenuClick::Server {
            guild_id: need(c.guild_id, "guild_id")?,
        },
        "chat_bar" => MenuClick::ChatBar,
        "server_list" => MenuClick::ServerList,
        "settings_page" => MenuClick::SettingsPage,
        "title_bar" => MenuClick::TitleBar {
            channel_id: c.channel_id,
        },
        "shortcut" => MenuClick::Shortcut {
            channel_id: c.channel_id,
        },
        other => return Err(format!("unknown menu {other:?}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ipc_click_needs_the_ids_of_its_menu() {
        use phoecord_loader::ipc::Click;
        use phoecord_transport::menu::MenuClick;
        let user = Click {
            menu: "user".into(),
            user_id: Some(7),
            guild_id: Some(10),
            ..Click::default()
        };
        assert_eq!(
            menu_click(&user),
            Ok(MenuClick::User {
                user_id: 7,
                guild_id: Some(10),
                channel_id: None
            })
        );
        let no_user = Click {
            menu: "user".into(),
            ..Click::default()
        };
        assert!(menu_click(&no_user).is_err());
        let odd = Click {
            menu: "emoji".into(),
            ..Click::default()
        };
        assert!(menu_click(&odd).is_err());
    }
    use host::ProxyHost;

    use phoecord_core::{
        ChainHost, Event, EventKind, Host, Manifest, Plugin, TIMER_EVENT, Verdict,
    };

    /// Rewrites MESSAGE_CREATE content and queues a presence re-send.
    struct Rewrite(Manifest);

    impl Plugin for Rewrite {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(
                e,
                EventKind::Dispatch {
                    name: "MESSAGE_CREATE"
                }
            )
        }
        fn wants_gateway(&self) -> bool {
            true
        }
        fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
            if let Event::Dispatch { payload, .. } = e
                && let Some(d) = payload.get_mut("d")
            {
                d.set("content", Val::Str("rewritten".into()));
                host.emit_send(3, Val::map());
                return Verdict::Changed;
            }
            Verdict::Pass
        }
    }

    fn test_proxy(on: bool) -> Arc<Proxy> {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-proxy-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let chain = Chain::new(vec![
            Box::new(phoecord_plugins::no_track::NoTrack::new()),
            Box::new(Rewrite(Manifest::new(
                "rewrite",
                "Rewrite",
                "0",
                String::new(),
            ))),
        ]);
        let mut cfg = Config::default();
        cfg.set_enabled("rewrite", on).unwrap();
        Proxy::new(paths, cfg, chain, false).unwrap()
    }

    fn msg() -> Val {
        Val::from_json(
            serde_json::from_str(
                r#"{"op":0,"t":"MESSAGE_CREATE","s":1,"d":{"content":"hi","channel_id":"5"}}"#,
            )
            .unwrap(),
        )
    }

    fn manifest(id: &str) -> Manifest {
        Manifest::new(id, id, "0", String::new())
    }

    /// Wants its timer and `POST /ping`; both queue a send (op 3 from a timer, op 4 from REST),
    /// a timer also answers the client. Counts its timer events.
    struct Ticker(Manifest, AtomicU64);

    impl Plugin for Ticker {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(e, EventKind::Dispatch { name } if *name == TIMER_EVENT)
                || matches!(e, EventKind::RestRequest { route: "/ping", .. })
        }
        fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
            match e {
                Event::Dispatch { payload, .. } => {
                    self.1.fetch_add(1, Ordering::Relaxed);
                    let tag = payload.str_at(&["d", "tag"]).unwrap_or("").to_string();
                    let mut d = Val::map();
                    d.set("tag", Val::Str(tag));
                    host.emit_send(3, d);
                    host.emit_dispatch(queued_frame(0, Val::Str("local".into())));
                }
                Event::RestRequest { .. } => host.emit_send(4, Val::map()),
                _ => {}
            }
            Verdict::Pass
        }
    }

    /// Stamps every client → server payload with `d.n += 1`, queues op 5 behind each op 3 and
    /// drops op 9.
    struct Stamp(Manifest);

    impl Plugin for Stamp {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(e, EventKind::Send { .. })
        }
        fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
            let Event::Send { op, payload } = e else {
                return Verdict::Pass;
            };
            if op == 9 {
                return Verdict::Drop;
            }
            if let Some(d) = payload.get_mut("d") {
                let n = d.get("n").and_then(Val::as_i64).unwrap_or(0);
                d.set("n", Val::Int(n + 1));
            }
            if op == 3 {
                host.emit_send(5, Val::map());
            }
            Verdict::Changed
        }
    }

    fn timer_proxy(enabled: &[&str]) -> (Arc<Proxy>, Arc<Ticker>, Arc<Ticker>) {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-timers-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let ticker = Arc::new(Ticker(manifest("ticker"), AtomicU64::new(0)));
        let other = Arc::new(Ticker(manifest("other"), AtomicU64::new(0)));
        let chain = Chain::new(vec![Box::new(Stamp(manifest("stamp")))]);
        chain.replace_dynamic(vec![ticker.clone(), other.clone()]);
        let mut cfg = Config::default();
        for id in ["ticker", "other", "stamp"] {
            cfg.set_enabled(id, enabled.contains(&id)).unwrap();
        }
        let proxy = Proxy::new(paths, cfg, chain, false).unwrap();
        (proxy, ticker, other)
    }

    fn schedule_for(p: &Proxy, plugin: &str, after_ms: u64, tag: &str) {
        let cfg = p.cfg();
        let mut h = ProxyHost::new(&p.shared, &cfg);
        h.begin_plugin(plugin);
        h.schedule(after_ms, tag).unwrap();
    }

    async fn next(rx: &mut live::LiveRx) -> Val {
        tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("a frame within 5 s")
            .expect("the channel is open")
    }

    #[tokio::test]
    async fn a_due_timer_fires_into_its_plugin_and_its_send_reaches_the_live_gateway() {
        let (p, ticker, other) = timer_proxy(&["ticker", "other", "stamp"]);
        let (_guard, mut rx) = p.live.register();
        let mut client = p.locals.subscribe();
        p.spawn_timers();
        p.spawn_timers(); // a second call starts nothing
        schedule_for(&p, "ticker", 0, "hb");
        schedule_for(&p, "ticker", 60_000, "later");
        let sent = next(&mut rx).await;
        assert_eq!(sent.get("op").and_then(Val::as_i64), Some(3));
        assert_eq!(sent.str_at(&["d", "tag"]), Some("hb"));
        assert_eq!(
            sent.get("d").and_then(|d| d.get("n")).and_then(Val::as_i64),
            Some(1),
            "the queued send went through the Send chain once"
        );
        let behind = next(&mut rx).await;
        assert_eq!(behind.get("op").and_then(Val::as_i64), Some(5));
        assert_eq!(
            behind.get("d").and_then(|d| d.get("n")),
            None,
            "a send queued while chaining is not chained again"
        );
        let local = tokio::time::timeout(Duration::from_secs(5), client.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(local.payload.get("d"), Some(&Val::Str("local".into())));
        assert_eq!(ticker.1.load(Ordering::Relaxed), 1);
        assert_eq!(
            other.1.load(Ordering::Relaxed),
            0,
            "only the scheduler gets it"
        );
        assert_eq!(p.shared.timers.pending("ticker"), 1, "the later one waits");
        p.shared.timers.cancel("ticker", "later");
        assert_eq!(p.shared.timers.pending("ticker"), 0);
    }

    /// A timer that waits for an answer, as a lookup does: `slow` takes `HOLD`, and cancels `next`.
    struct Waits(Manifest, std::sync::Mutex<Vec<String>>);

    const HOLD: Duration = Duration::from_millis(1500);

    impl Plugin for Waits {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(e, EventKind::Dispatch { name } if *name == TIMER_EVENT)
        }
        fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
            if let Event::Dispatch { payload, .. } = e {
                let tag = payload.str_at(&["d", "tag"]).unwrap_or("").to_string();
                let slow = tag == "slow" || tag == "late:1";
                self.1.lock().unwrap().push(tag);
                if slow {
                    tokio::task::block_in_place(|| std::thread::sleep(HOLD));
                    host.cancel_schedule("next");
                    self.1.lock().unwrap().push("done".into());
                }
            }
            Verdict::Pass
        }
    }

    /// ValidUser's timer took 2.5 s for its lookups, and every other plugin's timers (a click's
    /// answer, a clock) waited for it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_timer_that_waits_holds_up_only_its_own_plugin() {
        let (p, _, _) = timer_proxy(&["ticker", "stamp"]);
        let waits = Arc::new(Waits(manifest("other"), std::sync::Mutex::default()));
        assert!(p.chain.swap_dynamic(waits.clone()));
        let mut cfg = (*p.cfg()).clone();
        cfg.set_enabled("other", true).unwrap();
        p.apply(cfg);
        let (_guard, mut rx) = p.live.register();
        p.spawn_timers();
        schedule_for(&p, "other", 0, "slow");
        while waits.1.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let started = std::time::Instant::now();
        schedule_for(&p, "other", 200, "next");
        schedule_for(&p, "other", 201, "last");
        schedule_for(&p, "ticker", 100, "click");
        assert_eq!(next(&mut rx).await.str_at(&["d", "tag"]), Some("click"));
        let took = started.elapsed();
        println!("another plugin's timer, due after 100 ms, fired after {took:?}");
        assert_eq!(
            *waits.1.lock().unwrap(),
            ["slow"],
            "it waited for the slow one"
        );
        // The plugin's own ones wait, and the slow one could still cancel what was due meanwhile.
        while waits.1.lock().unwrap().len() < 3 {
            assert!(started.elapsed() < HOLD * 10);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(*waits.1.lock().unwrap(), ["slow", "done", "last"]);
    }

    /// Two plugins' late updates of one message build on each other: the second one's timer waits
    /// for the first one's, whose update goes out when it ends.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn late_updates_go_out_one_after_the_other() {
        let (p, _, _) = timer_proxy(&["ticker", "stamp"]);
        let waits = Arc::new(Waits(manifest("other"), std::sync::Mutex::default()));
        assert!(p.chain.swap_dynamic(waits.clone()));
        let mut cfg = (*p.cfg()).clone();
        cfg.set_enabled("other", true).unwrap();
        p.apply(cfg);
        let (_guard, mut rx) = p.live.register();
        p.spawn_timers();
        let started = std::time::Instant::now();
        schedule_for(&p, "other", 0, "late:1");
        schedule_for(&p, "ticker", 150, "late:1");
        assert_eq!(next(&mut rx).await.str_at(&["d", "tag"]), Some("late:1"));
        assert!(started.elapsed() >= HOLD, "{:?}", started.elapsed());
    }

    #[tokio::test]
    async fn a_timer_of_a_disabled_plugin_is_skipped() {
        let (p, ticker, _) = timer_proxy(&["stamp"]);
        let (_guard, mut rx) = p.live.register();
        p.fire_timer("ticker", "hb");
        assert_eq!(ticker.1.load(Ordering::Relaxed), 0);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_rest_path_send_reaches_the_live_gateway_at_once() {
        let (p, _, _) = timer_proxy(&["ticker", "stamp"]);
        let mut body = None;
        // No connection yet: dropped, nothing breaks.
        p.on_request("POST", "/ping", &mut body);
        let (_guard, mut rx) = p.live.register();
        assert_eq!(
            p.on_request("POST", "/ping", &mut body),
            RequestOutcome::Forward { changed: false }
        );
        let sent = rx.try_recv().expect("sent before on_request returned");
        assert_eq!(sent.get("op").and_then(Val::as_i64), Some(4));
        assert_eq!(
            sent.get("d").and_then(|d| d.get("n")).and_then(Val::as_i64),
            Some(1)
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn queued_sends_pass_the_send_chain_once_and_a_drop_holds() {
        let (p, _, _) = timer_proxy(&["stamp"]);
        let out = p.chain_queued(vec![(3, Val::map()), (8, Val::map())]);
        let ops: Vec<_> = out
            .iter()
            .map(|v| v.get("op").and_then(Val::as_i64).unwrap())
            .collect();
        assert_eq!(ops, vec![3, 5, 8]);
        let n = |v: &Val| v.get("d").and_then(|d| d.get("n")).and_then(Val::as_i64);
        assert_eq!(n(&out[0]), Some(1));
        assert_eq!(n(&out[1]), None);
        assert_eq!(n(&out[2]), Some(1));
        assert!(p.chain_queued(vec![(9, Val::map())]).is_empty(), "dropped");
        // With the Send plugin off the frames pass untouched.
        let (p, _, _) = timer_proxy(&[]);
        let out = p.chain_queued(vec![(3, Val::map())]);
        assert_eq!(out, vec![queued_frame(3, Val::map())]);
    }

    /// Wants `GET /gifs/search` and answers it with what `Host::request_query` gives; on the
    /// response, writes it into the body.
    struct QueryEcho(Manifest);

    impl Plugin for QueryEcho {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(
                e,
                EventKind::RestRequest {
                    route: "/gifs/search",
                    ..
                } | EventKind::RestResponse {
                    route: "/gifs/search",
                    ..
                }
            )
        }
        fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
            let q = Val::Str(host.request_query().unwrap_or_else(|| "none".into()));
            match e {
                Event::RestRequest { .. } => Verdict::Reply {
                    status: 200,
                    body: Some(q),
                },
                Event::RestResponse { body, .. } => {
                    *body = q;
                    Verdict::Changed
                }
                _ => Verdict::Pass,
            }
        }
    }

    #[test]
    fn plugins_read_the_query_of_the_call_they_handle() {
        let dir = std::env::temp_dir().join(format!("phoecord-test-query-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let chain = Chain::new(vec![Box::new(QueryEcho(manifest("query_echo")))]);
        let mut cfg = Config::default();
        cfg.set_enabled("query_echo", true).unwrap();
        let p = Proxy::new(paths, cfg, chain, false).unwrap();
        // The route alone decides `wants`; the query never shows up in it.
        assert!(p.wants_request("GET", "/gifs/search"));
        let mut body = None;
        assert_eq!(
            p.on_request_with_query("GET", "/gifs/search", Some("q=cat&limit=5"), &mut body),
            RequestOutcome::Reply {
                status: 200,
                body: Some(Val::Str("q=cat&limit=5".into()))
            }
        );
        // No query (and the old entry point) reads as `None`.
        assert_eq!(
            p.on_request("GET", "/gifs/search", &mut body),
            RequestOutcome::Reply {
                status: 200,
                body: Some(Val::Str("none".into()))
            }
        );
        let mut v = Val::map();
        assert!(p.on_response_with_query("GET", "/gifs/search", Some("q=dog"), 200, &mut v));
        assert_eq!(v, Val::Str("q=dog".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_track_answers_science_locally() {
        let p = test_proxy(false);
        assert!(p.wants_request("POST", "/science"));
        assert!(!p.wants_request("GET", "/users/@me"));
        let mut body = None;
        assert_eq!(
            p.on_request("POST", "/science", &mut body),
            RequestOutcome::Reply {
                status: 204,
                body: None
            }
        );
        assert_eq!(
            p.on_request("GET", "/users/@me", &mut body),
            RequestOutcome::Forward { changed: false }
        );
    }

    #[test]
    fn dispatch_goes_through_the_chain_only_when_enabled() {
        let off = test_proxy(false);
        assert!(!off.gateway_active());
        let r = off.on_dispatch(msg());
        assert!(!r.changed && r.sends.is_empty());

        let on = test_proxy(true);
        assert!(on.gateway_active());
        let r = on.on_dispatch(msg());
        assert!(r.changed && !r.drop);
        assert_eq!(r.payload.str_at(&["d", "content"]), Some("rewritten"));
        assert_eq!(r.sends.len(), 1);
        // Account learned the channel's guild-less message without choking.
        assert!(on.shared.account.lock().unwrap().user_id.is_none());
    }

    #[test]
    fn reload_switches_plugins_and_keeps_the_old_config_on_error() {
        let p = test_proxy(false);
        assert_eq!(p.chain.enabled_ids(), vec!["no_track".to_string()]);
        let mut cfg = (*p.cfg()).clone();
        cfg.set_enabled("rewrite", true).unwrap();
        p.apply(cfg);
        assert_eq!(p.chain.enabled_ids().len(), 2);
        std::fs::create_dir_all(p.paths.config.parent().unwrap()).unwrap();
        std::fs::write(&p.paths.config, "listen = [").unwrap();
        assert!(Config::load(&p.paths.config).is_err());
        assert_eq!(
            p.chain.enabled_ids().len(),
            2,
            "a broken file changes nothing"
        );
    }
}
