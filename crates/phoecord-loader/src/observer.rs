//! The observer of a proxy launch (task 2.4.28): what the read-only gateway inflate hook hands
//! each dispatch to.
//!
//! On a proxy launch the proxy keeps the wire and runs the whole plugin chain; the loader, inside
//! the client, has none of that, so the on-screen parts fed by plugin state (the typing line, the
//! call timer, the blur on media, ...) would have no data. [`ObserverSink`] gives them some: it
//! feeds the loader's observer engine ([`crate::start::observer_engine_from`]) each dispatch the
//! client decodes and throws the engine's answer away. The verdict is always `Pass`, nothing a
//! plugin queued is delivered and no frame is sent, so nothing is changed, dropped or done twice.

use crate::hooks::gateway::{self, GatewayAction};
use crate::hooks::guard::LogFn;
use phoecord_core::Val;
use phoecord_transport::{Engine, config::Config};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How often `config.toml` is looked at: the proxy's settings tab writes it, and a second is soon
/// enough for a switch to show.
pub const CONFIG_CHECK_EVERY: Duration = Duration::from_secs(1);

/// What identifies one version of `config.toml`: its modification time and size (`None`: no
/// file). The size beside the time, because some file systems stamp coarsely.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &std::path::Path) -> Stamp {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Follows `config.toml` so the observer's plugins are on and off as the proxy's switches say.
struct Watch {
    path: PathBuf,
    log: LogFn,
    state: Mutex<WatchState>,
}

struct WatchState {
    checked: Option<Instant>,
    seen: Stamp,
}

/// The sink of the read-only inflate hook: the observer engine behind a shared handle.
pub struct ObserverSink {
    engine: Arc<Engine>,
    watch: Option<Watch>,
    /// Voice states logged so far.
    voice_logged: AtomicU32,
    /// Server dispatches (`GUILD_CREATE`, `READY_SUPPLEMENTAL`) logged so far.
    guild_logged: AtomicU32,
    /// A voice state that was not the account's has been named in the log this session (reset by
    /// each `READY`).
    mismatch_logged: AtomicBool,
    /// The gateway session of each account a `READY` named this launch (session id to user): the
    /// account switcher keeps more than one account's connection, so the last `READY` is not
    /// always the active account. A voice state carries the `session_id` of the connection it
    /// was made on, and that says whose it is.
    sessions: Mutex<std::collections::HashMap<String, u64>>,
}

/// The most server dispatches a launch logs.
const GUILD_LINES: u32 = 40;

/// The most voice states a launch logs.
const VOICE_LINES: u32 = 20;

/// The user a `VOICE_STATE_UPDATE` is about: its `user_id`, or failing that the member's user.
pub fn voice_user(d: &Val) -> Option<u64> {
    d.id_at(&["user_id"])
        .or_else(|| d.id_at(&["member", "user", "id"]))
}

/// The account a `READY` is for (`d.user.id`).
pub fn ready_user(d: &Val) -> Option<u64> {
    d.id_at(&["user", "id"])
}

/// Whether a voice state is the account's: both known, and the same number.
pub fn is_yours(me: Option<u64>, user: Option<u64>) -> bool {
    me.is_some() && me == user
}

/// What a `VOICE_STATE_UPDATE` told the observer, without ids: whether it is this account's and
/// whether it names a channel, and whether CallTimer counts a call after it (CallTimer drew
/// nothing in the first live run).
fn voice_line(me: Option<u64>, d: &Val, timing: bool, why: &str) -> String {
    format!(
        "gateway observer: voice state, account known: {}, yours: {}, in a channel: {}, call timer running: {timing} (last state of yours: {why})",
        me.is_some(),
        is_yours(me, voice_user(d)),
        matches!(d.get("channel_id"), Some(Val::Str(_) | Val::Int(_)))
    )
}

/// The once-a-session line for a voice state that is not the account's although an account is
/// known: both ids (local log only, they are not secrets) and whether it is a server's or a DM
/// call's state, so a wrong account id shows at once.
fn mismatch_line(me: u64, d: &Val) -> String {
    let user = voice_user(d).map_or("none".to_string(), |u| u.to_string());
    let kind = if matches!(d.get("guild_id"), None | Some(Val::Null)) {
        "DM or group call"
    } else {
        "server"
    };
    format!("gateway observer: account {me}, voice state user {user} ({kind})")
}

/// What one server object says about itself, for the log: whether it carries an owner and roles,
/// its `data_mode` and whether it is `unavailable`.
fn guild_shape(g: &Val) -> (bool, bool, &str, bool) {
    let owner = g
        .str_at(&["properties", "owner_id"])
        .or_else(|| g.str_at(&["owner_id"]));
    (
        owner.is_some(),
        matches!(g.get("roles"), Some(Val::List(_))),
        g.str_at(&["data_mode"]).unwrap_or("-"),
        g.get("unavailable").and_then(Val::as_bool) == Some(true),
    )
}

/// The log line for a server dispatch: which servers the models can learn an owner and roles from.
/// `READY` is summed up (servers, how many with an owner, with roles, partial, unavailable, the
/// first few without an owner by id); `READY_SUPPLEMENTAL` by how many servers it names and
/// whether any carries an owner; `GUILD_CREATE` / `GUILD_UPDATE` one line each.
pub fn guilds_line(name: &str, d: &Val) -> Option<String> {
    match name {
        "READY" | "READY_SUPPLEMENTAL" => {
            let list = d.get("guilds").map_or(&[][..], Val::as_list);
            let (mut owner, mut roles, mut partial, mut away) = (0, 0, 0, 0);
            let mut none = Vec::new();
            for g in list {
                let (o, r, mode, gone) = guild_shape(g);
                owner += usize::from(o);
                roles += usize::from(r);
                partial += usize::from(mode == "partial");
                away += usize::from(gone);
                if !o && none.len() < 8 {
                    none.push(g.str_at(&["id"]).unwrap_or("?").to_string());
                }
            }
            let unavailable = d.get("unavailable_guilds").map_or(0, |v| v.as_list().len());
            Some(format!(
                "gateway observer: {name}: {} server(s), {owner} with an owner, {roles} with roles, \
                 {partial} partial, {away} unavailable (+{unavailable} unavailable_guilds); \
                 without an owner: [{}]",
                list.len(),
                none.join(", ")
            ))
        }
        "GUILD_CREATE" | "GUILD_UPDATE" => {
            let g = d.get("guild").filter(|g| g.str_at(&["id"]).is_some());
            let g = g.unwrap_or(d);
            let (owner, roles, mode, gone) = guild_shape(g);
            Some(format!(
                "gateway observer: {name} {}: owner {}, roles {}, data_mode {mode}, unavailable {gone}",
                g.str_at(&["id"]).unwrap_or("?"),
                if owner { "yes" } else { "NO" },
                if roles { "yes" } else { "NO" },
            ))
        }
        _ => None,
    }
}

impl ObserverSink {
    /// A sink over `engine` that keeps to the config it was built with.
    pub fn new(engine: Arc<Engine>) -> ObserverSink {
        ObserverSink {
            engine,
            watch: None,
            voice_logged: AtomicU32::new(0),
            guild_logged: AtomicU32::new(0),
            mismatch_logged: AtomicBool::new(false),
            sessions: Mutex::default(),
        }
    }

    /// A sink that also re-reads `config` when it changes on disk, looking at most every
    /// [`CONFIG_CHECK_EVERY`]. `engine` must have been built from the file as it is now.
    pub fn with_config(engine: Arc<Engine>, config: PathBuf, log: LogFn) -> ObserverSink {
        let seen = stamp(&config);
        ObserverSink {
            engine,
            voice_logged: AtomicU32::new(0),
            guild_logged: AtomicU32::new(0),
            mismatch_logged: AtomicBool::new(false),
            sessions: Mutex::default(),
            watch: Some(Watch {
                path: config,
                log,
                state: Mutex::new(WatchState {
                    checked: None,
                    seen,
                }),
            }),
        }
    }

    /// Re-reads `config.toml` when it changed since the last look, at most once per
    /// [`CONFIG_CHECK_EVERY`]. A file that cannot be read keeps the config in force (and is said
    /// once per change); a deleted one means the defaults, as at start.
    pub fn refresh(&self, now: Instant) {
        let Some(w) = &self.watch else { return };
        // The client's thread never waits for this: another thread is already looking.
        let Ok(mut st) = w.state.try_lock() else {
            return;
        };
        if st
            .checked
            .is_some_and(|t| now.saturating_duration_since(t) < CONFIG_CHECK_EVERY)
        {
            return;
        }
        st.checked = Some(now);
        let now_stamp = stamp(&w.path);
        if now_stamp == st.seen {
            return;
        }
        st.seen = now_stamp;
        let cfg = if now_stamp.is_some() {
            match Config::load(&w.path) {
                Ok(c) => c,
                Err(e) => {
                    (w.log)(&format!(
                        "gateway observer: {}: {e:#}; keeping the settings in force",
                        w.path.display()
                    ));
                    return;
                }
            }
        } else {
            Config::default()
        };
        self.engine.apply(cfg);
        let on = self.engine.chain.enabled_ids();
        (w.log)(&format!(
            "gateway observer: config.toml changed, {} plugin(s) on ({})",
            on.len(),
            on.join(", ")
        ));
    }

    /// Whether any plugin of the observer chain reads the gateway; when none does, the hook does
    /// not even parse frames.
    pub fn wants(&self) -> bool {
        self.refresh(Instant::now());
        self.engine.wants_gateway()
    }

    /// Keeps the account id the plugins compare voice states with: a `READY`'s user is the
    /// account (each switch of the account switcher gives one), and a voice state made on the
    /// gateway session of a known account says that account is the one in use, even when a
    /// later `READY` of another account came in after.
    fn follow_account(&self, name: &str, v: &Val) {
        if !matches!(name, "READY" | "VOICE_STATE_UPDATE") {
            return;
        }
        let mut sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let id = if name == "READY" {
            let id = ready_user(v);
            if let (Some(id), Some(sid)) = (id, v.str_at(&["session_id"])) {
                sessions.insert(sid.to_string(), id);
            }
            id
        } else {
            let user = voice_user(v);
            v.str_at(&["session_id"])
                .and_then(|sid| sessions.get(sid).copied())
                .filter(|owner| Some(*owner) == user)
        };
        if let Some(id) = id
            && let Ok(mut account) = self.engine.shared.account.lock()
        {
            account.user_id = Some(id);
            account.known_ids.insert(id);
        }
    }

    /// One dispatch (`d` as JSON) through the observer chain. Whatever the chain answers is
    /// dropped: the plugins learned from the event, and the answer is always "pass it on
    /// unchanged, nothing extra, nothing to send".
    pub fn dispatch(&self, name: &str, d: &[u8]) -> (GatewayAction, Vec<Val>, Vec<Val>) {
        let pass = (GatewayAction::Pass, Vec::new(), Vec::new());
        let servers = matches!(name, "READY_SUPPLEMENTAL" | "GUILD_CREATE" | "GUILD_UPDATE");
        let voice = name == "VOICE_STATE_UPDATE";
        if !(servers || voice || name == "READY" || self.engine.wants_gateway()) {
            return pass;
        }
        // Read once for everything below: this is the client's gateway thread. A `d` that is not
        // JSON, or a plugin that fails, only means this one event taught the observer nothing.
        let Ok(d) = serde_json::from_slice::<Val>(d) else {
            return pass;
        };
        self.follow_account(name, &d);
        let line = if self.watch.is_some()
            && (name == "READY"
                || servers && self.guild_logged.fetch_add(1, Ordering::Relaxed) < GUILD_LINES)
        {
            guilds_line(name, &d)
        } else {
            None
        };
        let state = (voice && self.watch.is_some()).then(|| d.clone());
        let _ = gateway::dispatch_read(&self.engine, name, d);
        if name == "READY" {
            self.mismatch_logged.store(false, Ordering::Relaxed);
        }
        if name == "READY"
            && let Some(watch) = &self.watch
        {
            let known = self
                .engine
                .shared
                .account
                .lock()
                .is_ok_and(|a| a.user_id.is_some());
            (watch.log)(&format!(
                "gateway observer: READY seen, account known: {known}"
            ));
        }
        if let (Some(watch), Some(line)) = (&self.watch, line) {
            (watch.log)(&line);
        }
        if let (Some(watch), Some(v)) = (&self.watch, &state)
            && let Some(me) = self
                .engine
                .shared
                .account
                .lock()
                .ok()
                .and_then(|a| a.user_id)
            && !is_yours(Some(me), voice_user(v))
            && !self.mismatch_logged.swap(true, Ordering::Relaxed)
        {
            (watch.log)(&mismatch_line(me, v));
        }
        if let (Some(watch), Some(v)) = (&self.watch, &state)
            && self.voice_logged.fetch_add(1, Ordering::Relaxed) < VOICE_LINES
        {
            let me = self
                .engine
                .shared
                .account
                .lock()
                .ok()
                .and_then(|a| a.user_id);
            let call = phoecord_plugins::call_timer::shared_call();
            let timing = call.elapsed().is_some();
            (watch.log)(&voice_line(me, v, timing, call.verdict()));
        }
        pass
    }
}

#[cfg(native_hooks)]
impl crate::hooks::gateway_recv::DispatchSink for ObserverSink {
    fn wants(&self) -> bool {
        ObserverSink::wants(self)
    }

    fn dispatch(&self, name: &str, d: &[u8]) -> (GatewayAction, Vec<Val>, Vec<Val>) {
        ObserverSink::dispatch(self, name, d)
    }
}

#[cfg(test)]
mod tests {
    /// The observer's own path, as a proxy launch builds it: each account's `READY` adds its id
    /// and its servers.
    #[test]
    fn two_accounts_readys_leave_both_ids_and_their_servers_known() {
        let mut cfg = Config::default();
        cfg.set_enabled("role_color_everywhere", true).unwrap();
        // Every plugin runs: their stores must not be another run's.
        let dir = std::env::temp_dir().join(format!("phoecord-observer-{}", std::process::id()));
        let mut shared = phoecord_transport::host::Shared::new(dir.join("plugins"));
        shared.config_path = dir.join("config.toml");
        let engine = Engine::new(Chain::new(phoecord_plugins::builtin()), shared, cfg);
        let sink = ObserverSink::new(Arc::new(engine));
        sink.dispatch(
            "READY",
            br#"{"session_id":"a","user":{"id":"101","username":"a"},"guilds":[{"id":"11"}]}"#,
        );
        sink.dispatch(
            "READY",
            br#"{"session_id":"b","user":{"id":"202","username":"b"},"guilds":[{"id":"22"}]}"#,
        );
        let account = sink.engine.shared.account.lock().unwrap();
        assert_eq!(
            account.told_of().accounts,
            [(101, vec![11]), (202, vec![22])]
        );
        assert_eq!(
            account.profile_account(Some(11), None),
            Some((101, "the open server"))
        );
        // Home, before any channel was opened: the last open server, else the first login.
        assert_eq!(
            account.profile_account(None, Some(22)),
            Some((202, "the last open server"))
        );
        assert_eq!(
            account.profile_account(None, None),
            Some((101, "the first login (a guess)"))
        );
    }

    /// What a `READY` costs the client's gateway thread on a proxy launch, release build:
    /// `cargo test -p phoecord-loader --release --lib -- --ignored --nocapture ready_costs`
    #[test]
    #[ignore = "a measurement"]
    fn ready_costs() {
        let id = |n: u64| (1_100_000_000_000_000_000 + n * 7919).to_string();
        let guild = |g: u64| {
            let channels: Vec<_> = (0..120)
                .map(|c| {
                    serde_json::json!({"id": id(g * 1000 + c), "type": 0, "name": "a-channel",
                    "position": c, "parent_id": id(g), "topic": "what this channel is for",
                    "permission_overwrites": [{"id": id(g), "type": 0, "allow": "0", "deny": "1024"}],
                    "last_message_id": id(c), "nsfw": false, "rate_limit_per_user": 0})
                })
                .collect();
            let roles: Vec<_> = (0..60)
                .map(|r| {
                    serde_json::json!({"id": id(g * 500 + r), "name": "a role", "color": 0,
                    "permissions": "1071698660929", "position": r, "hoist": false,
                    "managed": false, "mentionable": false, "flags": 0, "icon": null})
                })
                .collect();
            let emojis: Vec<_> = (0..200)
                .map(|e| {
                    serde_json::json!({"id": id(g * 300 + e), "name": "an_emoji", "roles": [],
                    "animated": false, "available": true, "managed": false, "require_colons": true})
                })
                .collect();
            serde_json::json!({"id": id(g), "properties": {"name": "A server", "owner_id": id(g + 1)},
                "channels": channels, "roles": roles, "emojis": emojis, "data_mode": "full"})
        };
        let guilds: Vec<_> = (0..40).map(guild).collect();
        let frame = serde_json::json!({"op": 0, "s": 1, "t": "READY", "d": {
            "session_id": "a", "user": {"id": "101", "username": "a"}, "guilds": guilds}})
        .to_string();
        let mut cfg = Config::default();
        for id in ["call_timer", "role_color_everywhere"] {
            cfg.set_enabled(id, true).unwrap();
        }
        let engine = Engine::new_observer(
            Chain::new(phoecord_plugins::builtin_observer()),
            Shared::read_only(std::env::temp_dir()),
            cfg,
            phoecord_plugins::OBSERVER_PLUGINS,
        );
        let sink = ObserverSink::with_config(
            Arc::new(engine),
            std::env::temp_dir().join("phoecord-no-such-config.toml"),
            Arc::new(|_| {}),
        );
        let mut all: Vec<f64> = (0..15)
            .map(|_| {
                let t = Instant::now();
                let (name, _, d) = gateway::split_dispatch(frame.as_bytes()).unwrap();
                sink.dispatch(&name, &d);
                t.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        all.sort_by(f64::total_cmp);
        println!(
            "READY {:.1} MB: median {:.1} ms, best {:.1} ms",
            frame.len() as f64 / 1e6,
            all[7],
            all[0]
        );
    }

    #[test]
    fn server_dispatches_say_which_servers_have_an_owner() {
        let v = |s: &str| serde_json::from_str::<Val>(s).unwrap();
        let ready = v(r#"{"guilds":[
            {"id":"1","properties":{"owner_id":"9"},"roles":[],"data_mode":"full"},
            {"id":"2","data_mode":"partial"},
            {"id":"3","unavailable":true}],
          "unavailable_guilds":["4"]}"#);
        let line = guilds_line("READY", &ready).unwrap();
        assert!(
            line.contains("3 server(s), 1 with an owner, 1 with roles, 1 partial, 1 unavailable")
        );
        assert!(
            line.contains("+1 unavailable_guilds") && line.contains("[2, 3]"),
            "{line}"
        );
        let line = guilds_line(
            "GUILD_CREATE",
            &v(r#"{"id":"7","owner_id":"9","roles":[]}"#),
        )
        .unwrap();
        assert!(line.contains("GUILD_CREATE 7: owner yes, roles yes"));
        let line = guilds_line("GUILD_CREATE", &v(r#"{"id":"8","data_mode":"partial"}"#)).unwrap();
        assert!(line.contains("owner NO, roles NO, data_mode partial"));
        assert_eq!(guilds_line("MESSAGE_CREATE", &v("{}")), None);
    }

    use super::*;
    use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
    use phoecord_plugin_runtime::Chain;
    use phoecord_transport::host::Shared;

    /// Learns the names of the dispatches it sees, and tries every way to act on them.
    struct StandIn(Manifest, Arc<Mutex<Vec<String>>>);

    impl Plugin for StandIn {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(e, EventKind::Dispatch { .. })
        }
        fn wants_gateway(&self) -> bool {
            true
        }
        fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
            if let Event::Dispatch {
                name,
                payload,
                extra,
            } = event
            {
                self.1.lock().unwrap().push(name.to_string());
                payload.set("d", Val::Str("rewritten".into()));
                extra.push(Val::map());
                host.emit_dispatch(Val::map());
                host.emit_send(3, Val::map());
                let _ = host.schedule(10, "later");
            }
            Verdict::Drop
        }
    }

    fn sink(id: &str, only: &[&str]) -> (ObserverSink, Arc<Mutex<Vec<String>>>) {
        let dir =
            std::env::temp_dir().join(format!("phoecord-observer-{id}-{}", std::process::id()));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let plugin = StandIn(Manifest::new(id, id, "1.0.0", ""), seen.clone());
        let mut cfg = Config::default();
        cfg.set_enabled(id, true).unwrap();
        let engine = Engine::new_observer(
            Chain::new(vec![Box::new(plugin)]),
            Shared::read_only(dir),
            cfg,
            only,
        );
        (ObserverSink::new(Arc::new(engine)), seen)
    }

    #[test]
    fn a_voice_state_is_logged_without_its_ids() {
        let v = |s: &str| serde_json::from_str::<Val>(s).unwrap();
        let line = voice_line(
            Some(7),
            &v(r#"{"user_id":"7","channel_id":"20"}"#),
            true,
            "joined",
        );
        assert!(line.contains("yours: true, in a channel: true, call timer running: true"));
        assert!(!line.contains("20"));
        let unknown = voice_line(
            None,
            &v(r#"{"user_id":"7","channel_id":null}"#),
            false,
            "left",
        );
        assert!(unknown.contains("account known: false, yours: false, in a channel: false"));
    }

    #[test]
    fn ids_match_as_numbers_whatever_their_spelling() {
        let v = |s: &str| serde_json::from_str::<Val>(s).unwrap();
        assert_eq!(
            voice_user(&v(r#"{"user_id":"123456789012345678"}"#)),
            Some(123456789012345678)
        );
        assert_eq!(
            voice_user(&v(r#"{"user_id":123456789012345678}"#)),
            Some(123456789012345678)
        );
        assert_eq!(voice_user(&v(r#"{"member":{"user":{"id":"9"}}}"#)), Some(9));
        assert_eq!(voice_user(&v(r#"{"channel_id":"1"}"#)), None);
        assert_eq!(ready_user(&v(r#"{"user":{"id":"5"}}"#)), Some(5));
        assert_eq!(ready_user(&v(r#"{"user":{"id":5}}"#)), Some(5));
        assert!(is_yours(Some(5), Some(5)));
        assert!(!is_yours(Some(5), Some(6)));
        assert!(
            !is_yours(None, None),
            "nobody is anyone before the account is known"
        );
        // A numeric user id and a numeric channel are read as well as strings.
        let line = voice_line(Some(7), &v(r#"{"user_id":7,"channel_id":20}"#), false, "x");
        assert!(line.contains("yours: true, in a channel: true"), "{line}");
    }

    #[test]
    fn each_ready_sets_the_account_even_after_another_account_and_the_mismatch_is_said_once() {
        let (sink, lines) = watched_sink();
        let id = |s: &ObserverSink| s.engine.shared.account.lock().unwrap().user_id;
        sink.dispatch("READY", br#"{"user":{"id":"1"}}"#);
        assert_eq!(id(&sink), Some(1));
        // The switcher: a second READY for another account takes over.
        sink.dispatch("READY", br#"{"user":{"id":"2"}}"#);
        assert_eq!(id(&sink), Some(2));
        let own = br#"{"user_id":"2","channel_id":"20"}"#;
        let other = br#"{"user_id":"1","channel_id":"20"}"#;
        sink.dispatch("VOICE_STATE_UPDATE", own);
        assert!(
            !lines
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("voice state user"))
        );
        // A DM call's state (no guild_id) of someone else: named once, not on every state.
        sink.dispatch("VOICE_STATE_UPDATE", other);
        sink.dispatch("VOICE_STATE_UPDATE", other);
        let said: Vec<String> = lines
            .lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains("voice state user"))
            .cloned()
            .collect();
        assert_eq!(
            said,
            ["gateway observer: account 2, voice state user 1 (DM or group call)"]
        );
        // A new session may say it again.
        sink.dispatch("READY", br#"{"user":{"id":"3"}}"#);
        sink.dispatch(
            "VOICE_STATE_UPDATE",
            br#"{"user_id":"2","guild_id":"9","channel_id":"1"}"#,
        );
        assert!(
            lines
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("account 3, voice state user 2 (server)"))
        );
    }

    #[test]
    fn with_two_accounts_the_one_that_acts_in_voice_is_yours() {
        let (sink, lines) = watched_sink();
        let id = |s: &ObserverSink| s.engine.shared.account.lock().unwrap().user_id;
        // The active account's READY first, the other account's connection after it.
        sink.dispatch("READY", br#"{"user":{"id":"100"},"session_id":"sa"}"#);
        sink.dispatch("READY", br#"{"user":{"id":"200"},"session_id":"sb"}"#);
        assert_eq!(id(&sink), Some(200), "the last READY is the first guess");
        // A's own voice state, on A's session: the account in use is A.
        sink.dispatch(
            "VOICE_STATE_UPDATE",
            br#"{"user_id":"100","session_id":"sa","channel_id":"20"}"#,
        );
        assert_eq!(id(&sink), Some(100));
        assert!(
            !lines
                .lock()
                .unwrap()
                .iter()
                .any(|l| l.contains("voice state user"))
        );
        // Someone else's state on another session changes nothing...
        sink.dispatch(
            "VOICE_STATE_UPDATE",
            br#"{"user_id":"300","session_id":"zz","channel_id":"20"}"#,
        );
        assert_eq!(id(&sink), Some(100));
        // ...and after a switch, B's own state moves the account to B.
        sink.dispatch(
            "VOICE_STATE_UPDATE",
            br#"{"user_id":"200","session_id":"sb","channel_id":"21"}"#,
        );
        assert_eq!(id(&sink), Some(200));
        // A state with A's id on B's session (not A's own connection) is not taken as A's.
        sink.dispatch(
            "VOICE_STATE_UPDATE",
            br#"{"user_id":"100","session_id":"sb","channel_id":"21"}"#,
        );
        assert_eq!(id(&sink), Some(200));
    }

    #[test]
    fn a_dispatch_reaches_the_plugin_and_nothing_comes_back() {
        let (sink, seen) = sink("stand_in", &["stand_in"]);
        assert!(sink.wants());
        let (action, before, after) = sink.dispatch("MESSAGE_CREATE", br#"{"id":"1"}"#);
        assert_eq!(*seen.lock().unwrap(), vec!["MESSAGE_CREATE".to_string()]);
        // The plugin said Drop, rewrote `d` and queued payloads; none of it is passed on.
        assert_eq!(action, GatewayAction::Pass);
        assert!(before.is_empty() && after.is_empty());
    }

    #[test]
    fn a_plugin_outside_the_allowlist_never_sees_it() {
        let (sink, seen) = sink("stand_in", &["something_else"]);
        assert!(
            !sink.wants(),
            "nothing allowed is on, so frames are not parsed"
        );
        let (action, before, after) = sink.dispatch("MESSAGE_CREATE", br#"{"id":"1"}"#);
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(action, GatewayAction::Pass);
        assert!(before.is_empty() && after.is_empty());
    }

    fn watched_sink() -> (ObserverSink, Arc<Mutex<Vec<String>>>) {
        let path = temp_config("ids");
        std::fs::write(&path, "[plugins.stand_in]\nenabled = true\n").unwrap();
        watched(&path)
    }

    fn temp_config(tag: &str) -> PathBuf {
        // One folder per call: tests run in parallel, and two sharing a folder removed it
        // under each other ("The system cannot find the path specified").
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "phoecord-observer-cfg-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    fn watched(path: &std::path::Path) -> (ObserverSink, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let plugin = StandIn(Manifest::new("stand_in", "s", "1.0.0", ""), seen.clone());
        let cfg = Config::load(path).unwrap();
        let engine = Engine::new_observer(
            Chain::new(vec![Box::new(plugin)]),
            Shared::read_only(path.with_file_name("data")),
            cfg,
            &["stand_in"],
        );
        let lines = Arc::new(Mutex::new(Vec::new()));
        let l = lines.clone();
        let log: LogFn = Arc::new(move |s: &str| l.lock().unwrap().push(s.to_string()));
        (
            ObserverSink::with_config(Arc::new(engine), path.into(), log),
            lines,
        )
    }

    #[test]
    fn the_config_is_followed_when_it_changes_and_not_more_than_once_a_second() {
        let path = temp_config("follow");
        std::fs::write(&path, "[plugins.stand_in]\nenabled = true\n").unwrap();
        let (sink, lines) = watched(&path);
        let t0 = Instant::now();
        sink.refresh(t0);
        assert!(sink.engine.wants_gateway(), "on, and nothing changed yet");
        assert!(lines.lock().unwrap().is_empty());

        // Switched off (a longer file, so the change shows on a coarse clock too).
        std::fs::write(&path, "[plugins.stand_in]\nenabled = false\n").unwrap();
        sink.refresh(t0 + Duration::from_millis(300));
        assert!(sink.engine.wants_gateway(), "too soon to look again");
        sink.refresh(t0 + CONFIG_CHECK_EVERY + Duration::from_millis(1));
        assert!(!sink.engine.wants_gateway(), "off now");
        assert_eq!(lines.lock().unwrap().len(), 1);

        // A broken file keeps what is in force and says so; the next good one is taken.
        std::fs::write(&path, "this is = = not toml at all").unwrap();
        sink.refresh(t0 + 3 * CONFIG_CHECK_EVERY);
        assert!(!sink.engine.wants_gateway());
        assert!(lines.lock().unwrap()[1].contains("keeping"));
        std::fs::write(&path, "[plugins.stand_in]\nenabled = true # on again\n").unwrap();
        sink.refresh(t0 + 5 * CONFIG_CHECK_EVERY);
        assert!(sink.engine.wants_gateway());
    }

    #[test]
    fn a_sink_without_a_config_to_follow_never_looks() {
        let (sink, _) = sink("stand_in", &["stand_in"]);
        sink.refresh(Instant::now());
        assert!(sink.wants());
    }

    #[test]
    fn bad_json_is_not_an_error() {
        let (sink, seen) = sink("stand_in", &["stand_in"]);
        let (action, _, _) = sink.dispatch("MESSAGE_CREATE", b"not json");
        assert_eq!(action, GatewayAction::Pass);
        assert!(seen.lock().unwrap().is_empty());
    }
}
