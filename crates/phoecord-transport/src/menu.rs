//! Plugin entries in the client's native context menus (tasks 2.3.5, 2.3.11).
//!
//! A plugin declares its entries in [`Manifest::menu`](phoecord_core::Manifest) (`[[menu]]` in a
//! package's `plugin.toml`): an id, the key of its label in the plugin's own strings and the menu
//! it goes in ([`MenuKind`]). The Phoenix loader's menu hooks ask for [`Engine::menu_items`]
//! (directly in an in-process launch, over the loader IPC through the proxy otherwise), show each
//! one in its menu, and a click comes back as [`Engine::menu_action`], which runs that menu's
//! `UiEvent` for the declaring plugin only.

use crate::host::ProxyHost;
use crate::{Effects, Engine};
use phoecord_core::{MenuKind, MenuWhen, UiEvent};
use serde::{Deserialize, Serialize};

/// One entry a running plugin adds to a context menu, its label already in the user's language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuItem {
    /// The declaring plugin's id.
    pub plugin: String,
    /// The entry's [`MenuEntry::id`](phoecord_core::MenuEntry).
    pub entry: String,
    /// The entry's label, looked up in the plugin's strings (`Host::t` rules: the user's language,
    /// then English, then the key itself).
    pub label: String,
    /// The menu it goes in ([`MenuKind::name`]).
    pub menu: String,
    /// The client icon it shows ([`MenuEntry::icon`](phoecord_core::MenuEntry)), by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// The condition the entry is drawn under ([`MenuWhen::name`]); `None`: always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
}

/// What a click on a menu entry is about: the ids of the menu it was in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuClick {
    Message {
        channel_id: u64,
        message_id: u64,
    },
    User {
        user_id: u64,
        guild_id: Option<u64>,
        channel_id: Option<u64>,
    },
    Channel {
        channel_id: u64,
        guild_id: Option<u64>,
    },
    Server {
        guild_id: u64,
    },
    /// A button over the chat input (2.3.15).
    ChatBar,
    /// A key a plugin answers in the chat (2.3.15), in the channel shown when known.
    Shortcut {
        channel_id: Option<u64>,
    },
    /// A button under Home in the server list (2.4.24).
    ServerList,
    /// A plugin's page opened in the settings sidebar.
    SettingsPage,
    /// A button in the title bar (#541), with the channel shown when known.
    TitleBar {
        channel_id: Option<u64>,
    },
}

impl MenuClick {
    pub fn kind(&self) -> MenuKind {
        match self {
            MenuClick::Message { .. } => MenuKind::Message,
            MenuClick::User { .. } => MenuKind::User,
            MenuClick::Channel { .. } => MenuKind::Channel,
            MenuClick::Server { .. } => MenuKind::Server,
            MenuClick::ChatBar => MenuKind::ChatBar,
            MenuClick::Shortcut { .. } => MenuKind::Shortcut,
            MenuClick::ServerList => MenuKind::ServerList,
            MenuClick::SettingsPage => MenuKind::SettingsPage,
            MenuClick::TitleBar { .. } => MenuKind::TitleBar,
        }
    }

    /// The event the declaring plugin gets for entry `entry`.
    pub fn event<'a>(&self, entry: &'a str) -> UiEvent<'a> {
        match *self {
            MenuClick::Message {
                channel_id,
                message_id,
            } => UiEvent::MenuAction {
                entry,
                channel_id,
                message_id,
            },
            MenuClick::User {
                user_id,
                guild_id,
                channel_id,
            } => UiEvent::UserMenuAction {
                entry,
                user_id,
                guild_id,
                channel_id,
            },
            MenuClick::Channel {
                channel_id,
                guild_id,
            } => UiEvent::ChannelMenuAction {
                entry,
                channel_id,
                guild_id,
            },
            MenuClick::Server { guild_id } => UiEvent::ServerMenuAction { entry, guild_id },
            MenuClick::ChatBar => UiEvent::ChatBarAction { entry },
            MenuClick::Shortcut { channel_id } => UiEvent::ShortcutAction { entry, channel_id },
            MenuClick::ServerList => UiEvent::ServerListAction { entry },
            MenuClick::SettingsPage => UiEvent::SettingsPageAction { entry },
            MenuClick::TitleBar { channel_id } => UiEvent::TitleBarAction { entry, channel_id },
        }
    }
}

impl Engine {
    /// `plugin`'s string `key` in the user's language (`Host::t` outside a plugin call), the key
    /// itself when the plugin lacks it. The settings tab labels settings with it (2.3.3).
    pub fn plugin_text(&self, plugin: &str, key: &str) -> String {
        let lang = self.shared.language(&self.cfg());
        self.shared.strings.t(plugin, &lang, key, &[])
    }

    /// The menu entries of every plugin that runs now (enabled and not crashed), in chain order.
    pub fn menu_items(&self) -> Vec<MenuItem> {
        let cfg = self.cfg();
        let running = self.chain.enabled_ids();
        let lang = self.shared.language(&cfg);
        self.chain
            .manifests()
            .into_iter()
            .filter(|m| running.contains(&m.id))
            .flat_map(|m| {
                let plugin = m.id;
                m.menu
                    .into_iter()
                    .map(|e| MenuItem {
                        label: {
                            let now = self.chain.menu_label(&plugin, &e.id);
                            let key = now.unwrap_or(&e.label);
                            self.shared.strings.t(&plugin, &lang, key, &[])
                        },
                        plugin: plugin.clone(),
                        entry: e.id,
                        menu: e.menu.name().to_string(),
                        icon: e.icon,
                        when: (e.when != MenuWhen::Always).then(|| e.when.name().to_string()),
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// A click on `plugin`'s menu entry `entry`: that menu's `UiEvent` for that plugin alone. What
    /// it queues is returned for the transport to deliver at once. An entry the plugin does not
    /// declare in that menu, or a plugin that is off, runs nothing (`Err` says why, for the log).
    pub fn menu_action(
        &self,
        plugin: &str,
        entry: &str,
        click: MenuClick,
    ) -> Result<Effects, String> {
        let declared = self
            .chain
            .manifests()
            .into_iter()
            .find(|m| m.id == plugin)
            .is_some_and(|m| {
                m.menu
                    .iter()
                    .any(|e| e.id == entry && e.menu == click.kind())
            });
        if !declared {
            return Err(format!(
                "{plugin} declares no {} menu entry {entry}",
                click.kind().name()
            ));
        }
        let cfg = self.cfg();
        let event = click.event(entry);
        let account = self.ui_session(plugin, &event);
        let mut host = ProxyHost::new(&self.shared, &cfg).acting_as(account);
        if self.chain.ui_to(&mut host, plugin, event).is_none() {
            return Err(format!(
                "{plugin} is off or does not listen to menu actions"
            ));
        }
        Ok(self.finish(host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::host::Shared;
    use phoecord_core::{
        Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, Val, Verdict,
    };
    use phoecord_plugin_runtime::Chain;
    use std::sync::{Arc, Mutex};

    /// Declares two menu entries and records the clicks it gets; answers each with a local payload.
    struct Clicks(Manifest, Arc<Mutex<Vec<String>>>);

    impl Plugin for Clicks {
        fn manifest(&self) -> &Manifest {
            &self.0
        }
        fn wants(&self, e: &EventKind) -> bool {
            matches!(e, EventKind::Ui { .. })
        }
        fn on_event(&self, host: &mut dyn Host, e: Event<'_>) -> Verdict {
            if let Event::Ui(UiEvent::MenuAction {
                entry,
                channel_id,
                message_id,
            }) = e
            {
                self.1
                    .lock()
                    .unwrap()
                    .push(format!("{entry} {channel_id} {message_id}"));
                host.emit_dispatch(Val::Str(entry.to_string()));
            }
            Verdict::Pass
        }
    }

    fn engine(ids: &[&str]) -> (Engine, Arc<Mutex<Vec<String>>>) {
        let dir = std::env::temp_dir().join(format!(
            "phoecord-test-menu-{}-{}",
            std::process::id(),
            ids.join("-")
        ));
        let log = Arc::new(Mutex::new(Vec::new()));
        let plugins: Vec<Box<dyn Plugin>> = ids
            .iter()
            .map(|id| {
                let mut m = Manifest::new(*id, *id, "0", "");
                m.menu = vec![
                    MenuEntry::new("copy_raw", "menu-copy-raw"),
                    MenuEntry::new("quote", "menu-quote"),
                ];
                Box::new(Clicks(m, log.clone())) as Box<dyn Plugin>
            })
            .collect();
        let e = Engine::new(Chain::new(plugins), Shared::new(dir), Config::default());
        // Test plugins are not in the config; turn them on by hand.
        e.chain.set_enabled(ids.iter().map(|s| s.to_string()));
        (e, log)
    }

    fn msg(channel_id: u64, message_id: u64) -> MenuClick {
        MenuClick::Message {
            channel_id,
            message_id,
        }
    }

    #[test]
    fn translate_and_restore_are_client_only_even_with_message_logger() {
        use phoecord_core::{FilePart, HostResponse};
        use phoecord_plugins::{
            message_logger::{Marks, MessageLogger},
            translate::{MENU_DISMISS, MENU_TRANSLATE, Translate, Translations},
        };
        use std::sync::atomic::{AtomicUsize, Ordering};
        #[derive(Default)]
        struct Provider(AtomicUsize, AtomicUsize);
        impl crate::host::Network for Provider {
            fn signed_in(&self) -> bool {
                true
            }
            fn discord_locale(&self, _: Option<u64>) -> Option<String> {
                Some("ru".into())
            }
            fn rest(
                &self,
                _: Option<u64>,
                _: &str,
                _: &str,
                _: Option<&Val>,
                _: Option<&str>,
            ) -> Result<HostResponse, String> {
                self.1.fetch_add(1, Ordering::Relaxed);
                Err("unexpected Discord request".into())
            }
            fn rest_files(
                &self,
                account: Option<u64>,
                m: &str,
                r: &str,
                v: Option<&Val>,
                _: &[FilePart],
                u: Option<&str>,
            ) -> Result<HostResponse, String> {
                self.rest(account, m, r, v, u)
            }
            fn fetch(
                &self,
                a: &[String],
                m: &str,
                url: &str,
                b: Option<&Val>,
                u: Option<&str>,
            ) -> Result<HostResponse, String> {
                self.fetch_with(a, m, url, &[], b, u)
            }
            fn fetch_with(
                &self,
                _: &[String],
                method: &str,
                url: &str,
                headers: &[(&str, &str)],
                body: Option<&Val>,
                _: Option<&str>,
            ) -> Result<HostResponse, String> {
                self.0.fetch_add(1, Ordering::Relaxed);
                assert_eq!(method, "GET");
                assert!(headers.is_empty() && body.is_none());
                assert!(url.contains("query.targetLanguage=ru&query.text=Hello"));
                let mut reply = HostResponse::new(200);
                reply.body = Some(Val::from_json(
                    serde_json::json!({"translation":"Привет","sourceLanguage":"en"}),
                ));
                Ok(reply)
            }
        }
        let net = Arc::new(Provider::default());
        let marks = Arc::new(Marks::default());
        let model = Arc::new(Translations::default());
        marks.show_in_rows();
        model.show_in_rows();
        let chain = Chain::new(vec![
            Box::new(MessageLogger::with_marks(marks.clone())),
            Box::new(Translate::with_model(model.clone())),
        ]);
        let shared = Shared::with_network(
            std::env::temp_dir().join(format!("phoecord-local-update-{}", std::process::id())),
            net.clone(),
        );
        let config = toml::from_str("[plugins.translate]\nreplaceText = true").unwrap();
        let engine = Engine::new(chain, shared, config);
        engine
            .chain
            .set_enabled(["translate".into(), "message_logger".into()]);
        let input = Val::from_json(
            serde_json::json!({"op":0,"t":"MESSAGE_CREATE","d":{"id":"5","channel_id":"8","content":"Hello","author":{"id":"3"},"type":0}}),
        );
        engine.on_dispatch(input);
        for (entry, expected) in [(MENU_TRANSLATE, "Привет"), (MENU_DISMISS, "Hello")] {
            let mut effect = engine.menu_action("translate", entry, msg(8, 5)).unwrap();
            assert!(effect.frames.is_empty());
            assert_eq!(effect.locals.len(), 1);
            let update = &mut effect.locals[0];
            assert!(engine.local_goes_out(update));
            assert_eq!(update.get(crate::TRANSLATE_MARK), None);
            assert_eq!(update.str_at(&["t"]), Some("MESSAGE_UPDATE"));
            assert_eq!(update.str_at(&["d", "content"]), Some(expected));
            assert_eq!(model.content_of(5).as_deref(), Some("Hello"));
            assert!(marks.get(5).is_none());
            if entry == MENU_TRANSLATE {
                model.dismiss_card(5);
                assert!(model.offers(MENU_DISMISS, 5));
            }
        }
        assert_eq!(net.0.load(Ordering::Relaxed), 1);
        assert_eq!(net.1.load(Ordering::Relaxed), 0);

        for id in ["5", "6"] {
            let message = Val::from_json(
                serde_json::json!({"op":0,"t":"MESSAGE_CREATE","d":{"id":id,"channel_id":"8","content":"Hello","author":{"id":"3"},"type":0}}),
            );
            engine.on_dispatch(message);
        }
        assert!(
            engine
                .menu_action("translate", MENU_TRANSLATE, msg(8, 5))
                .is_ok()
        );
        assert!(
            engine
                .menu_action("translate", MENU_TRANSLATE, msg(8, 6))
                .is_ok()
        );
        for (event, data, id) in [
            (
                "MESSAGE_DELETE",
                serde_json::json!({"id":"5","channel_id":"8"}),
                5,
            ),
            (
                "MESSAGE_DELETE_BULK",
                serde_json::json!({"ids":["6"],"channel_id":"8"}),
                6,
            ),
        ] {
            engine.on_dispatch(Val::from_json(
                serde_json::json!({"op":0,"t":event,"d":data}),
            ));
            assert!(marks.get(id).is_some());
            assert!(model.get(id).is_none());
            assert!(model.content_of(id).is_none());
            assert!(model.channel_of(id).is_none());
            assert!(!model.offers(MENU_TRANSLATE, id));
        }
        assert_eq!(net.0.load(Ordering::Relaxed), 3);

        // An edit handled before the queued translation goes out: the edit stays on screen. The
        // same for the way back.
        for undo in [false, true] {
            let id = if undo { 8 } else { 7 };
            let event = |name: &str, content: &str| {
                engine.on_dispatch(Val::from_json(serde_json::json!({"op":0,"t":name,"d":{
                    "id":id.to_string(),"channel_id":"8","content":content,"author":{"id":"3"},"type":0}})));
            };
            let act = |entry| {
                let mut effects = engine.menu_action("translate", entry, msg(8, id)).unwrap();
                effects.locals.pop().unwrap()
            };
            event("MESSAGE_CREATE", "Hello");
            let mut queued = act(MENU_TRANSLATE);
            if undo {
                assert!(engine.local_goes_out(&mut queued));
                queued = act(MENU_DISMISS);
            }
            event("MESSAGE_UPDATE", "Goodbye");
            assert!(!engine.local_goes_out(&mut queued), "undo: {undo}");
        }
        // With the plugin off nobody knows whether its update holds; other payloads go out.
        engine.chain.set_enabled(["message_logger".into()]);
        let mut update = Val::from_json(
            serde_json::json!({"op":0,"t":"MESSAGE_UPDATE","d":{"id":"7","content":"x"}}),
        );
        assert!(engine.local_goes_out(&mut update));
        update.set(crate::TRANSLATE_MARK, Val::Bool(true));
        assert!(!engine.local_goes_out(&mut update));
        assert_eq!(net.1.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_names_translate_is_told_things_by_are_its_own() {
        use phoecord_plugins::translate;
        assert_eq!(crate::TRANSLATE, translate::ID);
        assert_eq!(crate::TRANSLATE_DELETED, translate::DELETED_MESSAGES);
        assert_eq!(crate::TRANSLATE_LOCAL_UPDATE, translate::LOCAL_UPDATE);
        assert_eq!(crate::TRANSLATE_MARK, translate::LOCAL_MARK);
    }

    #[test]
    fn running_plugins_list_their_entries_in_chain_order() {
        let (e, _) = engine(&["a", "b"]);
        let items = e.menu_items();
        let got: Vec<(&str, &str)> = items
            .iter()
            .map(|i| (i.plugin.as_str(), i.entry.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("a", "copy_raw"),
                ("a", "quote"),
                ("b", "copy_raw"),
                ("b", "quote")
            ]
        );
        // No strings bundle for these plugins: the label falls back to its key.
        assert_eq!(items[0].label, "menu-copy-raw");

        e.chain.set_enabled(["b".to_string()]);
        assert!(e.menu_items().iter().all(|i| i.plugin == "b"));
    }

    #[test]
    fn an_entry_lists_the_condition_it_declares() {
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-menu-when-{}", std::process::id()));
        let mut m = Manifest::new("w", "w", "0", "");
        m.menu = vec![
            MenuEntry::new("always", "a"),
            MenuEntry::new("own", "b").when(MenuWhen::OwnMessage),
        ];
        let e = Engine::new(
            Chain::new(vec![Box::new(Clicks(m, Arc::default()))]),
            Shared::new(dir),
            Config::default(),
        );
        e.chain.set_enabled(["w".to_string()]);
        let when: Vec<Option<String>> = e.menu_items().into_iter().map(|i| i.when).collect();
        assert_eq!(when, [None, Some("own_message".to_string())]);
        // An older proxy's line has no `when`: it reads back as always.
        let old: MenuItem =
            serde_json::from_str(r#"{"plugin":"p","entry":"e","label":"l","menu":"message"}"#)
                .unwrap();
        assert_eq!(old.when, None);
    }

    #[test]
    fn a_user_menu_entry_gets_the_user_event() {
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-menu-user-{}", std::process::id()));
        let log = Arc::new(Mutex::new(Vec::new()));
        struct Users(Manifest, Arc<Mutex<Vec<String>>>);
        impl Plugin for Users {
            fn manifest(&self) -> &Manifest {
                &self.0
            }
            fn wants(&self, e: &EventKind) -> bool {
                matches!(e, EventKind::Ui { .. })
            }
            fn on_event(&self, _: &mut dyn Host, e: Event<'_>) -> Verdict {
                if let Event::Ui(ev) = e {
                    self.1
                        .lock()
                        .unwrap()
                        .push(format!("{} {:?}", ev.name(), ev.to_val()));
                }
                Verdict::Pass
            }
        }
        let mut m = Manifest::new("u", "u", "0", "");
        m.menu = vec![MenuEntry::new("avatar", "menu-avatar").in_menu(MenuKind::User)];
        let e = Engine::new(
            Chain::new(vec![Box::new(Users(m, log.clone()))]),
            Shared::new(dir),
            Config::default(),
        );
        e.chain.set_enabled(["u".to_string()]);
        assert_eq!(e.menu_items()[0].menu, "user");
        let click = MenuClick::User {
            user_id: 7,
            guild_id: Some(10),
            channel_id: None,
        };
        e.menu_action("u", "avatar", click).unwrap();
        assert!(log.lock().unwrap()[0].starts_with("user_menu_action "));
        assert!(
            e.menu_action("u", "avatar", msg(1, 2)).is_err(),
            "wrong menu"
        );
    }

    #[test]
    fn a_plugin_with_menu_entries_keeps_the_gateway_decoded() {
        // Its click answers with local payloads, which only a decoded connection can carry.
        let (e, _) = engine(&["a"]);
        assert!(e.wants_gateway());
        e.chain.set_enabled(Vec::<String>::new());
        assert!(!e.wants_gateway());
    }

    #[test]
    fn a_click_reaches_the_declaring_plugin_only() {
        let (e, log) = engine(&["a", "b"]);
        let effects = e.menu_action("b", "quote", msg(11, 50)).unwrap();
        assert_eq!(*log.lock().unwrap(), ["quote 11 50"]);
        assert_eq!(effects.locals, vec![Val::Str("quote".into())]);

        assert!(e.menu_action("b", "nope", msg(11, 50)).is_err());
        assert!(e.menu_action("zz", "quote", msg(11, 50)).is_err());
        let user = MenuClick::User {
            user_id: 7,
            guild_id: None,
            channel_id: None,
        };
        assert!(
            e.menu_action("b", "quote", user).is_err(),
            "quote is a message-menu entry"
        );
        e.chain.set_enabled(["a".to_string()]);
        assert!(
            e.menu_action("b", "quote", msg(11, 50)).is_err(),
            "b is off"
        );
        assert_eq!(log.lock().unwrap().len(), 1);
    }
}
