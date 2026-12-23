//! The proxy's end of the loader ↔ proxy IPC (protocol: [`phoecord_loader::ipc`]).
//!
//! `phoecord run` / `launch` call [`spawn`], which owns the per-user named pipe on Windows and the
//! per-user Unix socket on Linux (`phoecord_loader::pipe`, task 3.4.3: the loader is preloaded into
//! Linux Phoenix). Every connection is served on its own thread:
//! the proxy logs one `loader connected` line, answers `settings.get` / `settings.set` from
//! `config.toml` (the `[loader]` section only) and logs `ui.event` messages. Garbage, an
//! oversized line or a wrong protocol version drops the connection.
//!
//! The serving logic works on any `BufRead` / `Write`, so the tests run on every OS; only the
//! pipe or socket itself is OS code, and its `unsafe` lives in `phoecord_loader::pipe`.

use crate::config::Config;
use phoecord_loader::ipc::{self, Msg, Read1};
use phoecord_plugins::menu_gate::{self, Kind};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// Where loader settings live in `config.toml`: `[loader]`.
pub const SECTION: &str = "loader";

/// Longest setting key.
const MAX_KEY: usize = 64;

/// Most loader connections served at once. One client holds up to nine for as long as it runs
/// (the windows' poll and the pushes of the menu gate, MessageLogger, Translate, MentionAvatars,
/// USRBG, FakeNitro, SoundboardToVoice and SpotifyControls) and opens short ones beside them for
/// what its rows ask;
/// Stable and Canary may share this proxy.
#[cfg(any(windows, unix))]
const MAX_CONNECTIONS: usize = 64;

/// Where the proxy writes what the loader tells it (production: the `tracing` log).
pub type Sink = Arc<dyn Fn(String) + Send + Sync>;

/// What the loader's menu hook (2.3.5) needs from the plugin chain: the entries to show and a way
/// to run one. [`crate::Proxy`] is the real one; set it with [`set_ui`] before [`spawn`].
pub trait UiHost: Send + Sync {
    fn menu_items(&self) -> Vec<ipc::MenuItem>;
    /// The account the gateway's `READY` named.
    fn account_id(&self) -> Option<u64> {
        None
    }
    /// [`Account::told_of`](phoecord_transport::account::Account::told_of).
    fn accounts(&self) -> phoecord_transport::account::Told {
        Default::default()
    }
    fn menu_action(&self, plugin: &str, entry: &str, click: &ipc::Click) -> Result<(), String>;
    /// Who owns server `guild`, from what the gateway and REST answers told, or by asking Discord.
    fn guild_owner(&self, _guild: u64) -> Option<u64> {
        None
    }
    /// What the proxy fetched of a server the gateway never carried: `id`, `owner_id` and `roles`
    /// (the part the loader's names model reads). Already asked for by [`UiHost::guild_owner`].
    fn guild_data(&self, _guild: u64) -> Option<phoecord_core::Val> {
        None
    }
    /// What the user did with a window of one of the proxy's plugins.
    fn modal_event(&self, _plugin: &str, _event: phoecord_core::UiEvent<'_>) -> Result<(), String> {
        Err("no plugin chain here".into())
    }
    /// A visible row can ask the enabled WhoReacted plugin about an already known message.
    fn reactions(
        &self,
        _message: u64,
    ) -> Option<(Vec<phoecord_plugins::who_reacted::Shown>, bool)> {
        None
    }
    /// What the enabled AntiRickroll found in a message a row draws.
    fn rickroll(&self, _message: u64) -> Option<phoecord_plugins::anti_rickroll::Rickroll> {
        None
    }
    /// The enabled TimezoneDB's clock for a message a row draws. It can queue a lookup of that
    /// message's author, only when the client itself loaded the message.
    fn zone(&self, _message: u64) -> Option<phoecord_plugins::timezone_db::Clock> {
        None
    }
    /// The enabled TimezoneDB's clock of a user, for their context menu. It can queue a lookup.
    fn user_zone(&self, _user: u64) -> Option<phoecord_plugins::timezone_db::Clock> {
        None
    }
    /// The enabled FakeNitro's settings for received links; `None` while it is off.
    fn fake_nitro(&self) -> Option<phoecord_plugins::fake_nitro_view::Rules> {
        None
    }
    /// Every plugin the settings tab lists (2.3.3), labels in the user's language.
    fn plugins(&self) -> Vec<ipc::PluginInfo> {
        Vec::new()
    }
}

static UI: std::sync::OnceLock<Arc<dyn UiHost>> = std::sync::OnceLock::new();

/// Loader connections served now, by every pipe server of this process: how many each client's
/// process holds (`None`: a process the system did not tell).
static LOADERS: Mutex<BTreeMap<Option<u32>, usize>> = Mutex::new(BTreeMap::new());

fn loaders() -> std::sync::MutexGuard<'static, BTreeMap<Option<u32>, usize>> {
    LOADERS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One connection of `client` in [`LOADERS`], until it is dropped.
struct Connected(Option<u32>);

impl Connected {
    fn new(client: Option<u32>) -> Connected {
        *loaders().entry(client).or_default() += 1;
        Connected(client)
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        let mut all = loaders();
        if let Some(n) = all.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                all.remove(&self.0);
            }
        }
    }
}

/// How many loaders (one per Discord Phoenix running through this proxy) are connected now. A
/// running `phoecord run` installs a downloaded update only at zero (task 2.4.5, 2026-12-11).
pub fn loader_connections() -> usize {
    loaders().values().sum()
}

/// [`loader_connections`] of other clients than the process `own`.
pub fn loader_connections_beside(own: u32) -> usize {
    let all = loaders();
    let others = all.iter().filter(|(pid, _)| pid.is_some_and(|p| p != own));
    others.map(|(_, n)| n).sum()
}

/// The chain behind `menu.get` and `menu_action` for every loader connection (set once).
pub fn set_ui(ui: Arc<dyn UiHost>) {
    let _ = UI.set(ui);
}

/// The loader's settings, stored in the `[loader]` table of `config.toml`.
pub struct ConfigSettings {
    path: PathBuf,
    write: Mutex<()>,
}

impl ConfigSettings {
    pub fn new(path: PathBuf) -> ConfigSettings {
        ConfigSettings {
            path,
            write: Mutex::new(()),
        }
    }

    fn check_key(key: &str) -> Result<(), String> {
        let ok = !key.is_empty()
            && key.len() <= MAX_KEY
            && key
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if ok {
            Ok(())
        } else {
            Err(format!(
                "invalid key {key:?}: 1-{MAX_KEY} characters of letters, digits, _ and -"
            ))
        }
    }

    /// The value of `[loader] <key>`; `None` when it is not set.
    pub fn get(&self, key: &str) -> Result<Option<Value>, String> {
        Self::check_key(key)?;
        if !self.path.exists() {
            return Ok(None);
        }
        let cfg = Config::load(&self.path).map_err(|e| format!("{e:#}"))?;
        let Some(toml::Value::Table(t)) = cfg.extra.get(SECTION) else {
            return Ok(None);
        };
        match t.get(key) {
            Some(v) => serde_json::to_value(v).map(Some).map_err(|e| e.to_string()),
            None => Ok(None),
        }
    }

    /// Sets `[loader] <key>`; only booleans, numbers and strings are stored.
    pub fn set(&self, key: &str, value: Value) -> Result<(), String> {
        Self::check_key(key)?;
        let v: toml::Value =
            serde_json::from_value(value).map_err(|_| "value must be a scalar".to_string())?;
        if matches!(
            v,
            toml::Value::Array(_) | toml::Value::Table(_) | toml::Value::Datetime(_)
        ) {
            return Err("value must be a boolean, a number or a string".into());
        }
        let _guard = self.write.lock().unwrap();
        let mut cfg = Config::load_or_init(&self.path).map_err(|e| format!("{e:#}"))?;
        let entry = cfg
            .extra
            .entry(SECTION)
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let toml::Value::Table(t) = entry else {
            return Err(format!("`{SECTION}` in the config is not a table"));
        };
        t.insert(key.to_string(), v);
        cfg.save(&self.path).map_err(|e| format!("{e:#}"))
    }
}

/// Serves one connection until the loader closes it or sends something invalid. Returns why it
/// ended, for the log.
pub fn serve_connection<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    settings: &ConfigSettings,
    sink: &Sink,
) -> String {
    let mut hello: Option<Msg> = None;
    let mut status: Option<Msg> = None;
    let mut announced = false;
    let announce = |hello: &Option<Msg>, status: &Option<Msg>, announced: &mut bool| {
        if !*announced
            && let Some(h) = hello
            && let Some(line) = ipc::describe_connection(h, status.as_ref())
        {
            *announced = true;
            sink(line);
        }
    };
    // The account panel this connection tells of, if it does.
    let mut panel: Option<PanelEntry> = None;
    let end = loop {
        let line = match ipc::read_line(&mut reader) {
            Err(e) => break format!("read failed: {e}"),
            Ok(Err(e)) => break format!("dropped: {e}"),
            Ok(Ok(Read1::Eof)) => break "closed".to_string(),
            Ok(Ok(Read1::Line(l))) => l,
        };
        let msg = match ipc::decode_line(&line) {
            Ok(m) => m,
            Err(e) => break format!("dropped: {e}"),
        };
        match msg {
            Msg::Hello { pid, .. } => {
                // QuickMention's paste (P.42) goes to the client's window, not the proxy's.
                phoecord_loader::ui::clipboard::set_client_pid(pid);
                hello = Some(msg);
            }
            Msg::Status { .. } => {
                status = Some(msg);
                announce(&hello, &status, &mut announced);
            }
            Msg::SettingsGet { id, key } => {
                let reply = match settings.get(&key) {
                    Ok(value) => Msg::SettingsValue {
                        id,
                        key,
                        value,
                        error: None,
                    },
                    Err(error) => Msg::SettingsValue {
                        id,
                        key,
                        value: None,
                        error: Some(error),
                    },
                };
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::SettingsSet { id, key, value } => {
                let reply = match settings.set(&key, value.clone()) {
                    Ok(()) => Msg::SettingsValue {
                        id,
                        key,
                        value: Some(value),
                        error: None,
                    },
                    Err(error) => Msg::SettingsValue {
                        id,
                        key,
                        value: None,
                        error: Some(error),
                    },
                };
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::SettingsValue { .. } => break "dropped: a reply sent to the proxy".to_string(),
            Msg::UiEvent { name, payload } if name == "menu_action" => {
                match (ipc::parse_menu_action(&payload), UI.get()) {
                    (Some((plugin, entry, click)), Some(ui)) => {
                        // A click that reached no plugin is said at info: with the click not
                        // logged, a menu entry that does nothing could not be told from one
                        // that was never clicked.
                        match ui.menu_action(&plugin, &entry, &click) {
                            // Said for the live checks: which plugin heard which entry (no ids).
                            Ok(()) => tracing::info!(
                                "loader {} menu click {plugin}/{entry} given to {plugin}",
                                click.menu
                            ),
                            Err(e) => tracing::info!(
                                "loader {} menu click {plugin}/{entry} ran nothing: {e}",
                                click.menu
                            ),
                        }
                    }
                    (None, _) => {
                        tracing::debug!("loader menu_action without its fields: {payload}")
                    }
                    (_, None) => tracing::debug!("loader menu_action, but no plugin chain here"),
                }
            }
            Msg::UiEvent { name, payload } if name == "modal_event" => {
                match (ipc::parse_modal_event(&payload), UI.get()) {
                    (Some((plugin, event)), Some(ui)) => {
                        if let Err(e) = ui.modal_event(plugin, event) {
                            tracing::debug!("loader modal_event {plugin}: {e}");
                        }
                    }
                    _ => tracing::debug!("loader modal_event not run: {payload}"),
                }
            }
            Msg::UiEvent { name, payload } => {
                let payload = payload.to_string();
                let shown: String = payload.chars().take(200).collect();
                tracing::debug!("loader ui.event {name}: {shown}");
            }
            Msg::AccountGet { id } => {
                let user_id = UI.get().and_then(|ui| ui.account_id());
                let told = UI.get().map(|ui| ui.accounts()).unwrap_or_default();
                let reply = Msg::AccountValue {
                    id,
                    user_id,
                    accounts: told.accounts,
                    shown: told.shown,
                    first: told.first,
                };
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::NamesGet { id } => {
                let facts = phoecord_plugins::names::shared_names().facts();
                let facts = facts.iter().filter_map(|f| serde_json::to_value(f).ok());
                // Your friends' ids (QuickSwitcherFilter) come from the same `READY`s.
                let friends = phoecord_plugins::quick_switcher_filter::shared_friends().told();
                let friends = friends.iter().filter_map(|f| serde_json::to_value(f).ok());
                let facts = facts.chain(friends);
                let lines = ipc::names_lines(id, facts.collect());
                if let Err(e) = lines.iter().try_for_each(|m| reply_to(&mut writer, m)) {
                    break format!("write failed: {e}");
                }
            }
            Msg::OwnerGet { id, guild } => {
                let owner = UI.get().and_then(|ui| ui.guild_owner(guild));
                let data = UI
                    .get()
                    .and_then(|ui| ui.guild_data(guild))
                    .map(|v| v.to_json())
                    .filter(|v| v.to_string().len() < phoecord_loader::ipc::MAX_LINE / 2);
                let reply = Msg::OwnerValue {
                    id,
                    guild,
                    owner,
                    data,
                };
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::MembersGet { id, guild } => {
                let counts = phoecord_plugins::member_count::shared_counts().of(guild);
                let reply = Msg::MembersValue {
                    id,
                    guild,
                    members: counts.and_then(|c| c.members),
                    online: counts.and_then(|c| c.online),
                };
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::CallGet { id } => {
                let call = phoecord_plugins::call_timer::shared_call();
                let reply = Msg::CallValue {
                    id,
                    millis: call.elapsed().map(|d| d.as_millis() as u64),
                    streaming: call.streaming(),
                };
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::MenuGet { id } => {
                let items = UI.get().map(|ui| ui.menu_items()).unwrap_or_default();
                if let Err(e) = reply_to(&mut writer, &Msg::MenuItems { id, items }) {
                    break format!("write failed: {e}");
                }
            }
            Msg::TimeoutGet { id, message } => {
                let now_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as i64);
                let timeout = phoecord_plugins::show_timeout_duration::shared_timeouts()
                    .of_message(message, now_ms);
                let reply = Msg::TimeoutValue {
                    id,
                    until_ms: timeout.map(|t| t.until_ms),
                    hover_only: timeout.is_some_and(|t| t.hover_only),
                };
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::RickrollGet { id, message } => {
                let hit = UI.get().and_then(|ui| ui.rickroll(message));
                if let Err(e) = reply_to(&mut writer, &rickroll_reply(id, hit)) {
                    break format!("write failed: {e}");
                }
            }
            Msg::ZoneGet { id, message } => {
                let clock = UI.get().and_then(|ui| ui.zone(message));
                if let Err(e) = reply_to(&mut writer, &zone_reply(id, clock)) {
                    break format!("write failed: {e}");
                }
            }
            Msg::ZoneUserGet { id, user } => {
                let clock = UI.get().and_then(|ui| ui.user_zone(user));
                if let Err(e) = reply_to(&mut writer, &zone_reply(id, clock)) {
                    break format!("write failed: {e}");
                }
            }
            Msg::ReactionsGet { message } => {
                let snapshot = UI.get().and_then(|ui| ui.reactions(message));
                if let Err(e) = reply_to(&mut writer, &reactions_reply(message, snapshot)) {
                    break format!("write failed: {e}");
                }
            }
            Msg::MessageClick {
                id,
                message,
                count,
                ctrl,
                shift,
                backspace,
            } => {
                let reply = message_click_reply(id, message, count, ctrl, shift, backspace);
                if let Err(e) = reply_to(&mut writer, &reply) {
                    break format!("write failed: {e}");
                }
            }
            Msg::ModalPoll { id } => {
                let relay = crate::modal_relay::shared();
                let client = ipc::served_client();
                let op = relay.next(client, crate::modal_relay::WAIT);
                if let Err(e) = reply_to(&mut writer, &Msg::ModalOp { id, op }) {
                    relay.gone(client);
                    break format!("write failed: {e}");
                }
            }
            Msg::MenuShowGet { id, code, target } => {
                let shown = phoecord_plugins::menu_gate::answer(code, target);
                if let Err(e) = reply_to(&mut writer, &Msg::MenuShowValue { id, shown }) {
                    break format!("write failed: {e}");
                }
            }
            Msg::MenuGateSub { .. } => {
                // This connection now only carries pushes, until the loader goes.
                let end = serve_gate(
                    &mut writer,
                    &phoecord_plugins::menu_gate::snapshot,
                    GATE_TICK,
                );
                break end;
            }
            Msg::PhoenixStore { dir } => {
                // An absolute folder only: what the loader inside Phoenix found.
                let dir = PathBuf::from(dir);
                if dir.is_absolute() {
                    phoecord_transport::phoenix_store::set_data_dir(dir);
                }
            }
            Msg::AccountShown { user } => {
                let panel = panel.get_or_insert_with(PanelEntry::new);
                phoecord_transport::on_screen::put(panel.0, user);
            }
            Msg::LoggerKeptOwn { message } => {
                phoecord_plugins::message_logger::shared_marks().note_client_kept(message);
            }
            Msg::LoggerSub {
                id,
                keeps_own,
                reports_kept,
            } => {
                // This connection now only carries MessageLogger's marks, until the loader goes;
                // meanwhile its rows draw them, so the plugin leaves the text alone.
                let marks = phoecord_plugins::message_logger::shared_marks();
                marks.show_in_rows();
                if keeps_own {
                    marks.client_keeps_own();
                }
                let reports_kept = keeps_own && reports_kept;
                if reports_kept {
                    marks.kept_reports_on();
                }
                tracing::info!(
                    "message logger: loader subscribed (subscription {id}; {} now draw the rows, kept deletions are dropped for the client; the client keeps your own deleted messages: {keeps_own})",
                    marks.rows()
                );
                let end = serve_logger(&mut writer, &|| marks.all(), GATE_TICK);
                marks.rows_gone();
                if keeps_own {
                    marks.own_keeper_gone();
                }
                if reports_kept {
                    marks.kept_reports_gone();
                }
                tracing::info!(
                    "message logger: loader unsubscribed (subscription {id}: {end}; {} left{})",
                    marks.rows(),
                    if marks.rows() == 0 {
                        ", kept deletions go to the client as updates with their lines"
                    } else {
                        ""
                    }
                );
                break end;
            }
            Msg::AvatarsSub => break serve_avatars(&mut writer, GATE_TICK),
            Msg::PicturesSub { banner } => {
                break serve_pictures(
                    &mut writer,
                    &phoecord_plugins::picture_overrides::shared_pictures(),
                    banner,
                    GATE_TICK,
                );
            }
            Msg::TranslateDismiss { message } => {
                use phoecord_plugins::translate::{
                    ID, MENU_DISMISS, MessageTranslation, shared_translations,
                };
                let model = shared_translations();
                if matches!(
                    model.get(message),
                    Some(MessageTranslation::Translated { native: true, .. })
                ) {
                    let undone =
                        UI.get()
                            .zip(model.channel_of(message))
                            .is_some_and(|(ui, channel_id)| {
                                ui.menu_action(
                                    ID,
                                    MENU_DISMISS,
                                    &ipc::Click {
                                        menu: "message".into(),
                                        channel_id: Some(channel_id),
                                        message_id: Some(message),
                                        ..Default::default()
                                    },
                                )
                                .is_ok()
                            });
                    // Translate was switched off meanwhile: at least its caption goes away, and
                    // the original text is back when the channel is opened again.
                    if !undone {
                        model.dismiss(message);
                    }
                } else {
                    model.dismiss_card(message);
                }
            }
            Msg::TranslateSub => {
                break serve_translate(
                    &mut writer,
                    &phoecord_plugins::translate::shared_translations(),
                    GATE_TICK,
                );
            }
            Msg::MicSub { pid } => {
                break crate::mic_relay::shared().serve(&mut writer, pid, GATE_TICK);
            }
            Msg::MicDone { id, mic, full } => crate::mic_relay::shared().done(id, mic, full),
            Msg::VoiceOutcome { works } => crate::bypass_voice::report(works),
            Msg::FakeNitroSub => {
                break serve_fake_nitro(
                    &mut writer,
                    &phoecord_plugins::fake_nitro_view::shared_view(),
                    || UI.get().and_then(|ui| ui.fake_nitro()),
                    FAKE_TICK,
                );
            }
            Msg::SpotifySub => {
                #[cfg(windows)]
                crate::media::watch();
                break serve_spotify(
                    &mut writer,
                    &phoecord_plugins::spotify_controls::shared_player(),
                    GATE_TICK,
                );
            }
            Msg::ProfileGet { id, user } => {
                let (url, body) = crate::profile_cache::get(user).unzip();
                if let Err(e) = reply_to(&mut writer, &Msg::ProfileData { id, url, body }) {
                    break format!("write failed: {e}");
                }
            }
            Msg::MenuItems { .. }
            | Msg::PluginsList { .. }
            | Msg::AccountValue { .. }
            | Msg::NamesValue { .. }
            | Msg::OwnerValue { .. }
            | Msg::MembersValue { .. }
            | Msg::CallValue { .. }
            | Msg::ModalOp { .. }
            | Msg::TimeoutValue { .. }
            | Msg::RickrollValue { .. }
            | Msg::ZoneValue { .. }
            | Msg::ReactionsValue { .. }
            | Msg::MenuShowValue { .. }
            | Msg::MenuGatePush { .. }
            | Msg::LoggerPush { .. }
            | Msg::AvatarsPush { .. }
            | Msg::PicturesPush { .. }
            | Msg::TranslatePush { .. }
            | Msg::FakeNitroPush { .. }
            | Msg::SpotifyPush { .. }
            | Msg::MicPush { .. }
            | Msg::ProfileData { .. }
            | Msg::MessageCommands { .. } => {
                break "dropped: a reply sent to the proxy".to_string();
            }
            Msg::PluginsGet { id } => {
                let plugins = UI.get().map(|ui| ui.plugins()).unwrap_or_default();
                let (lines, dropped) = ipc::plugins_lines(id, plugins);
                if !dropped.is_empty() {
                    tracing::warn!(
                        "settings tab: too large for one IPC line, left out: {dropped:?}"
                    );
                }
                if let Err(e) = lines.iter().try_for_each(|m| reply_to(&mut writer, m)) {
                    break format!("write failed: {e}");
                }
            }
        }
    };
    announce(&hello, &status, &mut announced);
    end
}

/// One client's account panel in `phoecord_transport::on_screen`: gone with its connection.
struct PanelEntry(u64);

impl PanelEntry {
    fn new() -> PanelEntry {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        PanelEntry(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

impl Drop for PanelEntry {
    fn drop(&mut self) {
        phoecord_transport::on_screen::gone(self.0);
    }
}

/// How long the push of the menu gate's sets waits for a change before it sends a keep-alive (a
/// dead loader is found by the failed write) and looks again whatever was said.
const GATE_TICK: Duration = Duration::from_secs(10);
/// After a change, how long to wait for more of them: a burst of messages is one push.
const GATE_DEBOUNCE: Duration = Duration::from_millis(50);

/// What this connection's loader holds of each set of the menu gate.
#[derive(Default)]
struct GatePusher {
    sent: HashMap<Kind, HashSet<u64>>,
}

impl GatePusher {
    /// The lines that bring the loader's copy to what `snapshot` says now: each set whole the
    /// first time, then only the difference. Empty when nothing changed.
    fn next(&mut self, snapshot: &dyn Fn(Kind) -> Vec<u64>) -> Vec<Msg> {
        let mut out = Vec::new();
        for kind in Kind::ALL {
            let mut now = snapshot(kind);
            if now.len() > kind.cap() {
                now.drain(..now.len() - kind.cap());
            }
            let now_set: HashSet<u64> = now.iter().copied().collect();
            match self.sent.get(&kind) {
                None => out.extend(ipc::gate_lines(kind as u8, true, &now, &[])),
                Some(sent) => {
                    let add: Vec<u64> = now.iter().copied().filter(|i| !sent.contains(i)).collect();
                    let mut remove: Vec<u64> = sent
                        .iter()
                        .copied()
                        .filter(|i| !now_set.contains(i))
                        .collect();
                    remove.sort_unstable();
                    out.extend(ipc::gate_lines(kind as u8, false, &add, &remove));
                }
            }
            self.sent.insert(kind, now_set);
        }
        out
    }
}

/// Pushes the sets of the menu gate to the loader on `writer`: all of them at once, then the
/// difference after each change, until a write fails. Returns why it ended, for the log.
fn serve_gate<W: Write>(
    writer: &mut W,
    snapshot: &dyn Fn(Kind) -> Vec<u64>,
    tick: Duration,
) -> String {
    let mut pusher = GatePusher::default();
    loop {
        // Read the counter first: a change while this round runs makes the wait return at once.
        let seen = menu_gate::generation();
        let mut lines = pusher.next(snapshot);
        if lines.is_empty() {
            lines.push(Msg::MenuGatePush {
                kind: Kind::VoiceMessages as u8,
                reset: false,
                add: Vec::new(),
                remove: Vec::new(),
            });
        }
        if let Err(e) = lines.iter().try_for_each(|m| reply_to(writer, m)) {
            return format!("gate push: write failed: {e}");
        }
        if menu_gate::wait_changed(seen, tick) != seen {
            std::thread::sleep(GATE_DEBOUNCE);
        }
    }
}

/// An empty push is a keep-alive: a dead loader drops its subscription on the next write.
fn serve_avatars(writer: &mut impl Write, tick: Duration) -> String {
    let feed = phoecord_plugins::mention_avatars::shared_avatars().subscribe();
    loop {
        let users = feed.updates.recv_timeout(tick).unwrap_or_default();
        if let Err(e) = reply_to(writer, &Msg::AvatarsPush { users }) {
            return format!("avatars push: write failed: {e}");
        }
    }
}

/// What one loader holds of the proxy's banner overrides.
#[derive(Default)]
struct PicturePusher {
    sent: Option<HashMap<u64, String>>,
}

impl PicturePusher {
    /// The lines that bring the loader to `now`: everything with a reset the first time, the
    /// difference after that.
    fn next(&mut self, now: Vec<(u64, String)>) -> Vec<Msg> {
        let now: HashMap<u64, String> = now.into_iter().collect();
        let lines = match &self.sent {
            None => {
                let mut all: Vec<(u64, String)> =
                    now.iter().map(|(u, url)| (*u, url.clone())).collect();
                all.sort_unstable();
                ipc::pictures_lines(true, &all, &[])
            }
            Some(sent) => {
                let mut put: Vec<(u64, String)> = now
                    .iter()
                    .filter(|(u, url)| sent.get(u) != Some(url))
                    .map(|(u, url)| (*u, url.clone()))
                    .collect();
                put.sort_unstable();
                let mut gone: Vec<u64> = sent
                    .keys()
                    .filter(|u| !now.contains_key(u))
                    .copied()
                    .collect();
                gone.sort_unstable();
                ipc::pictures_lines(false, &put, &gone)
            }
        };
        self.sent = Some(now);
        lines
    }
}

/// Pushes the banner overrides of `model` (USRBG's, #978) to a loader whose banner detour reads
/// its own copy: all of them at once, then each change, until a write fails. While it runs the
/// plugin may edit profiles (`hook_remotely`). Returns why it ended, for the log.
fn serve_pictures<W: Write>(
    writer: &mut W,
    model: &Arc<phoecord_plugins::picture_overrides::PictureOverrides>,
    banner: bool,
    tick: Duration,
) -> String {
    use phoecord_plugins::picture_overrides::Picture;
    if !banner {
        return "pictures: the loader's banner detour is not in".to_string();
    }
    let _held = model.hook_remotely(Picture::Banner);
    tracing::info!("pictures: the loader's banner detour is in; USRBG gives banners through it");
    let mut pusher = PicturePusher::default();
    let mut told = false;
    loop {
        // Read the counter first: a change while this round runs makes the wait return at once.
        let seen = model.generation();
        let mut lines = pusher.next(model.banners());
        if !told
            && lines
                .iter()
                .any(|l| matches!(l, Msg::PicturesPush { banners, .. } if !banners.is_empty()))
        {
            told = true;
            tracing::info!("pictures: first banner pushed to the loader");
        }
        if lines.is_empty() {
            lines.push(Msg::PicturesPush {
                reset: false,
                banners: Vec::new(),
                remove: Vec::new(),
            });
        }
        if let Err(e) = lines.iter().try_for_each(|m| reply_to(writer, m)) {
            return format!("pictures push: write failed: {e}");
        }
        model.wait_changed(seen, tick);
    }
}

/// A MessageLogger mark as the pipe carries it.
fn wire_mark(id: u64, mark: &phoecord_plugins::message_logger::Mark) -> ipc::WireMark {
    ipc::WireMark {
        id,
        deleted: mark.deleted,
        deleted_at: mark.deleted_at,
        channel: mark.channel_id,
        posted_at: mark.posted_at.clone(),
        changes: mark
            .changes
            .iter()
            .map(|c| ipc::WireChange {
                text: c.text.clone(),
                removed: c.removed,
                at: c.at,
            })
            .collect(),
        current: (!mark.changes.is_empty()).then(|| mark.current.content.clone()),
        names: if mark.changes.is_empty() {
            Vec::new()
        } else {
            mark.names.clone()
        },
    }
}

type MarkList = Vec<(u64, phoecord_plugins::message_logger::Mark)>;

/// What this connection's loader holds of MessageLogger's marks.
#[derive(Default)]
struct LoggerPusher {
    sent: Option<HashMap<u64, ipc::WireMark>>,
}

impl LoggerPusher {
    /// The lines that bring the loader's copy to `now`: everything the first time, then the
    /// marks that changed and the ids that lost theirs. Empty when nothing changed.
    fn next(&mut self, now: &MarkList) -> Vec<Msg> {
        let now: HashMap<u64, ipc::WireMark> = now
            .iter()
            .map(|(id, mark)| (*id, wire_mark(*id, mark)))
            .collect();
        let lines = match &self.sent {
            None => {
                let mut all: Vec<ipc::WireMark> = now.values().cloned().collect();
                all.sort_by_key(|m| m.id);
                ipc::logger_lines(true, all, &[])
            }
            Some(sent) => {
                let mut put: Vec<ipc::WireMark> = now
                    .values()
                    .filter(|m| sent.get(&m.id) != Some(*m))
                    .cloned()
                    .collect();
                put.sort_by_key(|m| m.id);
                let mut gone: Vec<u64> = sent
                    .keys()
                    .copied()
                    .filter(|id| !now.contains_key(id))
                    .collect();
                gone.sort_unstable();
                if put.is_empty() && gone.is_empty() {
                    Vec::new()
                } else {
                    ipc::logger_lines(false, put, &gone)
                }
            }
        };
        self.sent = Some(now);
        lines
    }
}

/// Pushes MessageLogger's marks to the loader on `writer`: all of them at once, then what changed
/// after each change (the marks wake the menu gate's counter), until a write fails. Returns why
/// it ended, for the log.
fn serve_logger<W: Write>(writer: &mut W, marks: &dyn Fn() -> MarkList, tick: Duration) -> String {
    let mut pusher = LoggerPusher::default();
    loop {
        let seen = menu_gate::generation();
        let mut lines = pusher.next(&marks());
        if lines.is_empty() {
            lines.push(Msg::LoggerPush {
                reset: false,
                marks: Vec::new(),
                remove: Vec::new(),
            });
        }
        if let Err(e) = lines.iter().try_for_each(|m| reply_to(writer, m)) {
            return format!("logger push: write failed: {e}");
        }
        if menu_gate::wait_changed(seen, tick) != seen {
            std::thread::sleep(GATE_DEBOUNCE);
        }
    }
}

fn wire_translation_state(
    shown: phoecord_plugins::translate::MessageTranslation,
) -> ipc::WireTranslationState {
    use phoecord_plugins::translate::MessageTranslation;
    match shown {
        MessageTranslation::Translating => ipc::WireTranslationState::Translating,
        MessageTranslation::Translated {
            native,
            text,
            source_language,
        } => ipc::WireTranslationState::Translated {
            native,
            text,
            source_language,
        },
        MessageTranslation::Sent {
            original,
            source_language,
        } => ipc::WireTranslationState::Sent {
            original,
            source_language,
        },
        MessageTranslation::Failed { error } => ipc::WireTranslationState::Failed { error },
    }
}

/// What this connection's loader holds of Translate's translations and known message channels.
#[derive(Default)]
struct TranslatePusher {
    sent_entries: Option<HashMap<u64, ipc::WireTranslationState>>,
    sent_channels: HashMap<u64, u64>,
}

impl TranslatePusher {
    fn next(
        &mut self,
        entries: Vec<(u64, phoecord_plugins::translate::MessageTranslation)>,
        channels: Vec<(u64, u64)>,
    ) -> Vec<Msg> {
        let now_entries: HashMap<u64, ipc::WireTranslationState> = entries
            .into_iter()
            .map(|(id, shown)| (id, wire_translation_state(shown)))
            .collect();
        let now_channels: HashMap<u64, u64> = channels.into_iter().collect();
        let mut new_channels: Vec<(u64, u64)> = now_channels
            .iter()
            .filter(|(id, ch)| self.sent_channels.get(id) != Some(*ch))
            .map(|(id, ch)| (*id, *ch))
            .collect();
        new_channels.sort_unstable_by_key(|(id, _)| *id);
        let lines = match &self.sent_entries {
            None => {
                let mut all: Vec<ipc::WireTranslation> = now_entries
                    .iter()
                    .map(|(id, state)| ipc::WireTranslation {
                        id: *id,
                        state: state.clone(),
                    })
                    .collect();
                all.sort_unstable_by_key(|e| e.id);
                ipc::translate_lines(true, all, &[], &new_channels)
            }
            Some(sent) => {
                let mut put: Vec<ipc::WireTranslation> = now_entries
                    .iter()
                    .filter(|(id, state)| sent.get(id) != Some(*state))
                    .map(|(id, state)| ipc::WireTranslation {
                        id: *id,
                        state: state.clone(),
                    })
                    .collect();
                put.sort_unstable_by_key(|e| e.id);
                let mut gone: Vec<u64> = sent
                    .keys()
                    .copied()
                    .filter(|id| !now_entries.contains_key(id))
                    .collect();
                gone.sort_unstable();
                if put.is_empty() && gone.is_empty() && new_channels.is_empty() {
                    Vec::new()
                } else {
                    ipc::translate_lines(false, put, &gone, &new_channels)
                }
            }
        };
        self.sent_entries = Some(now_entries);
        self.sent_channels = now_channels;
        lines
    }
}

/// Pushes Translate's entries and message channel IDs to the loader on `writer` while keeping
/// `Translations::show_in_rows` active so menu clicks show under rows instead of ephemeral chat
/// messages.
fn serve_translate<W: Write>(
    writer: &mut W,
    model: &phoecord_plugins::translate::Translations,
    tick: Duration,
) -> String {
    struct RowGuard<'a>(&'a phoecord_plugins::translate::Translations);
    impl Drop for RowGuard<'_> {
        fn drop(&mut self) {
            self.0.rows_gone();
        }
    }
    model.show_in_rows();
    let _guard = RowGuard(model);
    let mut pusher = TranslatePusher::default();
    loop {
        let seen = model.generation();
        let mut lines = pusher.next(model.all(), model.all_channels());
        if lines.is_empty() {
            lines.push(Msg::TranslatePush {
                reset: false,
                entries: Vec::new(),
                remove: Vec::new(),
                channels: Vec::new(),
            });
        }
        if let Err(e) = lines.iter().try_for_each(|m| reply_to(writer, m)) {
            return format!("translate push: write failed: {e}");
        }
        if model.wait_changed(seen, tick) != seen {
            std::thread::sleep(GATE_DEBOUNCE);
        }
    }
}

/// How often FakeNitro's push looks whether the plugin or its settings were switched.
const FAKE_TICK: Duration = Duration::from_secs(2);

/// What this connection's loader holds of FakeNitro's emoji and stickers.
#[derive(Default)]
struct FakePusher(Option<HashMap<u64, ipc::WireFake>>);

impl FakePusher {
    fn next(
        &mut self,
        drawn: Vec<(u64, phoecord_plugins::fake_nitro_view::Transformed)>,
    ) -> Vec<Msg> {
        let now: HashMap<u64, ipc::WireFake> = drawn
            .into_iter()
            .map(|(id, shown)| {
                let emojis = shown.emojis.iter().take(ipc::FAKE_EMOJIS);
                let stickers = shown.stickers.iter().take(ipc::FAKE_STICKERS);
                let wire = ipc::WireFake {
                    id,
                    emojis: emojis.map(|e| (e.id, e.animated)).collect(),
                    stickers: stickers.map(|s| (s.id, s.gif)).collect(),
                };
                (id, wire)
            })
            .collect();
        let first = self.0.is_none();
        let sent = self.0.take().unwrap_or_default();
        let mut put: Vec<ipc::WireFake> = now
            .values()
            .filter(|w| sent.get(&w.id) != Some(*w))
            .cloned()
            .collect();
        put.sort_unstable_by_key(|w| w.id);
        let mut gone: Vec<u64> = sent
            .into_keys()
            .filter(|id| !now.contains_key(id))
            .collect();
        gone.sort_unstable();
        self.0 = Some(now);
        ipc::fake_lines(first, &put, &gone)
    }
}

/// Pushes the emoji and stickers FakeNitro found to the loader on `writer`, and has the plugin hide
/// the embeds they replace while the loader is there. `rules` is `None` while the plugin is off:
/// the loader's pictures then go.
fn serve_fake_nitro<W: Write>(
    writer: &mut W,
    view: &phoecord_plugins::fake_nitro_view::View,
    rules: impl Fn() -> Option<phoecord_plugins::fake_nitro_view::Rules>,
    tick: Duration,
) -> String {
    struct Drawing<'a>(&'a phoecord_plugins::fake_nitro_view::View);
    impl Drop for Drawing<'_> {
        fn drop(&mut self) {
            self.0.images_gone();
        }
    }
    view.show_images();
    let _drawing = Drawing(view);
    let mut pusher = FakePusher::default();
    let mut last = None;
    loop {
        // Read the counter first: a change while this round runs makes the wait return at once.
        let seen = view.generation();
        let rules = rules();
        let mut lines = Vec::new();
        if last != Some((seen, rules)) {
            lines = pusher.next(rules.map(|r| view.drawn(r)).unwrap_or_default());
            last = Some((seen, rules));
        }
        if lines.is_empty() {
            lines.push(Msg::FakeNitroPush {
                reset: false,
                entries: Vec::new(),
                remove: Vec::new(),
            });
        }
        if let Err(e) = lines.iter().try_for_each(|m| reply_to(writer, m)) {
            return format!("fake nitro push: write failed: {e}");
        }
        if view.wait_changed(seen, tick) != seen {
            std::thread::sleep(GATE_DEBOUNCE);
        }
    }
}

/// The longest title, artists or album sent of a track, in characters: the card cuts them far
/// shorter.
const TRACK_TEXT: usize = 300;

/// The most artists sent with their links, more than the card has room for.
const TRACK_ARTISTS: usize = 20;

/// `track` on the wire: of its cover's link only the hash goes.
fn wire_track(track: &phoecord_plugins::spotify_controls::Track) -> ipc::WireTrack {
    let short = |s: &str| s.chars().take(TRACK_TEXT).collect::<String>();
    let links = &track.links;
    ipc::WireTrack {
        links: ipc::WireLinks {
            track: links.track.clone(),
            album: links.album.clone(),
            artists: links
                .artists
                .iter()
                .take(TRACK_ARTISTS)
                .map(|(name, id)| (short(name), id.clone()))
                .collect(),
        },
        title: short(&track.title),
        artists: short(&track.artists),
        album: track.album.as_deref().map(short),
        cover: track.cover_hash().map(str::to_string),
        start_ms: track.start_ms,
        end_ms: track.end_ms,
        paused_ms: track.paused_ms,
    }
}

/// Pushes the track SpotifyControls asked Spotify for (you are Invisible) to the loader on
/// `writer`: whole each time, at once when it changes and every `tick` as a keep-alive.
fn serve_spotify<W: Write>(
    writer: &mut W,
    player: &phoecord_plugins::spotify_controls::Player,
    tick: Duration,
) -> String {
    loop {
        let (track, seen) = player.asked();
        // Read after `seen`: a change in between is pushed again at once.
        let modes = player.asked_modes();
        let push = Msg::SpotifyPush {
            track: track.as_ref().map(wire_track),
            shuffle: modes.shuffle,
            repeat: modes.repeat.word().into(),
        };
        if let Err(e) = reply_to(writer, &push) {
            return format!("spotify push: write failed: {e}");
        }
        player.wait_asked(seen, tick);
    }
}

/// The plugin limits one message to ten emoji and five validated hashes each, well under
/// `MAX_LINE`. Unknown messages and a disabled plugin both clear the loader's previous answer.
fn reactions_reply(
    message: u64,
    snapshot: Option<(Vec<phoecord_plugins::who_reacted::Shown>, bool)>,
) -> Msg {
    let (shown, pending) = snapshot.unwrap_or_default();
    let shown = shown
        .into_iter()
        .map(|r| ipc::WireReaction {
            name: r.emoji.name,
            id: r.emoji.id,
            animated: r.emoji.animated,
            count: r.count,
            avatars: r.avatars,
        })
        .collect();
    Msg::ReactionsValue {
        message,
        shown,
        pending,
    }
}

fn zone_reply(id: u64, clock: Option<phoecord_plugins::timezone_db::Clock>) -> Msg {
    let clock = clock.unwrap_or_default();
    Msg::ZoneValue {
        id,
        offset_min: clock.offset_min,
        h24: clock.h24,
        pending: clock.pending,
    }
}

/// What the row draws of a rickroll: that it is one and by which list. The link stays here.
fn rickroll_reply(id: u64, hit: Option<phoecord_plugins::anti_rickroll::Rickroll>) -> Msg {
    Msg::RickrollValue {
        id,
        found: hit.is_some(),
        custom: hit.as_ref().is_some_and(|h| h.custom),
        channel: hit.as_ref().map_or(0, |h| h.channel),
    }
}

/// Runs MessageClickActions for a click the loader saw and answers with the client's commands
/// the plugin asked for. A click that ran nothing is said once at info, the rest at debug.
fn message_click_reply(
    id: u64,
    message: u64,
    count: u32,
    ctrl: bool,
    shift: bool,
    backspace: bool,
) -> Msg {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let event = phoecord_core::UiEvent::MessageClick {
        message_id: message,
        count,
        ctrl,
        shift,
        backspace,
    };
    let ran = match UI.get() {
        Some(ui) => crate::message_relay::shared()
            .collect(|| ui.modal_event("message_click_actions", event)),
        None => Err("no plugin chain here".to_string()),
    };
    match ran {
        Ok(asked) => {
            let commands: Vec<ipc::WireCommand> = asked
                .into_iter()
                .filter_map(|(c, m)| ipc::WireCommand::of(c, m))
                .collect();
            if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::info!(
                    "loader message row click given to message_click_actions (first of this run; {} command(s) back)",
                    commands.len()
                );
            }
            Msg::MessageCommands {
                id,
                commands,
                error: None,
            }
        }
        Err(e) => {
            tracing::info!("loader message row click ran nothing: {e}");
            Msg::MessageCommands {
                id,
                commands: Vec::new(),
                error: Some(e),
            }
        }
    }
}

pub(crate) fn reply_to<W: Write>(w: &mut W, m: &Msg) -> std::io::Result<()> {
    let line = ipc::encode_line(m).map_err(std::io::Error::other)?;
    w.write_all(&line)?;
    w.flush()
}

/// Starts the pipe (Windows) or socket (Unix) server for the current user on a background thread.
/// While another phoecord owns it (the one of the client before a restart, on its way out) it is
/// tried again ([`BIND_AGAIN`]): a proxy without it would leave every later client without plugins.
pub fn spawn(config: PathBuf) {
    // SoundboardToVoice's way to the microphone in the client (P.72).
    phoecord_plugins::soundboard_to_voice::set_mixer(crate::mic_relay::shared());
    #[cfg(any(windows, unix))]
    {
        let sink: Sink = Arc::new(|line| tracing::info!("{line}"));
        match phoecord_loader::pipe::current_pipe_name() {
            Ok(name) => spawn_on(&name, config, sink),
            Err(e) => tracing::warn!("loader IPC is off: cannot name the pipe or socket: {e}"),
        }
    }
    #[cfg(not(any(windows, unix)))]
    let _ = config;
}

/// How long the proxy waits before it asks again for a pipe another phoecord owns; twice as long
/// each time, up to 2 s.
#[cfg(any(windows, unix))]
const BIND_AGAIN: std::time::Duration = std::time::Duration::from_millis(250);

/// [`spawn`] on a named pipe (Windows) or socket path (Unix) of your choosing, with your own sink
/// (the tests).
#[cfg(any(windows, unix))]
pub fn spawn_on(pipe_name: &str, config: PathBuf, sink: Sink) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let first = phoecord_loader::pipe::PipeServer::bind(pipe_name)
        .inspect_err(|e| {
            tracing::warn!(
                "loader IPC waits: cannot create {pipe_name} yet: {e} (is another phoecord running?)"
            );
        })
        .ok();
    let name = pipe_name.to_string();
    let settings = Arc::new(ConfigSettings::new(config));
    let live = Arc::new(AtomicUsize::new(0));
    let spawned = std::thread::Builder::new()
        .name("phoecord-ipc".into())
        .spawn(move || {
            let mut server = first.unwrap_or_else(|| {
                let mut wait = BIND_AGAIN;
                loop {
                    std::thread::sleep(wait);
                    wait = (wait * 2).min(BIND_AGAIN * 8);
                    if let Ok(server) = phoecord_loader::pipe::PipeServer::bind(&name) {
                        tracing::info!("loader IPC is on now: the other phoecord is gone");
                        break server;
                    }
                }
            });
            tracing::debug!("loader IPC listens on {name}");
            loop {
                let conn = match server.accept() {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::debug!("loader IPC accept: {e}");
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                };
                if live.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
                    live.fetch_sub(1, Ordering::SeqCst);
                    tracing::warn!("loader IPC: too many connections, one refused");
                    continue;
                }
                let (settings, sink, mine) = (settings.clone(), sink.clone(), live.clone());
                let spawned = std::thread::Builder::new()
                    .name("phoecord-ipc-conn".into())
                    .spawn(move || {
                        let client = phoecord_loader::pipe::peer_pid(&conn);
                        let _connected = Connected::new(client);
                        let reader = std::io::BufReader::new(&conn);
                        let end = ipc::serving(client, || {
                            serve_connection(reader, &conn, &settings, &sink)
                        });
                        tracing::debug!("loader connection {end}");
                        mine.fetch_sub(1, Ordering::SeqCst);
                    });
                if spawned.is_err() {
                    // The closure (and the connection) was dropped with the failed spawn.
                    live.fetch_sub(1, Ordering::SeqCst);
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("loader IPC is off: cannot start its thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Cursor;

    fn temp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("phoecord-test-ipc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("config.toml")
    }

    fn script(msgs: &[Msg]) -> Vec<u8> {
        msgs.iter()
            .flat_map(|m| ipc::encode_line(m).unwrap())
            .collect()
    }

    fn run(input: Vec<u8>, settings: &ConfigSettings) -> (String, Vec<String>, Vec<Msg>) {
        let logged = Arc::new(Mutex::new(Vec::new()));
        let l2 = logged.clone();
        let sink: Sink = Arc::new(move |s| l2.lock().unwrap().push(s));
        let mut out = Vec::new();
        let end = serve_connection(Cursor::new(input), &mut out, settings, &sink);
        let replies = out
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| ipc::decode_line(l).unwrap())
            .collect();
        let logged = logged.lock().unwrap().clone();
        (end, logged, replies)
    }

    #[test]
    fn the_loaders_voice_outcome_reaches_the_ladder() {
        let settings = ConfigSettings::new(temp("voice-outcome"));
        for works in [false, true] {
            let (end, _, replies) = run(script(&[Msg::VoiceOutcome { works }]), &settings);
            assert_eq!(end, "closed");
            assert!(replies.is_empty());
            assert_eq!(crate::bypass_voice::latest().map(|o| o.works), Some(works));
        }
    }

    fn sets(
        voice: &'static [u64],
        logged: &'static [u64],
        text: &'static [u64],
    ) -> impl Fn(Kind) -> Vec<u64> {
        move |k| {
            match k {
                Kind::VoiceMessages => voice,
                Kind::LoggedMessages => logged,
                Kind::NonVoiceChannels => text,
                _ => &[],
            }
            .to_vec()
        }
    }

    fn pushes(msgs: &[Msg], kind: Kind) -> Vec<(bool, Vec<u64>, Vec<u64>)> {
        msgs.iter()
            .filter_map(|m| match m {
                Msg::MenuGatePush {
                    kind: k,
                    reset,
                    add,
                    remove,
                } if *k == kind as u8 => Some((*reset, add.clone(), remove.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn who_reacted_answers_an_unknown_row_without_a_route_or_user_data() {
        let settings = ConfigSettings::new(temp("reactions"));
        let (end, log, replies) = run(script(&[Msg::ReactionsGet { message: 9 }]), &settings);
        assert_eq!(end, "closed");
        assert!(log.is_empty());
        assert_eq!(
            replies,
            [Msg::ReactionsValue {
                message: 9,
                shown: vec![],
                pending: false
            }]
        );
    }

    #[test]
    fn the_row_marks_of_an_unknown_message_are_empty_and_a_rickroll_keeps_its_link_here() {
        let settings = ConfigSettings::new(temp("row-marks"));
        let asks = [
            Msg::RickrollGet { id: 1, message: 9 },
            Msg::ZoneGet { id: 2, message: 9 },
        ];
        let (end, _, replies) = run(script(&asks), &settings);
        assert_eq!(end, "closed");
        assert_eq!(
            replies,
            [
                Msg::RickrollValue {
                    id: 1,
                    found: false,
                    custom: false,
                    channel: 0
                },
                Msg::ZoneValue {
                    id: 2,
                    offset_min: None,
                    h24: false,
                    pending: false
                }
            ]
        );
        let hit = phoecord_plugins::anti_rickroll::Rickroll {
            channel: 5,
            url: "https://youtu.be/dQw4w9WgXcQ".into(),
            custom: true,
        };
        let msg = rickroll_reply(3, Some(hit));
        assert_eq!(
            msg,
            Msg::RickrollValue {
                id: 3,
                found: true,
                custom: true,
                channel: 5
            }
        );
        assert!(!String::from_utf8_lossy(&ipc::encode_line(&msg).unwrap()).contains("youtu"));
    }

    #[test]
    fn who_reacted_even_a_full_row_fits_in_one_private_reply() {
        use phoecord_plugins::who_reacted::{Emoji, MAX_AVATARS, MAX_REACTIONS, Shown};
        let hash = "a_0123456789abcdef0123456789abcdef";
        let reaction = Shown {
            emoji: Emoji {
                name: "\0".repeat(128),
                id: Some(u64::MAX),
                animated: false,
            },
            count: u32::MAX,
            avatars: vec![(u64::MAX, Some(hash.into())); MAX_AVATARS],
            more: u32::MAX - MAX_AVATARS as u32,
        };
        let msg = reactions_reply(u64::MAX, Some((vec![reaction; MAX_REACTIONS], true)));
        let line = ipc::encode_line(&msg).unwrap();
        assert_eq!(ipc::decode_line(&line).unwrap(), msg);
        assert!(!String::from_utf8_lossy(&line).contains("https://"));
    }

    #[test]
    fn the_logger_push_sends_every_mark_first_then_what_changed() {
        use phoecord_plugins::message_logger::{Change, Mark};
        let mark = |deleted: bool, text: &str| Mark {
            deleted,
            deleted_at: deleted.then_some(5_000),
            channel_id: 9,
            changes: vec![Change {
                text: text.into(),
                removed: false,
                at: 1_000,
            }],
            ..Mark::default()
        };
        let mut p = LoggerPusher::default();
        let first = p.next(&vec![(1, mark(false, "a")), (2, mark(true, "b"))]);
        assert_eq!(first.len(), 1);
        let Msg::LoggerPush {
            reset,
            marks,
            remove,
        } = &first[0]
        else {
            panic!("{first:?}")
        };
        assert!(*reset && remove.is_empty());
        assert_eq!(marks.iter().map(|m| m.id).collect::<Vec<_>>(), [1, 2]);
        assert!(marks[1].deleted && marks[1].deleted_at == Some(5_000));
        assert_eq!(marks[0].changes[0].text, "a");
        // Nothing changed: nothing to say.
        assert!(
            p.next(&vec![(1, mark(false, "a")), (2, mark(true, "b"))])
                .is_empty()
        );
        // 1 deleted now, 2 cleared.
        let next = p.next(&vec![(1, mark(true, "a"))]);
        let Msg::LoggerPush {
            reset,
            marks,
            remove,
        } = &next[0]
        else {
            panic!("{next:?}")
        };
        assert!(!*reset);
        assert_eq!(marks.len(), 1);
        assert!(marks[0].id == 1 && marks[0].deleted);
        assert!(remove.is_empty());
        let Msg::LoggerPush { remove, .. } = &next[1] else {
            panic!("{next:?}")
        };
        assert_eq!(remove, &[2]);
        // The first push of nothing still says the copy is empty.
        let empty = LoggerPusher::default().next(&Vec::new());
        assert!(matches!(&empty[..], [Msg::LoggerPush { reset: true, .. }]));
    }

    #[test]
    fn the_gate_push_sends_every_set_whole_first_then_only_the_difference() {
        let mut p = GatePusher::default();
        let first = p.next(&sets(&[1, 2], &[], &[9]));
        assert_eq!(
            pushes(&first, Kind::VoiceMessages),
            vec![(true, vec![1, 2], vec![])]
        );
        // An empty set is still said, so the loader knows it is known.
        assert_eq!(
            pushes(&first, Kind::LoggedMessages),
            vec![(true, vec![], vec![])]
        );
        assert_eq!(
            pushes(&first, Kind::NonVoiceChannels),
            vec![(true, vec![9], vec![])]
        );
        assert!(p.next(&sets(&[1, 2], &[], &[9])).is_empty());
        let next = p.next(&sets(&[2, 3], &[], &[9]));
        assert_eq!(
            pushes(&next, Kind::VoiceMessages),
            vec![(false, vec![3], vec![]), (false, vec![], vec![1])]
        );
        assert_eq!(next.len(), 2);
    }

    #[test]
    fn the_message_flag_sets_are_pushed_like_the_others() {
        let mut p = GatePusher::default();
        let own = |ids: &'static [u64]| {
            move |k: Kind| match k {
                Kind::OwnMessages => ids.to_vec(),
                _ => Vec::new(),
            }
        };
        let first = p.next(&own(&[5, 6]));
        assert_eq!(
            pushes(&first, Kind::OwnMessages),
            vec![(true, vec![5, 6], vec![])]
        );
        // Every other flag is said whole and empty: the loader knows it is known.
        assert_eq!(
            pushes(&first, Kind::WithImages),
            vec![(true, vec![], vec![])]
        );
        let next = p.next(&own(&[6, 7]));
        assert_eq!(
            pushes(&next, Kind::OwnMessages),
            vec![(false, vec![7], vec![]), (false, vec![], vec![5])]
        );
    }

    /// A writer that takes `left` lines and then fails, as a closed pipe does.
    struct Limited {
        left: usize,
        lines: Vec<u8>,
    }

    impl Write for Limited {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.left == 0 {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            self.left -= 1;
            self.lines.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_banner_subscription_pushes_changes_and_lets_go_when_the_loader_leaves() {
        use phoecord_plugins::picture_overrides::{Picture, PictureOverrides};
        let model = Arc::new(PictureOverrides::default());
        assert!(model.set_banner(5, "https://usrbg.example/5"));
        // Not hooked: nothing is served and nothing is marked.
        let mut w = Limited {
            left: 9,
            lines: Vec::new(),
        };
        assert!(serve_pictures(&mut w, &model, false, Duration::ZERO).contains("not in"));
        assert!(w.lines.is_empty());
        let mut w = Limited {
            left: 3,
            lines: Vec::new(),
        };
        let end = serve_pictures(&mut w, &model, true, Duration::ZERO);
        assert!(end.contains("write failed"), "{end}");
        assert!(!model.hooked(Picture::Banner), "let go with the connection");
        let msgs: Vec<Msg> = w
            .lines
            .split_inclusive(|b| *b == b'\n')
            .map(|l| ipc::decode_line(l).unwrap())
            .collect();
        assert_eq!(
            msgs[0],
            Msg::PicturesPush {
                reset: true,
                banners: vec![(5, "https://usrbg.example/5".into())],
                remove: Vec::new(),
            }
        );
        assert_eq!(
            msgs[1],
            Msg::PicturesPush {
                reset: false,
                banners: Vec::new(),
                remove: Vec::new(),
            },
            "a keep-alive"
        );
    }

    #[test]
    fn the_picture_pusher_sends_only_the_difference() {
        let mut p = PicturePusher::default();
        let a = |u: u64, url: &str| (u, url.to_string());
        assert_eq!(
            p.next(Vec::new()),
            vec![Msg::PicturesPush {
                reset: true,
                banners: Vec::new(),
                remove: Vec::new(),
            }]
        );
        assert!(p.next(Vec::new()).is_empty());
        assert_eq!(
            p.next(vec![a(5, "https://x/5"), a(6, "https://x/6")]),
            vec![Msg::PicturesPush {
                reset: false,
                banners: vec![a(5, "https://x/5"), a(6, "https://x/6")],
                remove: Vec::new(),
            }]
        );
        assert_eq!(
            p.next(vec![a(5, "https://x/5?new")]),
            vec![
                Msg::PicturesPush {
                    reset: false,
                    banners: vec![a(5, "https://x/5?new")],
                    remove: Vec::new(),
                },
                Msg::PicturesPush {
                    reset: false,
                    banners: Vec::new(),
                    remove: vec![6],
                }
            ]
        );
    }

    #[test]
    fn mention_avatars_subscription_ends_when_the_loader_leaves() {
        let sub = ipc::encode_line(&Msg::AvatarsSub).unwrap();
        assert_eq!(ipc::decode_line(&sub).unwrap(), Msg::AvatarsSub);
        let mut writer = Limited {
            left: 1,
            lines: Vec::new(),
        };
        let end = serve_avatars(&mut writer, Duration::ZERO);
        assert!(end.contains("write failed"));
        assert_eq!(
            ipc::decode_line(&writer.lines).unwrap(),
            Msg::AvatarsPush { users: Vec::new() }
        );
    }

    #[test]
    fn a_subscribed_loader_gets_the_sets_at_once_and_keep_alives_until_the_pipe_breaks() {
        let sets_sent = Kind::ALL.len();
        let mut w = Limited {
            left: sets_sent + 2,
            lines: Vec::new(),
        };
        let end = serve_gate(&mut w, &sets(&[7], &[8], &[]), Duration::from_millis(5));
        assert!(end.contains("write failed"), "{end}");
        let msgs: Vec<Msg> = w
            .lines
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| ipc::decode_line(l).unwrap())
            .collect();
        // Every set whole, then keep-alives with nothing in them.
        assert_eq!(msgs.len(), sets_sent + 2);
        assert_eq!(
            pushes(&msgs, Kind::VoiceMessages)[0],
            (true, vec![7], vec![])
        );
        assert!(matches!(
            &msgs[sets_sent + 1],
            Msg::MenuGatePush { reset: false, add, remove, .. } if add.is_empty() && remove.is_empty()
        ));
    }

    #[test]
    fn a_subscription_turns_the_connection_into_a_push_that_ends_with_the_pipe() {
        // The script ends after the subscription: the loop is the gate push, not a reader.
        let input = script(&[Msg::MenuGateSub { id: 1 }]);
        let logged: Sink = Arc::new(|_| {});
        let mut w = Limited {
            left: 1,
            lines: Vec::new(),
        };
        let settings = ConfigSettings::new(temp("gate-sub"));
        let end = serve_connection(Cursor::new(input), &mut w, &settings, &logged);
        assert!(end.contains("write failed"), "{end}");
        assert!(!w.lines.is_empty());
    }

    /// Reads a script and, at its end, looks at who is on screen.
    struct AtTheEnd(Cursor<Vec<u8>>, Arc<Mutex<Vec<u64>>>);

    impl std::io::Read for AtTheEnd {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.read(buf)?;
            if n == 0 {
                *self.1.lock().unwrap() = on_screen();
            }
            Ok(n)
        }
    }

    const PANEL: [u64; 2] = [9_000_001, 9_000_002];

    fn on_screen() -> Vec<u64> {
        phoecord_transport::on_screen::shown(&PANEL.into_iter().collect(), None)
    }

    #[test]
    fn an_account_is_on_screen_as_long_as_its_clients_connection_is_open() {
        let input = script(&PANEL.map(|user| Msg::AccountShown { user }));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reader = std::io::BufReader::new(AtTheEnd(Cursor::new(input), seen.clone()));
        let settings = ConfigSettings::new(temp("account-shown"));
        let sink: Sink = Arc::new(|_| {});
        let end = serve_connection(reader, &mut Vec::new(), &settings, &sink);
        assert_eq!(end, "closed");
        assert_eq!(*seen.lock().unwrap(), [PANEL[1]], "the last one said");
        assert!(on_screen().is_empty());
    }

    fn hello() -> Msg {
        Msg::Hello {
            loader_version: "0.5.0".into(),
            client_version: Some("1.0.1355".into()),
            text_hash: "ab12".into(),
            pid: 7,
            detect_ms: 12,
        }
    }

    /// Lists one entry and records the clicks it is asked to run.
    struct FakeUi(Mutex<Vec<String>>);

    impl UiHost for FakeUi {
        fn menu_items(&self) -> Vec<ipc::MenuItem> {
            vec![ipc::MenuItem {
                plugin: "view_raw".into(),
                entry: "view_raw".into(),
                label: "View Raw".into(),
                menu: "message".into(),
                on: None,
                icon: None,
                when: None,
                voice: None,
            }]
        }
        fn menu_action(&self, plugin: &str, entry: &str, c: &ipc::Click) -> Result<(), String> {
            let (ch, m) = (c.channel_id.unwrap_or(0), c.message_id.unwrap_or(0));
            self.0
                .lock()
                .unwrap()
                .push(format!("{plugin}/{entry} {} {ch} {m}", c.menu));
            Ok(())
        }
        fn plugins(&self) -> Vec<ipc::PluginInfo> {
            vec![ipc::PluginInfo {
                id: "view_raw".into(),
                name: "ViewRaw".into(),
                version: "1.0.0".into(),
                description: "Shows raw JSON".into(),
                authors: vec![],
                package: false,
                crashed: false,
                stopped: None,
                rights: vec![],
                settings: vec![],
                layers: vec![],
                vencord: None,
            }]
        }
    }

    #[test]
    fn the_menu_is_listed_and_a_click_runs_through_the_chain() {
        // The only test that sets the process-wide UI host.
        static FAKE: std::sync::OnceLock<Arc<FakeUi>> = std::sync::OnceLock::new();
        let fake = FAKE
            .get_or_init(|| Arc::new(FakeUi(Mutex::new(Vec::new()))))
            .clone();
        set_ui(fake.clone());
        let s = ConfigSettings::new(temp("menu"));
        let (end, _, replies) = run(
            script(&[
                Msg::MenuGet { id: 3 },
                Msg::PluginsGet { id: 4 },
                ipc::menu_action(
                    "view_raw",
                    "view_raw",
                    &ipc::Click {
                        menu: "message".into(),
                        channel_id: Some(11),
                        message_id: Some(50),
                        ..ipc::Click::default()
                    },
                ),
            ]),
            &s,
        );
        assert_eq!(end, "closed");
        assert_eq!(
            replies,
            [
                Msg::MenuItems {
                    id: 3,
                    items: fake.menu_items()
                },
                Msg::PluginsList {
                    id: 4,
                    plugins: fake.plugins(),
                    more: false
                }
            ]
        );
        assert_eq!(*fake.0.lock().unwrap(), ["view_raw/view_raw message 11 50"]);
    }

    #[test]
    fn hello_and_status_make_one_log_line() {
        let s = ConfigSettings::new(temp("log"));
        let (end, logged, _) = run(
            script(&[
                hello(),
                Msg::Status {
                    ui: false,
                    reason: Some("no signatures".into()),
                },
            ]),
            &s,
        );
        assert_eq!(end, "closed");
        assert_eq!(logged.len(), 1);
        assert!(
            logged[0].starts_with(
                "loader connected: build 1.0.1355, hash ab12, UI layer off (no signatures)"
            ),
            "{logged:?}"
        );
    }

    #[test]
    fn a_hello_without_status_is_still_logged_once_at_the_end() {
        let s = ConfigSettings::new(temp("nostatus"));
        let (_, logged, _) = run(script(&[hello()]), &s);
        assert_eq!(logged.len(), 1);
        assert!(logged[0].contains("UI layer status not reported"));
        // Nothing but status: nothing to say.
        let (_, logged, _) = run(
            script(&[Msg::Status {
                ui: true,
                reason: None,
            }]),
            &s,
        );
        assert!(logged.is_empty());
    }

    #[test]
    fn settings_are_answered_from_config_toml_and_only_in_the_loader_section() {
        let path = temp("settings");
        std::fs::write(&path, "language = \"ru\"\n[loader]\nui = false\n").unwrap();
        let s = ConfigSettings::new(path.clone());
        let (_, _, replies) = run(
            script(&[
                Msg::SettingsGet {
                    id: 1,
                    key: "ui".into(),
                },
                Msg::SettingsGet {
                    id: 2,
                    key: "missing".into(),
                },
                Msg::SettingsSet {
                    id: 3,
                    key: "theme".into(),
                    value: json!("dark"),
                },
                Msg::SettingsGet {
                    id: 4,
                    key: "theme".into(),
                },
                Msg::SettingsGet {
                    id: 5,
                    key: "plugins.no_track".into(),
                },
                Msg::SettingsSet {
                    id: 6,
                    key: "x".into(),
                    value: json!({"a": 1}),
                },
                Msg::SettingsSet {
                    id: 7,
                    key: "x".into(),
                    value: json!(null),
                },
            ]),
            &s,
        );
        let val = |m: &Msg| match m {
            Msg::SettingsValue {
                id, value, error, ..
            } => (*id, value.clone(), error.is_some()),
            _ => panic!("not a reply: {m:?}"),
        };
        assert_eq!(val(&replies[0]), (1, Some(json!(false)), false));
        assert_eq!(val(&replies[1]), (2, None, false));
        assert_eq!(val(&replies[2]), (3, Some(json!("dark")), false));
        assert_eq!(val(&replies[3]), (4, Some(json!("dark")), false));
        assert_eq!(val(&replies[4]), (5, None, true), "a dotted key is refused");
        assert_eq!(val(&replies[5]), (6, None, true), "objects are refused");
        assert_eq!(val(&replies[6]), (7, None, true), "null is refused");
        // The write kept everything else in the file.
        let cfg = Config::load(&path).unwrap();
        assert_eq!(cfg.language.as_deref(), Some("ru"));
        assert!(cfg.is_enabled("no_track"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("[loader]") && text.contains("theme = \"dark\""),
            "{text}"
        );
    }

    #[test]
    fn garbage_oversize_and_wrong_version_drop_the_connection() {
        let s = ConfigSettings::new(temp("garbage"));
        let (end, logged, _) = run(b"not json\n".to_vec(), &s);
        assert!(end.starts_with("dropped:"), "{end}");
        assert!(logged.is_empty());
        let mut big = vec![b'x'; ipc::MAX_LINE * 2];
        big.push(b'\n');
        let (end, ..) = run(big, &s);
        assert!(end.contains("longer than"), "{end}");
        let (end, ..) = run(br#"{"v":9,"type":"status","ui":true}"#.to_vec(), &s);
        assert!(end.contains("protocol version 9"), "{end}");
        // Messages after the garbage are never read.
        let mut input = b"junk\n".to_vec();
        input.extend(script(&[hello()]));
        let (_, logged, _) = run(input, &s);
        assert!(logged.is_empty());
        // A reply sent to the proxy is a protocol error.
        let (end, ..) = run(
            script(&[Msg::SettingsValue {
                id: 1,
                key: "k".into(),
                value: None,
                error: None,
            }]),
            &s,
        );
        assert!(end.starts_with("dropped:"));
    }

    /// FakeNitro's pictures: ids only on the pipe, gone when the plugin is switched off, and the
    /// embeds are hidden only while a loader is there.
    #[test]
    fn fake_nitro_pushes_ids_and_takes_them_back_when_it_goes_off() {
        use phoecord_plugins::fake_nitro_view::{Rules, View};
        /// Ends the connection after `left` lines, seeing the view at each.
        struct Loader<'a> {
            lines: Vec<String>,
            left: usize,
            view: &'a View,
            on: &'a std::cell::Cell<bool>,
        }
        impl Write for Loader<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                if self.left == 0 {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                assert!(self.view.images_shown());
                self.lines.push(String::from_utf8_lossy(b).into_owned());
                self.left -= 1;
                match self.lines.len() {
                    1 => {
                        let link = "https://cdn.discordapp.com/emojis/111.gif?name=secret";
                        let m = json!({"id": "5", "content": link, "embeds": [{"url": link}]});
                        let mut m = phoecord_core::Val::from_json(m);
                        self.view.observe_message(&m, Rules::default());
                        assert!(self.view.hide_embeds(&mut m));
                    }
                    _ => self.on.set(false),
                }
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let view = View::default();
        let on = std::cell::Cell::new(true);
        let mut loader = Loader {
            lines: Vec::new(),
            left: 3,
            view: &view,
            on: &on,
        };
        let end = serve_fake_nitro(
            &mut loader,
            &view,
            || on.get().then(Rules::default),
            Duration::from_millis(5),
        );
        assert!(end.contains("write failed"), "{end}");
        assert!(!view.images_shown());
        let got: Vec<Msg> = loader
            .lines
            .iter()
            .map(|l| ipc::decode_line(l.trim_end().as_bytes()).unwrap())
            .collect();
        let push = |reset, entries, remove| Msg::FakeNitroPush {
            reset,
            entries,
            remove,
        };
        let wave = ipc::WireFake {
            id: 5,
            emojis: vec![(111, true)],
            stickers: Vec::new(),
        };
        assert_eq!(
            got,
            [
                push(true, vec![], vec![]),
                push(false, vec![wave], vec![]),
                push(false, vec![], vec![5]),
            ]
        );
        assert!(!loader.lines.concat().contains("secret"));
    }

    #[test]
    fn a_track_is_sent_with_its_covers_hash_only_and_fits_a_line() {
        let long = "\u{1F3B5}".repeat(100_000);
        let track = phoecord_plugins::spotify_controls::Track {
            links: Default::default(),
            title: long.clone(),
            artists: long.clone(),
            album: Some(long),
            cover: Some("https://i.scdn.co/image/ab67616d".into()),
            start_ms: 1_000_000,
            end_ms: 1_200_000,
            paused_ms: Some(1_050_000),
        };
        let sent = wire_track(&track);
        assert_eq!(sent.cover.as_deref(), Some("ab67616d"));
        assert_eq!((sent.start_ms, sent.end_ms), (1_000_000, 1_200_000));
        assert_eq!(sent.paused_ms, Some(1_050_000));
        let push = Msg::SpotifyPush {
            track: Some(sent),
            shuffle: true,
            repeat: "track".into(),
        };
        assert!(ipc::encode_line(&push).unwrap().len() < ipc::MAX_LINE);
    }

    #[test]
    fn spotifys_track_is_pushed_on_a_change_and_kept_alive() {
        use phoecord_plugins::spotify_controls::{Player, Track};
        /// Reads three lines, and has a track play after the first.
        struct Loader<'a>(Vec<Msg>, &'a Player);
        impl Write for Loader<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                if self.0.len() == 3 {
                    return Err(std::io::ErrorKind::BrokenPipe.into());
                }
                self.0.push(ipc::decode_line(b.trim_ascii_end()).unwrap());
                if self.0.len() == 1 {
                    let track = Track {
                        links: Default::default(),
                        title: "Song".into(),
                        artists: "A".into(),
                        album: None,
                        cover: None,
                        start_ms: 1_000_000,
                        end_ms: 1_200_000,
                        paused_ms: None,
                    };
                    assert!(self.1.set_asked(Some(7), Some(track)));
                }
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let player = Player::default();
        let mut loader = Loader(Vec::new(), &player);
        let end = serve_spotify(&mut loader, &player, Duration::from_millis(5));
        assert!(end.contains("write failed"), "{end}");
        let titles: Vec<Option<&str>> = loader
            .0
            .iter()
            .map(|m| match m {
                Msg::SpotifyPush { track, .. } => track.as_ref().map(|t| t.title.as_str()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(titles, [None, Some("Song"), Some("Song")]);
    }

    #[test]
    fn translate_pusher_sends_snapshot_diffs_and_new_channels() {
        use phoecord_plugins::translate::MessageTranslation;
        let mut p = TranslatePusher::default();
        let first = p.next(
            vec![(
                10,
                MessageTranslation::Translated {
                    native: false,
                    text: "Olá".into(),
                    source_language: "English".into(),
                },
            )],
            vec![(10, 55)],
        );
        assert_eq!(
            first,
            [
                Msg::TranslatePush {
                    reset: true,
                    entries: vec![ipc::WireTranslation {
                        id: 10,
                        state: ipc::WireTranslationState::Translated {
                            native: false,
                            text: "Olá".into(),
                            source_language: "English".into(),
                        },
                    }],
                    remove: Vec::new(),
                    channels: Vec::new(),
                },
                Msg::TranslatePush {
                    reset: false,
                    entries: Vec::new(),
                    remove: Vec::new(),
                    channels: vec![(10, 55)],
                },
            ]
        );
        // Unchanged state produces no lines.
        assert!(
            p.next(
                vec![(
                    10,
                    MessageTranslation::Translated {
                        native: false,
                        text: "Olá".into(),
                        source_language: "English".into(),
                    },
                )],
                vec![(10, 55)],
            )
            .is_empty()
        );
        // Removal and a new channel emit incremental lines.
        let diff = p.next(Vec::new(), vec![(10, 55), (11, 55)]);
        assert_eq!(
            diff,
            [
                Msg::TranslatePush {
                    reset: false,
                    entries: Vec::new(),
                    remove: vec![10],
                    channels: Vec::new(),
                },
                Msg::TranslatePush {
                    reset: false,
                    entries: Vec::new(),
                    remove: Vec::new(),
                    channels: vec![(11, 55)],
                },
            ]
        );
    }

    #[test]
    fn serve_translate_marks_in_rows_and_drops_it_when_closed() {
        let model = phoecord_plugins::translate::Translations::default();
        model.put(
            42,
            phoecord_plugins::translate::MessageTranslation::Translating,
        );
        // A failing writer exits the loop immediately after sending the first snapshot,
        // and the drop guard restores `in_rows` to false.
        let mut fail = std::io::Cursor::new(&mut [] as &mut [u8]);
        let end = serve_translate(&mut fail, &model, Duration::ZERO);
        assert!(end.contains("write failed"), "{end}");
        assert_eq!(model.all().len(), 1);
    }
}
