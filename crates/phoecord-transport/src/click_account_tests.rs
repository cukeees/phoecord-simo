//! Which account a click belongs to when the client holds two (each with a gateway connection of its
//! own): the one whose channel was clicked, not the one whose `READY` came last.

use crate::config::Config;
use crate::host::{Network, Shared};
use crate::message_command::MessageCommandSink;
use crate::{Engine, account};
use phoecord_core::{FilePart, HostResponse, MessageCommand, UiEvent, Val};
use phoecord_plugin_runtime::Chain;
use phoecord_plugins::message_click_actions::{MessageClickActions, channel_of, shared_notes};
use std::sync::{Arc, Mutex};

const FIRST: u64 = 101;
const SECOND: u64 = 202;
/// A server and channel only the first account has, one both have, and a DM between the two.
const OWN: (u64, u64) = (10, 11);
const BOTH: (u64, u64) = (20, 21);
const DM: u64 = 31;

/// Plugin REST calls, with the account each was made as.
#[derive(Default)]
struct Calls(Mutex<Vec<(Option<u64>, String)>>);

impl Network for Calls {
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
        let call = (account, format!("{method} {route}"));
        self.0.lock().unwrap().push(call);
        Ok(HostResponse::new(204))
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
        Err("no".into())
    }
}

#[derive(Default)]
struct Commands(Mutex<Vec<(MessageCommand, u64)>>);

impl MessageCommandSink for Commands {
    fn run(&self, _: &str, command: MessageCommand, message: u64) -> Result<(), String> {
        self.0.lock().unwrap().push((command, message));
        Ok(())
    }
}

struct Rig {
    engine: Engine,
    calls: Arc<Calls>,
    commands: Arc<Commands>,
}

fn j(v: serde_json::Value) -> Val {
    Val::from_json(v)
}

fn ready(user: u64, guilds: &[(u64, u64)]) -> Val {
    let guilds: Vec<_> = guilds
        .iter()
        .map(|(g, c)| {
            serde_json::json!({"id": g.to_string(), "properties": {"owner_id": "9"},
                "roles": [{"id": g.to_string(), "permissions": "3072"}],
                "channels": [{"id": c.to_string(), "type": 0}]})
        })
        .collect();
    j(serde_json::json!({"op": 0, "t": "READY", "d": {
        "user": {"id": user.to_string()}, "guilds": guilds,
        "private_channels": [{"id": DM.to_string(), "type": 1}]}}))
}

impl Rig {
    /// Two accounts signed in, the open one first; the other's `READY` is the newest.
    fn new() -> Rig {
        let calls = Arc::new(Calls::default());
        let commands = Arc::new(Commands::default());
        let dir = std::env::temp_dir().join(format!("phoecord-click-acc-{}", std::process::id()));
        let mut shared = Shared::with_network(dir, calls.clone());
        shared.message_commands = commands.clone();
        let chain = Chain::new(vec![Box::new(
            // The notes are the process's (the engine reads a message's channel there), the
            // permission model this rig's own.
            MessageClickActions::with_parts(shared_notes(), Arc::default()),
        )]);
        let engine = Engine::new(chain, shared, Config::default());
        engine
            .chain
            .set_enabled(["message_click_actions".to_string()]);
        engine.on_dispatch_as(Some(FIRST), ready(FIRST, &[OWN, BOTH]));
        engine.on_dispatch_as(Some(SECOND), ready(SECOND, &[BOTH]));
        Rig {
            engine,
            calls,
            commands,
        }
    }

    /// A message both connections that see it carry.
    fn message(&self, seen_by: &[u64], id: u64, channel: u64, author: u64) {
        for account in seen_by {
            self.engine.on_dispatch_as(
                Some(*account),
                j(serde_json::json!({"op": 0, "t": "MESSAGE_CREATE", "d": {
                    "id": id.to_string(), "channel_id": channel.to_string(),
                    "author": {"id": author.to_string()}, "type": 0}})),
            );
        }
    }

    /// The client opens a channel as `account`.
    fn open(&self, account: u64, channel: u64) {
        let route = format!("/channels/{channel}/messages");
        self.engine
            .on_request_as(Some(account), "GET", &route, None, &mut None);
    }

    fn click(&self, message_id: u64, backspace: bool) {
        let event = UiEvent::MessageClick {
            message_id,
            count: if backspace { 1 } else { 2 },
            ctrl: false,
            shift: false,
            backspace,
        };
        self.engine
            .message_click("message_click_actions", channel_of(message_id), event)
            .unwrap();
    }

    fn asked(&self) -> Vec<(MessageCommand, u64)> {
        std::mem::take(&mut *self.commands.0.lock().unwrap())
    }

    fn deleted(&self) -> Vec<(Option<u64>, String)> {
        std::mem::take(&mut *self.calls.0.lock().unwrap())
    }
}

#[test]
fn an_own_message_is_edited_though_another_accounts_ready_came_last() {
    let rig = Rig::new();
    rig.message(&[FIRST], 7001, OWN.1, FIRST);
    rig.click(7001, false);
    assert_eq!(rig.asked(), [(MessageCommand::Edit, 7001)]);
    rig.click(7001, true);
    let route = "DELETE /channels/11/messages/7001".to_string();
    assert_eq!(rig.deleted(), [(Some(FIRST), route)]);
}

#[test]
fn in_a_channel_both_accounts_have_the_one_that_opened_it_decides() {
    for (channel, id) in [(BOTH.1, 7100), (DM, 7200)] {
        let rig = Rig::new();
        rig.message(&[FIRST, SECOND], id, channel, FIRST);
        rig.message(&[SECOND, FIRST], id + 1, channel, SECOND);
        rig.open(FIRST, channel);
        rig.click(id, false);
        // Written by the owner's other account: it is not this account's message.
        rig.click(id + 1, false);
        let want = [(MessageCommand::Edit, id), (MessageCommand::Reply, id + 1)];
        assert_eq!(rig.asked(), want);
        rig.click(id + 1, true);
        assert!(rig.deleted().is_empty(), "the other account's message");
        // The account switcher: the second account opens the same channel.
        rig.open(SECOND, channel);
        rig.click(id, false);
        rig.click(id + 1, false);
        let want = [(MessageCommand::Reply, id), (MessageCommand::Edit, id + 1)];
        assert_eq!(rig.asked(), want);
        rig.click(id + 1, true);
        assert_eq!(rig.deleted()[0].0, Some(SECOND));
    }
}

#[test]
fn an_unknown_channel_keeps_the_newest_ready_and_its_own_token() {
    let rig = Rig::new();
    // A channel no READY named and nobody opened, seen on a connection of unknown account.
    rig.engine
        .on_dispatch(j(serde_json::json!({"op": 0, "t": "MESSAGE_CREATE", "d": {
        "id": "7301", "channel_id": "99", "author": {"id": SECOND.to_string()}, "type": 0}})));
    rig.click(7301, true);
    assert_eq!(rig.deleted()[0].0, Some(SECOND));
}

#[test]
fn the_rights_are_those_of_the_account_that_clicks() {
    let rig = Rig::new();
    // The first account manages messages in the shared server, the second does not.
    let member = |user: u64, role: &str| {
        j(
            serde_json::json!({"op": 0, "t": "GUILD_MEMBER_UPDATE", "d": {
            "guild_id": "20", "user": {"id": user.to_string()}, "roles": [role]}}),
        )
    };
    for account in [FIRST, SECOND] {
        rig.engine.on_dispatch_as(
            Some(account),
            j(serde_json::json!({"op": 0, "t": "GUILD_ROLE_CREATE", "d": {
                "guild_id": "20", "role": {"id": "22", "permissions": "8192"}}})),
        );
    }
    rig.engine.on_dispatch_as(Some(FIRST), member(FIRST, "22"));
    rig.engine
        .on_dispatch_as(Some(SECOND), member(SECOND, "20"));
    rig.message(&[FIRST, SECOND], 7401, BOTH.1, 555);
    rig.open(FIRST, BOTH.1);
    rig.click(7401, true);
    assert_eq!(rig.deleted()[0].0, Some(FIRST));
    rig.open(SECOND, BOTH.1);
    rig.click(7401, true);
    assert!(
        rig.deleted().is_empty(),
        "the second may not manage messages"
    );
}

/// Translate's click reads the message, and picks the language, as the account whose channel it is
/// in.
#[test]
fn a_message_is_translated_as_the_account_that_clicked_it() {
    use phoecord_plugins::translate::{MENU_TRANSLATE, MessageTranslation, Translate};
    #[derive(Default)]
    struct Net(Mutex<Vec<String>>);
    impl Network for Net {
        fn signed_in(&self) -> bool {
            true
        }
        fn discord_locale(&self, user: Option<u64>) -> Option<String> {
            Some(if user == Some(FIRST) { "ru" } else { "de" }.into())
        }
        fn rest(
            &self,
            account: Option<u64>,
            method: &str,
            route: &str,
            _: Option<&Val>,
            _: Option<&str>,
        ) -> Result<HostResponse, String> {
            let call = format!("{account:?} {method} {route}");
            self.0.lock().unwrap().push(call);
            let id = route.rsplit('=').next().unwrap();
            let mut answer = HostResponse::new(200);
            answer.body = Some(j(serde_json::json!([{"id": id, "content": "Hello"}])));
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
            allowed: &[String],
            _: &str,
            url: &str,
            _: &[(&str, &str)],
            _: Option<&Val>,
            _: Option<&str>,
        ) -> Result<HostResponse, String> {
            assert_eq!(allowed, ["translate-pa.googleapis.com"]);
            let to = url.split("targetLanguage=").nth(1).unwrap();
            let to = to.split('&').next().unwrap().to_string();
            self.0.lock().unwrap().push(to);
            let mut answer = HostResponse::new(200);
            answer.body = Some(j(
                serde_json::json!({"translation": "x", "sourceLanguage": "en"}),
            ));
            Ok(answer)
        }
    }
    let net = Arc::new(Net::default());
    let model = Arc::new(phoecord_plugins::translate::Translations::default());
    model.show_in_rows();
    let dir = std::env::temp_dir().join(format!("phoecord-translate-acc-{}", std::process::id()));
    let engine = Engine::new(
        Chain::new(vec![Box::new(Translate::with_model(model.clone()))]),
        Shared::with_network(dir, net.clone()),
        Config::default(),
    );
    engine.chain.set_enabled(["translate".to_string()]);
    engine.on_dispatch_as(Some(FIRST), ready(FIRST, &[OWN, BOTH]));
    engine.on_dispatch_as(Some(SECOND), ready(SECOND, &[BOTH]));
    let click = |channel_id: u64, message_id: u64| {
        let click = crate::menu::MenuClick::Message {
            channel_id,
            message_id,
        };
        engine
            .menu_action("translate", MENU_TRANSLATE, click)
            .unwrap();
        assert!(matches!(
            model.get(message_id),
            Some(MessageTranslation::Translated { .. })
        ));
        std::mem::take(&mut *net.0.lock().unwrap())
    };
    let read = |account: u64, channel: u64, message: u64| {
        format!("Some({account}) GET /channels/{channel}/messages?limit=1&around={message}")
    };
    // The second account's READY came last; the channel is the first's.
    assert_eq!(click(OWN.1, 7501), [read(FIRST, OWN.1, 7501), "ru".into()]);
    let opened = |account: u64| {
        let route = format!("/channels/{}/messages", BOTH.1);
        engine.on_request_as(Some(account), "GET", &route, None, &mut None);
    };
    opened(FIRST);
    assert_eq!(
        click(BOTH.1, 7502),
        [read(FIRST, BOTH.1, 7502), "ru".into()]
    );
    opened(SECOND);
    assert_eq!(
        click(BOTH.1, 7503),
        [read(SECOND, BOTH.1, 7503), "de".into()]
    );
}

#[test]
fn a_token_still_names_its_account() {
    assert_eq!(account::token_user_id("MTAx.x.y"), Some(FIRST));
}
