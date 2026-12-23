//! QuickReply: reply to a message with the keyboard (Vencord: QuickReply).
//!
//! Ported from Vencord `src/plugins/quickReply/index.ts` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors obscurity, Ven, pylix). In Vencord Ctrl+Up picks the
//! message above the one being replied to (the newest first), Ctrl+Down the one below, and past
//! the newest the reply is cancelled.
//!
//! Here the keys are this plugin's `MenuKind::Shortcut` entries ([`UP`], [`DOWN`]): the loader
//! sends them with the channel shown (task 2.3.15). The channel's latest messages are asked of
//! the API on the first key in a channel and kept up to date from the gateway. The pick is shown
//! as the chat bar button [`CANCEL`] ("↩ name"; a click cancels it), and the next message sent in
//! that channel gets it as its `message_reference`; the client's own reply, when there is one,
//! wins. Changing channel, sending, or cancelling forgets the pick.
//!
//! Setting `shouldMention` (default `true`, Vencord's "Enabled"): `false` sends the reply with
//! `allowed_mentions.replied_user = false`. NoReplyMention, when on, runs after this plugin and
//! may still decide (Vencord's "Follow NoReplyMention").
//!
//! Not ported: Ctrl+Shift+Up/Down to edit your own messages (Phoenix's Up arrow edits the last
//! one), scrolling the picked message into view, and the client's own reply bar (the pick is
//! shown in the chat bar instead).

use phoecord_core::{
    Event, EventKind, Host, HostResponse, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val,
    Verdict,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

const PLUGIN_ID: &str = "quick_reply";
/// The key that picks the message above.
pub const UP: &str = "ctrl_up";
/// The key that picks the message below.
pub const DOWN: &str = "ctrl_down";
/// The chat bar button that shows the pick; a click cancels it.
pub const CANCEL: &str = "cancel";
/// Messages kept per channel, newest first.
const KEPT: usize = 50;
/// Channels kept.
const CHANNELS: usize = 32;
/// Message types a reply can go to: a default message and a reply.
const REPLYABLE: [i64; 2] = [0, 19];

/// One message of a channel, as far as a reply needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Message {
    id: u64,
    author: String,
}

impl Message {
    fn from_val(m: &Val) -> Option<Message> {
        let kind = m.get("type").and_then(Val::as_i64).unwrap_or(0);
        if !REPLYABLE.contains(&kind) {
            return None;
        }
        let author = m.get("author")?;
        let name = author
            .str_at(&["global_name"])
            .filter(|s| !s.is_empty())
            .or_else(|| author.str_at(&["username"]))?;
        Some(Message {
            id: m.id_at(&["id"])?,
            author: name.to_string(),
        })
    }
}

/// The pick: the `index`th newest replyable message of `channel`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pick {
    channel: u64,
    guild: Option<u64>,
    index: usize,
    message: Message,
}

#[derive(Default)]
struct State {
    /// channel -> its latest messages, newest first.
    channels: HashMap<u64, Vec<Message>>,
    /// The channels in `channels`, the most recently used last.
    order: Vec<u64>,
    /// channel -> its server, for the channels in `channels`.
    guilds: HashMap<u64, u64>,
    pick: Option<Pick>,
}

impl State {
    fn keep(&mut self, channel: u64, messages: Vec<Message>) {
        self.order.retain(|&c| c != channel);
        self.order.push(channel);
        if self.order.len() > CHANNELS {
            let old = self.order.remove(0);
            self.channels.remove(&old);
            self.guilds.remove(&old);
        }
        self.channels.insert(channel, messages);
    }

    /// A new session: what was sent and deleted since the last one was not told, so every channel
    /// is read again when it is next needed. The reply already picked stays: it names its message.
    fn reconnected(&mut self) {
        self.channels.clear();
        self.order.clear();
        self.guilds.clear();
    }

    fn created(&mut self, m: &Val) {
        let Some(channel) = m.id_at(&["channel_id"]) else {
            return;
        };
        if let Some(g) = m.id_at(&["guild_id"])
            && self.channels.contains_key(&channel)
        {
            self.guilds.insert(channel, g);
        }
        let Some(message) = Message::from_val(m) else {
            return;
        };
        if let Some(list) = self.channels.get_mut(&channel) {
            // Two accounts in one channel: each connection brings the message.
            if list.iter().any(|known| known.id == message.id) {
                return;
            }
            list.insert(0, message);
            list.truncate(KEPT);
            // The pick stays on its message, which is one further from the newest now.
            if let Some(p) = self.pick.as_mut().filter(|p| p.channel == channel) {
                p.index += 1;
            }
        }
    }

    fn deleted(&mut self, m: &Val) {
        let (Some(channel), Some(id)) = (m.id_at(&["channel_id"]), m.id_at(&["id"])) else {
            return;
        };
        if let Some(list) = self.channels.get_mut(&channel) {
            list.retain(|msg| msg.id != id);
        }
        if self.pick.as_ref().is_some_and(|p| p.message.id == id) {
            self.pick = None;
        }
    }

    /// Moves the pick in `channel` one message up (`true`) or down; past the newest it is gone.
    fn step(&mut self, channel: u64, up: bool) {
        let index = match self.pick.as_ref().filter(|p| p.channel == channel) {
            Some(p) if up => p.index + 1,
            Some(p) => match p.index.checked_sub(1) {
                Some(i) => i,
                None => {
                    self.pick = None;
                    return;
                }
            },
            // Vencord: Down with nothing picked does nothing; Up picks the newest.
            None if up => 0,
            None => return,
        };
        let list = self
            .channels
            .get(&channel)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let Some(message) = list.get(index.min(list.len().saturating_sub(1))) else {
            self.pick = None;
            return;
        };
        self.pick = Some(Pick {
            channel,
            guild: self.guilds.get(&channel).copied(),
            index: index.min(list.len() - 1),
            message: message.clone(),
        });
    }
}

/// What the loader's chat bar reads: the pick's text, `None` when nothing is picked.
#[derive(Default)]
pub struct Shared {
    state: Mutex<State>,
    template: Mutex<Option<String>>,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The chat bar button's text while a message is picked ("↩ name"), else `None`.
    pub fn label(&self) -> Option<String> {
        let name = self.lock().pick.as_ref()?.message.author.clone();
        let template = self
            .template
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| "↩ {name}".into());
        Some(template.replace("{name}", &name))
    }
}

/// The state of the built-in plugin, which the loader's chat bar reads.
pub fn shared_reply() -> Arc<Shared> {
    static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct QuickReply {
    manifest: Manifest,
    shared: Arc<Shared>,
}

impl QuickReply {
    pub fn new() -> QuickReply {
        QuickReply::with(shared_reply())
    }

    /// The plugin over `shared` ([`shared_reply`] for the built-in one).
    pub fn with(shared: Arc<Shared>) -> QuickReply {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "QuickReply",
            env!("CARGO_PKG_VERSION"),
            "Reply to the messages above with Ctrl+Up and Ctrl+Down",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["obscurity".into(), "Ven".into(), "pylix".into()];
        m.vencord = Some("QuickReply".into());
        m.menu = vec![
            MenuEntry::new(UP, "qr-key-up").in_menu(MenuKind::Shortcut),
            MenuEntry::new(DOWN, "qr-key-down").in_menu(MenuKind::Shortcut),
            MenuEntry::new(CANCEL, "qr-cancel").in_menu(MenuKind::ChatBar),
        ];
        QuickReply {
            manifest: m,
            shared,
        }
    }

    /// Fills `channel`'s messages from the API when they are not kept yet.
    fn load(&self, host: &mut dyn Host, channel: u64) {
        if self.shared.lock().channels.contains_key(&channel) {
            return;
        }
        let route = format!("/channels/{channel}/messages?limit={KEPT}");
        let Ok(HostResponse {
            status: 200..=299,
            body: Some(Val::List(list)),
            ..
        }) = host.rest("GET", &route, None)
        else {
            host.log(&format!("quick reply: no messages for channel {channel}"));
            return;
        };
        // The messages of a history page name no server.
        let told = list.iter().find_map(|m| m.id_at(&["guild_id"]));
        let guild = told.or_else(|| host.channel_guild(channel));
        let mut state = self.shared.lock();
        if let Some(g) = guild {
            state.guilds.insert(channel, g);
        }
        let messages = list.iter().filter_map(Message::from_val).collect();
        state.keep(channel, messages);
    }

    fn key(&self, host: &mut dyn Host, entry: &str, channel: Option<u64>) {
        let Some(channel) = channel else {
            return;
        };
        let up = match entry {
            UP => true,
            DOWN => false,
            _ => return,
        };
        let template = host.t("qr-replying", &[("name", "{name}")]);
        *self
            .shared
            .template
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(template);
        self.load(host, channel);
        self.shared.lock().step(channel, up);
    }

    /// Adds the pick to a message sent in its channel; `true` when the body changed.
    fn send(&self, host: &dyn Host, channel: u64, body: &mut Val) -> bool {
        let mut state = self.shared.lock();
        let Some(pick) = state.pick.take() else {
            return false;
        };
        if pick.channel != channel {
            // Sent elsewhere: the pick was for a channel no longer shown.
            return false;
        }
        if body.get("message_reference").is_some() {
            return false;
        }
        let mut reference = vec![
            (
                Val::Str("message_id".into()),
                Val::Str(pick.message.id.to_string()),
            ),
            (Val::Str("channel_id".into()), Val::Str(channel.to_string())),
            (Val::Str("fail_if_not_exists".into()), Val::Bool(false)),
        ];
        if let Some(g) = pick.guild {
            reference.push((Val::Str("guild_id".into()), Val::Str(g.to_string())));
        }
        body.set("message_reference", Val::Map(reference));
        if host.setting("shouldMention").and_then(|v| v.as_bool()) == Some(false) {
            let mut allowed = body.get("allowed_mentions").cloned().unwrap_or_else(|| {
                Val::Map(vec![(
                    Val::Str("parse".into()),
                    Val::List(vec![
                        Val::Str("users".into()),
                        Val::Str("roles".into()),
                        Val::Str("everyone".into()),
                    ]),
                )])
            });
            allowed.set("replied_user", Val::Bool(false));
            body.set("allowed_mentions", allowed);
        }
        true
    }
}

impl Default for QuickReply {
    fn default() -> Self {
        Self::new()
    }
}

/// The channel of `POST /channels/{id}/messages`.
fn send_channel(method: &str, route: &str) -> Option<u64> {
    let path = route.split('?').next()?;
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    match seg.as_slice() {
        ["channels", id, "messages"] if method == "POST" => id.parse().ok(),
        _ => None,
    }
}

impl Plugin for QuickReply {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => send_channel(method, route).is_some(),
            EventKind::Dispatch { name } => {
                matches!(*name, "READY" | "MESSAGE_CREATE" | "MESSAGE_DELETE")
            }
            EventKind::Ui { name } => matches!(*name, "shortcut_action" | "chat_bar_action"),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::ShortcutAction { entry, channel_id }) => {
                self.key(host, entry, channel_id);
                Verdict::Pass
            }
            Event::Ui(UiEvent::ChatBarAction { entry }) => {
                if entry == CANCEL {
                    self.shared.lock().pick = None;
                }
                Verdict::Pass
            }
            Event::Dispatch { name, payload, .. } => {
                let data = crate::state::dispatch_data(payload);
                let mut state = self.shared.lock();
                match name {
                    "READY" => state.reconnected(),
                    "MESSAGE_CREATE" => state.created(data),
                    "MESSAGE_DELETE" => state.deleted(data),
                    _ => {}
                }
                Verdict::Pass
            }
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } => match send_channel(method, route) {
                Some(channel) if self.send(host, channel, body) => Verdict::Changed,
                _ => Verdict::Pass,
            },
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::plugin::HostResponse;
    use phoecord_plugin_runtime::Chain;

    const C: u64 = 1_324_239_354_708_754_475;
    const G: u64 = 1_324_239_354_154_975_252;

    fn history() -> Val {
        // Newest first, as the API answers; a join message (type 7) is skipped.
        j(r#"[
            {"id":"103","type":0,"guild_id":"1324239354154975252","author":{"id":"1","username":"ann","global_name":"Annie"}},
            {"id":"102","type":7,"author":{"id":"2","username":"bob"}},
            {"id":"101","type":19,"author":{"id":"2","username":"bob"}},
            {"id":"100","type":0,"author":{"id":"3","username":"cat"}}
        ]"#)
    }

    fn host() -> Rec {
        let mut h = Rec::default();
        let mut answer = HostResponse::new(200);
        answer.body = Some(history());
        h.rest_answers
            .insert(format!("GET /channels/{C}/messages?limit={KEPT}"), answer);
        h
    }

    fn setup() -> (Chain, Arc<Shared>, Rec) {
        let shared = Arc::new(Shared::default());
        let chain = Chain::new(vec![Box::new(QuickReply::with(shared.clone()))]);
        (chain, shared, host())
    }

    fn key(chain: &Chain, h: &mut Rec, entry: &str) {
        chain.ui_to(
            h,
            PLUGIN_ID,
            UiEvent::ShortcutAction {
                entry,
                channel_id: Some(C),
            },
        );
    }

    fn send(chain: &Chain, h: &mut Rec, channel: u64, body: &str) -> Val {
        let mut b = j(body);
        chain.rest_request(
            h,
            "POST",
            &format!("/channels/{channel}/messages"),
            Some(&mut b),
        );
        b
    }

    #[test]
    fn only_channels_with_kept_messages_have_a_server_kept() {
        let mut st = State::default();
        for channel in 1..=CHANNELS as u64 + 500 {
            st.created(&j(&format!(
                r#"{{"id":"9","channel_id":"{channel}","guild_id":"5"}}"#
            )));
        }
        assert!(st.guilds.is_empty());
        for channel in 1..=CHANNELS as u64 + 5 {
            st.keep(channel, Vec::new());
            st.guilds.insert(channel, 5);
        }
        assert_eq!(st.guilds.len(), CHANNELS);
    }

    #[test]
    fn a_history_page_without_a_server_takes_the_channels() {
        let mut h = Rec::default();
        h.channel_guilds.insert(C, G);
        let mut answer = HostResponse::new(200);
        answer.body = Some(j(
            r#"[{"id":"103","type":0,"author":{"id":"1","username":"ann"}}]"#,
        ));
        h.rest_answers
            .insert(format!("GET /channels/{C}/messages?limit={KEPT}"), answer);
        let p = QuickReply::with(Arc::default());
        p.load(&mut h, C);
        assert_eq!(p.shared.lock().guilds.get(&C), Some(&G));
    }

    #[test]
    fn up_picks_the_newest_then_older_ones_and_down_comes_back() {
        let (chain, shared, mut h) = setup();
        assert_eq!(shared.label(), None);
        key(&chain, &mut h, UP);
        assert_eq!(shared.label().as_deref(), Some("↩ Annie"));
        assert_eq!(h.rest_calls.len(), 1, "the history is asked once");
        key(&chain, &mut h, UP);
        assert_eq!(
            shared.label().as_deref(),
            Some("↩ bob"),
            "the join message is skipped"
        );
        key(&chain, &mut h, UP);
        key(&chain, &mut h, UP);
        assert_eq!(
            shared.label().as_deref(),
            Some("↩ cat"),
            "the oldest kept stays"
        );
        key(&chain, &mut h, DOWN);
        key(&chain, &mut h, DOWN);
        assert_eq!(shared.label().as_deref(), Some("↩ Annie"));
        key(&chain, &mut h, DOWN);
        assert_eq!(
            shared.label(),
            None,
            "past the newest the reply is cancelled"
        );
        key(&chain, &mut h, DOWN);
        assert_eq!(shared.label(), None);
        assert_eq!(h.rest_calls.len(), 1);
    }

    /// With two accounts in the channel the same message comes twice.
    #[test]
    fn a_message_told_twice_is_one_step() {
        let (chain, shared, mut h) = setup();
        key(&chain, &mut h, UP);
        assert_eq!(shared.label().as_deref(), Some("↩ Annie"));
        for _ in 0..2 {
            let mut m = j(&format!(
                r#"{{"op":0,"t":"MESSAGE_CREATE","d":{{"id":"104","type":0,"channel_id":"{C}","author":{{"id":"4","username":"dan"}}}}}}"#
            ));
            chain.dispatch(&mut h, "MESSAGE_CREATE", &mut m, &mut Vec::new());
        }
        key(&chain, &mut h, DOWN);
        assert_eq!(shared.label().as_deref(), Some("↩ dan"));
        key(&chain, &mut h, UP);
        assert_eq!(shared.label().as_deref(), Some("↩ Annie"));
        key(&chain, &mut h, DOWN);
        key(&chain, &mut h, DOWN);
        assert_eq!(shared.label(), None);
    }

    #[test]
    fn after_a_reconnect_the_messages_are_read_again() {
        let (chain, shared, mut h) = setup();
        key(&chain, &mut h, UP);
        assert_eq!(shared.label().as_deref(), Some("↩ Annie"));
        // The PC slept: a message came that no event told of.
        let mut answer = HostResponse::new(200);
        answer.body = Some(j(
            r#"[{"id":"104","type":0,"author":{"id":"4","username":"dan"}},
                {"id":"103","type":0,"author":{"id":"1","username":"ann"}}]"#,
        ));
        h.rest_answers
            .insert(format!("GET /channels/{C}/messages?limit={KEPT}"), answer);
        let mut ready = j(r#"{"op":0,"t":"READY","d":{}}"#);
        chain.dispatch(&mut h, "READY", &mut ready, &mut Vec::new());
        assert!(shared.label().is_some(), "the picked reply stays");
        key(&chain, &mut h, DOWN);
        assert_eq!(shared.label(), None);
        key(&chain, &mut h, UP);
        assert_eq!(shared.label().as_deref(), Some("↩ dan"));
        assert_eq!(h.rest_calls.len(), 2);
    }

    #[test]
    fn the_next_message_in_the_channel_replies_to_the_pick() {
        let (chain, _shared, mut h) = setup();
        key(&chain, &mut h, UP);
        key(&chain, &mut h, UP);
        let body = send(&chain, &mut h, C, r#"{"content":"hi"}"#);
        let r = body.get("message_reference").unwrap();
        assert_eq!(r.str_at(&["message_id"]), Some("101"));
        assert_eq!(r.str_at(&["channel_id"]), Some(C.to_string().as_str()));
        assert_eq!(r.str_at(&["guild_id"]), Some(G.to_string().as_str()));
        assert_eq!(
            body.get("allowed_mentions"),
            None,
            "mentions as the client sends"
        );
        let again = send(&chain, &mut h, C, r#"{"content":"again"}"#);
        assert_eq!(
            again.get("message_reference"),
            None,
            "the pick is used once"
        );
    }

    #[test]
    fn should_mention_off_does_not_ping_the_author() {
        let (chain, _shared, mut h) = setup();
        h.settings.insert("shouldMention".into(), Val::Bool(false));
        key(&chain, &mut h, UP);
        let body = send(&chain, &mut h, C, r#"{"content":"hi"}"#);
        assert_eq!(
            body.get("allowed_mentions")
                .and_then(|a| a.get("replied_user"))
                .and_then(Val::as_bool),
            Some(false)
        );
    }

    #[test]
    fn the_clients_own_reply_and_other_channels_are_left_alone() {
        let (chain, shared, mut h) = setup();
        key(&chain, &mut h, UP);
        let own = send(
            &chain,
            &mut h,
            C,
            r#"{"content":"x","message_reference":{"message_id":"5"}}"#,
        );
        assert_eq!(own.str_at(&["message_reference", "message_id"]), Some("5"));
        assert_eq!(shared.label(), None, "sending forgets the pick");
        key(&chain, &mut h, UP);
        let other = send(&chain, &mut h, 42, r#"{"content":"x"}"#);
        assert_eq!(other.get("message_reference"), None);
    }

    #[test]
    fn the_chat_bar_button_cancels_and_new_messages_keep_the_pick_on_its_message() {
        let (chain, shared, mut h) = setup();
        key(&chain, &mut h, UP);
        let mut d = j(&format!(
            r#"{{"id":"104","channel_id":"{C}","type":0,"author":{{"id":"9","username":"dan"}}}}"#
        ));
        chain.dispatch(&mut h, "MESSAGE_CREATE", &mut d, &mut Vec::new());
        assert_eq!(
            shared.label().as_deref(),
            Some("↩ Annie"),
            "still the same message"
        );
        key(&chain, &mut h, DOWN);
        assert_eq!(shared.label().as_deref(), Some("↩ dan"));
        let mut del = j(&format!(r#"{{"id":"104","channel_id":"{C}"}}"#));
        chain.dispatch(&mut h, "MESSAGE_DELETE", &mut del, &mut Vec::new());
        assert_eq!(shared.label(), None, "the picked message was deleted");
        key(&chain, &mut h, UP);
        chain.ui_to(&mut h, PLUGIN_ID, UiEvent::ChatBarAction { entry: CANCEL });
        assert_eq!(shared.label(), None);
    }

    #[test]
    fn a_key_without_a_channel_or_history_does_nothing() {
        let (chain, shared, mut h) = setup();
        chain.ui_to(
            &mut h,
            PLUGIN_ID,
            UiEvent::ShortcutAction {
                entry: UP,
                channel_id: None,
            },
        );
        assert_eq!(shared.label(), None);
        chain.ui_to(
            &mut h,
            PLUGIN_ID,
            UiEvent::ShortcutAction {
                entry: UP,
                channel_id: Some(77),
            },
        );
        assert_eq!(shared.label(), None, "no history answered");
        assert!(h.logs.iter().any(|l| l.contains("no messages")));
    }

    #[test]
    fn the_label_is_in_the_users_language() {
        let (chain, shared, _) = setup();
        let mut h = Rec {
            lang: "ru",
            ..host()
        };
        key(&chain, &mut h, UP);
        let label = shared.label().unwrap();
        assert!(label.contains("Annie") && label != "↩ Annie", "{label}");
    }
}
