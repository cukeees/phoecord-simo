//! Rules every built-in plugin keeps, checked on all of them: a new plugin is covered the day it
//! joins `builtin()`. Each test drives the real engine through a day in a client (`scenario`),
//! with a network that never leaves the process and a data folder of its own.

mod scenario;

use phoecord_core::{Modal, ModalItem, SettingKind, UiEvent, Val};
use phoecord_i18n::PluginStrings;
use phoecord_plugin_runtime::Chain;
use phoecord_transport::config::Config;
use phoecord_transport::dev::DevEntry;
use phoecord_transport::host::{Network, Shared};
use phoecord_transport::menu::MenuClick;
use phoecord_transport::modal::ModalSink;
use phoecord_transport::{Effects, Engine, RequestOutcome};
use scenario::{Cast, Rng, SECRETS, Step, as_etf, damaged, odd};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// What Discord and everything else on the net answers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Weather {
    /// Every call fails.
    Down,
    /// `200` with this body.
    Says(usize),
    /// `200` without a body.
    Silent,
    /// A refusal.
    Refuses(u16),
}

const WEATHER: [Weather; 12] = [
    Weather::Down,
    Weather::Silent,
    Weather::Refuses(401),
    Weather::Refuses(404),
    Weather::Refuses(429),
    Weather::Refuses(500),
    Weather::Says(0),
    Weather::Says(1),
    Weather::Says(4),
    Weather::Says(7),
    Weather::Says(8),
    Weather::Says(9),
];

thread_local! {
    /// What the gateway waits for on this thread: the event being handled.
    static ON_GATEWAY: RefCell<Option<String>> = const { RefCell::new(None) };
    static PANIC: RefCell<Option<String>> = const { RefCell::new(None) };
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

struct Call {
    /// `METHOD route`.
    what: String,
    /// Whose session a call to Discord leaves as.
    account: Option<u64>,
    /// The gateway event that waited for it.
    waits: Option<String>,
}

struct Net {
    weather: Weather,
    calls: Mutex<Vec<Call>>,
}

impl Net {
    fn answer(
        &self,
        account: Option<u64>,
        what: String,
    ) -> Result<phoecord_core::HostResponse, String> {
        let waits = ON_GATEWAY.with_borrow(Clone::clone);
        self.calls.lock().unwrap().push(Call {
            what,
            account,
            waits,
        });
        let with = |status, body| {
            let mut r = phoecord_core::HostResponse::new(status);
            r.body = body;
            Ok(r)
        };
        match self.weather {
            Weather::Down => Err("connection refused".into()),
            Weather::Silent => with(200, None),
            Weather::Says(n) => with(200, Some(Val::from_json(odd(n)))),
            Weather::Refuses(status) => with(
                status,
                Some(Val::from_json(
                    json!({"message": "no", "code": 0, "retry_after": 0.3}),
                )),
            ),
        }
    }
}

type Answer = Result<phoecord_core::HostResponse, String>;

impl Network for Net {
    fn signed_in(&self) -> bool {
        true
    }
    fn rest(&self, by: Option<u64>, m: &str, r: &str, _: Option<&Val>, _: Option<&str>) -> Answer {
        self.answer(by, format!("{m} {r}"))
    }
    fn rest_files(
        &self,
        by: Option<u64>,
        m: &str,
        r: &str,
        _: Option<&Val>,
        _: &[phoecord_core::FilePart],
        _: Option<&str>,
    ) -> Answer {
        self.answer(by, format!("{m} {r}"))
    }
    fn fetch(&self, _: &[String], m: &str, url: &str, _: Option<&Val>, _: Option<&str>) -> Answer {
        self.answer(None, format!("{m} {url}"))
    }
    fn fetch_with(
        &self,
        _: &[String],
        m: &str,
        url: &str,
        _: &[(&str, &str)],
        _: Option<&Val>,
        _: Option<&str>,
    ) -> Answer {
        self.answer(None, format!("{m} {url}"))
    }
}

#[derive(Default)]
struct Windows(Mutex<Vec<(String, Modal)>>);

impl ModalSink for Windows {
    fn open(&self, plugin: &str, modal: Modal) -> Result<(), String> {
        self.0.lock().unwrap().push((plugin.into(), modal));
        Ok(())
    }
    fn close(&self, _: &str, _: &str) {}
}

/// How the plugins under test are set up.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Setup {
    Defaults,
    /// Every switch the other way, every choice the last one, every number at its end.
    Flipped,
    /// Values of the wrong kind, as a hand-edited `config.toml` has them.
    Wrong(usize),
}

struct Rig {
    engine: Engine,
    net: Arc<Net>,
    windows: Arc<Windows>,
    logs: Arc<Mutex<Vec<String>>>,
    notes: Arc<Mutex<Vec<String>>>,
    data: PathBuf,
}

/// A folder no other test has.
fn folder() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("phoecord-every-plugin-{}", std::process::id()))
        .join(n.to_string())
}

fn ids() -> Vec<String> {
    Chain::new(phoecord_plugins::builtin()).ids()
}

fn configured(chain: &Chain, on: &[&str], setup: Setup) -> Config {
    let mut cfg = Config::default();
    for id in chain.ids() {
        cfg.set_enabled(&id, on.contains(&id.as_str())).unwrap();
    }
    for m in chain.manifests() {
        for spec in &m.settings {
            let value = match (setup, spec.kind) {
                (Setup::Defaults, _) => continue,
                (Setup::Wrong(n), _) => Val::from_json(odd(n)),
                (_, SettingKind::Bool) => Val::Bool(spec.default != Val::Bool(true)),
                (_, SettingKind::Choice) => spec.options.last().unwrap().clone(),
                (_, SettingKind::Number) => match spec.max {
                    Some(max) => Val::Int(max as i64),
                    None => spec.default.clone(),
                },
                (_, SettingKind::List) => Val::List(vec![Val::Str("plain".into())]),
                (_, _) => Val::Str("plain".into()),
            };
            if let Some(v) = phoecord_transport::config::toml_of(&value) {
                cfg.set_plugin_setting(&m.id, &spec.key, v).unwrap();
            }
        }
    }
    cfg
}

fn rig(on: &[&str], setup: Setup, weather: Weather, data: PathBuf) -> Rig {
    let chain = Chain::new(phoecord_plugins::builtin());
    let net = Arc::new(Net {
        weather,
        calls: Mutex::default(),
    });
    let notes: Arc<Mutex<Vec<String>>> = Arc::default();
    let told = notes.clone();
    let mut shared = Shared::with_network_and_notifier(
        data.join("plugins"),
        net.clone(),
        Box::new(move |title, body| told.lock().unwrap().push(format!("{title}: {body}"))),
    );
    let windows = Arc::new(Windows::default());
    shared.modals = windows.clone();
    shared.messages = phoecord_plugins::late::saw_frame;
    shared.config_path = data.join("config.toml");
    shared.set_os_language(Some("en".into()));
    static STRINGS: OnceLock<Arc<PluginStrings>> = OnceLock::new();
    let strings = STRINGS.get_or_init(|| {
        let strings = PluginStrings::new();
        phoecord_plugins::register_strings(&strings);
        Arc::new(strings)
    });
    shared.strings = strings.clone();
    let cfg = configured(&chain, on, setup);
    let engine = Engine::new(chain, shared, cfg);
    let logs: Arc<Mutex<Vec<String>>> = Arc::default();
    let lines = logs.clone();
    engine.shared.dev.subscribe(Box::new(move |e| {
        if let DevEntry::Log {
            plugin, message, ..
        } = e
            && !message.starts_with("slow: ")
        {
            lines.lock().unwrap().push(format!("{plugin}: {message}"));
        }
        true
    }));
    Rig {
        engine,
        net,
        windows,
        logs,
        notes,
        data,
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

fn frame(name: &str, d: Val) -> Val {
    let mut v = Val::map();
    v.set("op", Val::Int(0));
    v.set("s", Val::Int(1));
    v.set("t", Val::Str(name.into()));
    v.set("d", d);
    v
}

fn list(v: &[Val]) -> Value {
    v.iter().map(Val::to_json).collect()
}

fn effects(e: &Effects) -> Value {
    json!({"to the client": list(&e.locals), "to Discord": list(&e.frames)})
}

impl Rig {
    /// Everything on, or one plugin with the command plugin that shows its answers.
    fn only(id: &str, setup: Setup, weather: Weather) -> Rig {
        rig(&[id, "commands"], setup, weather, folder())
    }

    /// Hands `step` to the engine as `account`'s; everything that came of it.
    fn step(&self, account: u64, step: &Step, etf: bool) -> Value {
        let before = self.notes.lock().unwrap().len();
        let mut out = self.hand(account, step, etf);
        if let Value::Object(out) = &mut out {
            let told = self.notes.lock().unwrap()[before..].to_vec();
            out.insert("told".into(), json!(told));
        }
        out
    }

    fn hand(&self, account: u64, step: &Step, etf: bool) -> Value {
        let val = |v: &Value| {
            if etf {
                as_etf(v)
            } else {
                Val::from_json(v.clone())
            }
        };
        let e = &self.engine;
        let account = Some(account);
        match step {
            Step::Dispatch(name, d) => {
                ON_GATEWAY.set(Some((*name).to_string()));
                let r = e.on_dispatch_as(account, frame(name, val(d)));
                ON_GATEWAY.set(None);
                json!({"drop": r.drop, "frame": r.payload.to_json(), "to the client": list(&r.extra),
                       "to Discord": r.sends.iter().map(|(op, v)| json!([op, v.to_json()])).collect::<Vec<_>>()})
            }
            Step::Send(op, d) => {
                let mut payload = phoecord_transport::queued_frame(*op, val(d));
                ON_GATEWAY.set(Some(format!("op {op}")));
                let r = e.on_send_as(account, &mut payload);
                ON_GATEWAY.set(None);
                json!({"drop": r.drop, "frame": payload.to_json(), "to the client": list(&r.locals),
                       "to Discord": r.sends.iter().map(|(op, v)| json!([op, v.to_json()])).collect::<Vec<_>>()})
            }
            Step::Request(method, route, query, body) => {
                // REST is JSON whatever the gateway speaks.
                let mut body = body.clone().map(Val::from_json);
                let (outcome, fx) = e.on_request_as(account, method, route, *query, &mut body);
                let outcome = match outcome {
                    RequestOutcome::Forward { .. } => json!("on"),
                    RequestOutcome::Reply { status, body } => {
                        json!([status, body.map(|b| b.to_json())])
                    }
                };
                json!({"request": outcome, "body": body.map(|b| b.to_json()), "then": effects(&fx)})
            }
            Step::Response(method, route, query, body) => {
                let mut body = Val::from_json(body.clone());
                let (_, fx) = e.on_response_as(account, method, route, *query, 200, &mut body);
                json!({"body": body.to_json(), "then": effects(&fx)})
            }
            Step::Timers => {
                // A day later: whatever was set is due. What these set in turn waits.
                let due = Instant::now() + Duration::from_secs(25 * 3600);
                let fired = e.shared.timers.take_due(due);
                // A timer that does nothing is left out: whether it was still set is a matter of
                // how fast the plugin's own thread ran.
                let nothing = effects(&Effects::default());
                fired
                    .into_iter()
                    .map(|(account, plugin, tag)| effects(&e.fire_timer_as(account, &plugin, &tag)))
                    .filter(|told| *told != nothing)
                    .collect()
            }
        }
    }

    fn play(&self, account: u64, steps: &[Step], etf: bool) -> Vec<Value> {
        steps.iter().map(|s| self.step(account, s, etf)).collect()
    }

    /// Every menu entry, button, key, page, command and window of the plugins that run.
    fn press_everything(&self, cast: Cast) {
        let e = &self.engine;
        for item in e.menu_items() {
            let (channel_id, message_id) = (cast.text(), cast.id(31));
            let clicks = match item.menu.as_str() {
                "message" => vec![
                    MenuClick::Message {
                        channel_id,
                        message_id,
                    },
                    MenuClick::Message {
                        channel_id: 1,
                        message_id: 2,
                    },
                ],
                "user" => vec![
                    MenuClick::User {
                        user_id: cast.other(),
                        guild_id: Some(cast.guild()),
                        channel_id: Some(channel_id),
                    },
                    MenuClick::User {
                        user_id: 1,
                        guild_id: None,
                        channel_id: None,
                    },
                ],
                "channel" => vec![
                    MenuClick::Channel {
                        channel_id,
                        guild_id: Some(cast.guild()),
                    },
                    MenuClick::Channel {
                        channel_id: cast.dm(),
                        guild_id: None,
                    },
                ],
                "server" => vec![
                    MenuClick::Server {
                        guild_id: cast.guild(),
                    },
                    MenuClick::Server { guild_id: 1 },
                ],
                "chat_bar" => vec![MenuClick::ChatBar, MenuClick::ChatBar],
                "shortcut" => vec![
                    MenuClick::Shortcut {
                        channel_id: Some(channel_id),
                    },
                    MenuClick::Shortcut { channel_id: None },
                ],
                "server_list" => vec![MenuClick::ServerList],
                "settings_page" => vec![MenuClick::SettingsPage],
                "title_bar" => vec![MenuClick::TitleBar {
                    channel_id: Some(channel_id),
                }],
                other => panic!("a menu this test does not know: {other}"),
            };
            for click in clicks {
                let _ = e.menu_action(&item.plugin, &item.entry, click);
            }
        }
        self.run_commands(cast);
        self.use_windows();
        self.step(cast.me(), &Step::Timers, false);
        self.use_windows();
        for id in e.chain.enabled_ids() {
            for action in ["previous", "toggle", "next", "?"] {
                let _ = e.modal_event(&id, UiEvent::PlayerAction { action });
            }
            for (count, held) in [(1, true), (2, false)] {
                let event = UiEvent::MessageClick {
                    message_id: cast.id(31),
                    count,
                    ctrl: held,
                    shift: false,
                    backspace: held,
                };
                let _ = e.message_click(&id, Some(cast.text()), event);
            }
        }
    }

    /// Each `/phoecord` command, as the client offers and sends it. One whose plugin is off says
    /// so whatever is typed, so it is asked once in the whole run.
    fn run_commands(&self, cast: Cast) {
        /// Which plugin a command said it needs.
        static NEEDS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
        let on = self.engine.chain.enabled_ids();
        let route = format!("/channels/{}/application-command-index", cast.text());
        let mut index = Val::from_json(json!({"applications": [], "application_commands": []}));
        self.engine
            .on_response_as(Some(cast.me()), "GET", &route, None, 200, &mut index);
        let index = index.to_json();
        let commands = index["application_commands"].as_array().unwrap();
        for sub in commands
            .iter()
            .flat_map(|c| c["options"].as_array().unwrap())
        {
            let name = sub["name"].as_str().unwrap();
            if let Some(plugin) = NEEDS.lock().unwrap().get(name)
                && !on.contains(plugin)
            {
                continue;
            }
            let options = sub["options"].as_array().cloned().unwrap_or_default();
            for typed in ["", "1", "on", "<@1300000000000000001>", "é👍 x=y"] {
                let given: Vec<Value> = options
                    .iter()
                    .map(|o| json!({"type": 3, "name": o["name"], "value": typed}))
                    .collect();
                let body = json!({"type": 2, "nonce": "1", "channel_id": cast.text().to_string(),
                    "guild_id": cast.guild().to_string(), "session_id": "s",
                    "data": {"name": "phoecord", "type": 1, "options": [{"type": 1, "name": sub["name"], "options": given}]}});
                let step = Step::Request("POST", "/interactions".into(), None, Some(body));
                let told = self.step(cast.me(), &step, false).to_string();
                if let Some((before, _)) = told.split_once("` plugin is off") {
                    let plugin = before.rsplit('`').next().unwrap().to_string();
                    NEEDS.lock().unwrap().insert(name.to_string(), plugin);
                    break;
                }
            }
        }
    }

    /// Fills in and clicks everything in the windows that opened, and closes them.
    fn use_windows(&self) {
        for _ in 0..3 {
            let open = std::mem::take(&mut *self.windows.0.lock().unwrap());
            // Each click draws the window anew: two of a kind a round, the newest among them.
            let mut seen: BTreeMap<(&str, &str), usize> = BTreeMap::new();
            let newest = open.iter().rev().filter(|(plugin, modal)| {
                let n = seen.entry((plugin, &modal.id)).or_default();
                *n += 1;
                *n <= 2
            });
            for (plugin, modal) in newest.take(12) {
                let tell = |event| drop(self.engine.modal_event(plugin, event));
                let id = modal.id.as_str();
                let mut actions: Vec<String> = Vec::new();
                for item in modal.body.iter().chain(&modal.side) {
                    match item {
                        ModalItem::Field { id: field, .. } => {
                            for value in ["é👍", "12"] {
                                tell(UiEvent::ModalField {
                                    modal: id,
                                    field,
                                    value,
                                });
                            }
                        }
                        ModalItem::Row { action, .. } => actions.push(action.clone()),
                        ModalItem::Choice {
                            action, options, ..
                        } => {
                            actions.push(action.clone());
                            actions.extend((0..=options.len()).map(|n| format!("{action}.{n}")));
                        }
                        other => actions.extend(other.click_action().map(str::to_string)),
                    }
                }
                // Experiments lists hundreds of rows of one kind and opens its window anew after
                // each click: 15 from all over such a list do.
                let every = if actions.len() > 60 {
                    actions.len().div_ceil(15)
                } else {
                    1
                };
                let mut actions: Vec<String> = actions.into_iter().step_by(every).collect();
                actions.extend(modal.buttons.iter().map(|b| b.id.clone()));
                actions.push("nothing:here".into());
                for action in &actions {
                    tell(UiEvent::ModalAction { modal: id, action });
                }
                tell(UiEvent::ModalClosed {
                    modal: id,
                    reason: phoecord_core::CloseReason::Escape,
                });
            }
        }
    }

    /// The plugins that panicked, with where.
    fn panics(&self, how: &str) -> Vec<String> {
        let at = PANIC.take().unwrap_or_default();
        let ids = self.engine.chain.crashed_ids();
        ids.iter().map(|id| format!("{id} {at} ({how})")).collect()
    }
}

/// Keeps where a plugin panicked, instead of printing it.
fn catch_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if QUIET.get() {
                PANIC.set(Some(info.to_string().replace('\n', " ")));
            } else {
                print(info);
            }
        }));
    });
}

/// Held by each plugin's check; alone by the test that looks at what all plugins share.
static SHARED: RwLock<()> = RwLock::new(());

/// `check` on every plugin, on a few threads; what it found, all at once.
fn on_every_plugin(check: impl Fn(&str) -> Vec<String> + Sync) {
    // A plugin keeps some of its state once per process, so two checks never run the same one at
    // the same time: a busy one goes to the end of the line.
    static BUSY: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    // Each check starts at another plugin.
    static CHECKS: AtomicUsize = AtomicUsize::new(0);
    catch_panics();
    let mut line = VecDeque::from(ids());
    assert!(line.len() > 100);
    let start = CHECKS.fetch_add(1, Ordering::Relaxed) * 19 % line.len();
    line.rotate_left(start);
    let line = Mutex::new(line);
    let found = Mutex::new(BTreeSet::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                loop {
                    let Some(id) = line.lock().unwrap().pop_front() else {
                        break;
                    };
                    if !BUSY.lock().unwrap().insert(id.clone()) {
                        line.lock().unwrap().push_back(id);
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    let _shared = SHARED.read().unwrap();
                    QUIET.set(true);
                    let bad = catch_unwind(AssertUnwindSafe(|| check(&id)));
                    QUIET.set(false);
                    BUSY.lock().unwrap().remove(&id);
                    let at = || format!("{id}, outside the chain: {}", PANIC.take().unwrap());
                    let bad = bad.unwrap_or_else(|_| vec![at()]);
                    found.lock().unwrap().extend(bad);
                }
            });
        }
    });
    let found = found.into_inner().unwrap();
    assert!(
        found.is_empty(),
        "{} finding(s):\n{}",
        found.len(),
        found.into_iter().collect::<Vec<_>>().join("\n")
    );
}

fn seed(id: &str) -> Rng {
    Rng(id.bytes().fold(7, |n, b| n.wrapping_mul(31) + u64::from(b)))
}

#[test]
fn no_plugin_panics_on_frames_twice_out_of_order_or_before_the_login() {
    on_every_plugin(|id| {
        let mut rng = seed(id);
        let mut bad = Vec::new();
        for setup in [Setup::Defaults, Setup::Flipped] {
            let weather = WEATHER[rng.below(WEATHER.len())];
            let r = Rig::only(id, setup, weather);
            let cast = Cast::new();
            let mut day = cast.day();
            // Before the login, then as it is, twice, then shuffled.
            r.play(cast.me(), &day[2..], false);
            r.play(cast.me(), &day, false);
            r.press_everything(cast);
            r.play(cast.me(), &day, false);
            rng.shuffle(&mut day);
            r.play(cast.me(), &day, false);
            bad.extend(r.panics(&format!("{setup:?}, {weather:?}")));
        }
        bad
    });
}

#[test]
fn no_plugin_panics_on_damaged_frames_and_answers() {
    on_every_plugin(|id| {
        let mut rng = seed(id);
        let r = Rig::only(id, Setup::Flipped, WEATHER[rng.below(WEATHER.len())]);
        let cast = Cast::new();
        r.play(cast.me(), &cast.day(), false);
        for _ in 0..3 {
            for step in cast.day() {
                let step = match step {
                    Step::Dispatch(name, d) => Step::Dispatch(name, damaged(&d, &mut rng)),
                    Step::Send(op, d) => Step::Send(op, damaged(&d, &mut rng)),
                    Step::Request(m, route, q, Some(b)) => {
                        Step::Request(m, route, q, Some(damaged(&b, &mut rng)))
                    }
                    Step::Response(m, route, q, b) => {
                        Step::Response(m, route, q, damaged(&b, &mut rng))
                    }
                    other => other,
                };
                r.step(cast.me(), &step, false);
                let bad = r.panics(&format!("{step:?}").chars().take(300).collect::<String>());
                if !bad.is_empty() {
                    return bad;
                }
            }
        }
        r.press_everything(cast);
        r.panics("the clicks after damaged frames")
    });
}

#[test]
fn no_plugin_panics_with_settings_of_the_wrong_kind() {
    on_every_plugin(|id| {
        let mut bad = Vec::new();
        for n in [1, 3, 4, 5, 6, 10] {
            let r = Rig::only(id, Setup::Wrong(n), Weather::Down);
            let cast = Cast::new();
            r.play(cast.me(), &cast.day(), false);
            if n == 5 {
                r.press_everything(cast);
            }
            bad.extend(r.panics(&format!("settings are {}", odd(n))));
        }
        bad
    });
}

/// `kv.json` of `id` after a day and every click, `None` when it keeps nothing.
fn store_after_a_day(id: &str, cast: Cast, data: &Path) -> Option<Value> {
    let r = rig(
        &[id, "commands"],
        Setup::Flipped,
        Weather::Silent,
        data.to_path_buf(),
    );
    r.play(cast.me(), &cast.day(), false);
    r.press_everything(cast);
    let kept = std::fs::read(data.join("plugins").join(id).join("kv.json")).ok()?;
    Some(serde_json::from_slice(&kept).unwrap())
}

#[test]
fn no_plugin_panics_on_a_damaged_store() {
    let keeping = AtomicUsize::new(0);
    on_every_plugin(|id| {
        let mut rng = seed(id);
        let cast = Cast::new();
        let Some(good) = store_after_a_day(id, cast, &folder()) else {
            return Vec::new();
        };
        keeping.fetch_add(1, Ordering::Relaxed);
        let mut stores: Vec<Vec<u8>> = vec![
            Vec::new(),
            b"{\"a\":".to_vec(),
            b"[1]".to_vec(),
            vec![0; 64],
        ];
        for key in good.as_object().unwrap().keys() {
            for n in 0..scenario::ODD {
                let mut store = good.clone();
                store[key] = odd(n);
                stores.push(store.to_string().into_bytes());
            }
        }
        stores.extend((0..12).map(|_| damaged(&good, &mut rng).to_string().into_bytes()));
        let mut bad = Vec::new();
        for store in stores {
            let data = folder();
            let dir = data.join("plugins").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("kv.json"), &store).unwrap();
            let r = rig(&[id, "commands"], Setup::Flipped, Weather::Silent, data);
            r.play(cast.me(), &cast.day()[..12], false);
            r.press_everything(cast);
            bad.extend(
                r.panics(
                    &String::from_utf8_lossy(&store)
                        .chars()
                        .take(200)
                        .collect::<String>(),
                ),
            );
        }
        bad
    });
    assert!(
        keeping.into_inner() >= 8,
        "the day fills no stores: this test checks nothing"
    );
}

#[test]
fn no_plugin_makes_the_gateway_wait_for_the_network() {
    on_every_plugin(|id| {
        let mut bad = Vec::new();
        for setup in [Setup::Defaults, Setup::Flipped] {
            for weather in [Weather::Down, Weather::Says(7)] {
                let r = Rig::only(id, setup, weather);
                let cast = Cast::new();
                r.play(cast.me(), &cast.day(), false);
                r.press_everything(cast);
                r.play(cast.me(), &cast.day(), false);
                for call in r.net.calls.lock().unwrap().iter() {
                    if let Some(event) = &call.waits {
                        bad.push(format!(
                            "{id}: {event} waits for {}",
                            cast.anonymous(&call.what)
                        ));
                    }
                }
            }
        }
        bad
    });
}

#[test]
fn no_plugin_writes_what_people_said_to_the_log() {
    on_every_plugin(|id| {
        let mut bad = Vec::new();
        for (setup, weather) in [
            (Setup::Defaults, Weather::Down),
            (Setup::Flipped, Weather::Refuses(500)),
            (Setup::Flipped, Weather::Says(7)),
        ] {
            let r = Rig::only(id, setup, weather);
            let cast = Cast::new();
            r.play(cast.me(), &cast.day(), false);
            r.press_everything(cast);
            let token = cast.token();
            for line in r.logs.lock().unwrap().iter() {
                if SECRETS.iter().any(|s| line.contains(s)) || line.contains(&token) {
                    bad.push(cast.anonymous(line));
                }
            }
        }
        bad
    });
}

#[test]
fn ids_as_integers_change_nothing() {
    on_every_plugin(|id| {
        if RANDOM.contains(&id) {
            return Vec::new();
        }
        let mut bad = Vec::new();
        for setup in [Setup::Defaults, Setup::Flipped] {
            let as_text = |etf: bool| {
                let r = Rig::only(id, setup, Weather::Down);
                let cast = Cast::new();
                let day = cast.day();
                if ONE_SWITCH.contains(&id) {
                    // Whatever an earlier check left switched on is used up first.
                    r.play(cast.me(), &day, etf);
                }
                let out = r.play(cast.me(), &day, etf);
                let out = out.iter().map(|v| cast.anonymous(&plain(v).to_string()));
                let steps = day
                    .iter()
                    .map(|s| format!("{s:?}").chars().take(60).collect());
                steps.zip(out).collect::<Vec<(String, String)>>()
            };
            let (json, etf) = (as_text(false), as_text(true));
            for ((step, a), (_, b)) in json.iter().zip(&etf) {
                if a != b {
                    bad.push(format!(
                        "{id} {setup:?} {step}\n  json: {}\n  etf:  {}",
                        around(a, b),
                        around(b, a)
                    ));
                    break;
                }
            }
        }
        bad
    });
}

/// One switch in the chat bar for the whole client, as in Vencord: a message of either account
/// uses it up.
const ONE_SWITCH: &[&str] = &["silent_message_toggle", "spoiler_mode"];

/// Plugins whose answers are never twice the same: random file names.
const RANDOM: &[&str] = &["anonymise_file_names"];

/// `v` with every id a string, and no time of day in a text.
fn plain(v: &Value) -> Value {
    match v {
        Value::String(s) => {
            let mut parts = s.split("<t:");
            let mut text = parts.next().unwrap_or_default().to_string();
            for part in parts {
                text += "<t";
                text += part.trim_start_matches(|c: char| c.is_ascii_digit());
            }
            json!(text)
        }
        Value::Number(n) if n.as_u64().is_some_and(|n| n > 1 << 53) => json!(n.to_string()),
        Value::Array(a) => a.iter().map(plain).collect(),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), plain(v))).collect()),
        other => other.clone(),
    }
}

/// `a` around where it stops being `b`.
fn around(a: &str, b: &str) -> String {
    let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    a.chars().skip(same.saturating_sub(60)).take(220).collect()
}

#[test]
fn another_account_changes_nothing_for_this_one() {
    on_every_plugin(|id| {
        if RANDOM.contains(&id) || ONE_SWITCH.contains(&id) {
            return Vec::new();
        }
        let mut bad = Vec::new();
        for setup in [Setup::Defaults, Setup::Flipped] {
            let seen = |other: bool| {
                let r = Rig::only(id, setup, Weather::Down);
                let (me, them) = (Cast::new(), Cast::new());
                let their_day = them.day();
                let mut out = Vec::new();
                for (n, step) in me.day().iter().enumerate() {
                    if other && n > 0 {
                        // Their login after mine, then their events between mine.
                        if let Some(theirs) =
                            their_day.get(n - 1).filter(|s| !matches!(s, Step::Timers))
                        {
                            r.step(them.me(), theirs, false);
                        }
                    }
                    if matches!(step, Step::Timers) {
                        // Both accounts' timers are due: which is whose, a test of its own tells.
                        r.step(me.me(), step, false);
                        continue;
                    }
                    let got = me.anonymous(&plain(&r.step(me.me(), step, false)).to_string());
                    out.push((
                        format!("{step:?}").chars().take(60).collect::<String>(),
                        got,
                    ));
                }
                out
            };
            for ((step, a), (_, b)) in seen(false).iter().zip(&seen(true)) {
                if a != b {
                    bad.push(format!(
                        "{id} {setup:?} {step}\n  alone: {}\n  both:  {}",
                        around(a, b),
                        around(b, a)
                    ));
                    break;
                }
            }
        }
        bad
    });
}

#[test]
fn a_late_update_never_brings_back_an_older_text() {
    on_every_plugin(|id| {
        let mut bad = Vec::new();
        for setup in [Setup::Defaults, Setup::Flipped] {
            let r = Rig::only(id, setup, Weather::Says(7));
            let cast = Cast::new();
            let day = cast.day();
            r.play(cast.me(), &day[..4], false);
            let old = cast.message(
                cast.id(45),
                cast.other(),
                cast.text(),
                "OLDTEXT https://discord.com/channels/1/2/3",
            );
            let mut new = old.clone();
            new["content"] = json!("NEWTEXT");
            r.step(cast.me(), &Step::Dispatch("MESSAGE_CREATE", old), false);
            r.step(cast.me(), &Step::Dispatch("MESSAGE_UPDATE", new), false);
            let late = r.step(cast.me(), &Step::Timers, false).to_string();
            if late.contains("OLDTEXT") {
                bad.push(format!("{id} {setup:?}: {}", around(&late, "")));
            }
        }
        bad
    });
}

#[test]
fn a_frame_that_comes_twice_is_told_and_answered_once() {
    on_every_plugin(|id| {
        let mut bad = Vec::new();
        for setup in [Setup::Defaults, Setup::Flipped] {
            let r = Rig::only(id, setup, Weather::Down);
            let cast = Cast::new();
            let day = cast.day();
            r.play(cast.me(), &day[..2], false);
            for step in &cast.events() {
                if matches!(step, Step::Timers) {
                    r.step(cast.me(), step, false);
                    continue;
                }
                let once = |r: &Rig| {
                    let (notes, calls) = (
                        r.notes.lock().unwrap().len(),
                        r.net.calls.lock().unwrap().len(),
                    );
                    let out = r.step(cast.me(), step, false);
                    let sends = out["to Discord"].as_array().map_or(0, Vec::len);
                    let notes = r.notes.lock().unwrap().len() - notes;
                    (notes, sends, r.net.calls.lock().unwrap().len() - calls)
                };
                let (first, again) = (once(&r), once(&r));
                if first != (0, 0, 0) && again != (0, 0, 0) {
                    let step: String = format!("{step:?}").chars().take(60).collect();
                    bad.push(format!(
                        "{id} {setup:?} {step}: (notes, sends, calls) {first:?}, again {again:?}"
                    ));
                }
            }
        }
        bad
    });
}

/// What the loader draws from the plugins' shared models, of `cast`'s people and places.
fn drawn(cast: Cast) -> Vec<(&'static str, String)> {
    use phoecord_plugins as p;
    let (guild, friend, other) = (cast.guild(), cast.friend(), cast.other());
    let names = p::names::shared_names();
    let voice = p::user_voice_show::shared_voice();
    let show = p::platform_indicators::shared_presences();
    let all = |v: String| cast.anonymous(&v);
    vec![
        (
            "the friend's platforms",
            all(format!(
                "{:?} {:?}",
                show.indicators(friend),
                show.status(friend)
            )),
        ),
        (
            "the member's platforms",
            all(format!(
                "{:?} {:?}",
                show.indicators(other),
                show.status(other)
            )),
        ),
        (
            "the member's activities",
            all(format!(
                "{:?}",
                p::better_activities::shared_activities().of(other)
            )),
        ),
        (
            "the mutual groups",
            all(format!(
                "{:?}",
                p::mutual_group_dms::shared_groups().mutual(friend)
            )),
        ),
        (
            "the member's voice channel",
            all(format!(
                "{:?} {:?}",
                voice.channel_of(other),
                voice.badge_of(other)
            )),
        ),
        (
            "the member's names",
            all(format!(
                "{:?} {:?} {:?}",
                names.who(Some(guild), other),
                names.role_color(guild, other),
                names.owner(guild)
            )),
        ),
        (
            "the member's permissions",
            all(format!(
                "{:?}",
                p::permissions_viewer::shared_permissions().user(guild, other)
            )),
        ),
        (
            "the server's channel rights",
            all(format!(
                "{:?}",
                p::permissions_viewer::shared_permissions().channel(cast.text())
            )),
        ),
        (
            "the server's counts",
            all(format!("{:?}", p::member_count::shared_counts().of(guild))),
        ),
        (
            "the timeout",
            all(format!(
                "{:?}",
                p::show_hidden_things::shared_hidden().timed_out(guild, other)
            )),
        ),
        (
            "the server's pictures",
            all(format!("{:?}", p::view_icons::shared_icons().server(guild))),
        ),
        (
            "the typing line",
            all(format!(
                "{:?}",
                p::typing_indicator::shared_rows()
                    .indicator(cast.text(), None)
                    .is_some()
            )),
        ),
        (
            "the reply's time",
            all(format!(
                "{:?}",
                p::reply_timestamp::shared_replies()
                    .get(cast.id(31))
                    .is_some()
            )),
        ),
        (
            "the message's code",
            all(format!(
                "{:?}",
                p::shiki_codeblocks::shared_code()
                    .of_message(cast.id(31))
                    .is_some()
            )),
        ),
    ]
}

/// The shared models are filled by all plugins at once, as in a client with everything on.
#[test]
fn what_is_drawn_for_one_account_stays_when_another_logs_in() {
    let _alone = SHARED.write().unwrap_or_else(PoisonError::into_inner);
    let on = ids();
    let on: Vec<&str> = on.iter().map(String::as_str).collect();
    let r = rig(&on, Setup::Defaults, Weather::Down, folder());
    let (me, them) = (Cast::new(), Cast::new());
    let mut day = me.day();
    let end = day
        .iter()
        .position(|s| matches!(s, Step::Dispatch("VOICE_STATE_UPDATE", _)))
        .unwrap();
    day.truncate(end);
    day.push(Step::Dispatch(
        "PRESENCE_UPDATE",
        json!({"user": {"id": me.friend().to_string()}, "status": "online",
        "client_status": {"desktop": "online"}, "activities": []}),
    ));
    // What the day leaves empty or takes back again.
    let (guild, other) = (me.guild().to_string(), me.other().to_string());
    let mut server = me.guild_create();
    server["icon"] = json!("a1b2c3d4e5f60718293a4b5c6d7e8f90");
    day.push(Step::Dispatch("GUILD_UPDATE", server));
    day.push(Step::Dispatch(
        "GUILD_MEMBER_UPDATE",
        json!({"guild_id": guild, "user": {"id": other, "username": "other", "discriminator": "0", "avatar": null},
        "nick": "Other nick", "roles": [me.role().to_string()], "joined_at": "2025-01-01T00:00:00+00:00",
        "communication_disabled_until": "2099-01-01T00:00:00+00:00"}),
    ));
    day.push(Step::Dispatch(
        "VOICE_STATE_UPDATE",
        json!({"guild_id": guild, "user_id": other, "channel_id": me.voice().to_string(), "session_id": "v",
        "deaf": false, "mute": false, "self_deaf": false, "self_mute": false, "self_video": false, "suppress": false}),
    ));
    let nothing = drawn(me);
    r.play(me.me(), &day, false);
    let before = drawn(me);
    let empty: Vec<_> = before.iter().filter(|now| nothing.contains(now)).collect();
    assert!(
        empty.is_empty(),
        "the day shows nothing of these: {empty:?}"
    );
    r.play(them.me(), &them.day()[..3], false);
    let lost: Vec<_> = before
        .iter()
        .zip(drawn(me))
        .filter(|(b, n)| *b != n)
        .map(|(b, n)| format!("{}\n  before: {}\n  after:  {}", b.0, b.1, n.1))
        .collect();
    assert!(
        lost.is_empty(),
        "gone with the other account's login:\n{}",
        lost.join("\n")
    );
}

/// Lookups leave with the token of the account they are for: another account may not see the place
/// at all.
#[test]
fn a_lookup_leaves_as_the_account_whose_event_it_is_for() {
    on_every_plugin(|id| {
        let mut bad = Vec::new();
        for setup in [Setup::Defaults, Setup::Flipped] {
            let asked = |other: bool| {
                let r = Rig::only(id, setup, Weather::Down);
                let (me, them) = (Cast::new(), Cast::new());
                r.play(me.me(), &me.day()[..2], false);
                if other {
                    r.play(them.me(), &them.day()[..2], false);
                }
                r.play(me.me(), &me.events()[..8], false);
                r.step(me.me(), &Step::Timers, false);
                let calls = r.net.calls.lock().unwrap();
                calls
                    .iter()
                    .map(|c| {
                        format!(
                            "{} as {}",
                            me.anonymous(&c.what),
                            me.anonymous(&format!("{:?}", c.account))
                        )
                    })
                    .collect::<BTreeSet<String>>()
            };
            let both = asked(true);
            bad.extend(
                asked(false)
                    .difference(&both)
                    .map(|call| format!("{id} {setup:?}: {call} is asked otherwise: {both:?}")),
            );
        }
        bad
    });
}
