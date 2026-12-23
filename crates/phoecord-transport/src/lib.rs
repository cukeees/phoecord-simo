//! The transport boundary: one entry between whatever carries Discord's traffic and the plugin
//! chain.
//!
//! [`Engine`] owns the plugin [`Chain`], the host state ([`Shared`]: account facts, KV store,
//! rate limits, timers, strings) and the live [`Config`]. A transport (the local proxy today, the
//! in-process hooks of the loader on Phoenix) feeds it the four events and acts on what it gives
//! back:
//!
//! | Event | Method | Gives back |
//! |:---|:---|:---|
//! | REST request | [`Engine::on_request`] | [`RequestOutcome`] (forward, changed, or a local reply) + [`Effects`] |
//! | REST response | [`Engine::on_response`] | whether the body was rewritten + [`Effects`] |
//! | Gateway dispatch (server → client) | [`Engine::on_dispatch`] | [`DispatchResult`]: payload, extra payloads, verdict, queued sends |
//! | Gateway send (client → server) | [`Engine::on_send`] | [`SendResult`]: verdict, queued sends, local payloads |
//!
//! Plus [`Engine::chain_queued`] (run queued sends through the Send chain), [`Engine::fire_timer`]
//! with [`timers::Timers::next_due`] / [`timers::Timers::take_due`] (timer ticks), and
//! [`Engine::apply`] / [`Engine::sync_packages`] (config and packages).
//!
//! What a transport supplies: the [`host::Network`] behind `Host::rest` and `Host::fetch` (the
//! client's session headers, TLS, an upstream proxy), a clock that calls [`Engine::fire_timer`],
//! and delivery of [`Effects`]: `locals` go to the client as server → client payloads, `frames`
//! go to the server as client → server frames. Nothing here knows about sockets, TLS or HTTP.

pub mod account;
pub mod client_link;
pub mod config;
pub mod dev;
pub mod full_ready;
pub mod host;
pub mod menu;
pub mod message_command;
pub mod modal;
pub mod net_rules;
pub mod on_screen;
pub mod parts;
pub mod phoenix_store;
pub mod streamer_mode;
pub mod timers;

use config::Config;
use host::{ProxyHost, Shared};
use phoecord_core::{EventKind, LOCAL_DELETE_EVENT, TIMER_EVENT, UiEvent, Val, message_facts};
use phoecord_plugin_runtime::package::PackageSet;
use phoecord_plugin_runtime::{Chain, Outcome};
use std::sync::{Arc, Mutex, RwLock};

/// Translate and what only it is told (its `ID`, `DELETED_MESSAGES`, `LOCAL_UPDATE` and
/// `LOCAL_MARK`; this crate knows the plugins only in tests, which compare them).
const TRANSLATE: &str = "translate";
const TRANSLATE_DELETED: &str = "PHOECORD_TRANSLATE_DELETED_MESSAGES";
const TRANSLATE_LOCAL_UPDATE: &str = "PHOECORD_LOCAL_MESSAGE_UPDATE";
const TRANSLATE_MARK: &str = "phoecord_translate";

/// What the chain decided about a REST request.
#[derive(Debug, PartialEq)]
pub enum RequestOutcome {
    /// Forward it; `changed` says the body must be re-serialized.
    Forward { changed: bool },
    /// Answer locally, the request never reaches Discord.
    Reply { status: u16, body: Option<Val> },
}

/// What the chain decided about a server → client gateway payload.
#[derive(Debug)]
pub struct DispatchResult {
    pub payload: Val,
    pub extra: Vec<Val>,
    pub changed: bool,
    pub drop: bool,
    /// Client → server payloads plugins queued with `Host::emit_send`.
    pub sends: Vec<(i64, Val)>,
}

/// What the chain decided about a client → server gateway payload.
#[derive(Debug)]
pub struct SendResult {
    pub changed: bool,
    pub drop: bool,
    pub sends: Vec<(i64, Val)>,
    /// Server → client payloads plugins queued with `Host::emit_dispatch`.
    pub locals: Vec<Val>,
}

/// What plugins queued outside a gateway frame (a REST event, a timer): the transport delivers it
/// at once.
#[derive(Debug, Default, PartialEq)]
pub struct Effects {
    /// The account of the event that queued them: `frames` go on its gateway connection and no
    /// other account's. `None`: unknown.
    pub account: Option<u64>,
    /// Server → client payloads (`Host::emit_dispatch`): to the client's gateway connection.
    pub locals: Vec<Val>,
    /// Client → server frames (`{"op":…,"d":…}`), already through the Send chain: to the live
    /// gateway connection of `account` (unknown: the newest one; none: dropped).
    pub frames: Vec<Val>,
}

pub struct Engine {
    pub shared: Shared,
    pub chain: Chain,
    config: RwLock<Arc<Config>>,
    /// Keeps the chain's dynamic segment in step with `data/plugins/` (WASM packages).
    pub(crate) packages: Mutex<Option<PackageSet>>,
    /// An observer's allowlist (task 2.4.28): when set, only these plugins can ever run, whatever
    /// the config enables, and every later [`Engine::apply`] keeps to it.
    only: Option<Vec<String>>,
}

impl Engine {
    /// An engine for `chain` with `shared` host state, running `cfg`.
    pub fn new(chain: Chain, shared: Shared, cfg: Config) -> Engine {
        Engine::build(chain, shared, cfg, None)
    }

    /// An engine that only observes (task 2.4.28): of the plugins `cfg` enables, only the ones
    /// in `only` run. Meant for a [`Shared::read_only`] host and a transport that never acts on
    /// what the chain says, so a plugin that acts on the wire is never run a second time beside
    /// the transport that owns it. The allowlist outlives [`Engine::apply`] and
    /// [`Engine::sync_packages`].
    pub fn new_observer(chain: Chain, shared: Shared, cfg: Config, only: &[&str]) -> Engine {
        let only = only.iter().map(|id| id.to_string()).collect();
        Engine::build(chain, shared, cfg, Some(only))
    }

    fn build(chain: Chain, shared: Shared, cfg: Config, only: Option<Vec<String>>) -> Engine {
        let engine = Engine {
            shared,
            chain,
            config: RwLock::new(Arc::new(Config::default())),
            packages: Mutex::new(None),
            only,
        };
        engine.apply(cfg);
        // The dev console (1.3.9) hears about every plugin run; with nobody attached this is a
        // timestamp and an atomic load.
        let bus = engine.shared.dev.clone();
        engine.chain.set_observer(Some(Arc::new(move |r| {
            bus.run(r.kind, r.plugin, &r.verdict, r.elapsed);
        })));
        engine
    }

    pub fn cfg(&self) -> Arc<Config> {
        self.config.read().unwrap().clone()
    }

    /// Make `cfg` the live config and switch the chain to the plugins it enables.
    pub fn apply(&self, cfg: Config) {
        self.set_enabled_from(&cfg);
        *self.config.write().unwrap() = Arc::new(cfg);
    }

    fn set_enabled_from(&self, cfg: &Config) {
        let enabled: Vec<String> = self
            .chain
            .ids()
            .into_iter()
            .filter(|id| cfg.is_enabled(id))
            .filter(|id| self.only.as_ref().is_none_or(|only| only.contains(id)))
            .collect();
        self.chain.set_enabled(enabled);
    }

    /// Follow `data/plugins/` with `packages`: load what is new now and on every later
    /// [`Engine::sync_packages`]. Returns whether anything changed now.
    pub fn watch_packages(&self, packages: PackageSet) -> bool {
        *self.packages.lock().unwrap() = Some(packages);
        self.sync_packages()
    }

    /// Load new packages and unload removed ones, then switch the chain to what the config
    /// enables. Returns whether anything changed (a transport that replays state through the chain
    /// on a change does so then). Does nothing when no packages are watched or nothing changed.
    /// Compiling a WASM package takes a while, so call this off an async executor's threads.
    pub fn sync_packages(&self) -> bool {
        let logs = match self.packages.lock().unwrap().as_mut() {
            Some(set) => {
                let before = self.chain.dynamic_plugins();
                let logs = set.sync(&self.chain);
                for p in &before {
                    if !self.chain.is_dynamic(&p.manifest().id) {
                        self.shared.forget_plugin(&p.manifest().id);
                    }
                }
                logs
            }
            None => return false,
        };
        if logs.is_empty() {
            return false;
        }
        for line in &logs {
            tracing::info!("{line}");
        }
        self.set_enabled_from(&self.cfg());
        true
    }

    /// Whether any enabled plugin wants gateway payloads.
    /// Whether the gateway must be decoded: a plugin reads it, or a plugin with message menu
    /// entries runs (a click answers with local payloads, which need a decoded connection to be
    /// put into; 2.3.5).
    pub fn wants_gateway(&self) -> bool {
        self.chain.wants_gateway()
            || self.chain.wants(&EventKind::Ui {
                name: "menu_action",
            })
    }

    pub fn wants_request(&self, method: &str, route: &str) -> bool {
        self.chain.wants(&EventKind::RestRequest { method, route })
            || (message_delete(method, route).is_some()
                && self.chain.wants(&EventKind::Dispatch {
                    name: LOCAL_DELETE_EVENT,
                }))
    }

    pub fn wants_response(&self, method: &str, route: &str) -> bool {
        self.chain.wants(&EventKind::RestResponse { method, route })
            || self.wants_message_facts(method, route)
    }

    /// Whether the answer of this call holds messages whose facts a menu entry's condition needs
    /// ([`phoecord_core::message_facts`]): history, pins and search results, when a running plugin
    /// has such an entry.
    fn wants_message_facts(&self, method: &str, route: &str) -> bool {
        method == "GET"
            && message_facts::is_message_route(route)
            && self.chain.has_menu_conditions()
    }

    /// An account a connection proved (its token) is one of this client's accounts.
    fn know(&self, account: Option<u64>) {
        if let Some(id) = account
            && self.shared.account.lock().unwrap().known_ids.insert(id)
        {
            phoecord_core::message_facts::note_account(id);
        }
    }

    /// The client made a request for `route` as `session`'s account: one of its accounts, and for
    /// a channel's route the one that has it open.
    pub fn saw_request(&self, session: Option<u64>, route: &str) {
        self.know(session);
        let Some(account) = session else { return };
        let opened = self.shared.account.lock().unwrap().asked(account, route);
        if let Some(channel) = opened {
            message_facts::shared().viewed(channel, account);
        }
    }

    /// Whether the client holds more than one account, as far as was seen.
    pub fn several_accounts(&self) -> bool {
        self.shared.account.lock().unwrap().known_ids.len() > 1
    }

    /// The account something the user did in the client belongs to, by the channel or server it was
    /// done in. An event of a plugin's window belongs to the account whose event opened it, any
    /// other that names no place to the account on screen ([`Engine::place_account`]).
    fn ui_session(&self, plugin: &str, event: &UiEvent<'_>) -> Option<u64> {
        if let Some(modal) = modal::modal_of(event)
            && let Some(account) = self.shared.modal_account(plugin, modal)
        {
            return Some(account);
        }
        let (channel, guild) = match *event {
            UiEvent::MenuAction { channel_id, .. } => (Some(channel_id), None),
            UiEvent::UserMenuAction {
                channel_id,
                guild_id,
                ..
            } => (channel_id, guild_id),
            UiEvent::ChannelMenuAction {
                channel_id,
                guild_id,
                ..
            } => (Some(channel_id), guild_id),
            UiEvent::ServerMenuAction { guild_id, .. } => (None, Some(guild_id)),
            // The window's own: the account on screen, whatever channel was open before it.
            UiEvent::ShortcutAction { channel_id, .. }
            | UiEvent::TitleBarAction { channel_id, .. } => {
                return self
                    .screen_account()
                    .or_else(|| self.place_account(channel_id, None));
            }
            _ => (None, None),
        };
        self.place_account(channel, guild)
    }

    /// The account that has the place; without a place, or with several accounts there, the one
    /// on screen ([`on_screen::shown`]); with that unknown too,
    /// [`Account::account_or_shown`](account::Account::account_or_shown).
    fn place_account(&self, channel: Option<u64>, guild: Option<u64>) -> Option<u64> {
        let place = channel.is_some() || guild.is_some();
        let (placed, fallback) = {
            let account = self.shared.account.lock().unwrap();
            (
                account.account_at(channel, guild).filter(|_| place),
                account.account_or_shown(channel, guild),
            )
        };
        placed.or_else(|| self.screen_account()).or(fallback)
    }

    /// The one account on screen, with several signed in; `None` when nobody knows, or two
    /// clients show one each.
    fn screen_account(&self) -> Option<u64> {
        let (known, asked) = {
            let account = self.shared.account.lock().unwrap();
            (account.known_ids.clone(), account.account_at(None, None))
        };
        if known.len() < 2 {
            return None;
        }
        match on_screen::shown(&known, asked)[..] {
            [one] => Some(one),
            _ => None,
        }
    }

    /// The host for a REST call of `session`'s account, or, with that unknown, of the account its
    /// route's channel or server tells.
    fn rest_host<'a>(
        &'a self,
        cfg: &'a Config,
        session: Option<u64>,
        route: &str,
        query: Option<&str>,
    ) -> ProxyHost<'a> {
        let host = ProxyHost::new(&self.shared, cfg).with_query(query);
        if session.is_some() {
            return host.acting_as(session);
        }
        let (channel, guild) = account::place_of_route(route);
        host.with_session(self.place_account(channel, guild))
    }

    /// A REST request: plugins may rewrite `body`, answer it themselves or let it through.
    pub fn on_request(
        &self,
        method: &str,
        route: &str,
        body: &mut Option<Val>,
    ) -> (RequestOutcome, Effects) {
        self.on_request_with_query(method, route, None, body)
    }

    /// [`Engine::on_request`] for a call with a query string (`q=cat`, no leading `?`), which
    /// plugins read with `Host::request_query`. `route` stays the path alone.
    pub fn on_request_with_query(
        &self,
        method: &str,
        route: &str,
        query: Option<&str>,
        body: &mut Option<Val>,
    ) -> (RequestOutcome, Effects) {
        self.on_request_as(None, method, route, query, body)
    }

    /// [`Engine::on_request_with_query`] for the request of one account (the owner of the REST
    /// token, see [`account::token_user_id`]); `None` when it is unknown.
    pub fn on_request_as(
        &self,
        session: Option<u64>,
        method: &str,
        route: &str,
        query: Option<&str>,
        body: &mut Option<Val>,
    ) -> (RequestOutcome, Effects) {
        self.saw_request(session, route);
        let cfg = self.cfg();
        self.shared
            .dev
            .remember("rest_request", format!("{method} {route}"), || {
                dev::Replay::RestRequest {
                    method: method.to_string(),
                    route: route.to_string(),
                    body: body.clone(),
                }
            });
        self.shared
            .account
            .lock()
            .unwrap()
            .record_request(method, route, body.as_ref());
        let mut host = self.rest_host(&cfg, session, route, query);
        let outcome = self
            .chain
            .rest_request(&mut host, method, route, body.as_mut());
        let effects = self.finish(host);
        let outcome = match outcome {
            Outcome::Untouched => RequestOutcome::Forward { changed: false },
            Outcome::Changed => RequestOutcome::Forward { changed: true },
            Outcome::Replied { by, status, body } => {
                tracing::debug!("{by}: answered {method} {route} locally ({status})");
                RequestOutcome::Reply { status, body }
            }
            Outcome::Dropped { by } => {
                tracing::debug!("{by}: dropped {method} {route}");
                RequestOutcome::Reply {
                    status: 204,
                    body: None,
                }
            }
        };
        let mut effects = effects;
        if matches!(outcome, RequestOutcome::Forward { .. })
            && let Some((channel, message)) = message_delete(method, route)
        {
            let local = self.local_delete(session, channel, message);
            effects.locals.extend(local.locals);
            effects.frames.extend(local.frames);
        }
        (outcome, effects)
    }

    /// The user deleted a message (task 2.3.6): a [`LOCAL_DELETE_EVENT`] dispatch for every plugin
    /// that wants it, run when the client's `DELETE` leaves, before Discord confirms. The
    /// optimistic removal in Phoenix is local and fires this same request at once (checked live,
    /// 2026-11-27), so the request is the moment. Only an observation: the payload never reaches
    /// the client, and a verdict on it does not stop the delete.
    fn local_delete(&self, session: Option<u64>, channel: u64, message: u64) -> Effects {
        let guild = self
            .shared
            .account
            .lock()
            .unwrap()
            .channel_guild
            .get(&channel)
            .copied();
        let mut payload = local_delete_payload(channel, message, guild);
        let cfg = self.cfg();
        let mut extra = Vec::new();
        let mut host = ProxyHost::new(&self.shared, &cfg).with_session(session);
        self.chain
            .dispatch(&mut host, LOCAL_DELETE_EVENT, &mut payload, &mut extra);
        extra.append(&mut host.locals);
        host.locals = extra;
        self.finish(host)
    }

    /// A REST answer: plugins may rewrite `body`; returns whether they did.
    pub fn on_response(
        &self,
        method: &str,
        route: &str,
        status: u16,
        body: &mut Val,
    ) -> (bool, Effects) {
        self.on_response_with_query(method, route, None, status, body)
    }

    /// [`Engine::on_response`] for a call with a query string, as [`Engine::on_request_with_query`].
    pub fn on_response_with_query(
        &self,
        method: &str,
        route: &str,
        query: Option<&str>,
        status: u16,
        body: &mut Val,
    ) -> (bool, Effects) {
        self.on_response_as(None, method, route, query, status, body)
    }

    /// [`Engine::on_response_with_query`] for the answer to one account's request.
    pub fn on_response_as(
        &self,
        session: Option<u64>,
        method: &str,
        route: &str,
        query: Option<&str>,
        status: u16,
        body: &mut Val,
    ) -> (bool, Effects) {
        let cfg = self.cfg();
        if status < 300 && self.wants_message_facts(method, route) {
            let (channel, guild) = account::place_of_route(route);
            let me = session.or_else(|| self.place_account(channel, guild));
            message_facts::see_response(route, body, me);
        }
        self.shared
            .dev
            .remember("rest_response", format!("{method} {route}"), || {
                dev::Replay::RestResponse {
                    method: method.to_string(),
                    route: route.to_string(),
                    status,
                    body: body.clone(),
                }
            });
        let mut host = self.rest_host(&cfg, session, route, query);
        let outcome = self
            .chain
            .rest_response(&mut host, method, route, status, body);
        let effects = self.finish(host);
        (outcome == Outcome::Changed, effects)
    }

    /// A payload a plugin made for the client is going out now: whether it still should. It waited
    /// in a queue while gateway events and REST answers went on, so Translate is asked again about
    /// a `MESSAGE_UPDATE` and may change it. A transport calls this in the order it writes to the
    /// client.
    pub fn local_goes_out(&self, payload: &mut Val) -> bool {
        if payload.str_at(&["t"]) != Some("MESSAGE_UPDATE") {
            return true;
        }
        let cfg = self.cfg();
        let mut host = ProxyHost::new(&self.shared, &cfg);
        let outcome = self.chain.dispatch_to(
            &mut host,
            TRANSLATE,
            TRANSLATE_LOCAL_UPDATE,
            payload,
            &mut Vec::new(),
        );
        match outcome {
            Some(Outcome::Dropped { .. }) => false,
            Some(_) => true,
            // Translate went off meanwhile: nobody tells whether its own update still holds.
            None => !payload.remove(TRANSLATE_MARK),
        }
    }

    /// A server → client payload: learn from it, then let plugins change it.
    pub fn on_dispatch(&self, payload: Val) -> DispatchResult {
        self.on_dispatch_as(None, payload)
    }

    /// [`Engine::on_dispatch`] for a dispatch that arrived on the gateway connection of `session`'s
    /// account (`None`: unknown, as in-process: the account its channel or server tells, else the
    /// one that last opened a channel, else the newest `READY`'s). A `READY` names its own
    /// account, whatever `session` says.
    pub fn on_dispatch_as(&self, session: Option<u64>, mut payload: Val) -> DispatchResult {
        let cfg = self.cfg();
        let mut extra = Vec::new();
        let name = if payload.get("op").and_then(Val::as_i64) == Some(0) {
            payload.str_at(&["t"]).map(str::to_string)
        } else {
            None
        };
        let Some(name) = name else {
            return DispatchResult {
                payload,
                extra,
                changed: false,
                drop: false,
                sends: Vec::new(),
            };
        };
        self.shared
            .dev
            .remember("dispatch", name.clone(), || dev::Replay::Dispatch {
                name: name.clone(),
                payload: payload.clone(),
            });
        if let Some(d) = payload.get("d") {
            let ready_user = (name == "READY")
                .then(|| d.id_at(&["user", "id"]))
                .flatten();
            let session = ready_user.or(session);
            {
                let mut account = self.shared.account.lock().unwrap();
                account.track(&name, d);
                if let Some(id) = session {
                    account.saw(id, &name, d);
                }
                account.forget_left(&name, d);
                let me = session.or(account.user_id);
                account.brought(me, &name, d);
            }
            if name.starts_with("MESSAGE_") && self.chain.has_menu_conditions() {
                let (channel, guild) = account::place_of(&name, d);
                let me = session.or_else(|| self.place_account(channel, guild));
                message_facts::see_dispatch(&name, d, me);
            }
            if name == "READY" {
                let (partial, total) = full_ready::partial_guilds(d);
                if partial > 0 {
                    tracing::info!("READY: {partial} of {total} guilds arrived partial");
                } else {
                    tracing::debug!("READY: {total} guilds, all full");
                }
                self.log_ready_servers(session, d);
            }
        }
        let session = ready_user_of(&name, &payload).or(session).or_else(|| {
            let d = payload.get("d")?;
            let (channel, guild) = account::place_of(&name, d);
            self.place_account(channel, guild)
        });
        let mut host = ProxyHost::new(&self.shared, &cfg).with_session(session);
        if matches!(name.as_str(), "MESSAGE_DELETE" | "MESSAGE_DELETE_BULK") {
            // Before the chain: MessageLogger rewrites the frame.
            (self.shared.messages)(&name, payload.get("d").unwrap_or(&payload), false);
            // MessageLogger can retain the row and consume the original deletion.
            self.chain.dispatch_to(
                &mut host,
                TRANSLATE,
                TRANSLATE_DELETED,
                &mut payload.clone(),
                &mut Vec::new(),
            );
        }
        let outcome = self
            .chain
            .dispatch(&mut host, &name, &mut payload, &mut extra);
        let (changed, drop) = match outcome {
            Outcome::Untouched => (false, false),
            Outcome::Changed => (true, false),
            Outcome::Dropped { .. } | Outcome::Replied { .. } => (false, true),
        };
        if matches!(name.as_str(), "MESSAGE_CREATE" | "MESSAGE_UPDATE") {
            (self.shared.messages)(&name, payload.get("d").unwrap_or(&payload), drop);
        }
        extra.append(&mut host.locals);
        DispatchResult {
            payload,
            extra,
            changed,
            drop,
            sends: host.sends,
        }
    }

    /// Says in the log which servers the client's cache held and which `READY` carried, so a
    /// server the gateway left out shows by id (the plugins' models never see it).
    fn log_ready_servers(&self, session: Option<u64>, d: &Val) {
        let (ready, unavailable) = full_ready::ready_guilds(d);
        let missing = self.missing_guilds(session);
        let ids = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        let cached = {
            let account = self.shared.account.lock().unwrap();
            account.cached_guilds(session).len()
        };
        tracing::info!(
            "READY: {} server(s) [{}], {} unavailable [{}]; the client's IDENTIFY held {cached}; \
             held but not in READY: [{}]",
            ready.len(),
            ids(&ready),
            unavailable.len(),
            ids(&unavailable),
            ids(&missing)
        );
    }

    /// The servers the client's cache held for `account` that neither its `READY` nor a
    /// `GUILD_CREATE` carried (yet).
    pub fn missing_guilds(&self, account: Option<u64>) -> Vec<u64> {
        self.shared.account.lock().unwrap().missing_guilds(account)
    }

    /// The account that surely has `channel` or `guild`; `None` where nothing tells, or with
    /// neither given.
    pub fn account_of_place(&self, channel: Option<u64>, guild: Option<u64>) -> Option<u64> {
        channel.or(guild)?;
        self.shared
            .account
            .lock()
            .unwrap()
            .account_at(channel, guild)
    }

    /// The account to ask Discord about `guild` as.
    pub fn account_of_guild(&self, guild: u64) -> Option<u64> {
        self.shared.account.lock().unwrap().account_of_guild(guild)
    }

    /// Lets the plugins learn, as `account`, from a server payload that did not come over the gateway (a server
    /// fetched over REST): it runs through the chain like a dispatch from Discord, and whatever
    /// the chain answers is dropped, since the client already has the server (or never will).
    pub fn learn(&self, account: Option<u64>, name: &str, d: Val) {
        let mut payload = Val::map();
        payload.set("op", Val::Int(0));
        payload.set("t", Val::Str(name.to_string()));
        payload.set("d", d);
        let _ = self.on_dispatch_as(account, payload);
    }

    /// A client → server payload.
    pub fn on_send(&self, payload: &mut Val) -> SendResult {
        self.on_send_as(None, payload)
    }

    /// [`Engine::on_send`] for a payload of one gateway connection's account. An `IDENTIFY`
    /// names its account by its token, so the plugins see it as that account's even before `READY`.
    pub fn on_send_as(&self, session: Option<u64>, payload: &mut Val) -> SendResult {
        let session = identify_account(payload).or(session);
        self.know(session);
        let cfg = self.cfg();
        let Some(op) = payload.get("op").and_then(Val::as_i64) else {
            return SendResult {
                changed: false,
                drop: false,
                sends: Vec::new(),
                locals: Vec::new(),
            };
        };
        self.shared
            .dev
            .remember("send", format!("op {op}"), || dev::Replay::Send {
                op,
                payload: payload.clone(),
            });
        // The servers the client holds in its cache, before `full_ready` empties them: `READY` is
        // expected to carry each of them.
        let cached = full_ready::cached_guilds(payload);
        if !cached.is_empty() {
            let mut account = self.shared.account.lock().unwrap();
            account.identified(session, cached);
        }
        // Before the plugins, so they see the IDENTIFY that is actually sent.
        let full = cfg.phoenix.full_ready && {
            let dropped = full_ready::ask_full_ready(payload);
            if let Some(n) = dropped {
                tracing::info!(
                    "IDENTIFY: asked for a full READY ({n} cached guild versions dropped)"
                );
            }
            dropped.is_some()
        };
        // ReadAllNotificationsButton needs every read state and every DM's last message (#782).
        let read_all = cfg.is_enabled("read_all_notifications_button");
        let dms =
            (cfg.is_enabled("pin_dms") || read_all) && full_ready::ask_private_channels(payload);
        let reads = read_all && full_ready::ask_full_read_state(payload);
        if reads {
            tracing::info!("IDENTIFY: asked for every read state (ReadAllNotificationsButton)");
        }
        let session = session.or_else(|| {
            let (channel, guild) = payload
                .get("d")
                .map_or((None, None), |d| account::place_of("", d));
            self.place_account(channel, guild)
        });
        let mut host = ProxyHost::new(&self.shared, &cfg).with_session(session);
        let outcome = self.chain.send(&mut host, op, payload);
        SendResult {
            changed: full || dms || reads || outcome == Outcome::Changed,
            drop: matches!(outcome, Outcome::Dropped { .. } | Outcome::Replied { .. }),
            sends: host.sends,
            locals: host.locals,
        }
    }

    /// A due timer: a [`TIMER_EVENT`] dispatch for `plugin` alone (skipped when it is off or does
    /// not want it). What it queues is returned for the transport to deliver at once.
    pub fn fire_timer(&self, plugin: &str, tag: &str) -> Effects {
        self.fire_timer_as(None, plugin, tag)
    }

    /// [`Engine::fire_timer`] for a timer set by something the user did as `account`: it, and the
    /// timers it sets, stay that account's.
    pub fn fire_timer_as(&self, account: Option<u64>, plugin: &str, tag: &str) -> Effects {
        let cfg = self.cfg();
        let mut payload = timers::timer_payload(tag);
        let mut extra = Vec::new();
        let mut host = ProxyHost::new(&self.shared, &cfg).acting_as(account);
        let ran = self
            .chain
            .dispatch_to(&mut host, plugin, TIMER_EVENT, &mut payload, &mut extra);
        if ran.is_none() {
            tracing::debug!(
                plugin,
                tag,
                "timer skipped: the plugin is off or not listening"
            );
        }
        extra.append(&mut host.locals);
        host.locals = extra;
        self.finish(host)
    }

    /// Run sends plugins queued with `Host::emit_send` through the Send chain once and return
    /// the frames (`{"op":…,"d":…}`) to send, in order, with the local payloads plugins queued on
    /// the way. A send the chain drops is left out; sends plugins queue while this runs follow the
    /// frame as they are (never chained again, so a plugin cannot loop).
    pub fn chain_queued(&self, sends: Vec<(i64, Val)>) -> Effects {
        self.chain_queued_as(None, sends)
    }

    /// [`Engine::chain_queued`] for sends queued by an event of `account`.
    pub fn chain_queued_as(&self, account: Option<u64>, sends: Vec<(i64, Val)>) -> Effects {
        let mut out = Effects {
            account,
            ..Effects::default()
        };
        if sends.is_empty() {
            return out;
        }
        let cfg = self.cfg();
        for (op, payload) in sends {
            let mut frame = queued_frame(op, payload);
            let mut host = ProxyHost::new(&self.shared, &cfg).with_session(account);
            let outcome = self.chain.send(&mut host, op, &mut frame);
            out.locals.append(&mut host.locals);
            if !matches!(outcome, Outcome::Dropped { .. } | Outcome::Replied { .. }) {
                out.frames.push(frame);
            }
            out.frames
                .extend(host.sends.into_iter().map(|(op, p)| queued_frame(op, p)));
        }
        out
    }

    /// The effects of one event outside a gateway frame: its local payloads, and its queued
    /// sends through the Send chain.
    fn finish(&self, mut host: ProxyHost<'_>) -> Effects {
        let mut locals = std::mem::take(&mut host.locals);
        let mut effects = self.chain_queued_as(host.account(), host.sends);
        locals.append(&mut effects.locals);
        effects.locals = locals;
        effects
    }
}

/// `DELETE /channels/{channel}/messages/{message}`: the channel and message ids.
fn message_delete(method: &str, route: &str) -> Option<(u64, u64)> {
    if method != "DELETE" {
        return None;
    }
    match route
        .trim_matches('/')
        .split('/')
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["channels", c, "messages", m] => Some((c.parse().ok()?, m.parse().ok()?)),
        _ => None,
    }
}

/// `{"op":0,"t":"PHOECORD_LOCAL_DELETE","d":{"id","channel_id","guild_id"?}}`, ids as strings like
/// Discord's `MESSAGE_DELETE`; `guild_id` only when the channel's guild is known.
fn local_delete_payload(channel: u64, message: u64, guild: Option<u64>) -> Val {
    let mut d = Val::map();
    d.set("id", Val::Str(message.to_string()));
    d.set("channel_id", Val::Str(channel.to_string()));
    if let Some(g) = guild {
        d.set("guild_id", Val::Str(g.to_string()));
    }
    let mut v = Val::map();
    v.set("op", Val::Int(0));
    v.set("t", Val::Str(LOCAL_DELETE_EVENT.to_string()));
    v.set("d", d);
    v
}

/// A payload a plugin queued with `Host::emit_send`, as a gateway frame: `{"op": op, "d": payload}`.
pub fn queued_frame(op: i64, payload: Val) -> Val {
    let mut v = Val::map();
    v.set("op", Val::Int(op));
    v.set("d", payload);
    v
}

/// The account a `READY` frame names.
fn ready_user_of(name: &str, payload: &Val) -> Option<u64> {
    (name == "READY")
        .then(|| payload.id_at(&["d", "user", "id"]))
        .flatten()
}

/// The account the token of an `IDENTIFY` (op 2) or a `RESUME` (op 6, which gets no `READY`)
/// belongs to; remembered as a known account.
pub fn identify_account(payload: &Val) -> Option<u64> {
    if !matches!(payload.get("op").and_then(Val::as_i64), Some(2 | 6)) {
        return None;
    }
    payload
        .str_at(&["d", "token"])
        .and_then(account::token_user_id)
}

#[cfg(test)]
mod click_account_tests;
#[cfg(test)]
mod event_account_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        let dir = std::env::temp_dir().join(format!("phoecord-test-engine-{}", std::process::id()));
        let chain = Chain::new(vec![Box::new(phoecord_plugins::no_track::NoTrack::new())]);
        Engine::new(chain, Shared::new(dir), Config::default())
    }

    #[test]
    fn an_observer_runs_only_its_allowlist_and_keeps_to_it() {
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-observer-{}", std::process::id()));
        let chain = Chain::new(vec![
            Box::new(phoecord_plugins::no_track::NoTrack::new()),
            Box::new(phoecord_plugins::message_logger::MessageLogger::new()),
        ]);
        let mut cfg = Config::default();
        cfg.set_enabled("no_track", true).unwrap();
        cfg.set_enabled("message_logger", true).unwrap();
        let e = Engine::new_observer(chain, Shared::read_only(dir), cfg.clone(), &["no_track"]);
        assert_eq!(e.chain.enabled_ids(), vec!["no_track".to_string()]);
        // A later config (the loader re-reads config.toml) cannot widen it.
        e.apply(cfg);
        assert_eq!(e.chain.enabled_ids(), vec!["no_track".to_string()]);
        let mut off = Config::default();
        off.set_enabled("no_track", false).unwrap();
        off.set_enabled("message_logger", true).unwrap();
        e.apply(off);
        assert!(e.chain.enabled_ids().is_empty(), "a switch-off is followed");
    }

    #[test]
    fn a_cached_server_ready_left_out_is_missing_until_its_guild_create() {
        let e = engine();
        let j = |s: &str| Val::from_json(serde_json::from_str(s).unwrap());
        let mut identify = j(r#"{"op":2,"d":{"client_state":{"guild_versions":{"1":5,"2":9}}}}"#);
        e.on_send(&mut identify);
        e.on_dispatch(j(
            r#"{"op":0,"t":"READY","d":{"user":{"id":"9"},"guilds":[{"id":"1"}]}}"#,
        ));
        assert_eq!(e.missing_guilds(Some(9)), vec![2]);
        e.learn(
            Some(9),
            "GUILD_CREATE",
            j(r#"{"id":"2","owner_id":"9","roles":[]}"#),
        );
        assert!(e.missing_guilds(Some(9)).is_empty());
    }

    #[test]
    fn the_engine_runs_the_four_events_without_any_transport() {
        let e = engine();
        assert!(e.wants_request("POST", "/science"));
        let mut body = None;
        let (outcome, effects) = e.on_request("POST", "/science", &mut body);
        assert_eq!(
            outcome,
            RequestOutcome::Reply {
                status: 204,
                body: None
            }
        );
        assert_eq!(effects, Effects::default());
        let (outcome, _) = e.on_request("GET", "/users/@me", &mut body);
        assert_eq!(outcome, RequestOutcome::Forward { changed: false });
        let mut resp = Val::map();
        assert!(!e.on_response("GET", "/users/@me", 200, &mut resp).0);
        let r = e.on_dispatch(Val::map());
        assert!(!r.changed && !r.drop);
        let mut frame = queued_frame(3, Val::map());
        assert!(!e.on_send(&mut frame).changed);
        assert_eq!(
            e.chain_queued(vec![(3, Val::map())]).frames,
            vec![queued_frame(3, Val::map())]
        );
    }

    /// Records the `PHOECORD_LOCAL_DELETE` payloads it gets and wants nothing else.
    struct Deletes(phoecord_core::Manifest, Mutex<Vec<Val>>);

    impl phoecord_core::Plugin for Deletes {
        fn manifest(&self) -> &phoecord_core::Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(e, EventKind::Dispatch { name } if *name == LOCAL_DELETE_EVENT)
        }
        fn on_event(
            &self,
            _: &mut dyn phoecord_core::Host,
            e: phoecord_core::Event<'_>,
        ) -> phoecord_core::Verdict {
            if let phoecord_core::Event::Dispatch { payload, .. } = e {
                self.1.lock().unwrap().push(payload.clone());
            }
            phoecord_core::Verdict::Pass
        }
    }

    fn deletes_engine() -> (Engine, Arc<Deletes>) {
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-deletes-{}", std::process::id()));
        let rec = Arc::new(Deletes(
            phoecord_core::Manifest::new("deletes", "deletes", "0", ""),
            Mutex::new(Vec::new()),
        ));
        struct Shim(Arc<Deletes>);
        impl phoecord_core::Plugin for Shim {
            fn manifest(&self) -> &phoecord_core::Manifest {
                self.0.manifest()
            }
            fn wants(&self, e: &EventKind) -> bool {
                self.0.wants(e)
            }
            fn on_event(
                &self,
                h: &mut dyn phoecord_core::Host,
                e: phoecord_core::Event<'_>,
            ) -> phoecord_core::Verdict {
                self.0.on_event(h, e)
            }
        }
        let chain = Chain::new(vec![Box::new(Shim(rec.clone()))]);
        let e = Engine::new(chain, Shared::new(dir), Config::default());
        // Test plugins are not in the config; turn them on by hand.
        e.chain.set_enabled(["deletes".to_string()]);
        (e, rec)
    }

    #[test]
    fn a_message_delete_request_becomes_a_local_delete_dispatch() {
        let (e, rec) = deletes_engine();
        // Wanted even though no plugin looks at REST: the in-process `send` detour asks first.
        assert!(e.wants_request("DELETE", "/channels/11/messages/50"));
        assert!(!e.wants_request("DELETE", "/channels/11"));
        assert!(!e.wants_request("GET", "/channels/11/messages/50"));

        let (outcome, effects) = e.on_request("DELETE", "/channels/11/messages/50", &mut None);
        assert_eq!(outcome, RequestOutcome::Forward { changed: false });
        assert_eq!(effects, Effects::default());
        // A guild channel the account knows from READY gets its guild_id.
        e.shared
            .account
            .lock()
            .unwrap()
            .channel_guild
            .insert(12, 10);
        e.on_request("DELETE", "/channels/12/messages/51", &mut None);
        // Not a message delete: nothing.
        e.on_request("DELETE", "/channels/12/messages/x", &mut None);
        e.on_request("DELETE", "/channels/12/messages/51/reactions", &mut None);

        let got = rec.1.lock().unwrap().clone();
        assert_eq!(
            got,
            vec![
                local_delete_payload(11, 50, None),
                local_delete_payload(12, 51, Some(10)),
            ]
        );
        assert_eq!(got[0].str_at(&["t"]), Some(LOCAL_DELETE_EVENT));
        assert_eq!(got[1].str_at(&["d", "guild_id"]), Some("10"));
        assert_eq!(got[0].at(&["d", "guild_id"]), None);
    }

    #[test]
    fn a_delete_a_plugin_answered_itself_sends_no_local_delete() {
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-answered-{}", std::process::id()));
        struct Blocks;
        static M: std::sync::OnceLock<phoecord_core::Manifest> = std::sync::OnceLock::new();
        impl phoecord_core::Plugin for Blocks {
            fn manifest(&self) -> &phoecord_core::Manifest {
                M.get_or_init(|| phoecord_core::Manifest::new("blocks", "blocks", "0", ""))
            }
            fn wants(&self, e: &EventKind) -> bool {
                matches!(
                    e,
                    EventKind::RestRequest { .. } | EventKind::Dispatch { .. }
                )
            }
            fn on_event(
                &self,
                _: &mut dyn phoecord_core::Host,
                e: phoecord_core::Event<'_>,
            ) -> phoecord_core::Verdict {
                match e {
                    phoecord_core::Event::Dispatch { .. } => panic!("no local delete expected"),
                    _ => phoecord_core::Verdict::Drop,
                }
            }
        }
        let e = Engine::new(
            Chain::new(vec![Box::new(Blocks)]),
            Shared::new(dir),
            Config::default(),
        );
        e.chain.set_enabled(["blocks".to_string()]);
        let (outcome, _) = e.on_request("DELETE", "/channels/11/messages/50", &mut None);
        assert!(matches!(outcome, RequestOutcome::Reply { .. }));
    }

    #[test]
    fn two_connections_each_dispatch_sees_its_own_account() {
        use std::sync::{Arc, Mutex};
        type Seen = Vec<(Option<u64>, Vec<u64>)>;
        struct Probe(Arc<Mutex<Seen>>);
        static M: std::sync::OnceLock<phoecord_core::Manifest> = std::sync::OnceLock::new();
        impl phoecord_core::Plugin for Probe {
            fn manifest(&self) -> &phoecord_core::Manifest {
                M.get_or_init(|| phoecord_core::Manifest::new("probe", "probe", "0", ""))
            }
            fn wants(&self, e: &EventKind) -> bool {
                matches!(e, EventKind::Dispatch { .. })
            }
            fn on_event(
                &self,
                h: &mut dyn phoecord_core::Host,
                _: phoecord_core::Event<'_>,
            ) -> phoecord_core::Verdict {
                self.0.lock().unwrap().push((h.self_id(), h.self_ids()));
                phoecord_core::Verdict::Pass
            }
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-two-conn-{}", std::process::id()));
        let e = Engine::new(
            Chain::new(vec![Box::new(Probe(seen.clone()))]),
            Shared::new(dir),
            Config::default(),
        );
        e.chain.set_enabled(["probe".to_string()]);
        let ready = |id: &str| {
            Val::from_json(serde_json::json!({"op":0,"t":"READY","d":{"user":{"id":id}}}))
        };
        let msg = Val::from_json(serde_json::json!({"op":0,"t":"MESSAGE_CREATE","d":{"id":"9"}}));
        e.on_dispatch_as(Some(1), ready("1"));
        e.on_dispatch_as(Some(2), ready("2"));
        // A message on the first connection, after the second one's READY.
        e.on_dispatch_as(Some(1), msg.clone());
        e.on_dispatch_as(Some(2), msg.clone());
        // A connection that is unknown falls back to the newest READY.
        e.on_dispatch(msg);
        let seen = seen.lock().unwrap().clone();
        let ids: Vec<Option<u64>> = seen.iter().map(|s| s.0).collect();
        assert_eq!(ids, vec![Some(1), Some(2), Some(1), Some(2), Some(2)]);
        assert!(seen[2..].iter().all(|s| s.1 == vec![1, 2]));
    }

    #[test]
    fn plugins_have_no_network_unless_the_transport_supplies_one() {
        use phoecord_core::{ChainHost, Host};
        let e = engine();
        let cfg = e.cfg();
        let mut h = ProxyHost::new(&e.shared, &cfg);
        h.begin_plugin("p");
        assert!(h.rest("GET", "/users/@me", None).is_err());
    }
}
