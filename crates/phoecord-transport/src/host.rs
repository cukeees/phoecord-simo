//! [`ProxyHost`]: the [`Host`] the engine hands to plugins, plus the state it reads (account, KV
//! store, rate limits). The only network-shaped part is the [`Network`] a transport supplies.

use crate::account::Account;
use crate::client_link::{Asked, ClientLinkSink, NoClientLinks};
use crate::config::Config;
use crate::message_command::{MessageCommandSink, NoMessageCommands};
use crate::modal::{ModalSink, NoModals};
use crate::streamer_mode::{NoStreamerMode, StreamerModeSink};
use crate::timers::Timers;
use phoecord_core::client_link::ClientLink;
use phoecord_core::{ChainHost, FilePart, Host, HostResponse, MessageCommand, Modal, Val};
use phoecord_i18n::PluginStrings;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// At most this many Discord API calls a second across all plugins.
pub const GLOBAL_PER_SECOND: usize = 5;

/// What a transport supplies for `Host::rest`, `Host::rest_files` and `Host::fetch`: the client's
/// own Discord session and the outgoing HTTPS. Everything about headers, TLS and the upstream
/// proxy stays behind it. `upstream` is the raw `upstream` setting of the config (`None` or empty
/// means connect directly); the implementation parses it and reports a bad value as an `Err`.
pub trait Network: Send + Sync {
    /// The UI locale already supplied on an authenticated Discord API request.
    fn discord_locale(&self, _user: Option<u64>) -> Option<String> {
        None
    }
    /// Whether the client's session is known, so `rest` can be made as the client.
    fn signed_in(&self) -> bool;

    /// A Discord API call as the client's own session of `account`, never another account's;
    /// `None`: the account is unknown, the session seen last.
    fn rest(
        &self,
        account: Option<u64>,
        method: &str,
        route: &str,
        body: Option<&Val>,
        upstream: Option<&str>,
    ) -> Result<HostResponse, String>;

    /// A Discord API call with files (`multipart/form-data`), as [`Network::rest`].
    fn rest_files(
        &self,
        account: Option<u64>,
        method: &str,
        route: &str,
        payload: Option<&Val>,
        files: &[FilePart],
        upstream: Option<&str>,
    ) -> Result<HostResponse, String>;

    /// HTTPS to an outside host of the plugin's `fetch` list (`allowed`), without credentials.
    fn fetch(
        &self,
        allowed: &[String],
        method: &str,
        url: &str,
        body: Option<&Val>,
        upstream: Option<&str>,
    ) -> Result<HostResponse, String>;

    /// [`Network::fetch_with`] plus an `Authorization: Bearer` the host adds itself. Only
    /// [`ProxyHost`]'s grant ([`BEARER_GRANT`]) calls it. The default refuses.
    #[allow(clippy::too_many_arguments)]
    fn fetch_bearer(
        &self,
        allowed: &[String],
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        bearer: &str,
        body: Option<&Val>,
        upstream: Option<&str>,
    ) -> Result<HostResponse, String> {
        let _ = (allowed, method, url, headers, bearer, body, upstream);
        Err("this transport cannot send a bearer token".into())
    }

    /// [`Network::fetch`] with the caller's extra request headers.
    fn fetch_with(
        &self,
        allowed: &[String],
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&Val>,
        upstream: Option<&str>,
    ) -> Result<HostResponse, String>;
}

/// The only plugin and host a request may carry `Authorization: Bearer` to (task 2.3.17: the
/// Spotify player's buttons call Spotify's API with the token Discord holds for the user).
pub const BEARER_GRANT: (&str, &str) = ("spotify_controls", "api.spotify.com");

/// A transport without network access: every call fails with a clear error.
pub struct NoNetwork;

const NO_NETWORK: &str = "this transport has no network access for plugins";

impl Network for NoNetwork {
    fn signed_in(&self) -> bool {
        false
    }
    fn rest(
        &self,
        _: Option<u64>,
        _: &str,
        _: &str,
        _: Option<&Val>,
        _: Option<&str>,
    ) -> Result<HostResponse, String> {
        Err(NO_NETWORK.into())
    }
    fn rest_files(
        &self,
        _: Option<u64>,
        _: &str,
        _: &str,
        _: Option<&Val>,
        _: &[FilePart],
        _: Option<&str>,
    ) -> Result<HostResponse, String> {
        Err(NO_NETWORK.into())
    }
    fn fetch(
        &self,
        _: &[String],
        _: &str,
        _: &str,
        _: Option<&Val>,
        _: Option<&str>,
    ) -> Result<HostResponse, String> {
        Err(NO_NETWORK.into())
    }
    fn fetch_with(
        &self,
        _: &[String],
        _: &str,
        _: &str,
        _: &[(&str, &str)],
        _: Option<&Val>,
        _: Option<&str>,
    ) -> Result<HostResponse, String> {
        Err(NO_NETWORK.into())
    }
}

/// At most `max` hits per key within `window`.
pub struct RateLimiter {
    max: usize,
    window: Duration,
    hits: HashMap<String, VecDeque<Instant>>,
}

impl RateLimiter {
    pub fn new(max: usize, window: Duration) -> RateLimiter {
        RateLimiter {
            max,
            window,
            hits: HashMap::new(),
        }
    }

    /// Record a hit for `key` at `now` and say whether it is within the limit.
    pub fn allow(&mut self, key: &str, now: Instant) -> bool {
        self.check(key, now).is_ok()
    }

    /// Record a hit for `key` at `now`, or refuse it with how long until the next hit fits.
    pub fn check(&mut self, key: &str, now: Instant) -> Result<(), Duration> {
        let q = self.hits.entry(key.to_string()).or_default();
        while q
            .front()
            .is_some_and(|t| now.saturating_duration_since(*t) >= self.window)
        {
            q.pop_front();
        }
        if q.len() >= self.max {
            let oldest = q.front().copied().unwrap_or(now);
            return Err(self
                .window
                .saturating_sub(now.saturating_duration_since(oldest)));
        }
        q.push_back(now);
        Ok(())
    }
}

/// Per-plugin key/value files: `data/plugins/<id>/kv.json`, cached in memory, written atomically.
pub struct KvStore {
    dir: PathBuf,
    cache: HashMap<String, serde_json::Map<String, serde_json::Value>>,
    /// `false` for a read-only host: [`KvStore::set`] then changes the memory copy only.
    persist: bool,
}

impl KvStore {
    pub fn new(plugins_dir: PathBuf) -> KvStore {
        KvStore {
            dir: plugins_dir,
            cache: HashMap::new(),
            persist: true,
        }
    }

    /// A store that reads `kv.json` files but never writes one (see [`Shared::read_only`]).
    pub fn memory_only(plugins_dir: PathBuf) -> KvStore {
        KvStore {
            persist: false,
            ..KvStore::new(plugins_dir)
        }
    }

    fn file(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("kv.json")
    }

    /// The keys of `id`. An error when its file is there but cannot be read now (a backup or a
    /// virus scanner holds it): it is not taken for an empty one, which the next save would make
    /// it.
    fn map(
        &mut self,
        id: &str,
    ) -> std::io::Result<&mut serde_json::Map<String, serde_json::Value>> {
        if !self.cache.contains_key(id) {
            let loaded = match std::fs::read(self.file(id)) {
                Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                    tracing::warn!("{id}: its stored values are damaged ({e}); it starts anew");
                    if self.persist {
                        // The next save would write over what may still be told from it.
                        let file = self.file(id);
                        let _ = std::fs::rename(&file, file.with_extension("json.damaged"));
                    }
                    Default::default()
                }),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
                Err(e) => return Err(e),
            };
            self.cache.insert(id.to_string(), loaded);
        }
        Ok(self.cache.get_mut(id).unwrap())
    }

    /// A copy of every key of `id`.
    pub fn dump(&mut self, id: &str) -> serde_json::Map<String, serde_json::Value> {
        self.map(id).map(|m| m.clone()).unwrap_or_default()
    }

    pub fn get(&mut self, id: &str, key: &str) -> Option<Val> {
        let map = self.map(id).ok()?;
        map.get(key).cloned().map(Val::from_json)
    }

    pub fn set(&mut self, id: &str, key: &str, value: &Val) -> std::io::Result<()> {
        self.map(id)?.insert(key.to_string(), value.to_json());
        if !self.persist {
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(self.map(id)?)?;
        let path = self.file(id);
        std::fs::create_dir_all(path.parent().unwrap())?;
        phoecord_core::atomic::write(&path, &bytes)
    }
}

/// Desktop notifications (D-Bus on Linux, toasts on Windows, Notification Center on macOS).
pub fn desktop_notify(title: &str, body: &str) {
    // Only that there was one: it may quote a message (KeywordNotify), and users post this log.
    tracing::info!("notify: a notification of {} bytes", body.len());
    if std::env::var_os("PHOECORD_NO_NOTIFY").is_some() {
        return;
    }
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        if let Err(e) = notify_rust::Notification::new()
            .appname("PhoeCord")
            .summary(&title)
            .body(&body)
            .show()
        {
            tracing::warn!("notification failed: {e}");
        }
    });
}

type Notifier = Box<dyn Fn(&str, &str) + Send + Sync>;

/// Discord API calls (`Host::rest`, `Host::rest_files`) one plugin may make per
/// [`PLUGIN_REST_WINDOW`]: the same 1 a second on average, with room for a short burst.
pub const PLUGIN_REST_BURST: usize = 5;
pub const PLUGIN_REST_WINDOW: Duration = Duration::from_secs(5);

/// Links one plugin may open in the client (`Host::open_link_in_client`) per
/// [`CLIENT_LINK_WINDOW`]: a person clicking about, not a loop.
pub const CLIENT_LINK_BURST: usize = 5;
pub const CLIENT_LINK_WINDOW: Duration = Duration::from_secs(10);

/// State shared by every [`ProxyHost`]. Each lock is taken per call, never held across the chain.
pub struct Shared {
    pub account: Mutex<Account>,
    /// The client's Discord session and the HTTP client behind `Host::rest` / `Host::fetch`,
    /// supplied by the transport.
    pub net: Arc<dyn Network>,
    rest_global: Mutex<RateLimiter>,
    kv: Mutex<KvStore>,
    plugins_dir: PathBuf,
    /// `config.toml`, for `Host::set_plugin_enabled` (empty in tests that never toggle).
    pub config_path: PathBuf,
    config_lock: Mutex<()>,
    notify_limit: Mutex<RateLimiter>,
    rest_limit: Mutex<RateLimiter>,
    client_link_limit: Mutex<RateLimiter>,
    notifier: Notifier,
    /// Pending plugin timers (`Host::schedule`), fired by the proxy's timer driver.
    pub timers: Arc<Timers>,
    /// What the dev console is attached to (task 1.3.9): log lines, plugin runs, replayable events.
    pub dev: Arc<crate::dev::DevBus>,
    /// The plugins' own strings (`Host::t`): built-in bundles and the `i18n/` of WASM packages.
    pub strings: Arc<PluginStrings>,
    /// `--lang`, the first source of the language `Host::t` answers in.
    lang_flag: RwLock<Option<String>>,
    /// The operating system language, looked up once (the last source before English).
    os_lang: OnceLock<Option<String>>,
    /// Where `Host::open_modal` shows a modal (task 2.3.12): [`NoModals`] until a host that
    /// draws the client's UI puts its own here.
    pub modals: Arc<dyn ModalSink>,
    /// Told of each `MESSAGE_CREATE` / `MESSAGE_UPDATE` as the plugins left it for the client, of
    /// each deletion as it came, and whether the frame was dropped. A host that runs the built-in
    /// plugins puts `phoecord_plugins::late::saw_frame` here.
    pub messages: fn(&str, &Val, bool),
    /// The account whose event opened each window, by plugin and window id.
    modal_accounts: Mutex<HashMap<(String, String), u64>>,
    /// Where `Host::message_command` sends the client's own reply and edit commands (task
    /// 2.4.18): [`NoMessageCommands`] until a host that drives the client's UI puts its own here.
    pub message_commands: Arc<dyn MessageCommandSink>,
    /// Where `Host::open_link_in_client` sends a channel or message link: [`NoClientLinks`] until
    /// a host that reaches the client's loader puts its own here.
    pub client_links: Arc<dyn ClientLinkSink>,
    /// Where `Host::set_streamer_mode` switches the client's streamer mode (P.73):
    /// [`NoStreamerMode`] until a host inside the client puts its own here. The observer behind
    /// the proxy may have one too: the switch is the client's own state, not the wire's.
    pub streamer_mode: Arc<dyn StreamerModeSink>,
    /// A host that only lets plugins learn (task 2.4.28): nothing is written to disk, nothing is
    /// scheduled and no plugin is switched. Set by [`Shared::read_only`] alone.
    read_only: bool,
}

impl Shared {
    /// Whether this host is read-only (see [`Shared::read_only`]).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Set the `--lang` value. `language` in the config and the OS language follow it.
    pub fn set_language_flag(&self, flag: Option<String>) {
        *self.lang_flag.write().unwrap() = flag;
    }

    /// Fix the OS language instead of asking the system (tests).
    pub fn set_os_language(&self, lang: Option<String>) {
        let _ = self.os_lang.set(lang);
    }

    /// The language plugins' strings are shown in: `--lang`, config `language`, the OS, `en`.
    pub(crate) fn language(&self, config: &Config) -> String {
        let os = self.os_lang.get_or_init(phoecord_i18n::detect_os_language);
        phoecord_i18n::resolve_language(
            self.lang_flag.read().unwrap().as_deref(),
            config.language.as_deref(),
            os.as_deref(),
        )
        .lang
    }
}

impl Shared {
    /// Write `enabled` for plugin `id` into `config.toml` (what `Host::set_plugin_enabled` and the
    /// dev console do). The caller applies the new config.
    pub fn persist_enabled(&self, id: &str, on: bool) -> Result<(), String> {
        self.persist(|cfg| cfg.set_enabled(id, on).map_err(|e| format!("{e:#}")))
            .map(drop)
    }

    /// Change `config.toml` with `edit` under the config lock: the file is read fresh, so edits
    /// made elsewhere (the CLI, the installer) are kept, and written back only when `edit`
    /// succeeds. Returns the saved config; the caller applies it. A missing file is started from
    /// the defaults (the PhoeCord settings tab, task 2.3.3, may be the first to write it).
    pub fn persist(
        &self,
        edit: impl FnOnce(&mut Config) -> Result<(), String>,
    ) -> Result<Config, String> {
        if self.read_only {
            return Err("this host is read-only".into());
        }
        let path = &self.config_path;
        if path.as_os_str().is_empty() {
            return Err("no config file".into());
        }
        let _guard = self.config_lock.lock().unwrap();
        let mut cfg = if path.exists() {
            Config::load(path).map_err(|e| format!("{e:#}"))?
        } else {
            Config::default()
        };
        edit(&mut cfg)?;
        cfg.save(path).map_err(|e| format!("{e:#}"))?;
        Ok(cfg)
    }

    /// Run `f` under the config lock, for a writer of `config.toml` that does not go through
    /// [`Shared::persist`] (the package store, task 2.3.3), so neither overwrites the other.
    pub fn with_config_lock<R>(&self, f: impl FnOnce() -> R) -> R {
        let _guard = self.config_lock.lock().unwrap();
        f()
    }

    /// The account whose event opened `plugin`'s window `modal`.
    pub(crate) fn modal_account(&self, plugin: &str, modal: &str) -> Option<u64> {
        let accounts = self.modal_accounts.lock().unwrap();
        accounts
            .get(&(plugin.to_string(), modal.to_string()))
            .copied()
    }

    pub(crate) fn forget_modal(&self, plugin: &str, modal: &str) {
        let key = (plugin.to_string(), modal.to_string());
        self.modal_accounts.lock().unwrap().remove(&key);
    }

    /// A package was removed: what is kept in memory of its data goes with its folder, so the same
    /// plugin installed again does not find (and write back) what the user deleted.
    pub fn forget_plugin(&self, id: &str) {
        self.kv.lock().unwrap().cache.remove(id);
        self.timers.forget(id);
    }

    /// Everything in `id`'s `kv.json`.
    pub fn kv_dump(&self, id: &str) -> serde_json::Value {
        serde_json::Value::Object(self.kv.lock().unwrap().dump(id))
    }
}

impl Shared {
    pub fn new(plugins_dir: PathBuf) -> Shared {
        Shared::with_notifier(plugins_dir, Box::new(desktop_notify))
    }

    pub fn with_notifier(plugins_dir: PathBuf, notifier: Notifier) -> Shared {
        Shared::with_parts(plugins_dir, notifier, Arc::new(NoNetwork))
    }

    /// State with the transport's `net` behind `Host::rest` and `Host::fetch`.
    pub fn with_network(plugins_dir: PathBuf, net: Arc<dyn Network>) -> Shared {
        Shared::with_parts(plugins_dir, Box::new(desktop_notify), net)
    }

    /// [`Shared::with_network`] with a notifier of the caller's own behind `Host::notify`.
    pub fn with_network_and_notifier(
        plugins_dir: PathBuf,
        net: Arc<dyn Network>,
        notifier: Notifier,
    ) -> Shared {
        Shared::with_parts(plugins_dir, notifier, net)
    }

    /// State for an observer that only lets plugins learn UI state from what the client decodes
    /// (task 2.4.28): no network ([`NoNetwork`]), a silent notifier, and read-only.
    /// `Host::kv_set` and `Host::append_data` succeed without touching the disk (the key/value
    /// store keeps the value in memory), `Host::schedule` and `Host::set_plugin_enabled` fail,
    /// and [`Shared::persist`] refuses, so the transport that owns the wire stays the only one
    /// that writes, sends or tells the user anything.
    pub fn read_only(plugins_dir: PathBuf) -> Shared {
        let mut shared = Shared::with_parts(
            plugins_dir.clone(),
            Box::new(|_, _| {}),
            Arc::new(NoNetwork),
        );
        shared.kv = Mutex::new(KvStore::memory_only(plugins_dir));
        shared.read_only = true;
        shared
    }

    fn with_parts(plugins_dir: PathBuf, notifier: Notifier, net: Arc<dyn Network>) -> Shared {
        Shared {
            account: Mutex::new(Account::default()),
            net,
            rest_global: Mutex::new(RateLimiter::new(GLOBAL_PER_SECOND, Duration::from_secs(1))),
            kv: Mutex::new(KvStore::new(plugins_dir.clone())),
            plugins_dir,
            config_path: PathBuf::new(),
            config_lock: Mutex::new(()),
            // 5 notifications a minute per plugin.
            notify_limit: Mutex::new(RateLimiter::new(5, Duration::from_secs(60))),
            // Discord API calls per plugin: 1 a second on average, in bursts of up to 5.
            rest_limit: Mutex::new(RateLimiter::new(PLUGIN_REST_BURST, PLUGIN_REST_WINDOW)),
            client_link_limit: Mutex::new(RateLimiter::new(CLIENT_LINK_BURST, CLIENT_LINK_WINDOW)),
            notifier,
            timers: Arc::new(Timers::default()),
            dev: Arc::new(crate::dev::DevBus::default()),
            strings: Arc::new(PluginStrings::new()),
            lang_flag: RwLock::new(None),
            os_lang: OnceLock::new(),
            modals: Arc::new(NoModals),
            messages: |_, _, _| {},
            modal_accounts: Mutex::default(),
            message_commands: Arc::new(NoMessageCommands),
            client_links: Arc::new(NoClientLinks),
            streamer_mode: Arc::new(NoStreamerMode),
            read_only: false,
        }
    }
}

/// The [`Host`] for one event: scoped to the plugin the chain announces through `begin_plugin`.
pub struct ProxyHost<'a> {
    shared: &'a Shared,
    config: &'a Config,
    plugin: String,
    /// `fetch` hosts of the plugin being run (its manifest).
    fetch_hosts: Vec<String>,
    /// Client → server payloads queued by plugins; the gateway sends them after the current frame.
    pub sends: Vec<(i64, Val)>,
    /// Server → client payloads queued by plugins with `Host::emit_dispatch`.
    pub locals: Vec<Val>,
    /// Query string of the REST call being handled ([`Host::request_query`]).
    query: Option<String>,
    /// The account of the connection the event arrived on (a gateway session, a REST token),
    /// when the transport knows it; `Host::self_id` answers it before the newest READY's account.
    session: Option<u64>,
    /// The event is something the user did as `session` (a click, a request), so what it starts
    /// (a window, a timer) stays that account's.
    acting: bool,
}

impl<'a> ProxyHost<'a> {
    pub fn new(shared: &'a Shared, config: &'a Config) -> ProxyHost<'a> {
        ProxyHost {
            shared,
            config,
            plugin: String::new(),
            fetch_hosts: Vec::new(),
            sends: Vec::new(),
            locals: Vec::new(),
            query: None,
            session: None,
            acting: false,
        }
    }

    /// The same host for an event of the connection that belongs to this account.
    pub fn with_session(mut self, account: Option<u64>) -> ProxyHost<'a> {
        self.session = account;
        self
    }

    /// The same host for something the user did as this account: the windows it opens and the
    /// timers it sets are the account's too.
    pub fn acting_as(mut self, account: Option<u64>) -> ProxyHost<'a> {
        self.session = account;
        self.acting = account.is_some();
        self
    }

    /// The account the event belongs to, when it is known.
    pub(crate) fn account(&self) -> Option<u64> {
        self.session
    }

    /// The account what this event starts belongs to.
    fn actor(&self) -> Option<u64> {
        self.session.filter(|_| self.acting)
    }

    /// The same host for one REST call with this query string (no leading `?`).
    pub fn with_query(mut self, query: Option<&str>) -> ProxyHost<'a> {
        self.query = query.filter(|q| !q.is_empty()).map(str::to_string);
        self
    }
}

impl ChainHost for ProxyHost<'_> {
    fn begin_plugin(&mut self, id: &str) {
        self.plugin.clear();
        self.plugin.push_str(id);
        self.fetch_hosts.clear();
    }

    fn set_fetch_hosts(&mut self, hosts: &[String]) {
        self.fetch_hosts = hosts.to_vec();
        self.fetch_hosts
            .extend(user_fetch_hosts(self.config, &self.plugin));
    }
}

/// Extra `fetch` hosts the user allowed for one plugin in `config.toml`
/// (`[plugins.<id>] fetch_hosts = ["lb.example.org"]`, task 2.4.2 c: a self-hosted ListenBrainz).
/// Only the user writes `config.toml`, never a plugin, so this widens nothing a plugin can choose.
/// Exact host names only: a pattern, a scheme, a port or a path is skipped.
pub fn user_fetch_hosts(config: &Config, plugin: &str) -> Vec<String> {
    let Some(list) = config
        .plugins
        .get(plugin)
        .and_then(|t| t.get("fetch_hosts"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|v| v.as_str())
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| is_plain_host(h))
        .collect()
}

/// `a.b` style DNS name: labels of `a-z`, `0-9` and `-`, at least two, none empty or starting or
/// ending with `-`.
fn is_plain_host(h: &str) -> bool {
    h.len() <= 253
        && h.contains('.')
        && h.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

impl ProxyHost<'_> {
    fn interface_locale(&self) -> String {
        let user = self.self_id();
        self.shared
            .net
            .discord_locale(user)
            .or_else(|| {
                self.shared
                    .account
                    .lock()
                    .unwrap()
                    .locales
                    .get(&user?)
                    .cloned()
            })
            .unwrap_or_else(|| self.shared.language(self.config))
    }
}
/// [`Host::trim_data`] on the file at `path`.
fn trim_file(path: &Path, max_bytes: u64) -> std::io::Result<()> {
    if max_bytes == 0 {
        return std::fs::remove_file(path);
    }
    if std::fs::metadata(path)?.len() <= max_bytes {
        return Ok(());
    }
    let all = std::fs::read(path)?;
    let keep = usize::try_from(max_bytes - max_bytes / 4).unwrap_or(usize::MAX);
    // From the first line that starts inside what is kept: no line is cut in two.
    let from = all.len().saturating_sub(keep);
    let start = match from.checked_sub(1) {
        Some(before) => all[before..]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(all.len(), |i| before + i + 1),
        None => 0,
    };
    phoecord_core::atomic::write(path, &all[start..])
}

/// Whether Windows reads `file` as a device (`NUL`, `com1.txt`), whatever its extension.
fn is_device_name(file: &str) -> bool {
    let lower = file.to_lowercase();
    let stem = lower.split('.').next().unwrap_or("").trim_end();
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|d| {
            stem.strip_prefix(d)
                .is_some_and(|n| n.chars().count() == 1 && !n.starts_with(char::is_alphabetic))
        })
}

/// Whether a plugin may write a file of this name in its folder: a bare name that means the same
/// file on every system (Windows reads `C:x` as a path on another drive, `x:y` as a stream of `x`
/// and drops trailing dots and spaces, and `PLUGIN~1.TOM` is a short name of another file), and none of the package's own files. A plugin that
/// appends to its `plugin.toml` would grant itself events and `fetch` hosts nobody agreed to.
fn is_data_name(file: &str) -> bool {
    const OWN: &[&str] = &[
        "plugin.toml",
        "plugin.wasm",
        "kv.json",
        "kv.json.tmp",
        ".catalog.json",
        "i18n",
    ];
    !file.is_empty()
        && !file.contains(['/', '\\', ':', '~'])
        && !is_device_name(file)
        && !file.chars().any(char::is_control)
        && !file.ends_with(['.', ' '])
        && !OWN.iter().any(|own| file.eq_ignore_ascii_case(own))
}

impl ProxyHost<'_> {
    /// Where the running plugin's data file `file` (a bare name) is.
    fn data_file(&self, file: &str) -> Result<PathBuf, String> {
        if self.plugin.is_empty() || !is_data_name(file) {
            return Err(format!("invalid data file name {file:?}"));
        }
        Ok(self.shared.plugins_dir.join(&self.plugin).join(file))
    }
}

impl Host for ProxyHost<'_> {
    fn setting(&self, key: &str) -> Option<Val> {
        // Built-in, read-only runtime value. No new public Host or WASM ABI.
        if self.plugin == "translate" && key == "_discord_interface_locale" {
            return Some(Val::Str(self.interface_locale()));
        }
        let v = self.config.plugins.get(&self.plugin)?.get(key)?;
        Some(Val::from_json(serde_json::to_value(v).ok()?))
    }

    fn kv_get(&self, key: &str) -> Option<Val> {
        self.shared.kv.lock().unwrap().get(&self.plugin, key)
    }

    fn kv_set(&mut self, key: &str, value: Val) {
        if let Err(e) = self
            .shared
            .kv
            .lock()
            .unwrap()
            .set(&self.plugin, key, &value)
        {
            tracing::warn!(plugin = %self.plugin, "could not save kv.json: {e}");
        }
    }

    fn self_id(&self) -> Option<u64> {
        self.session
            .or_else(|| self.shared.account.lock().unwrap().user_id)
    }

    fn self_ids(&self) -> Vec<u64> {
        let account = self.shared.account.lock().unwrap();
        let mut ids: Vec<u64> = account.known_ids.iter().copied().collect();
        ids.extend(account.user_id.into_iter().chain(self.session));
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    fn shown_accounts(&self) -> Vec<u64> {
        let (known, asked) = {
            let account = self.shared.account.lock().unwrap();
            (account.known_ids.clone(), account.account_at(None, None))
        };
        crate::on_screen::shown(&known, asked)
    }

    fn request_query(&self) -> Option<String> {
        self.query.clone()
    }

    fn phoenix_message(&self, channel_id: u64, message_id: u64) -> Option<Val> {
        crate::phoenix_store::message(channel_id, message_id).map(Val::from_json)
    }

    fn open_modal(&mut self, modal: Modal) -> Result<(), String> {
        modal.check().map_err(|e| e.to_string())?;
        // Before the window shows: its first answer may come at once.
        if let Some(account) = self.actor() {
            let key = (self.plugin.clone(), modal.id.clone());
            let mut accounts = self.shared.modal_accounts.lock().unwrap();
            accounts.insert(key, account);
        }
        self.shared
            .modals
            .open_as(self.session, &self.plugin, modal)
    }

    fn close_modal(&mut self, id: &str) {
        self.shared.forget_modal(&self.plugin, id);
        self.shared.modals.close(&self.plugin, id);
    }

    fn message_command(&mut self, command: MessageCommand, message_id: u64) -> Result<(), String> {
        self.shared
            .message_commands
            .run(&self.plugin, command, message_id)
    }

    fn open_link_in_client(&mut self, url: &str) -> Result<(), String> {
        let link = ClientLink::parse(url).ok_or("not a link to a Discord channel or message")?;
        let account = self.self_id().ok_or("no account is signed in yet")?;
        let several = self.self_ids().iter().any(|id| *id != account);
        self.shared
            .client_link_limit
            .lock()
            .unwrap()
            .check(&self.plugin, Instant::now())
            .map_err(|wait| format!("too many links; again in {} ms", wait.as_millis()))?;
        let asked = Asked {
            link,
            account,
            several,
        };
        self.shared.client_links.go(&self.plugin, asked)
    }

    fn set_streamer_mode(&mut self, on: bool) -> Result<(), String> {
        self.shared.streamer_mode.set(&self.plugin, on)
    }

    fn notify(&mut self, title: &str, body: &str) {
        let ok = self
            .shared
            .notify_limit
            .lock()
            .unwrap()
            .allow(&self.plugin, Instant::now());
        if ok {
            (self.shared.notifier)(title, body);
        } else {
            tracing::debug!(plugin = %self.plugin, "notification dropped: rate limit");
        }
    }

    fn log(&mut self, message: &str) {
        tracing::info!(plugin = %self.plugin, "{message}");
        self.shared.dev.log(&self.plugin, message);
    }

    fn t(&self, key: &str, args: &[(&str, &str)]) -> String {
        let lang = self.shared.language(self.config);
        self.shared.strings.t(&self.plugin, &lang, key, args)
    }

    fn emit_send(&mut self, op: i64, payload: Val) {
        self.sends.push((op, payload));
    }

    fn emit_dispatch(&mut self, payload: Val) {
        self.locals.push(payload);
    }

    fn schedule(&mut self, after_ms: u64, tag: &str) -> Result<(), String> {
        if self.shared.read_only {
            return Err("this host is read-only: nothing can be scheduled".into());
        }
        self.shared
            .timers
            .schedule_as(self.actor(), &self.plugin, after_ms, tag, Instant::now())
    }

    fn schedule_as_event(&mut self, after_ms: u64, tag: &str) -> Result<(), String> {
        if self.shared.read_only {
            return Err("this host is read-only: nothing can be scheduled".into());
        }
        self.shared
            .timers
            .schedule_as(self.session, &self.plugin, after_ms, tag, Instant::now())
    }

    fn cancel_schedule(&mut self, tag: &str) {
        self.shared.timers.cancel(&self.plugin, tag);
    }

    fn plugin_enabled(&self, id: &str) -> Option<bool> {
        Some(self.config.is_enabled(id))
    }

    fn set_plugin_enabled(&mut self, id: &str, on: bool) -> Result<(), String> {
        if self.shared.read_only {
            return Err("this host is read-only: no plugin can be switched".into());
        }
        self.shared.persist_enabled(id, on)
    }

    fn set_setting(&mut self, key: &str, value: Val) -> Result<(), String> {
        if self.shared.read_only {
            return Err("this host is read-only: no setting can be written".into());
        }
        let value = crate::config::toml_of(&value)
            .ok_or_else(|| format!("{key}: not a value a setting can hold"))?;
        let plugin = self.plugin.clone();
        self.shared
            .persist(|cfg| {
                cfg.set_plugin_setting(&plugin, key, value)
                    .map_err(|e| format!("{e:#}"))
            })
            .map(drop)
    }

    fn guild_emojis(&self, guild_id: u64) -> Vec<u64> {
        let a = self.shared.account.lock().unwrap();
        let mut v: Vec<u64> = a
            .guild_emojis
            .get(&guild_id)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        v.sort_unstable();
        v
    }

    fn channel_guild(&self, channel_id: u64) -> Option<u64> {
        self.shared
            .account
            .lock()
            .unwrap()
            .channel_guild
            .get(&channel_id)
            .copied()
    }

    fn append_data(&mut self, file: &str, line: &str) -> Result<(), String> {
        use std::io::Write;
        let path = self.data_file(file)?;
        if self.shared.read_only {
            return Ok(());
        }
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(path.parent().unwrap())?;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            writeln!(f, "{line}")
        };
        write().map_err(|e| e.to_string())
    }

    fn trim_data(&mut self, file: &str, max_bytes: u64) -> Result<(), String> {
        let path = self.data_file(file)?;
        if self.shared.read_only {
            return Ok(());
        }
        match trim_file(&path, max_bytes) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    fn rest(
        &mut self,
        method: &str,
        route: &str,
        body: Option<&Val>,
    ) -> Result<HostResponse, String> {
        self.rest_gate()?;
        let account = self.self_id();
        self.shared
            .net
            .rest(account, method, route, body, self.upstream())
    }

    fn rest_files(
        &mut self,
        method: &str,
        route: &str,
        payload: Option<&Val>,
        files: &[FilePart],
    ) -> Result<HostResponse, String> {
        self.rest_gate()?;
        let account = self.self_id();
        self.shared
            .net
            .rest_files(account, method, route, payload, files, self.upstream())
    }

    fn fetch(
        &mut self,
        method: &str,
        url: &str,
        body: Option<&Val>,
    ) -> Result<HostResponse, String> {
        self.shared
            .net
            .fetch(&self.fetch_hosts, method, url, body, self.upstream())
    }

    fn fetch_with(
        &mut self,
        method: &str,
        url: &str,
        headers: &[(&str, &str)],
        body: Option<&Val>,
    ) -> Result<HostResponse, String> {
        // The one credential a plugin may send: a bearer token for Spotify's API, from the
        // Spotify player plugin only. Everything else with an `Authorization` falls through to
        // the refusal in `net_rules::fetch_headers`.
        let (grant_plugin, grant_host) = BEARER_GRANT;
        let is_auth = |n: &str| n.trim().eq_ignore_ascii_case("authorization");
        if self.plugin == grant_plugin
            && headers.iter().any(|(n, _)| is_auth(n))
            && crate::net_rules::parse_fetch_url(url)
                .is_ok_and(|u| u.host.eq_ignore_ascii_case(grant_host))
        {
            let mut bearers = headers.iter().filter(|(n, _)| is_auth(n));
            let token = bearers
                .next()
                .and_then(|(_, v)| v.strip_prefix("Bearer "))
                .filter(|_| bearers.next().is_none())
                .ok_or("only one `Authorization: Bearer <token>` header is allowed")?;
            let rest: Vec<(&str, &str)> = headers
                .iter()
                .copied()
                .filter(|(n, _)| !is_auth(n))
                .collect();
            return self.shared.net.fetch_bearer(
                &self.fetch_hosts,
                method,
                url,
                &rest,
                token,
                body,
                self.upstream(),
            );
        }
        self.shared.net.fetch_with(
            &self.fetch_hosts,
            method,
            url,
            headers,
            body,
            self.upstream(),
        )
    }
}

impl ProxyHost<'_> {
    /// Sign-in and the per-plugin and global caps shared by `rest` and `rest_files`.
    fn rest_gate(&mut self) -> Result<(), String> {
        if !self.shared.net.signed_in() {
            return Err("client not signed in yet".into());
        }
        self.rest_limits(Instant::now())
    }

    /// The per-plugin and global caps at `now`. A refusal says how long to wait, like a 429.
    fn rest_limits(&mut self, now: Instant) -> Result<(), String> {
        let per_plugin = self
            .shared
            .rest_limit
            .lock()
            .unwrap()
            .check(&self.plugin, now);
        if let Err(wait) = per_plugin {
            return Err(format!(
                "rate limited: at most {PLUGIN_REST_BURST} Discord API calls per {} s per plugin, retry in {:.1}s",
                PLUGIN_REST_WINDOW.as_secs(),
                wait.as_secs_f32()
            ));
        }
        if let Err(wait) = self.shared.rest_global.lock().unwrap().check("all", now) {
            return Err(format!(
                "rate limited: at most {GLOBAL_PER_SECOND} Discord API calls per second in total, retry in {:.1}s",
                wait.as_secs_f32()
            ));
        }
        Ok(())
    }

    /// The `upstream` setting for the transport's [`Network`]; empty counts as unset.
    fn upstream(&self) -> Option<&str> {
        self.config
            .upstream
            .as_deref()
            .filter(|s| !s.trim().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("phoecord-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_plugin_writes_its_own_setting_and_nothing_else() {
        let dir = temp("set-setting");
        let mut shared = Shared::new(dir.join("plugins"));
        shared.config_path = dir.join("config.toml");
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("permissions_viewer");
        h.set_setting("permissionsSortOrder", Val::Int(1)).unwrap();
        let saved = Config::load(&shared.config_path).unwrap();
        assert_eq!(
            saved.plugins["permissions_viewer"].get("permissionsSortOrder"),
            Some(&toml::Value::Integer(1))
        );
        // Only its own table: the others are as they were.
        let mut others = saved.plugins.clone();
        others.remove("permissions_viewer");
        let mut defaults = Config::default().plugins;
        defaults.remove("permissions_viewer");
        assert_eq!(others, defaults);
        // Not a setting, or not a setting's shape: refused, the file stays.
        assert!(h.set_setting("enabled", Val::Bool(false)).is_err());
        assert!(h.set_setting("bad key", Val::Int(1)).is_err());
        assert!(h.set_setting("x", Val::Null).is_err());
        let again = Config::load(&shared.config_path).unwrap();
        assert_eq!(again.plugins, saved.plugins);
        // A read-only host (the loader's observer) writes nothing.
        let observer = Shared::read_only(dir.join("plugins"));
        let mut h = ProxyHost::new(&observer, &cfg);
        h.begin_plugin("permissions_viewer");
        assert!(h.set_setting("permissionsSortOrder", Val::Int(0)).is_err());
    }

    #[test]
    fn persist_reads_fresh_writes_on_success_and_starts_from_defaults() {
        let dir = temp("persist");
        let mut shared = Shared::new(dir.join("plugins"));
        assert!(shared.persist(|_| Ok(())).is_err(), "no config path");
        shared.config_path = dir.join("config.toml");

        let cfg = shared
            .persist(|c| c.set_enabled("clear_urls", true).map_err(|e| e.to_string()))
            .unwrap();
        assert!(cfg.is_enabled("clear_urls"));
        assert!(cfg.is_enabled("no_track"), "started from the defaults");

        // An edit made elsewhere in the meantime is kept.
        let mut other = Config::load(&shared.config_path).unwrap();
        other.language = Some("ru".into());
        other.save(&shared.config_path).unwrap();
        let cfg = shared.persist(|_| Ok(())).unwrap();
        assert_eq!(cfg.language.as_deref(), Some("ru"));

        let before = std::fs::read_to_string(&shared.config_path).unwrap();
        let err = shared.persist(|c| {
            c.language = Some("en".into());
            Err("refused".into())
        });
        assert_eq!(err.err().as_deref(), Some("refused"));
        assert_eq!(
            std::fs::read_to_string(&shared.config_path).unwrap(),
            before
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_user_can_add_fetch_hosts_for_one_plugin_only() {
        let cfg: Config = toml::from_str(
            "[plugins.music_rich_presence]
fetch_hosts = [\"LB.example.org \", \"*.evil.com\",              \"https://x.org\", \"x.org:443\", \"nodot\", 5]
",
        )
        .unwrap();
        let shared = Shared::new(temp("fetchhosts"));
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("music_rich_presence");
        h.set_fetch_hosts(&["api.listenbrainz.org".into()]);
        assert_eq!(h.fetch_hosts, ["api.listenbrainz.org", "lb.example.org"]);
        h.begin_plugin("other");
        h.set_fetch_hosts(&[]);
        assert!(h.fetch_hosts.is_empty());
    }

    #[test]
    fn kv_round_trip_survives_a_restart() {
        let dir = temp("kv");
        let cfg = Config::default();
        let shared = Shared::new(dir.clone());
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("a");
        assert_eq!(h.kv_get("n"), None);
        h.kv_set("n", Val::Int(7));
        h.begin_plugin("b");
        assert_eq!(h.kv_get("n"), None, "plugins do not share a store");
        // A fresh Shared reads the file back.
        let shared2 = Shared::new(dir.clone());
        let mut h2 = ProxyHost::new(&shared2, &cfg);
        h2.begin_plugin("a");
        assert_eq!(h2.kv_get("n"), Some(Val::Int(7)));
        assert!(dir.join("a").join("kv.json").exists());
        assert!(!dir.join("a").join("kv.json.tmp").exists());
    }

    #[test]
    fn a_damaged_store_is_put_aside() {
        let dir = temp("kv-damaged");
        let file = dir.join("a/kv.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, r#"{"pins":[1,2"#).unwrap();
        let mut seen = KvStore::memory_only(dir.clone());
        assert_eq!(seen.get("a", "pins"), None);
        assert!(file.exists(), "a read-only host moves nothing");
        let mut kv = KvStore::new(dir.clone());
        kv.set("a", "n", &Val::Int(1)).unwrap();
        let aside = std::fs::read_to_string(dir.join("a/kv.json.damaged")).unwrap();
        assert_eq!(aside, r#"{"pins":[1,2"#);
        assert_eq!(KvStore::new(dir).get("a", "n"), Some(Val::Int(1)));
    }

    /// A `kv.json` another program holds at the first read keeps what is in it.
    #[cfg(windows)]
    #[test]
    fn a_locked_store_is_not_taken_for_an_empty_one() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = temp("kv-locked");
        KvStore::new(dir.clone())
            .set("a", "pins", &Val::Int(7))
            .unwrap();
        let mut kv = KvStore::new(dir.clone());
        let mut exclusive = std::fs::OpenOptions::new();
        let held = exclusive
            .read(true)
            .share_mode(0)
            .open(kv.file("a"))
            .unwrap();
        assert_eq!(kv.get("a", "pins"), None);
        assert!(kv.set("a", "other", &Val::Int(1)).is_err());
        drop(held);
        kv.set("a", "other", &Val::Int(1)).unwrap();
        assert_eq!(kv.get("a", "pins"), Some(Val::Int(7)));
        assert_eq!(KvStore::new(dir.clone()).dump("a").len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Another process may be at its own write of the same file: neither uses a temporary file the
    /// other one knows (here that name cannot be written at all).
    #[test]
    fn saving_does_not_share_a_temporary_file() {
        let dir = temp("own-tmp");
        for taken in ["config.toml.tmp", "a/kv.json.tmp", "a/log.jsonl.tmp"] {
            std::fs::create_dir_all(dir.join(taken)).unwrap();
        }
        Config::default().save(&dir.join("config.toml")).unwrap();
        let mut kv = KvStore::new(dir.clone());
        kv.set("a", "n", &Val::Int(7)).unwrap();
        let log = dir.join("a").join("log.jsonl");
        std::fs::write(&log, "old line\nnew\n").unwrap();
        trim_file(&log, 8).unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "new\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_read_only_host_writes_nothing_and_schedules_nothing() {
        let dir = temp("read-only");
        let cfg_path = dir.join("config.toml");
        let mut shared = Shared::read_only(dir.join("plugins"));
        shared.config_path = cfg_path.clone();
        assert!(shared.is_read_only());
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        // The value is remembered for the session, so a plugin still reads back what it set.
        h.kv_set("n", Val::Int(7));
        assert_eq!(h.kv_get("n"), Some(Val::Int(7)));
        h.append_data("log.jsonl", "{\"a\":1}").unwrap();
        assert!(
            h.append_data("../x", "l").is_err(),
            "names are still checked"
        );
        assert!(h.schedule(10, "tag").is_err());
        assert!(h.set_plugin_enabled("message_logger", true).is_err());
        assert!(shared.persist_enabled("message_logger", true).is_err());
        // Silent: no toast.
        h.notify("title", "body");
        assert!(h.rest("GET", "/users/@me", None).is_err());
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "nothing was written under the data dir"
        );
        assert!(!cfg_path.exists());
    }

    #[test]
    fn append_data_adds_lines_inside_the_plugin_dir() {
        let dir = temp("append");
        let shared = Shared::new(dir.clone());
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        h.append_data("log.jsonl", "{\"a\":1}").unwrap();
        h.append_data("log.jsonl", "{\"a\":2}").unwrap();
        let text = std::fs::read_to_string(dir.join("p").join("log.jsonl")).unwrap();
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            vec!["{\"a\":1}", "{\"a\":2}"]
        );
        assert!(h.append_data("../x", "l").is_err());
        assert!(h.append_data(r"a\b", "l").is_err());
    }

    #[test]
    fn a_plugin_cannot_write_its_own_package_or_leave_its_folder() {
        let dir = temp("append-own");
        let shared = Shared::new(dir.clone());
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        for bad in [
            "plugin.toml",
            "PLUGIN.TOML",
            "plugin.toml.",
            "plugin.toml ",
            "plugin.toml::$DATA",
            "PLUGIN~1.TOM",
            "NUL",
            "com1.txt",
            "plugin.wasm",
            "kv.json",
            ".catalog.json",
            "i18n",
            "C:phoecord-escaped.txt",
            "a:b",
            "a\0",
            "..",
            ".",
            "",
        ] {
            assert!(h.append_data(bad, "x").is_err(), "{bad:?}");
            assert!(h.trim_data(bad, 0).is_err(), "{bad:?}");
        }
        assert!(!dir.join("p").exists());
        h.append_data("quests.v2.jsonl", "x").unwrap();
    }

    #[test]
    fn a_removed_packages_values_are_not_kept_in_memory() {
        let dir = temp("kv-forget");
        let shared = Shared::new(dir.clone());
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        h.kv_set("token", Val::Int(7));
        h.schedule(1000, "tick").unwrap();
        std::fs::remove_dir_all(dir.join("p")).unwrap();
        shared.forget_plugin("p");
        // Installed again: it starts empty, and no timer of the old one is left.
        assert_eq!(h.kv_get("token"), None);
        assert_eq!(shared.timers.pending("p"), 0);
    }

    #[test]
    fn trim_data_drops_the_oldest_lines_and_zero_deletes_the_file() {
        let dir = temp("trim");
        let shared = Shared::new(dir.clone());
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        let file = dir.join("p").join("log.jsonl");
        assert_eq!(h.trim_data("log.jsonl", 100), Ok(()), "no file yet");
        for i in 10..30 {
            h.append_data("log.jsonl", &format!("line {i}")).unwrap();
        }
        let read = || std::fs::read_to_string(&file).unwrap();
        // 20 lines of 8 bytes: at the limit nothing goes.
        h.trim_data("log.jsonl", 160).unwrap();
        assert_eq!(read().len(), 160);
        // 75 of 100 bytes hold nine whole lines, the newest.
        h.trim_data("log.jsonl", 100).unwrap();
        assert_eq!(read().lines().count(), 9);
        assert!(read().starts_with("line 21\n") && read().ends_with("line 29\n"));
        h.append_data("log.jsonl", "line 30").unwrap();
        assert_eq!(read().lines().count(), 10);
        assert_eq!(std::fs::read_dir(dir.join("p")).unwrap().count(), 1);
        h.trim_data("log.jsonl", 0).unwrap();
        assert!(!file.exists());
        assert!(h.trim_data("../x", 0).is_err());
    }

    #[test]
    fn plugins_can_be_switched_through_the_host() {
        let dir = temp("toggle");
        let cfg_path = dir.join("config.toml");
        Config::default().save(&cfg_path).unwrap();
        let mut shared = Shared::new(dir.clone());
        shared.config_path = cfg_path.clone();
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        assert_eq!(h.plugin_enabled("no_track"), Some(true));
        assert_eq!(h.plugin_enabled("message_logger"), Some(false));
        h.set_plugin_enabled("message_logger", true).unwrap();
        assert!(
            Config::load(&cfg_path)
                .unwrap()
                .is_enabled("message_logger")
        );
        assert!(h.set_plugin_enabled("../x", true).is_err());
        h.emit_dispatch(Val::map());
        assert_eq!(h.locals.len(), 1);
    }

    #[test]
    fn discord_locale_is_account_specific_and_falls_back_to_host() {
        let shared = Shared::new(temp("locale"));
        shared.set_os_language(Some("en".into()));
        let config = Config::default();
        let host = ProxyHost::new(&shared, &config).with_session(Some(9));
        assert_eq!(host.interface_locale(), "en");
        shared.account.lock().unwrap().track("READY",&Val::from_json(serde_json::json!({"user":{"id":"9","locale":"de"},"user_settings":{"locale":"ru"}})));
        assert_eq!(host.interface_locale(), "ru");
        shared.account.lock().unwrap().track(
            "USER_UPDATE",
            &Val::from_json(serde_json::json!({"id":"9","locale":"fr"})),
        );
        assert_eq!(host.interface_locale(), "fr");
        assert_eq!(
            ProxyHost::new(&shared, &config)
                .with_session(Some(3))
                .interface_locale(),
            "en"
        );
    }

    #[test]
    fn strings_come_from_the_plugin_bundle_in_the_configured_language() {
        let shared = Shared::new(temp("strings"));
        shared.set_os_language(Some("en".into()));
        shared
            .strings
            .set("p", "en", "hi = Hello, { $who }!\nonly-en = English");
        shared.strings.set("p", "ru", "hi = Привет, { $who }!");
        let ru: Config = toml::from_str("language = \"ru\"\n").unwrap();
        let en = Config::default();
        let mut h = ProxyHost::new(&shared, &ru);
        h.begin_plugin("p");
        assert_eq!(h.t("hi", &[("who", "Мир")]), "Привет, Мир!");
        assert_eq!(h.t("only-en", &[]), "English", "falls back to English");
        assert_eq!(h.t("nope", &[]), "nope", "then to the key");
        h.begin_plugin("q");
        assert_eq!(
            h.t("hi", &[]),
            "hi",
            "another plugin's bundle is not visible"
        );
        let mut h = ProxyHost::new(&shared, &en);
        h.begin_plugin("p");
        assert_eq!(h.t("hi", &[("who", "World")]), "Hello, World!");
        // `--lang` beats the config.
        shared.set_language_flag(Some("en".into()));
        let mut h = ProxyHost::new(&shared, &ru);
        h.begin_plugin("p");
        assert_eq!(h.t("hi", &[("who", "World")]), "Hello, World!");
    }

    #[test]
    fn rate_limiter_windows() {
        let mut r = RateLimiter::new(2, Duration::from_secs(60));
        let t = Instant::now();
        assert!(r.allow("a", t));
        assert!(r.allow("a", t));
        assert!(!r.allow("a", t));
        assert!(r.allow("b", t), "keys are independent");
        assert!(r.allow("a", t + Duration::from_secs(61)));
    }

    /// A network that records what reached it.
    #[derive(Default)]
    struct Spy(std::sync::Mutex<Vec<String>>);

    impl Network for Spy {
        fn signed_in(&self) -> bool {
            true
        }
        fn rest(
            &self,
            _: Option<u64>,
            _: &str,
            _: &str,
            _: Option<&Val>,
            _: Option<&str>,
        ) -> Result<HostResponse, String> {
            Err("no".into())
        }
        fn rest_files(
            &self,
            _: Option<u64>,
            _: &str,
            _: &str,
            _: Option<&Val>,
            _: &[FilePart],
            _: Option<&str>,
        ) -> Result<HostResponse, String> {
            Err("no".into())
        }
        fn fetch(
            &self,
            _: &[String],
            _: &str,
            _: &str,
            _: Option<&Val>,
            _: Option<&str>,
        ) -> Result<HostResponse, String> {
            Err("no".into())
        }
        fn fetch_with(
            &self,
            _: &[String],
            _: &str,
            url: &str,
            headers: &[(&str, &str)],
            _: Option<&Val>,
            _: Option<&str>,
        ) -> Result<HostResponse, String> {
            self.0
                .lock()
                .unwrap()
                .push(format!("plain {url} {}", headers.len()));
            Ok(HostResponse::new(200))
        }
        fn fetch_bearer(
            &self,
            _: &[String],
            method: &str,
            url: &str,
            headers: &[(&str, &str)],
            bearer: &str,
            _: Option<&Val>,
            _: Option<&str>,
        ) -> Result<HostResponse, String> {
            self.0
                .lock()
                .unwrap()
                .push(format!("bearer {method} {url} {bearer} {}", headers.len()));
            Ok(HostResponse::new(200))
        }
    }

    fn fetch_as(
        plugin: &str,
        url: &str,
        auth: &str,
    ) -> (Result<HostResponse, String>, Vec<String>) {
        let spy = Arc::new(Spy::default());
        let shared = Shared::with_network(temp("bearer"), spy.clone());
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin(plugin);
        h.set_fetch_hosts(&["api.spotify.com".into(), "example.org".into()]);
        let got = h.fetch_with(
            "GET",
            url,
            &[("Authorization", auth), ("Accept", "x")],
            None,
        );
        let seen = spy.0.lock().unwrap().clone();
        (got, seen)
    }

    #[test]
    fn only_the_spotify_player_may_send_a_bearer_and_only_to_spotifys_api() {
        let url = "https://api.spotify.com/v1/me/player";
        let (got, seen) = fetch_as("spotify_controls", url, "Bearer abc.def-1_2");
        assert!(got.is_ok());
        assert_eq!(seen, [format!("bearer GET {url} abc.def-1_2 1")]);
        // Another plugin: its Authorization reaches the plain path, which refuses it.
        let (_, seen) = fetch_as("other", url, "Bearer abc");
        assert_eq!(seen, [format!("plain {url} 2")]);
        // Another host, even for the Spotify plugin.
        let (_, seen) = fetch_as("spotify_controls", "https://example.org/x", "Bearer abc");
        assert_eq!(seen, ["plain https://example.org/x 2"]);
        // Not a bearer, or two of them.
        let (got, seen) = fetch_as("spotify_controls", url, "Basic abc");
        assert!(got.is_err() && seen.is_empty());
    }

    #[test]
    fn a_plugin_may_burst_five_discord_calls_and_keeps_one_a_second_on_average() {
        let shared = Shared::new(temp("rest-limit"));
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        let t = Instant::now();
        let ms = |n: u64| t + Duration::from_millis(n);
        // Five quick calls (200 ms apart, like an edit then a delete) are fine.
        for i in 0..5 {
            h.rest_limits(ms(i * 200)).unwrap();
        }
        let err = h.rest_limits(ms(1000)).unwrap_err();
        assert!(
            err.starts_with(
                "rate limited: at most 5 Discord API calls per 5 s per plugin, retry in "
            ),
            "{err}"
        );
        assert!(err.ends_with("retry in 4.0s"), "{err}");
        assert!(h.rest_limits(ms(4999)).is_err());
        // The first call leaves the window after 5 s.
        h.rest_limits(ms(5000)).unwrap();
        // Over a long run the average stays at one call a second.
        let mut ok = 6;
        for i in 0..200u64 {
            if h.rest_limits(ms(5001 + i * 100)).is_ok() {
                ok += 1;
            }
        }
        // 25.1 s in total: at most 5 per started 5 s window.
        assert!(ok <= 30, "{ok} calls in about 25 s");
        // Another plugin has its own budget; the global cap still applies across plugins.
        let shared = Shared::new(temp("rest-global"));
        let mut h = ProxyHost::new(&shared, &cfg);
        for id in ["a", "b", "c", "d", "e"] {
            h.begin_plugin(id);
            h.rest_limits(t).unwrap();
        }
        h.begin_plugin("f");
        let err = h.rest_limits(t).unwrap_err();
        assert!(
            err.starts_with(
                "rate limited: at most 5 Discord API calls per second in total, retry in "
            ),
            "{err}"
        );
    }

    #[test]
    fn timers_are_scheduled_for_the_current_plugin() {
        let shared = Shared::new(temp("timers"));
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        assert!(h.schedule(100, "x").is_err(), "no plugin announced yet");
        h.begin_plugin("p");
        h.schedule(100, "x").unwrap();
        h.schedule(100, "x").unwrap();
        h.begin_plugin("q");
        h.schedule(100, "x").unwrap();
        h.cancel_schedule("x");
        assert_eq!(shared.timers.pending("p"), 2, "q cancels only its own");
        assert_eq!(shared.timers.pending("q"), 0);
        assert!(h.schedule(24 * 60 * 60 * 1000 + 1, "far").is_err());
    }

    #[test]
    fn notify_is_limited_to_five_a_minute_per_plugin() {
        let seen = Arc::new(Mutex::new(0usize));
        let s = seen.clone();
        let shared = Shared::with_notifier(
            temp("notify"),
            Box::new(move |_, _| *s.lock().unwrap() += 1),
        );
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        for _ in 0..8 {
            h.notify("t", "b");
        }
        assert_eq!(*seen.lock().unwrap(), 5);
        h.begin_plugin("q");
        h.notify("t", "b");
        assert_eq!(*seen.lock().unwrap(), 6);
    }

    #[test]
    fn a_host_can_bring_its_own_network_and_notifier() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let into = seen.clone();
        let shared = Shared::with_network_and_notifier(
            temp("net-notify"),
            Arc::new(NoNetwork),
            Box::new(move |title, body| into.lock().unwrap().push(format!("{title}: {body}"))),
        );
        let cfg = Config::default();
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("p");
        h.notify("t", "b");
        assert_eq!(*seen.lock().unwrap(), ["t: b"]);
    }

    #[test]
    fn settings_come_from_the_current_plugin_table() {
        let cfg: Config =
            toml::from_str("[plugins.fake_nitro]\nemoji_size = 64\nhyperlinks = true\n").unwrap();
        let shared = Shared::new(temp("settings"));
        let mut h = ProxyHost::new(&shared, &cfg);
        h.begin_plugin("fake_nitro");
        assert_eq!(h.setting("emoji_size"), Some(Val::Int(64)));
        assert_eq!(h.setting("hyperlinks"), Some(Val::Bool(true)));
        assert_eq!(h.setting("missing"), None);
        h.begin_plugin("unknown_plugin");
        assert_eq!(h.setting("emoji_size"), None);
    }

    #[test]
    fn two_accounts_each_connection_reads_its_own_self_id() {
        let shared = Shared::new(temp("two-accounts"));
        let cfg = Config::default();
        for id in ["1", "2"] {
            shared.account.lock().unwrap().track(
                "READY",
                &Val::from_json(
                    serde_json::from_str(&format!(r#"{{"user":{{"id":"{id}"}}}}"#)).unwrap(),
                ),
            );
        }
        // The newest READY (account 2) is only the fallback for an unknown connection.
        let unknown = ProxyHost::new(&shared, &cfg);
        assert_eq!(unknown.self_id(), Some(2));
        let first = ProxyHost::new(&shared, &cfg).with_session(Some(1));
        assert_eq!(first.self_id(), Some(1));
        let second = ProxyHost::new(&shared, &cfg).with_session(Some(2));
        assert_eq!(second.self_id(), Some(2));
        // Every host knows both accounts.
        for h in [&unknown, &first, &second] {
            assert_eq!(h.self_ids(), vec![1, 2]);
        }
    }

    #[test]
    fn account_facts_and_send_queue() {
        let shared = Shared::new(temp("account"));
        let cfg = Config::default();
        shared.account.lock().unwrap().track(
            "READY",
            &Val::from_json(
                serde_json::from_str(
                    r#"{"user":{"id":"1","username":"me"},
                        "guilds":[{"id":"10","emojis":[{"id":"100"},{"id":"101"}],"channels":[{"id":"11"}]}]}"#,
                )
                .unwrap(),
            ),
        );
        let mut h = ProxyHost::new(&shared, &cfg);
        assert_eq!(h.self_id(), Some(1));
        assert_eq!(h.guild_emojis(10), vec![100, 101]);
        assert_eq!(h.guild_emojis(99), Vec::<u64>::new());
        assert_eq!(h.channel_guild(11), Some(10));
        assert_eq!(h.channel_guild(12), None);
        h.emit_send(3, Val::map());
        assert_eq!(h.sends.len(), 1);
    }
}
