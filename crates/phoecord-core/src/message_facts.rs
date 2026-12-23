//! What PhoeCord knows about each message it saw, kept to decide which plugin entries a message's
//! context menu draws ([`MenuWhen`](crate::MenuWhen)).
//!
//! The transport feeds [`shared`] from the gateway (`MESSAGE_CREATE`, `MESSAGE_UPDATE`,
//! `MESSAGE_DELETE`) and from the history, pins and search results the client loads. Each message
//! is reduced to a few flags ([`facts_of`]) so the store stays small and a menu is decided with one
//! lookup, never a wait. On the proxy transport the proxy pushes the ids that have each flag to the
//! loader, which decides from its own copy (`phoecord_plugins::menu_gate`).

use crate::{MenuWhen, Val};
use std::collections::{HashMap, VecDeque};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

/// The flags of a message, one bit each.
pub mod bit {
    /// The message was written by the signed-in user (with several accounts in the client: by the
    /// one that has the channel open).
    pub const OWN: u16 = 1 << 0;
    /// It has attachments.
    pub const ATTACHMENTS: u16 = 1 << 1;
    /// It has an image (an attachment, or an embed's picture or GIF).
    pub const IMAGES: u16 = 1 << 2;
    /// It has a video (an attachment, or an embed that plays one).
    pub const VIDEOS: u16 = 1 << 3;
    /// It has a text file attachment.
    pub const TEXT_FILES: u16 = 1 << 4;
    /// It has a custom emoji (text, reactions, or a forwarded message's text).
    pub const EMOJI: u16 = 1 << 5;
    /// It has attachments, embeds, stickers or components (or a forwarded message does).
    pub const MEDIA: u16 = 1 << 6;
    /// It has a PDF attachment.
    pub const PDFS: u16 = 1 << 7;
}

/// Every flag, in the order of their bits.
pub const ALL_BITS: [u16; 8] = [
    bit::OWN,
    bit::ATTACHMENTS,
    bit::IMAGES,
    bit::VIDEOS,
    bit::TEXT_FILES,
    bit::EMOJI,
    bit::MEDIA,
    bit::PDFS,
];

/// The flag a condition tests; `None` for [`MenuWhen::Always`] (and a condition a newer version
/// adds, which no flag decides yet).
pub fn bit_of(when: MenuWhen) -> Option<u16> {
    Some(match when {
        MenuWhen::OwnMessage => bit::OWN,
        MenuWhen::HasAttachments => bit::ATTACHMENTS,
        MenuWhen::HasImages => bit::IMAGES,
        MenuWhen::HasVideos => bit::VIDEOS,
        MenuWhen::HasTextFiles => bit::TEXT_FILES,
        MenuWhen::HasCustomEmoji => bit::EMOJI,
        MenuWhen::HasMedia => bit::MEDIA,
        MenuWhen::HasPdfs => bit::PDFS,
        _ => return None,
    })
}

/// The most messages kept; the oldest seen go first.
pub const KEPT: usize = 20_000;

const IMAGE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "avif", "apng"];
const VIDEO_EXTENSIONS: [&str; 4] = ["mp4", "webm", "mov", "m4v"];
/// Types that are text without starting with `text/` (as CopyFileContents reads them).
const TEXT_TYPES: [&str; 6] = [
    "application/json",
    "application/xml",
    "application/javascript",
    "application/x-sh",
    "application/toml",
    "application/yaml",
];
/// Extensions read as text when an attachment has no useful type (as CopyFileContents reads them).
const TEXT_EXTENSIONS: [&str; 28] = [
    "txt", "md", "log", "json", "xml", "yaml", "yml", "toml", "ini", "cfg", "csv", "tsv", "js",
    "ts", "jsx", "tsx", "py", "rs", "c", "h", "cpp", "cs", "java", "go", "lua", "sh", "css",
    "html",
];

fn items<'a>(v: &'a Val, key: &str) -> &'a [Val] {
    v.get(key).map(Val::as_list).unwrap_or(&[])
}

fn extension(name: &str) -> String {
    let name = name.split(['?', '#']).next().unwrap_or("");
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn type_of(a: &Val) -> String {
    a.str_at(&["content_type"])
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase()
}

/// Whether an attachment is a PDF: by its type, else (no type, or a generic one) by its name.
pub fn is_pdf(attachment: &Val) -> bool {
    match type_of(attachment).as_str() {
        "application/pdf" | "application/x-pdf" => true,
        "" | "application/octet-stream" => {
            extension(attachment.str_at(&["filename"]).unwrap_or("")) == "pdf"
        }
        _ => false,
    }
}

/// Whether `text` holds a custom emoji, `<:name:id>` or `<a:name:id>`.
pub fn has_custom_emoji(text: &str) -> bool {
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        let body = rest.strip_prefix("a:").or_else(|| rest.strip_prefix(':'));
        let Some(body) = body else { continue };
        let Some(close) = body.find('>') else { break };
        if let Some((name, id)) = body[..close].split_once(':')
            && !name.is_empty()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn has_own_media(m: &Val) -> bool {
    ["attachments", "embeds", "sticker_items", "components"]
        .iter()
        .any(|k| !items(m, k).is_empty())
}

/// The flags of `message` (a message object of Discord's API or gateway); `me` is the signed-in
/// user, for [`bit::OWN`].
pub fn facts_of(message: &Val, me: Option<u64>) -> u16 {
    let mut f = 0;
    if me.is_some() && message.id_at(&["author", "id"]) == me {
        f |= bit::OWN;
    }
    let attachments = items(message, "attachments");
    if !attachments.is_empty() {
        f |= bit::ATTACHMENTS;
    }
    for a in attachments {
        let kind = type_of(a);
        let ext = extension(a.str_at(&["filename"]).unwrap_or(""));
        if kind.starts_with("image/") || IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            f |= bit::IMAGES;
        }
        if kind.starts_with("video/") || VIDEO_EXTENSIONS.contains(&ext.as_str()) {
            f |= bit::VIDEOS;
        }
        if kind.starts_with("text/")
            || TEXT_TYPES.contains(&kind.as_str())
            || TEXT_EXTENSIONS.contains(&ext.as_str())
        {
            f |= bit::TEXT_FILES;
        }
        if is_pdf(a) {
            f |= bit::PDFS;
        }
    }
    for e in items(message, "embeds") {
        if matches!(e.str_at(&["type"]), Some("image" | "gifv"))
            || e.at(&["image", "url"]).is_some()
            || e.at(&["thumbnail", "url"]).is_some()
        {
            f |= bit::IMAGES;
        }
        if e.at(&["video", "proxy_url"]).is_some() {
            f |= bit::VIDEOS;
        }
    }
    let snapshots = items(message, "message_snapshots");
    let text_has_emoji = |m: &Val| m.str_at(&["content"]).is_some_and(has_custom_emoji);
    if text_has_emoji(message)
        || items(message, "reactions")
            .iter()
            .any(|r| r.id_at(&["emoji", "id"]).is_some())
        || snapshots
            .iter()
            .any(|s| s.get("message").is_some_and(text_has_emoji))
    {
        f |= bit::EMOJI;
    }
    if has_own_media(message)
        || snapshots
            .iter()
            .any(|s| s.get("message").is_some_and(has_own_media))
    {
        f |= bit::MEDIA;
    }
    f
}

/// What is kept of one message.
#[derive(Clone, Copy, Default)]
struct Seen {
    flags: u16,
    /// Who wrote it and where, `0` until told: what decides [`bit::OWN`] when another account of
    /// the client opens the channel.
    author: u64,
    channel: u64,
}

impl Seen {
    fn decide_own(&mut self, viewers: &HashMap<u64, u64>) {
        if let Some(viewer) = viewers.get(&self.channel)
            && self.author != 0
        {
            self.flags &= !bit::OWN;
            if self.author == *viewer {
                self.flags |= bit::OWN;
            }
        }
    }
}

#[derive(Default)]
struct Inner {
    seen: HashMap<u64, Seen>,
    /// The account that last opened each channel.
    viewers: HashMap<u64, u64>,
    /// The ids, the oldest first.
    order: VecDeque<u64>,
}

/// The flags of the messages seen. See the module docs.
#[derive(Default)]
pub struct MessageFacts {
    inner: Mutex<Inner>,
}

impl MessageFacts {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes one message object: a whole one (it has an `author`, as a created message or a
    /// message of a history page does) replaces what was kept; a partial update (an embed filled
    /// in, a reaction) only adds the flags it shows. `me` is the account the message was told to;
    /// in a channel an account opened ([`MessageFacts::viewed`]) that one decides [`bit::OWN`].
    /// Whether anything changed.
    pub fn see(&self, message: &Val, me: Option<u64>) -> bool {
        let Some(id) = message.id_at(&["id"]) else {
            return false;
        };
        let now = facts_of(message, me);
        let whole = message.get("author").is_some();
        let changed = {
            let mut guard = self.lock();
            let g = &mut *guard;
            let old = g.seen.get(&id).copied();
            let mut next = old.unwrap_or_default();
            next.flags = if whole { now } else { next.flags | now };
            next.author = message.id_at(&["author", "id"]).unwrap_or(next.author);
            next.channel = message.id_at(&["channel_id"]).unwrap_or(next.channel);
            next.decide_own(&g.viewers);
            g.seen.insert(id, next);
            if old.is_none() {
                g.order.push_back(id);
                while g.order.len() > KEPT {
                    if let Some(old) = g.order.pop_front() {
                        g.seen.remove(&old);
                    }
                }
            }
            old.is_none_or(|old| old.flags != next.flags)
        };
        if changed {
            changed_now();
        }
        changed
    }

    /// `account` opened `channel`: its messages are now [`bit::OWN`] by that account, whichever
    /// account's connection told of them.
    pub fn viewed(&self, channel: u64, account: u64) {
        let changed = {
            let mut guard = self.lock();
            let g = &mut *guard;
            if g.viewers.insert(channel, account) == Some(account) {
                return;
            }
            let mut changed = false;
            for seen in g.seen.values_mut().filter(|s| s.channel == channel) {
                let old = seen.flags;
                seen.decide_own(&g.viewers);
                changed |= seen.flags != old;
            }
            changed
        };
        if changed {
            changed_now();
        }
    }

    /// Takes each message of `list` ([`MessageFacts::see`]).
    pub fn see_all(&self, list: &[Val], me: Option<u64>) {
        for m in list {
            self.see(m, me);
        }
    }

    /// Forgets message `id`.
    pub fn remove(&self, id: u64) {
        let had = {
            let mut g = self.lock();
            let had = g.seen.remove(&id).is_some();
            if had {
                g.order.retain(|i| *i != id);
            }
            had
        };
        if had {
            changed_now();
        }
    }

    /// Whether message `id` was seen and has every flag of `mask`.
    pub fn has(&self, id: u64, mask: u16) -> bool {
        self.flags(id).is_some_and(|f| f & mask == mask)
    }

    /// The flags of message `id`, `None` when it was not seen.
    pub fn flags(&self, id: u64) -> Option<u16> {
        self.lock().seen.get(&id).map(|s| s.flags)
    }

    /// The ids of the messages with flag `mask`, oldest first.
    pub fn ids(&self, mask: u16) -> Vec<u64> {
        let g = self.lock();
        g.order
            .iter()
            .copied()
            .filter(|id| g.seen.get(id).is_some_and(|s| s.flags & mask == mask))
            .collect()
    }
}

/// The store of this process: the engine feeds it, and the menu gate reads it.
pub fn shared() -> &'static MessageFacts {
    static SHARED: OnceLock<MessageFacts> = OnceLock::new();
    SHARED.get_or_init(MessageFacts::default)
}

/// Takes what a server → client payload says about messages: a created or updated message, a
/// deletion (one or a bulk). `d` is the payload's data.
pub fn see_dispatch(name: &str, d: &Val, me: Option<u64>) {
    match name {
        "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
            shared().see(d, me);
        }
        "MESSAGE_DELETE" => {
            if let Some(id) = d.id_at(&["id"]) {
                shared().remove(id);
            }
        }
        "MESSAGE_DELETE_BULK" => {
            for id in items(d, "ids").iter().filter_map(Val::snowflake) {
                shared().remove(id);
            }
        }
        _ => {}
    }
}

/// Whether a `GET` answer of `route` (no query) carries messages [`see_response`] reads: a
/// channel's history or one message, its pins (`/pins`, `/messages/pins`), and the search results
/// of a channel (`/messages/search`) or a server.
pub fn is_message_route(route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    matches!(
        seg.as_slice(),
        ["channels", _, "messages"]
            | ["channels", _, "messages", _]
            | ["channels", _, "pins"]
            | ["guilds", _, "messages", "search"]
    )
}

/// Takes the messages in the body of a `GET` answer of `route` ([`is_message_route`]): a list, one
/// message, the `items` of the pins (each with its `message`), or the `messages` groups of a
/// search.
pub fn see_response(route: &str, body: &Val, me: Option<u64>) {
    if !is_message_route(route) {
        return;
    }
    let store = shared();
    match body {
        Val::List(list) => store.see_all(list, me),
        Val::Map(_) => {
            if body.id_at(&["id"]).is_some() {
                store.see(body, me);
            }
            for item in items(body, "items") {
                if let Some(m) = item.get("message") {
                    store.see(m, me);
                }
            }
            for group in items(body, "messages") {
                match group {
                    Val::List(list) => store.see_all(list, me),
                    one => {
                        store.see(one, me);
                    }
                }
            }
        }
        _ => {}
    }
}

/// How many times the store changed, and who waits for the next change.
static GENERATION: Mutex<u64> = Mutex::new(0);
static CHANGED: Condvar = Condvar::new();

/// Says that a set the menu gate decides from may have changed (the proxy pushes the difference to
/// the loader).
pub fn changed_now() {
    let mut n = GENERATION.lock().unwrap_or_else(PoisonError::into_inner);
    *n = n.wrapping_add(1);
    CHANGED.notify_all();
}

/// The number of changes so far.
pub fn generation() -> u64 {
    *GENERATION.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Waits up to `limit` for a change after generation `seen`; returns the generation then.
pub fn wait_changed(seen: u64, limit: Duration) -> u64 {
    let n = GENERATION.lock().unwrap_or_else(PoisonError::into_inner);
    let (n, _) = CHANGED
        .wait_timeout_while(n, limit, |n| *n == seen)
        .unwrap_or_else(PoisonError::into_inner);
    *n
}

fn known_accounts() -> std::sync::MutexGuard<'static, std::collections::BTreeSet<u64>> {
    use std::collections::BTreeSet;
    use std::sync::{Mutex, PoisonError};
    static OWN: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
    OWN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Says that `id` is one of this client's accounts (the transport, as it learns them): a user menu
/// entry may be for your own accounts only.
pub fn note_account(id: u64) {
    let new = known_accounts().insert(id);
    if new {
        changed_now();
    }
}

/// This client's accounts so far.
pub fn accounts() -> Vec<u64> {
    known_accounts().iter().copied().collect()
}

pub fn is_account(id: u64) -> bool {
    known_accounts().contains(&id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j(s: &str) -> Val {
        Val::from_json(serde_json::from_str(s).unwrap())
    }

    #[test]
    fn a_text_only_message_has_no_flags() {
        let m = j(r#"{"id":"1","author":{"id":"9"},"content":"hello <@5> :smile:"}"#);
        assert_eq!(facts_of(&m, Some(1)), 0);
    }

    #[test]
    fn own_messages_are_the_signed_in_users() {
        let m = j(r#"{"id":"1","author":{"id":"9"},"content":"x"}"#);
        assert_eq!(facts_of(&m, Some(9)), bit::OWN);
        assert_eq!(facts_of(&m, Some(8)), 0);
        // Without a known user, no message is yours.
        assert_eq!(facts_of(&m, None), 0);
    }

    #[test]
    fn attachments_say_what_they_are() {
        let m = j(r#"{"id":"1","attachments":[
                {"filename":"a.png","content_type":"image/png"},
                {"filename":"clip.mp4"},
                {"filename":"notes.txt","content_type":"text/plain; charset=utf-8"}]}"#);
        let f = facts_of(&m, None);
        for b in [
            bit::ATTACHMENTS,
            bit::IMAGES,
            bit::VIDEOS,
            bit::TEXT_FILES,
            bit::MEDIA,
        ] {
            assert!(f & b != 0, "{b:#b} in {f:#b}");
        }
        let zip = j(
            r#"{"id":"2","attachments":[{"filename":"a.zip","content_type":"application/zip"}]}"#,
        );
        assert_eq!(facts_of(&zip, None), bit::ATTACHMENTS | bit::MEDIA);
    }

    #[test]
    fn embeds_give_images_and_videos() {
        let link = j(r#"{"id":"1","embeds":[{"type":"link","url":"https://x"}]}"#);
        assert_eq!(facts_of(&link, None), bit::MEDIA);
        let pic =
            j(r#"{"id":"1","embeds":[{"type":"rich","thumbnail":{"url":"https://x/a.png"}}]}"#);
        assert_eq!(facts_of(&pic, None), bit::IMAGES | bit::MEDIA);
        let gif = j(
            r#"{"id":"1","embeds":[{"type":"gifv","url":"https://tenor.com/x","video":{"proxy_url":"https://m/x.mp4"}}]}"#,
        );
        assert_eq!(facts_of(&gif, None), bit::IMAGES | bit::VIDEOS | bit::MEDIA);
    }

    #[test]
    fn custom_emoji_are_found_in_text_reactions_and_forwards() {
        assert!(has_custom_emoji("hi <:wave:123> there"));
        assert!(has_custom_emoji("<a:party_1:5>"));
        assert!(!has_custom_emoji(
            "<:bad name:3> <:c:x> <@123> <t:1700000000:R> :smile:"
        ));
        assert!(!has_custom_emoji("<:a:"));
        assert!(has_custom_emoji("<a <:ok:1>"));
        let text = j(r#"{"id":"1","content":"<:a:1>"}"#);
        assert_eq!(facts_of(&text, None), bit::EMOJI);
        let react = j(r#"{"id":"1","reactions":[{"emoji":{"id":"7","name":"x"}}]}"#);
        assert_eq!(facts_of(&react, None), bit::EMOJI);
        let unicode = j(r#"{"id":"1","reactions":[{"emoji":{"id":null,"name":"👽"}}]}"#);
        assert_eq!(facts_of(&unicode, None), 0);
        let fwd = j(r#"{"id":"1","message_snapshots":[{"message":{"content":"<:f:9>"}}]}"#);
        assert_eq!(facts_of(&fwd, None), bit::EMOJI);
    }

    #[test]
    fn media_counts_stickers_components_and_forwards() {
        let sticker = j(r#"{"id":"1","sticker_items":[{"id":"5"}]}"#);
        assert_eq!(facts_of(&sticker, None), bit::MEDIA);
        let fwd =
            j(r#"{"id":"1","message_snapshots":[{"message":{"attachments":[{"filename":"a"}]}}]}"#);
        assert_eq!(facts_of(&fwd, None), bit::MEDIA);
    }

    #[test]
    fn a_whole_message_replaces_and_a_partial_update_only_adds() {
        let store = MessageFacts::default();
        let created = j(r#"{"id":"1","author":{"id":"9"},"content":"x"}"#);
        assert!(store.see(&created, Some(9)));
        assert_eq!(store.flags(1), Some(bit::OWN));
        // An embed filled in later: no author, only adds.
        let partial = j(r#"{"id":"1","embeds":[{"type":"image","url":"https://x/a.png"}]}"#);
        assert!(store.see(&partial, Some(9)));
        assert_eq!(store.flags(1), Some(bit::OWN | bit::IMAGES | bit::MEDIA));
        assert!(!store.see(&partial, Some(9)), "nothing new");
        // The whole message again, now without them.
        assert!(store.see(&created, Some(9)));
        assert_eq!(store.flags(1), Some(bit::OWN));
        // No id, nothing to keep.
        assert!(!store.see(&j(r#"{"content":"x"}"#), None));
    }

    #[test]
    fn the_store_answers_by_flag_and_forgets_deleted_messages() {
        let store = MessageFacts::default();
        store.see(
            &j(r#"{"id":"1","author":{"id":"2"},"attachments":[{"filename":"a.png"}]}"#),
            Some(2),
        );
        store.see(
            &j(r#"{"id":"3","author":{"id":"4"},"content":"hi"}"#),
            Some(2),
        );
        assert!(store.has(1, bit::OWN | bit::IMAGES));
        assert!(!store.has(3, bit::IMAGES));
        assert!(!store.has(99, bit::IMAGES), "never seen");
        assert_eq!(store.ids(bit::IMAGES), [1]);
        assert_eq!(store.ids(0), [1, 3]);
        store.remove(1);
        assert!(store.ids(bit::IMAGES).is_empty());
        assert_eq!(store.flags(1), None);
    }

    #[test]
    fn the_store_keeps_to_its_cap_dropping_the_oldest() {
        let store = MessageFacts::default();
        for id in 1..=(KEPT as u64 + 3) {
            store.see(
                &j(&format!(r#"{{"id":"{id}","author":{{"id":"1"}}}}"#)),
                None,
            );
        }
        assert_eq!(store.flags(1), None);
        assert_eq!(store.flags(3), None);
        assert_eq!(store.flags(4), Some(0));
        assert_eq!(store.ids(0).len(), KEPT);
    }

    #[test]
    fn gateway_payloads_feed_the_shared_store() {
        let id = 8_100_001u64;
        let created = j(&format!(
            r#"{{"id":"{id}","author":{{"id":"5"}},"attachments":[{{"filename":"a.gif"}}]}}"#
        ));
        see_dispatch("MESSAGE_CREATE", &created, Some(5));
        assert!(shared().has(id, bit::OWN | bit::IMAGES));
        see_dispatch(
            "MESSAGE_DELETE",
            &j(&format!(r#"{{"id":"{id}"}}"#)),
            Some(5),
        );
        assert_eq!(shared().flags(id), None);
        let (a, b) = (id + 1, id + 2);
        for m in [a, b] {
            see_dispatch(
                "MESSAGE_CREATE",
                &j(&format!(r#"{{"id":"{m}","author":{{"id":"5"}}}}"#)),
                None,
            );
        }
        see_dispatch(
            "MESSAGE_DELETE_BULK",
            &j(&format!(r#"{{"ids":["{a}","{b}"]}}"#)),
            None,
        );
        assert_eq!((shared().flags(a), shared().flags(b)), (None, None));
    }

    #[test]
    fn answers_of_history_pins_and_search_are_read() {
        assert!(is_message_route("/channels/1/messages"));
        assert!(is_message_route("/channels/1/messages/2"));
        assert!(is_message_route("/channels/1/pins"));
        assert!(is_message_route("/channels/1/messages/pins"));
        assert!(is_message_route("/guilds/1/messages/search"));
        assert!(!is_message_route("/channels/1/typing"));
        assert!(!is_message_route("/users/@me"));
        let (h, p, s) = (8_200_001u64, 8_200_002u64, 8_200_003u64);
        see_response(
            "/channels/1/messages",
            &j(&format!(
                r#"[{{"id":"{h}","author":{{"id":"1"}},"content":"<:e:2>"}}]"#
            )),
            None,
        );
        see_response(
            "/channels/1/messages/pins",
            &j(&format!(
                r#"{{"items":[{{"message":{{"id":"{p}","author":{{"id":"1"}}}}}}]}}"#
            )),
            None,
        );
        see_response(
            "/guilds/1/messages/search",
            &j(&format!(
                r#"{{"messages":[[{{"id":"{s}","author":{{"id":"1"}}}}]]}}"#
            )),
            None,
        );
        assert!(shared().has(h, bit::EMOJI));
        assert_eq!(shared().flags(p), Some(0));
        assert_eq!(shared().flags(s), Some(0));
        // Another route is ignored.
        see_response("/users/@me", &j(r#"[{"id":"8200009"}]"#), None);
        assert_eq!(shared().flags(8_200_009), None);
    }

    #[test]
    fn a_change_wakes_the_waiter() {
        let seen = generation();
        let waiter = std::thread::spawn(move || wait_changed(seen, Duration::from_secs(10)));
        std::thread::sleep(Duration::from_millis(20));
        changed_now();
        assert_ne!(waiter.join().unwrap(), seen);
    }

    #[test]
    fn every_condition_but_always_has_a_flag() {
        for w in MenuWhen::ALL {
            assert_eq!(bit_of(w).is_some(), w != MenuWhen::Always, "{w:?}");
        }
        for b in ALL_BITS {
            assert_eq!(b.count_ones(), 1);
        }
    }
}
