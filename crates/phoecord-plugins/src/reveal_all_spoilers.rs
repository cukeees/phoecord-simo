//! RevealAllSpoilers: reveal every spoiler of a message at once (Vencord: RevealAllSpoilers).
//!
//! Ported from Vencord `src/plugins/revealAllSpoilers/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; author whqwert). In Vencord, Ctrl-clicking a spoiler reveals
//! every hidden spoiler of its message, and Ctrl+Shift-clicking one reveals every spoiler of the
//! chat; the client only drops the spoiler cover, nothing is sent to Discord.
//!
//! Here (task P.43) Phoenix has no hook on the click of a spoiler, so the clicks are menu entries:
//! "Reveal All Spoilers" in the message menu (Vencord's Ctrl-click) and in the channel menu
//! (Vencord's Ctrl+Shift-click: the channel's last [`PAGE`] messages). Each asks Discord for the
//! messages and sends the client, as a `MESSAGE_UPDATE` that only it sees, every message that has
//! spoilers without them: the `||` bars of its text (code is left as it is), the `SPOILER_` name
//! and spoiler flag of its attachments, the same in the messages it forwards. As in Vencord the
//! reveal is not kept: the message comes back covered when the client is sent it again. Your own
//! messages are left covered: the client would save the uncovered text if you edited one.

use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};

const PLUGIN_ID: &str = "reveal_all_spoilers";
/// The message menu entry (Vencord's Ctrl-click).
const MENU_MESSAGE: &str = "reveal_spoilers";
/// The channel menu entry (Vencord's Ctrl+Shift-click).
const MENU_CHANNEL: &str = "reveal_channel_spoilers";
/// How many of a channel's last messages the channel entry reveals.
pub const PAGE: u32 = 50;
/// An attachment's spoiler flag (Discord's `IS_SPOILER`, `1 << 3`).
const IS_SPOILER: i64 = 1 << 3;
/// The file name prefix that makes an attachment a spoiler.
const SPOILER_PREFIX: &str = "SPOILER_";

/// The byte ranges of `text` that are code: fenced blocks (```` ``` ````) and inline spans
/// (`` ` ``). Spoiler bars inside them are text, not markup.
pub(crate) fn code_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(body) = rest.strip_prefix("```") {
            match body.find("```") {
                Some(end) => {
                    out.push((i, i + 3 + end + 3));
                    i += 3 + end + 3;
                }
                None => i += 3,
            }
        } else if let Some(body) = rest.strip_prefix('`') {
            match body.find('`') {
                Some(end) => {
                    out.push((i, i + 1 + end + 1));
                    i += 1 + end + 1;
                }
                None => i += 1,
            }
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// `text` without its spoiler bars: each `||` outside code that has a closing `||` after it is
/// dropped with that closing one; a last `||` without a partner stays.
pub fn uncover(text: &str) -> String {
    let code = code_ranges(text);
    let in_code = |at: usize| code.iter().any(|&(s, e)| at >= s && at < e);
    let mut bars = Vec::new();
    let mut i = 0;
    while let Some(found) = text[i..].find("||") {
        let at = i + found;
        if in_code(at) {
            i = at + 1;
        } else {
            bars.push(at);
            i = at + 2;
        }
    }
    if bars.len() % 2 == 1 {
        bars.pop();
    }
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for at in bars {
        out.push_str(&text[last..at]);
        last = at + 2;
    }
    out.push_str(&text[last..]);
    out
}

/// Uncovers one attachment: drops the `SPOILER_` name prefix and the spoiler flag.
fn uncover_attachment(a: &mut Val) -> bool {
    let mut changed = false;
    if let Some(name) = a.str_at(&["filename"])
        && let Some(plain) = name.strip_prefix(SPOILER_PREFIX)
    {
        let plain = a.get("filename").map_or(Val::Null, |v| v.str_like(plain));
        a.set("filename", plain);
        changed = true;
    }
    if let Some(flags) = a.get("flags").and_then(Val::as_i64)
        && flags & IS_SPOILER != 0
    {
        a.set("flags", Val::Int(flags & !IS_SPOILER));
        changed = true;
    }
    changed
}

/// Uncovers the text and attachments of `message` (not what it forwards).
fn uncover_own(message: &mut Val) -> bool {
    let mut changed = false;
    if let Some(text) = message.str_at(&["content"]) {
        let plain = uncover(text);
        if plain != text {
            let plain = message
                .get("content")
                .map_or(Val::Null, |v| v.str_like(&plain));
            message.set("content", plain);
            changed = true;
        }
    }
    if let Some(list) = message.get_mut("attachments").and_then(Val::as_list_mut) {
        for a in list {
            changed |= uncover_attachment(a);
        }
    }
    changed
}

/// Uncovers `message` and the messages it forwards (`message_snapshots`); whether it had
/// anything to uncover.
pub fn reveal(message: &mut Val) -> bool {
    let mut changed = uncover_own(message);
    if let Some(list) = message
        .get_mut("message_snapshots")
        .and_then(Val::as_list_mut)
    {
        for snap in list {
            if let Some(inner) = snap.get_mut("message") {
                changed |= uncover_own(inner);
            }
        }
    }
    changed
}

/// Whether `message` was sent by `me` (those are left covered: see the module's notes).
fn is_mine(message: &Val, me: Option<u64>) -> bool {
    me.is_some() && message.id_at(&["author", "id"]) == me
}

/// A page of messages from Discord: `route` is a `GET /channels/{id}/messages` query.
fn page(host: &mut dyn Host, route: &str) -> Vec<Val> {
    match host.rest("GET", route, None) {
        Ok(HostResponse {
            status: 200..=299,
            body: Some(Val::List(list)),
            ..
        }) => list,
        _ => Vec::new(),
    }
}

pub struct RevealAllSpoilers {
    manifest: Manifest,
}

impl RevealAllSpoilers {
    pub fn new() -> RevealAllSpoilers {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "RevealAllSpoilers",
            env!("CARGO_PKG_VERSION"),
            "Reveal all spoilers in a message by Ctrl-clicking a spoiler, or in the chat with Ctrl+Shift-click",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["whqwert".into()];
        m.vencord = Some("RevealAllSpoilers".into());
        m.menu = vec![
            MenuEntry::new(MENU_MESSAGE, "menu-reveal-spoilers").with_icon("Eye"),
            MenuEntry::new(MENU_CHANNEL, "menu-reveal-spoilers")
                .with_icon("Eye")
                .in_menu(MenuKind::Channel),
        ];
        RevealAllSpoilers { manifest: m }
    }

    /// Uncovers each of `messages` that has spoilers and sends it to the client; how many were
    /// sent.
    fn send_revealed(&self, host: &mut dyn Host, channel: u64, messages: Vec<Val>) -> usize {
        let me = host.self_id();
        let guild = host.channel_guild(channel);
        let mut sent = 0;
        for mut message in messages {
            if is_mine(&message, me) || !reveal(&mut message) {
                continue;
            }
            if message.get("guild_id").is_none()
                && let Some(guild) = guild
            {
                message.set("guild_id", Val::Str(guild.to_string()));
            }
            host.emit_dispatch(Val::Map(vec![
                (Val::Str("op".into()), Val::Int(0)),
                (Val::Str("t".into()), Val::Str("MESSAGE_UPDATE".into())),
                (Val::Str("d".into()), message),
            ]));
            sent += 1;
        }
        sent
    }

    fn reveal_message(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let route = format!("/channels/{channel}/messages?limit=1&around={id}");
        let found: Vec<Val> = page(host, &route)
            .into_iter()
            .filter(|m| m.id_at(&["id"]) == Some(id))
            .collect();
        if found.is_empty() {
            self.tell(host, "reveal-spoilers-no-message");
        } else if self.send_revealed(host, channel, found) == 0 {
            self.tell(host, "reveal-spoilers-none");
        }
    }

    fn reveal_channel(&self, host: &mut dyn Host, channel: u64) {
        let route = format!("/channels/{channel}/messages?limit={PAGE}");
        let messages = page(host, &route);
        if self.send_revealed(host, channel, messages) == 0 {
            self.tell(host, "reveal-spoilers-none-channel");
        }
    }

    fn tell(&self, host: &mut dyn Host, key: &str) {
        let title = host.t("menu-reveal-spoilers", &[]);
        let body = host.t(key, &[]);
        host.notify(&title, &body);
    }
}

impl Default for RevealAllSpoilers {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for RevealAllSpoilers {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Ui { name } if *name == "menu_action" || *name == "channel_menu_action")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_MESSAGE,
                channel_id,
                message_id,
            }) => self.reveal_message(host, channel_id, message_id),
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU_CHANNEL,
                channel_id,
                ..
            }) => self.reveal_channel(host, channel_id),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const CHANNEL: u64 = 10;
    const ID: u64 = 20;
    const ME: u64 = 99;

    #[test]
    fn bars_are_dropped_in_pairs_and_code_is_left_alone() {
        assert_eq!(uncover("a ||b|| c ||d||"), "a b c d");
        assert_eq!(uncover("||only one"), "||only one");
        assert_eq!(uncover("||a|| and ||b"), "a and ||b");
        assert_eq!(uncover("`||x||` ||y||"), "`||x||` y");
        assert_eq!(uncover("```\n||x||\n``` ||y||"), "```\n||x||\n``` y");
        assert_eq!(uncover("||привет|| мир"), "привет мир");
        assert_eq!(uncover("no spoilers"), "no spoilers");
    }

    #[test]
    fn attachments_and_forwards_are_uncovered() {
        let mut m = j(r#"{"id":"20","content":"||hi||",
            "attachments":[{"filename":"SPOILER_cat.png","flags":8},{"filename":"dog.png","flags":0}],
            "message_snapshots":[{"message":{"content":"x ||y||","attachments":[]}}]}"#);
        assert!(reveal(&mut m));
        assert_eq!(m.str_at(&["content"]), Some("hi"));
        let atts = m.get("attachments").unwrap().as_list();
        assert_eq!(atts[0].str_at(&["filename"]), Some("cat.png"));
        assert_eq!(atts[0].get("flags").and_then(Val::as_i64), Some(0));
        assert_eq!(atts[1].str_at(&["filename"]), Some("dog.png"));
        let snap = &m.get("message_snapshots").unwrap().as_list()[0];
        assert_eq!(snap.str_at(&["message", "content"]), Some("x y"));
        let mut plain = j(r#"{"id":"1","content":"nothing","attachments":[{"filename":"a.png"}]}"#);
        assert!(!reveal(&mut plain));
    }

    fn host() -> Rec {
        let mut host = Rec {
            self_id: Some(ME),
            ..Rec::default()
        };
        host.channel_guilds.insert(CHANNEL, 5);
        host
    }

    fn click_message(host: &mut Rec) {
        RevealAllSpoilers::new().on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_MESSAGE,
                channel_id: CHANNEL,
                message_id: ID,
            }),
        );
    }

    fn click_channel(host: &mut Rec) {
        RevealAllSpoilers::new().on_event(
            host,
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU_CHANNEL,
                channel_id: CHANNEL,
                guild_id: Some(5),
            }),
        );
    }

    #[test]
    fn the_message_entry_sends_the_uncovered_message_to_the_client_only() {
        let mut host = host().answer(
            "GET",
            "/channels/10/messages?limit=1&around=20",
            200,
            r#"[{"id":"20","channel_id":"10","author":{"id":"1"},"content":"see ||this||"}]"#,
        );
        click_message(&mut host);
        assert_eq!(host.dispatched.len(), 1);
        let frame = &host.dispatched[0];
        assert_eq!(frame.str_at(&["t"]), Some("MESSAGE_UPDATE"));
        assert_eq!(frame.str_at(&["d", "content"]), Some("see this"));
        assert_eq!(frame.str_at(&["d", "guild_id"]), Some("5"));
        assert!(host.notes.is_empty());
        assert!(
            host.rest_calls
                .iter()
                .all(|(call, _)| call.starts_with("GET "))
        );
    }

    #[test]
    fn nothing_to_reveal_own_messages_and_missing_ones_are_said() {
        let mut none = host().answer(
            "GET",
            "/channels/10/messages?limit=1&around=20",
            200,
            r#"[{"id":"20","author":{"id":"1"},"content":"plain"}]"#,
        );
        click_message(&mut none);
        assert!(none.dispatched.is_empty());
        assert_eq!(none.notes[0].1, "This message has no spoilers to reveal.");

        let mut mine = host().answer(
            "GET",
            "/channels/10/messages?limit=1&around=20",
            200,
            r#"[{"id":"20","author":{"id":"99"},"content":"||mine||"}]"#,
        );
        click_message(&mut mine);
        assert!(mine.dispatched.is_empty());

        let mut gone = host().answer("GET", "/channels/10/messages?limit=1&around=20", 404, "{}");
        click_message(&mut gone);
        assert_eq!(gone.notes[0].1, "The message could not be loaded.");
    }

    #[test]
    fn the_channel_entry_reveals_each_message_with_spoilers() {
        let mut each = host().answer(
            "GET",
            "/channels/10/messages?limit=50",
            200,
            r#"[{"id":"3","author":{"id":"1"},"content":"||a||"},
                {"id":"2","author":{"id":"1"},"content":"b"},
                {"id":"1","author":{"id":"1"},"content":"","attachments":[{"filename":"SPOILER_x.png","flags":8}]}]"#,
        );
        click_channel(&mut each);
        let ids: Vec<_> = each
            .dispatched
            .iter()
            .map(|f| f.str_at(&["d", "id"]).unwrap_or(""))
            .collect();
        assert_eq!(ids, ["3", "1"]);
        let mut quiet = host().answer(
            "GET",
            "/channels/10/messages?limit=50",
            200,
            r#"[{"id":"2","author":{"id":"1"},"content":"b"}]"#,
        );
        click_channel(&mut quiet);
        assert_eq!(
            quiet.notes[0].1,
            "The last messages of this channel have no spoilers to reveal."
        );
    }
}
