//! Which account the events that name no channel belong to when the client holds two accounts, and
//! what stays that account's: its windows, its timers, its gateway frames, its missing servers.

use crate::config::Config;
use crate::host::{Network, Shared};
use crate::menu::MenuClick;
use crate::modal::ModalSink;
use crate::{Effects, Engine};
use phoecord_core::message_facts::{self, bit};
use phoecord_core::{
    CloseReason, Event, EventKind, FilePart, Host, HostResponse, Manifest, MenuEntry, MenuKind,
    MenuWhen, Modal, Plugin, TIMER_EVENT, UiEvent, Val, Verdict,
};
use phoecord_plugin_runtime::Chain;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FIRST: u64 = 101;
const SECOND: u64 = 202;

/// The account (`Host::self_id`, whose token a REST call leaves with) of each event.
type Asked = Arc<Mutex<Vec<Option<u64>>>>;

struct Windows;

impl ModalSink for Windows {
    fn open(&self, _: &str, _: Modal) -> Result<(), String> {
        Ok(())
    }
    fn close(&self, _: &str, _: &str) {}
}

/// Notes the account of every event of the user's; entry `open` also opens the window `w`, `later`
/// sets a timer (which sets itself again), `send` queues a presence.
struct Probe(Manifest, Asked);

const ENTRIES: [&str; 4] = ["just", "open", "later", "send"];

impl Probe {
    fn new(asked: Asked) -> Probe {
        let mut m = Manifest::new("probe", "Probe", "0", "");
        for menu in [
            MenuKind::Message,
            MenuKind::ChatBar,
            MenuKind::ServerList,
            MenuKind::SettingsPage,
            MenuKind::TitleBar,
        ] {
            for id in ENTRIES {
                let entry = MenuEntry::new(id, "l").in_menu(menu);
                m.menu.push(entry.when(MenuWhen::OwnMessage));
            }
        }
        Probe(m, asked)
    }
}

impl Plugin for Probe {
    fn manifest(&self) -> &Manifest {
        &self.0
    }
    fn wants(&self, _: &EventKind) -> bool {
        true
    }
    fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
        match e {
            Event::Ui(event) => {
                self.1.lock().unwrap().push(host.self_id());
                let entry = match event {
                    UiEvent::MenuAction { entry, .. }
                    | UiEvent::ChatBarAction { entry }
                    | UiEvent::ServerListAction { entry }
                    | UiEvent::SettingsPageAction { entry } => entry,
                    _ => "",
                };
                match entry {
                    "open" => host.open_modal(Modal::new("w", "t")).unwrap(),
                    "later" => host.schedule(50, "t").unwrap(),
                    "send" => host.emit_send(3, Val::map()),
                    _ => {}
                }
            }
            Event::Dispatch {
                name: TIMER_EVENT, ..
            } => {
                self.1.lock().unwrap().push(host.self_id());
                host.schedule(50, "t").unwrap();
            }
            Event::Dispatch { .. } | Event::Send { .. } | Event::RestRequest { .. } => {
                self.1.lock().unwrap().push(host.self_id());
            }
            _ => {}
        }
        Verdict::Pass
    }
}

struct Rig {
    engine: Engine,
    asked: Asked,
}

fn j(v: serde_json::Value) -> Val {
    Val::from_json(v)
}

fn ready(user: u64, guilds: &[u64]) -> Val {
    // Server 10 has channel 101, server 20 channel 201, and so on.
    let guilds: Vec<_> = guilds
        .iter()
        .map(|g| json!({"id": g.to_string(), "channels": [{"id": format!("{g}1"), "type": 0}]}))
        .collect();
    j(json!({"op": 0, "t": "READY", "d": {"user": {"id": user.to_string()}, "guilds": guilds}}))
}

impl Rig {
    /// Both accounts are in servers 20 and 30, only the first in 10; the second's `READY` is the newest.
    fn new(name: &str) -> Rig {
        let rig = Rig::empty(name);
        rig.engine
            .on_dispatch_as(Some(FIRST), ready(FIRST, &[10, 20, 30]));
        rig.engine
            .on_dispatch_as(Some(SECOND), ready(SECOND, &[20, 30]));
        rig.accounts();
        rig
    }

    fn empty(name: &str) -> Rig {
        let asked = Asked::default();
        let dir =
            std::env::temp_dir().join(format!("phoecord-event-acc-{name}-{}", std::process::id()));
        let mut shared = Shared::new(dir);
        shared.modals = Arc::new(Windows);
        let chain = Chain::new(vec![Box::new(Probe::new(asked.clone()))]);
        let engine = Engine::new(chain, shared, Config::default());
        engine.chain.set_enabled(["probe".to_string()]);
        Rig { engine, asked }
    }

    fn open(&self, account: u64, channel: u64) {
        let route = format!("/channels/{channel}/messages");
        self.engine
            .on_request_as(Some(account), "GET", &route, None, &mut None);
        self.asked.lock().unwrap().pop();
    }

    fn menu(&self, click: MenuClick, entry: &str) -> Effects {
        self.engine.menu_action("probe", entry, click).unwrap()
    }

    fn window(&self, event: UiEvent<'_>) {
        self.engine.modal_event("probe", event).unwrap();
    }

    /// The accounts of the events since the last look.
    fn accounts(&self) -> Vec<Option<u64>> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

const PRESS: UiEvent<'_> = UiEvent::ModalAction {
    modal: "w",
    action: "ok",
};

#[test]
fn an_event_without_a_place_is_the_accounts_that_last_opened_a_channel() {
    let rig = Rig::new("place");
    let all = || {
        for click in [
            MenuClick::ChatBar,
            MenuClick::ServerList,
            MenuClick::SettingsPage,
        ] {
            rig.menu(click, "just");
        }
        rig.window(PRESS);
        rig.window(UiEvent::PlayerAction { action: "next" });
        rig.accounts()
    };
    assert_eq!(all(), [Some(SECOND); 5], "nothing opened: the newest READY");
    rig.open(FIRST, 101);
    assert_eq!(all(), [Some(FIRST); 5]);
    rig.open(SECOND, 201);
    assert_eq!(all(), [Some(SECOND); 5]);
}

/// A window's button acts for the account the user looks at, not the one that connected last or
/// opened a channel last.
#[test]
fn an_event_without_a_place_is_the_account_on_screen() {
    // Accounts and a client of its own: what is on screen is the process's.
    let (main, other, client) = (8_400_001, 8_400_002, 8_400_000);
    let rig = Rig::empty("screen");
    for account in [main, other] {
        rig.engine
            .on_dispatch_as(Some(account), ready(account, &[20, 30]));
    }
    rig.open(other, 201);
    rig.accounts();
    crate::on_screen::put(client, main);
    rig.menu(MenuClick::SettingsPage, "just");
    rig.menu(MenuClick::ServerList, "open");
    rig.window(PRESS);
    assert_eq!(rig.accounts(), [Some(main); 3]);
    // The title bar still names the channel the other account had open.
    let bar = || MenuClick::TitleBar {
        channel_id: Some(201),
    };
    rig.menu(bar(), "just");
    assert_eq!(rig.accounts(), [Some(main)]);
    crate::on_screen::put(client, other);
    rig.menu(MenuClick::SettingsPage, "just");
    rig.menu(bar(), "just");
    assert_eq!(rig.accounts(), [Some(other); 2]);
    crate::on_screen::gone(client);
}

#[test]
fn an_account_that_signed_out_is_nobodys_choice() {
    let rig = Rig::new("logout");
    rig.open(FIRST, 101);
    rig.engine
        .on_request_as(Some(FIRST), "POST", "/auth/logout", None, &mut None);
    rig.accounts();
    rig.menu(MenuClick::ServerList, "just");
    assert_eq!(rig.accounts(), [Some(SECOND)]);
}

#[test]
fn a_window_stays_the_accounts_whose_event_opened_it() {
    let rig = Rig::new("window");
    let message = MenuClick::Message {
        channel_id: 101,
        message_id: 1,
    };
    rig.menu(message, "open");
    rig.open(SECOND, 201);
    rig.window(PRESS);
    let closed = UiEvent::ModalClosed {
        modal: "w",
        reason: CloseReason::Escape,
    };
    rig.window(closed);
    assert_eq!(rig.accounts(), [Some(FIRST); 3]);
    // Closed: the next window of that name is of the account that opens it.
    rig.menu(MenuClick::ServerList, "open");
    rig.open(FIRST, 101);
    rig.window(PRESS);
    assert_eq!(rig.accounts(), [Some(SECOND); 2]);
}

#[test]
fn an_own_message_is_the_open_accounts_whichever_connection_told_last() {
    let rig = Rig::new("facts");
    let store = message_facts::shared();
    // Its own channel: the store is the process's.
    let (mine, theirs) = (8_300_001, 8_300_002);
    let message = |id: u64, author: u64| json!({"id": id.to_string(), "channel_id": "301", "author": {"id": author.to_string()}});
    let tell = |connection: Option<u64>| {
        for m in [message(mine, FIRST), message(theirs, SECOND)] {
            let d = json!({"op": 0, "t": "MESSAGE_CREATE", "d": m});
            rig.engine.on_dispatch_as(connection, j(d));
        }
    };
    let own = || (store.has(mine, bit::OWN), store.has(theirs, bit::OWN));
    rig.open(FIRST, 301);
    tell(Some(FIRST));
    tell(Some(SECOND));
    assert_eq!(own(), (true, false));
    // In-process a dispatch does not say whose connection it came on.
    tell(None);
    assert_eq!(own(), (true, false));
    // The account switcher: known messages change sides with the channel.
    rig.open(SECOND, 301);
    assert_eq!(own(), (false, true));
    tell(Some(FIRST));
    assert_eq!(own(), (false, true));
    // A history page.
    let mut page = j(json!([message(mine, FIRST), message(theirs, SECOND)]));
    let route = "/channels/301/messages";
    rig.engine
        .on_response_as(None, "GET", route, None, 200, &mut page);
    assert_eq!(own(), (false, true));
}

#[test]
fn an_account_alone_in_a_channel_owns_its_messages_there_before_it_is_opened() {
    let rig = Rig::new("facts-alone");
    let id = 8_300_011;
    let d = json!({"id": id.to_string(), "channel_id": "101", "author": {"id": "101"}});
    // In-process: no connection named, and the second account's READY is the newest.
    let frame = json!({"op": 0, "t": "MESSAGE_CREATE", "d": d});
    rig.engine.on_dispatch(j(frame));
    assert!(message_facts::shared().has(id, bit::OWN));
}

#[test]
fn what_a_click_starts_stays_its_accounts() {
    let rig = Rig::new("started");
    rig.open(FIRST, 101);
    let effects = rig.menu(MenuClick::ServerList, "send");
    assert_eq!((effects.account, effects.frames.len()), (Some(FIRST), 1));
    rig.menu(MenuClick::ServerList, "later");
    rig.open(SECOND, 201);
    rig.accounts();
    // The timer, and the one it sets, are the first's though the second is on screen now.
    let mut now = Instant::now();
    for _ in 0..2 {
        now += Duration::from_secs(1);
        for (account, plugin, tag) in rig.engine.shared.timers.take_due(now) {
            let effects = rig.engine.fire_timer_as(account, &plugin, &tag);
            assert_eq!(effects.account, Some(FIRST));
        }
    }
    assert_eq!(rig.accounts(), [Some(FIRST); 2]);
}

#[test]
fn a_resume_names_its_account_as_an_identify_does() {
    // base64 of 101: what a user token starts with.
    let frame = |op: i64| j(json!({"op": op, "d": {"token": "MTAx.a.b"}}));
    assert_eq!(crate::identify_account(&frame(2)), Some(FIRST));
    assert_eq!(crate::identify_account(&frame(6)), Some(FIRST));
    assert_eq!(crate::identify_account(&frame(3)), None);
}

#[test]
fn each_account_misses_the_servers_of_its_own_cache() {
    let rig = Rig::empty("missing");
    let identify = |account: u64, cached: serde_json::Value| {
        let mut frame = j(json!({"op": 2, "d": {"client_state": {"guild_versions": cached}}}));
        rig.engine.on_send_as(Some(account), &mut frame);
    };
    // Both connect at once: the second's IDENTIFY and READY come around the first's READY.
    identify(FIRST, json!({"10": 1, "50": 1}));
    identify(SECOND, json!({"20": 1, "60": 1}));
    rig.engine.on_dispatch_as(Some(FIRST), ready(FIRST, &[10]));
    rig.engine
        .on_dispatch_as(Some(SECOND), ready(SECOND, &[20]));
    let e = &rig.engine;
    assert_eq!(e.missing_guilds(Some(FIRST)), [50]);
    assert_eq!(e.missing_guilds(Some(SECOND)), [60]);
    assert_eq!(e.account_of_guild(50), Some(FIRST));
    assert_eq!(e.account_of_guild(60), Some(SECOND));
    e.learn(Some(FIRST), "GUILD_CREATE", j(json!({"id": "50"})));
    assert!(e.missing_guilds(Some(FIRST)).is_empty());
    assert_eq!(e.account_of_guild(50), Some(FIRST), "it has it now");
}

/// In-process a gateway event does not name its connection.
#[test]
fn an_event_of_no_known_connection_is_its_places_or_the_open_accounts() {
    let rig = Rig::new("unnamed");
    let tell = |t: &str, d: serde_json::Value| {
        rig.engine.on_dispatch(j(json!({"op": 0, "t": t, "d": d})));
        rig.accounts()
    };
    let typing = |channel: &str| json!({"channel_id": channel, "user_id": "5"});
    assert_eq!(tell("SESSIONS_REPLACE", json!([])), [Some(SECOND)]);
    assert_eq!(
        tell("TYPING_START", typing("101")),
        [Some(FIRST)],
        "only the first has it"
    );
    assert_eq!(tell("TYPING_START", typing("201")), [Some(SECOND)]);
    rig.open(FIRST, 201);
    assert_eq!(tell("SESSIONS_REPLACE", json!([])), [Some(FIRST)]);
    assert_eq!(tell("TYPING_START", typing("201")), [Some(FIRST)]);
    assert_eq!(tell("GUILD_DELETE", json!({"id": "20"})), [Some(FIRST)]);
    rig.engine.on_send(&mut j(json!({"op": 3, "d": {}})));
    assert_eq!(rig.accounts(), [Some(FIRST)]);
    // A request whose token was not read: the channel's account.
    rig.open(SECOND, 201);
    rig.engine
        .on_request("POST", "/channels/101/messages", &mut None);
    assert_eq!(rig.accounts(), [Some(FIRST)]);
    // The connection, when it is known, always decides.
    let d = json!({"op": 0, "t": "TYPING_START", "d": typing("101")});
    rig.engine.on_dispatch_as(Some(SECOND), j(d));
    assert_eq!(rig.accounts(), [Some(SECOND)]);
}

/// Answers what ExpressionManager asks and records the account of each call.
#[derive(Default)]
struct Emojis(Mutex<Vec<(Option<u64>, String)>>);

impl Network for Emojis {
    fn signed_in(&self) -> bool {
        true
    }
    fn rest(
        &self,
        account: Option<u64>,
        method: &str,
        route: &str,
        _: Option<&Val>,
        _: Option<&str>,
    ) -> Result<HostResponse, String> {
        self.0
            .lock()
            .unwrap()
            .push((account, format!("{method} {route}")));
        let mut answer = HostResponse::new(200);
        answer.body = Some(j(if route == "/users/@me/guilds" {
            json!([{"id": "10", "name": "s", "owner": true}])
        } else if method == "GET" {
            json!([{"id": "1", "content": "<:wave:7>"}])
        } else {
            json!({})
        }));
        Ok(answer)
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
        _: &str,
        _: &[(&str, &str)],
        _: Option<&Val>,
        _: Option<&str>,
    ) -> Result<HostResponse, String> {
        let mut picture = HostResponse::new(200);
        picture.bytes = Some(vec![1]);
        Ok(picture)
    }
}

/// A window drawn again (a click that changes it) tells the plugin the old one was replaced: the
/// new one stays the same account's.
#[test]
fn a_window_drawn_again_stays_the_accounts_that_opened_it() {
    let rig = Rig::new("redrawn");
    let message = MenuClick::Message {
        channel_id: 101,
        message_id: 1,
    };
    rig.menu(message, "open");
    rig.open(SECOND, 201);
    rig.window(UiEvent::ModalClosed {
        modal: "w",
        reason: CloseReason::Replaced,
    });
    rig.window(PRESS);
    assert_eq!(rig.accounts(), [Some(FIRST); 3]);
}

#[test]
fn expression_managers_window_changes_emoji_as_the_account_that_opened_it() {
    let plugin = phoecord_plugins::expression_manager::ExpressionManager::new();
    let (id, menu) = (
        plugin.manifest().id.clone(),
        plugin.manifest().menu[0].id.clone(),
    );
    for wanted in ["rename", "clone-10", "delete"] {
        let net = Arc::new(Emojis::default());
        let dir = std::env::temp_dir().join(format!("phoecord-event-em-{}", std::process::id()));
        let mut shared = Shared::with_network_and_notifier(dir, net.clone(), Box::new(|_, _| {}));
        shared.modals = Arc::new(Windows);
        let plugin = phoecord_plugins::expression_manager::ExpressionManager::new();
        let engine = Engine::new(
            Chain::new(vec![Box::new(plugin)]),
            shared,
            Config::default(),
        );
        engine.chain.set_enabled([id.clone()]);
        let emoji = r#"{"op":0,"t":"GUILD_CREATE","d":{"id":"10","emojis":[{"id":"7"}]}}"#;
        engine.on_dispatch_as(Some(FIRST), ready(FIRST, &[10, 20]));
        engine.on_dispatch_as(
            Some(FIRST),
            Val::from_json(serde_json::from_str(emoji).unwrap()),
        );
        engine.on_dispatch_as(Some(SECOND), ready(SECOND, &[20]));
        let click = MenuClick::Message {
            channel_id: 101,
            message_id: 1,
        };
        engine.menu_action(&id, &menu, click).unwrap();
        // The second account is on screen when the window is answered.
        engine.on_request_as(
            Some(SECOND),
            "GET",
            "/channels/201/messages",
            None,
            &mut None,
        );
        let field = UiEvent::ModalField {
            modal: "expressions",
            field: "name",
            value: "wave2",
        };
        engine.modal_event(&id, field).unwrap();
        let press = |modal: &str, action: &str| {
            let event = UiEvent::ModalAction { modal, action };
            engine.modal_event(&id, event).unwrap();
        };
        press("expressions", wanted);
        if wanted == "delete" {
            press("expressions-delete", "yes");
        }
        let calls = net.0.lock().unwrap();
        assert_eq!(calls.len(), 3, "{wanted}: {calls:?}");
        assert!(calls.iter().all(|c| c.0 == Some(FIRST)), "{calls:?}");
    }
}

/// Looks something up for every message, late ([`phoecord_plugins::late`]); notes the account and
/// the text it finds then.
struct Waits(Manifest, Arc<Mutex<Vec<Found>>>);

type Found = (Option<u64>, Vec<String>);

impl Plugin for Waits {
    fn manifest(&self) -> &Manifest {
        &self.0
    }
    fn wants(&self, e: &EventKind) -> bool {
        matches!(e, EventKind::Dispatch { name } if matches!(*name, "MESSAGE_CREATE" | TIMER_EVENT))
    }
    fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
        let late = phoecord_plugins::late::shared();
        let Event::Dispatch { name, payload, .. } = e else {
            return Verdict::Pass;
        };
        if late.is_due(host, "waits", name, payload) {
            let texts = late.of(host, "waits");
            let text = |m: &Val| m.str_at(&["content"]).unwrap_or_default().to_string();
            let texts = texts.iter().map(|(_, m)| text(m)).collect();
            self.1.lock().unwrap().push((host.self_id(), texts));
        } else {
            late.wait(host, "waits", payload.get("d").unwrap(), 50);
        }
        Verdict::Pass
    }
}

#[test]
fn a_late_lookup_is_the_accounts_the_message_came_to_and_follows_the_message() {
    let seen = Arc::default();
    let dir = std::env::temp_dir().join(format!("phoecord-late-{}", std::process::id()));
    let plugin = Waits(Manifest::new("waits", "Waits", "0", ""), Arc::clone(&seen));
    let mut shared = Shared::new(dir);
    shared.messages = phoecord_plugins::late::saw_frame;
    let engine = Engine::new(
        Chain::new(vec![Box::new(plugin)]),
        shared,
        Config::default(),
    );
    engine.chain.set_enabled(["waits".to_string()]);
    engine.on_dispatch_as(Some(FIRST), ready(FIRST, &[10]));
    engine.on_dispatch_as(Some(SECOND), ready(SECOND, &[20]));
    let event = |name: &str, d: serde_json::Value| {
        let frame = json!({"op": 0, "t": name, "d": d});
        engine.on_dispatch_as(Some(FIRST), j(frame));
    };
    let tick = || {
        let later = Instant::now() + Duration::from_secs(1);
        let due = engine.shared.timers.take_due(later);
        assert_eq!(due.len(), 1);
        for (account, plugin, tag) in due {
            engine.fire_timer_as(account, &plugin, &tag);
        }
        seen.lock().unwrap().pop().unwrap()
    };
    let ids = json!({"id": "770001", "channel_id": "101"});
    let with = |text: &str| {
        let mut d = ids.clone();
        d["content"] = text.into();
        d
    };
    event("MESSAGE_CREATE", with("old"));
    event("MESSAGE_UPDATE", with("new"));
    assert_eq!(tick(), (Some(FIRST), vec!["new".to_string()]));
    event("MESSAGE_CREATE", with("again"));
    event("MESSAGE_DELETE", ids.clone());
    assert_eq!(tick(), (Some(FIRST), vec![]));
}
