//! HideMedia: hide a message's attachments and embeds (Vencord: HideMedia, formerly
//! HideAttachments).
//!
//! Ported from Vencord `src/plugins/hideAttachments/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; authors Ven, c0nnorgg). Vencord adds a button to a message's
//! hover bar, shown when the message (or a message it forwards) has attachments, embeds, stickers
//! or components; it toggles the message's id in a stored set, and the client then draws the
//! message without its attachments, embeds and stickers, with "Media Hidden" in place of its
//! components.
//!
//! Here (task P.51) the button is an entry of the message menu, "Hide or Show Media". It asks
//! Discord for the message, flips its id in the plugin's store (`hidden`, kept across restarts,
//! at most [`MAX_HIDDEN`] ids: past that the id hidden longest ago is shown again),
//! and sends the client the message again as a `MESSAGE_UPDATE` that only it sees: without its
//! media when hidden, as Discord has it when shown. Every message the client is sent after that
//! (`MESSAGE_CREATE`, `MESSAGE_UPDATE`, the history pages of `GET /channels/{id}/messages`) comes
//! without the media of a hidden id, the forwarded messages in it too. The "Media Hidden" label
//! is not drawn: Phoenix's row has no hook for it yet, and adding it to the text would be saved
//! with an edit of the message.

use crate::state::{dispatch_data_mut, is_one_of};
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Plugin, UiEvent, Val, Verdict,
};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;

const PLUGIN_ID: &str = "hide_media";
/// The message menu entry (Vencord's hover button).
const MENU_TOGGLE: &str = "hide_media";
/// The store's key: the hidden message ids, as strings, in the order they were hidden.
const KEY: &str = "hidden";
/// The most ids kept hidden; hiding one more shows the one hidden longest ago again.
pub const MAX_HIDDEN: usize = 1000;
/// What a message's media is: the fields that are emptied.
const MEDIA: [&str; 4] = ["attachments", "embeds", "sticker_items", "components"];

fn has_items(message: &Val, key: &str) -> bool {
    !message.get(key).map(Val::as_list).unwrap_or(&[]).is_empty()
}

/// Whether `message` has media of its own (Vencord's `hasMedia`).
fn has_own_media(message: &Val) -> bool {
    MEDIA.iter().any(|k| has_items(message, k))
}

/// Whether `message`, or a message it forwards, has media (Vencord's test for the button).
pub fn has_media(message: &Val) -> bool {
    has_own_media(message)
        || message
            .get("message_snapshots")
            .map(Val::as_list)
            .unwrap_or(&[])
            .iter()
            .any(|s| s.get("message").is_some_and(has_own_media))
}

fn empty(message: &mut Val) -> bool {
    let mut changed = false;
    for key in MEDIA {
        if has_items(message, key) {
            message.set(key, Val::List(Vec::new()));
            changed = true;
        }
    }
    changed
}

/// `message` without its media and the media of what it forwards; whether anything went.
pub fn strip(message: &mut Val) -> bool {
    let mut changed = empty(message);
    if let Some(snapshots) = message
        .get_mut("message_snapshots")
        .and_then(Val::as_list_mut)
    {
        for s in snapshots {
            if let Some(m) = s.get_mut("message") {
                changed |= empty(m);
            }
        }
    }
    changed
}

fn is_history(method: &str, route: &str) -> bool {
    method == "GET"
        && route.starts_with("/channels/")
        && route
            .split('?')
            .next()
            .is_some_and(|p| p.ends_with("/messages"))
}

pub struct HideMedia {
    manifest: Manifest,
    /// The hidden ids, read from the store at the first need.
    hidden: Mutex<Option<Hidden>>,
}

/// The hidden ids: a set to look them up, and the order they were hidden in.
#[derive(Default)]
struct Hidden {
    set: BTreeSet<u64>,
    order: VecDeque<u64>,
}

impl Hidden {
    fn load(stored: Option<Val>) -> Hidden {
        let mut h = Hidden::default();
        for id in stored
            .map(|v| {
                v.as_list()
                    .iter()
                    .filter_map(Val::snowflake)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
        {
            h.insert(id);
        }
        h
    }

    fn contains(&self, id: u64) -> bool {
        self.set.contains(&id)
    }

    /// Hides `id`; past [`MAX_HIDDEN`] the oldest ids are shown again.
    fn insert(&mut self, id: u64) {
        if self.set.insert(id) {
            self.order.push_back(id);
        }
        while self.order.len() > MAX_HIDDEN {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
    }

    /// Shows `id` again; whether it was hidden.
    fn remove(&mut self, id: u64) -> bool {
        if !self.set.remove(&id) {
            return false;
        }
        self.order.retain(|&i| i != id);
        true
    }

    fn stored(&self) -> Val {
        Val::List(self.order.iter().map(|i| Val::Str(i.to_string())).collect())
    }
}

impl HideMedia {
    pub fn new() -> HideMedia {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "HideMedia",
            env!("CARGO_PKG_VERSION"),
            "Hide attachments and embeds for individual messages via hover button",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Ven".into(), "c0nnorgg".into()];
        m.vencord = Some("HideMedia".into());
        m.menu = vec![
            MenuEntry::new(MENU_TOGGLE, "menu-hide-media")
                .with_icon("EyeSlash")
                .when(MenuWhen::HasMedia),
        ];
        HideMedia {
            manifest: m,
            hidden: Mutex::new(None),
        }
    }

    /// The hidden ids, loaded from the store once.
    fn with_hidden<R>(&self, host: &dyn Host, f: impl FnOnce(&mut Hidden) -> R) -> R {
        let mut hidden = self.hidden.lock().unwrap_or_else(|e| e.into_inner());
        let set = hidden.get_or_insert_with(|| Hidden::load(host.kv_get(KEY)));
        f(set)
    }

    fn is_hidden(&self, host: &dyn Host, id: u64) -> bool {
        self.with_hidden(host, |s| s.contains(id))
    }

    /// Strips `message` when its id is hidden.
    fn apply(&self, host: &dyn Host, message: &mut Val) -> bool {
        match message.id_at(&["id"]) {
            Some(id) if self.is_hidden(host, id) => strip(message),
            _ => false,
        }
    }

    fn toggle(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let title = host.t("menu-hide-media", &[]);
        let Some(mut message) = fetch(host, channel, id) else {
            let body = host.t("hide-media-no-message", &[]);
            host.notify(&title, &body);
            return;
        };
        // Checked before the store is touched: hiding a message without media must not evict
        // the oldest id from a full store.
        let media = has_media(&message);
        let hidden = self.with_hidden(host, |s| {
            if s.remove(id) {
                Some(false)
            } else if media {
                s.insert(id);
                Some(true)
            } else {
                None
            }
        });
        let Some(hidden) = hidden else {
            // Nothing to hide (Vencord shows no button): the store is left as it was.
            let body = host.t("hide-media-no-media", &[]);
            host.notify(&title, &body);
            return;
        };
        let ids = self.with_hidden(host, |s| s.stored());
        host.kv_set(KEY, ids);
        if hidden {
            strip(&mut message);
        }
        if message.get("guild_id").is_none()
            && let Some(guild) = host.channel_guild(channel)
        {
            message.set("guild_id", Val::Str(guild.to_string()));
        }
        host.emit_dispatch(Val::Map(vec![
            (Val::Str("op".into()), Val::Int(0)),
            (Val::Str("t".into()), Val::Str("MESSAGE_UPDATE".into())),
            (Val::Str("d".into()), message),
        ]));
    }
}

/// The message `id` in `channel`, from Discord.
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

impl Default for HideMedia {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for HideMedia {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, &["MESSAGE_CREATE", "MESSAGE_UPDATE"]),
            EventKind::RestResponse { method, route } => is_history(method, route),
            EventKind::Ui { name } => *name == "menu_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let changed = match event {
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_TOGGLE,
                channel_id,
                message_id,
            }) => {
                self.toggle(host, channel_id, message_id);
                false
            }
            Event::Dispatch { payload, .. } => self.apply(host, dispatch_data_mut(payload)),
            Event::RestResponse {
                status: 200..=299,
                body,
                ..
            } => {
                let mut changed = false;
                if let Some(list) = body.as_list_mut() {
                    for m in list {
                        changed |= self.apply(host, m);
                    }
                }
                changed
            }
            _ => false,
        };
        if changed {
            Verdict::Changed
        } else {
            Verdict::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const CHANNEL: u64 = 10;
    const ID: u64 = 20;
    const WITH_MEDIA: &str = r#"{"id":"20","channel_id":"10","content":"look",
        "attachments":[{"id":"1","filename":"a.png"}],"embeds":[{"type":"image"}],
        "sticker_items":[],"components":[]}"#;

    fn host_with(message: &str) -> Rec {
        let mut host = Rec::default();
        let mut ok = HostResponse::new(200);
        ok.body = Some(j(&format!("[{message}]")));
        host.rest_answers.insert(
            format!("GET /channels/{CHANNEL}/messages?limit=1&around={ID}"),
            ok,
        );
        host.channel_guilds.insert(CHANNEL, 5);
        host
    }

    fn click(p: &HideMedia, host: &mut Rec) {
        p.on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_TOGGLE,
                channel_id: CHANNEL,
                message_id: ID,
            }),
        );
    }

    fn update(host: &Rec, n: usize) -> &Val {
        let frame = &host.dispatched[n];
        assert_eq!(frame.str_at(&["t"]), Some("MESSAGE_UPDATE"));
        frame.get("d").unwrap()
    }

    #[test]
    fn media_is_found_in_the_message_and_in_what_it_forwards() {
        assert!(has_media(&j(WITH_MEDIA)));
        assert!(!has_media(&j(r#"{"id":"1","content":"hi","embeds":[]}"#)));
        let mut forward = j(
            r#"{"id":"2","message_snapshots":[{"message":{"content":"","sticker_items":[{"id":"9"}]}}]}"#,
        );
        assert!(has_media(&forward));
        assert!(strip(&mut forward));
        assert!(!has_media(&forward));
        assert!(!strip(&mut forward));
    }

    #[test]
    fn the_entry_hides_then_shows_and_the_store_keeps_it() {
        let p = HideMedia::new();
        assert_eq!(p.manifest().menu[0].id, MENU_TOGGLE);
        let mut host = host_with(WITH_MEDIA);
        click(&p, &mut host);
        let hidden = update(&host, 0);
        assert_eq!(hidden.get("attachments").unwrap().as_list().len(), 0);
        assert_eq!(hidden.get("embeds").unwrap().as_list().len(), 0);
        assert_eq!(hidden.str_at(&["content"]), Some("look"));
        assert_eq!(hidden.str_at(&["guild_id"]), Some("5"));
        assert_eq!(host.kv.get(KEY), Some(&j(r#"["20"]"#)));

        // A new instance (a restart) reads the store; the history comes without the media.
        let q = HideMedia::new();
        let mut page = j(&format!(
            r#"[{WITH_MEDIA},{{"id":"21","attachments":[{{"id":"2"}}]}}]"#
        ));
        let v = q.on_event(
            &mut host,
            Event::RestResponse {
                method: "GET",
                route: "/channels/10/messages",
                status: 200,
                body: &mut page,
            },
        );
        assert_eq!(v, Verdict::Changed);
        assert!(!has_media(&page.as_list()[0]));
        assert!(has_media(&page.as_list()[1]));

        click(&q, &mut host);
        let shown = update(&host, 1);
        assert_eq!(shown.get("attachments").unwrap().as_list().len(), 1);
        assert_eq!(host.kv.get(KEY), Some(&j("[]")));
    }

    #[test]
    fn gateway_messages_of_a_hidden_id_lose_their_media() {
        let p = HideMedia::new();
        let mut host = host_with(WITH_MEDIA);
        click(&p, &mut host);
        let mut payload = j(&format!(
            r#"{{"op":0,"t":"MESSAGE_UPDATE","d":{WITH_MEDIA}}}"#
        ));
        let mut extra = Vec::new();
        let v = p.on_event(
            &mut host,
            Event::Dispatch {
                name: "MESSAGE_UPDATE",
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        assert_eq!(v, Verdict::Changed);
        assert!(!has_media(payload.get("d").unwrap()));
        let mut other = j(r#"{"op":0,"t":"MESSAGE_CREATE","d":{"id":"99","embeds":[{}]}}"#);
        let v = p.on_event(
            &mut host,
            Event::Dispatch {
                name: "MESSAGE_CREATE",
                payload: &mut other,
                extra: &mut extra,
            },
        );
        assert_eq!(v, Verdict::Pass);
    }

    #[test]
    fn the_store_keeps_at_most_max_hidden_ids_and_drops_the_oldest() {
        let mut h = Hidden::load(Some(j(r#"["7","3","7"]"#)));
        assert_eq!(h.stored(), j(r#"["7","3"]"#));
        for id in 100..100 + MAX_HIDDEN as u64 {
            h.insert(id);
        }
        assert_eq!(h.set.len(), MAX_HIDDEN);
        assert_eq!(h.order.len(), MAX_HIDDEN);
        assert!(!h.contains(7) && !h.contains(3));
        assert!(h.contains(100) && h.contains(99 + MAX_HIDDEN as u64));
        assert!(h.remove(100));
        assert!(!h.remove(100));
        h.insert(5);
        assert_eq!(h.order.back(), Some(&5));
        assert_eq!(h.set.len(), MAX_HIDDEN);
    }

    #[test]
    fn a_message_without_media_leaves_a_full_store_as_it_was() {
        let p = HideMedia::new();
        let mut host = host_with(r#"{"id":"20","content":"text"}"#);
        let full: Vec<Val> = (1000..1000 + MAX_HIDDEN as u64)
            .map(|i| Val::Str(i.to_string()))
            .collect();
        host.kv.insert(KEY.into(), Val::List(full));
        click(&p, &mut host);
        assert_eq!(host.notes[0].1, "This message has no media to hide.");
        p.with_hidden(&host, |s| {
            assert_eq!(s.set.len(), MAX_HIDDEN);
            assert!(s.contains(1000) && !s.contains(ID));
        });
    }

    #[test]
    fn a_message_without_media_or_one_not_found_is_said() {
        let p = HideMedia::new();
        let mut host = host_with(r#"{"id":"20","content":"text"}"#);
        click(&p, &mut host);
        assert!(host.dispatched.is_empty());
        assert_eq!(host.notes[0].1, "This message has no media to hide.");
        assert_eq!(host.kv.get(KEY), None);
        let mut missing = Rec::default();
        click(&p, &mut missing);
        assert_eq!(missing.notes[0].1, "The message could not be loaded.");
    }
}
