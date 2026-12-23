//! CopyEmojiMarkdown: copy an emoji as the markdown that sends it (Vencord: CopyEmojiMarkdown).
//!
//! Ported from Vencord `src/plugins/copyEmojiMarkdown/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; authors HappyEnderman, Vishnya). Vencord adds "Copy Emoji
//! Markdown" to the menu of a custom emoji in the expression picker and the chat: it copies
//! `<:name:id>`, or `<a:name:id>` for an animated one (the `~1` Discord adds to a repeated name is
//! dropped). Its setting `copyUnicode` (copy a default emoji as its character, not `:name:`) is
//! read where a default emoji is copied.
//!
//! Here (task P.30) Phoenix's emoji menus are not located, so the entry is in the message menu:
//! it asks Discord for the message and copies the markdown of every custom emoji in it, its text
//! first, then its reactions, then the messages it forwards, each once, separated by spaces. With
//! `copyUnicode` on, the default emojis of its reactions are added as their characters (their
//! `:name:` is not known here, so with it off they are left out). Not ported: the entry in the
//! expression picker's menu (not located).

use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Plugin, UiEvent, Val, Verdict,
};

use crate::outside;

const PLUGIN_ID: &str = "copy_emoji_markdown";
/// The message menu entry.
const MENU_COPY: &str = "copy_emoji_markdown";

/// One custom emoji: its name (as written, without a `~n` suffix), id and whether it moves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Custom {
    pub name: String,
    pub id: u64,
    pub animated: bool,
}

impl Custom {
    /// Vencord's `getEmojiMarkdown` for a custom emoji.
    pub fn markdown(&self) -> String {
        let a = if self.animated { "a" } else { "" };
        format!("<{a}:{}:{}>", trim_repeat(&self.name), self.id)
    }
}

/// `name` without the `~1`, `~2`… Discord adds to a repeated emoji name.
fn trim_repeat(name: &str) -> &str {
    match name.rsplit_once('~') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

/// The custom emojis written in `text` (`<:name:id>`, `<a:name:id>`), in order.
pub fn customs_in(text: &str) -> Vec<Custom> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('>') else { break };
        let inner = &rest[..end];
        let (animated, body) = match inner.strip_prefix("a:") {
            Some(b) => (true, b),
            None => match inner.strip_prefix(':') {
                Some(b) => (false, b),
                None => continue,
            },
        };
        if let Some((name, id)) = body.split_once(':')
            && !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'~')
            && let Ok(id) = id.parse::<u64>()
        {
            out.push(Custom {
                name: name.to_string(),
                id,
                animated,
            });
            rest = &rest[end + 1..];
        }
    }
    out
}

/// What the entry copies for `message`: the markdown of its custom emojis (text, reactions,
/// forwarded messages), each once; with `unicode`, its reactions' default emojis as characters.
pub fn markdown_of(message: &Val, unicode: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |s: String| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    let mut texts = vec![message.str_at(&["content"]).unwrap_or("")];
    for snap in message
        .get("message_snapshots")
        .map(Val::as_list)
        .unwrap_or(&[])
    {
        texts.push(snap.str_at(&["message", "content"]).unwrap_or(""));
    }
    for c in customs_in(texts[0]) {
        add(c.markdown());
    }
    for r in message.get("reactions").map(Val::as_list).unwrap_or(&[]) {
        let Some(emoji) = r.get("emoji") else {
            continue;
        };
        let name = emoji.str_at(&["name"]).unwrap_or("");
        match emoji.id_at(&["id"]) {
            Some(id) if !name.is_empty() => add(Custom {
                name: name.to_string(),
                id,
                animated: emoji.get("animated").and_then(Val::as_bool) == Some(true),
            }
            .markdown()),
            None if unicode && !name.is_empty() => add(name.to_string()),
            _ => {}
        }
    }
    for text in &texts[1..] {
        for c in customs_in(text) {
            add(c.markdown());
        }
    }
    out
}

fn fetch(host: &mut dyn Host, channel: u64, id: u64) -> Option<Val> {
    let route = format!("/channels/{channel}/messages?limit=1&around={id}");
    match host.rest("GET", &route, None).ok()? {
        HostResponse {
            status: 200..=299,
            body: Some(page),
            ..
        } => page
            .as_list()
            .iter()
            .find(|m| m.id_at(&["id"]) == Some(id))
            .cloned(),
        _ => None,
    }
}

pub struct CopyEmojiMarkdown {
    manifest: Manifest,
}

impl CopyEmojiMarkdown {
    pub fn new() -> CopyEmojiMarkdown {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "CopyEmojiMarkdown",
            env!("CARGO_PKG_VERSION"),
            "Allows you to copy emojis as formatted string (<:blobcatcozy:1026533070955872337>)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["HappyEnderman".into(), "Vishnya".into()];
        m.vencord = Some("CopyEmojiMarkdown".into());
        m.menu = vec![
            MenuEntry::new(MENU_COPY, "menu-copy-emoji-markdown")
                .with_icon("Copy")
                .when(MenuWhen::HasCustomEmoji),
        ];
        CopyEmojiMarkdown { manifest: m }
    }

    fn copy(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let title = host.t("menu-copy-emoji-markdown", &[]);
        let unicode = host
            .setting("copyUnicode")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let Some(message) = fetch(host, channel, id) else {
            let body = host.t("copy-emoji-no-message", &[]);
            host.notify(&title, &body);
            return;
        };
        let found = markdown_of(&message, unicode);
        // A message with no custom emoji has nothing worth copying, whatever its reactions.
        if !found.iter().any(|m| m.starts_with('<')) {
            let body = host.t("copy-emoji-none", &[]);
            host.notify(&title, &body);
            return;
        }
        let text = found.join(" ");
        if outside::copy_or_tell(host, &title, &text) {
            let body = host.t("copy-emoji-copied", &[]);
            host.notify(&title, &body);
        }
    }
}

impl Default for CopyEmojiMarkdown {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for CopyEmojiMarkdown {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Ui { name } if *name == "menu_action")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::MenuAction {
            entry: MENU_COPY,
            channel_id,
            message_id,
        }) = event
        {
            self.copy(host, channel_id, message_id);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rec;

    const ROUTE: &str = "/channels/10/messages?limit=1&around=20";

    #[test]
    fn markdown_is_written_as_vencord_writes_it() {
        let c = Custom {
            name: "blobcatcozy~1".into(),
            id: 1026533070955872337,
            animated: false,
        };
        assert_eq!(c.markdown(), "<:blobcatcozy:1026533070955872337>");
        let a = Custom {
            name: "party".into(),
            id: 5,
            animated: true,
        };
        assert_eq!(a.markdown(), "<a:party:5>");
        assert_eq!(trim_repeat("name~x"), "name~x");
    }

    #[test]
    fn custom_emojis_are_found_in_text() {
        let found = customs_in("hi <:a:1> <@123> <a:b_2:2> <:bad name:3> <t:1700000000:R> <:c:x>");
        let names: Vec<_> = found
            .iter()
            .map(|c| (c.name.as_str(), c.id, c.animated))
            .collect();
        assert_eq!(names, [("a", 1, false), ("b_2", 2, true)]);
    }

    #[test]
    fn text_reactions_and_forwards_each_once() {
        let m = crate::testutil::j(
            r#"{"content":"<:a:1> <:a:1>","reactions":[
                {"emoji":{"id":"1","name":"a"}},
                {"emoji":{"id":"7","name":"spin","animated":true}},
                {"emoji":{"id":null,"name":"👽"}}],
              "message_snapshots":[{"message":{"content":"<:f:9>"}}]}"#,
        );
        assert_eq!(
            markdown_of(&m, true),
            ["<:a:1>", "<a:spin:7>", "👽", "<:f:9>"]
        );
        assert_eq!(markdown_of(&m, false), ["<:a:1>", "<a:spin:7>", "<:f:9>"]);
    }

    fn click(host: &mut Rec) {
        CopyEmojiMarkdown::new().on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_COPY,
                channel_id: 10,
                message_id: 20,
            }),
        );
    }

    #[test]
    fn the_entry_shows_the_markdown_without_a_copier_and_says_what_is_missing() {
        let mut host = Rec::default().answer(
            "GET",
            ROUTE,
            200,
            r#"[{"id":"20","content":"<:a:1> and <a:b:2>"}]"#,
        );
        click(&mut host);
        assert_eq!(
            host.notes,
            [("Copy Emoji Markdown".into(), "<:a:1> <a:b:2>".into())]
        );

        let mut none = Rec::default().answer("GET", ROUTE, 200, r#"[{"id":"20","content":"hi"}]"#);
        click(&mut none);
        assert_eq!(none.notes[0].1, "No emojis in this message");

        let mut gone = Rec::default().answer("GET", ROUTE, 403, "{}");
        click(&mut gone);
        assert_eq!(gone.notes[0].1, "The message could not be loaded.");
    }

    #[test]
    fn the_setting_is_described_with_vencords_default() {
        let specs = crate::settings::specs(PLUGIN_ID);
        assert_eq!(specs[0].key, "copyUnicode");
        assert_eq!(specs[0].default, Val::Bool(true));
    }
}
