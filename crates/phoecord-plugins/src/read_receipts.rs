//! ReadReceipts: Instagram-style receipts under your own last message in a direct message (P.107,
//! GitHub issue #1184).
//!
//! Written for PhoeCord from the behaviour the issue and the README of the userplugin
//! ReadReceiptsVencord describe; that repository carries no license, so none of its code is used.
//!
//! Discord tells nobody whether another user read a message. "Seen" is therefore an estimate,
//! as in the reference: your last message in a 1:1 DM shows "Sent" until the other person shows
//! activity in that DM after it, then "Seen", with their avatar when `showAvatar` is on. What
//! counts as activity, seen by this client after your message:
//!
//! - they send a message there (`MESSAGE_CREATE`, also in history the client loads);
//! - they edit one of their messages there (`MESSAGE_UPDATE` with an `edited_timestamp`);
//! - they start typing there (`TYPING_START`);
//! - they react to a message there (`MESSAGE_REACTION_ADD`).
//!
//! Group DMs and server channels are left out (the issue asks for DMs only). Nothing is sent and
//! nothing is changed: the plugin only keeps notes ([`shared_receipts`]), which the message-row
//! hook in the same process reads to draw the line under the message (`ui::row_extras` in the
//! loader). It records state only, so it may run as the loader's observer behind a proxy.
//!
//! A DM is known by its type: `channel_type` on `MESSAGE_CREATE`, the channels of `READY`,
//! `CHANNEL_CREATE` / `CHANNEL_UPDATE` and the client's `GET /users/@me/channels`. A message
//! without a server whose channel type is not known yet counts as a DM; a known group DM never
//! does.

use crate::bounded::Bounded;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

pub const PLUGIN_ID: &str = "read_receipts";
/// Setting: show "Sent" before the recipient's activity (else nothing until "Seen").
pub const SHOW_SENT: &str = "showSent";
/// Setting: the recipient's avatar next to "Seen".
pub const SHOW_AVATAR: &str = "showAvatar";

/// Channel types of Discord's API.
const DM: i64 = 1;
const GROUP_DM: i64 = 3;

/// The most DMs, messages and users kept; the oldest go first.
const MAX_CHANNELS: usize = 2_000;
const MAX_USERS: usize = 5_000;
/// The most rows waiting to be drawn again.
const MAX_DIRTY: usize = 256;

/// What the row of one of your messages shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// "Seen" (else "Sent").
    pub seen: bool,
    /// The recipient and their avatar hash (`None`: the default avatar), when `showAvatar` is on
    /// and the message is seen.
    pub avatar: Option<(u64, Option<String>)>,
}

/// Your last message in one DM and who showed activity after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Note {
    message: u64,
    seen_by: Option<u64>,
}

struct Inner {
    /// DM and group DM channels with their type.
    types: Bounded<u64, i64>,
    /// Per DM, your last message there.
    last: Bounded<u64, Note>,
    /// Your noted messages, with their channel.
    channel_of: Bounded<u64, u64>,
    /// user -> avatar hash.
    avatars: Bounded<u64, Option<String>>,
    /// Messages whose receipt changed ([`Receipts::take_dirty`]).
    dirty: Vec<u64>,
    show_sent: bool,
    show_avatar: bool,
}

/// The plugin's notes, read by the loader's row hook.
pub struct Receipts {
    inner: Mutex<Inner>,
}

impl Default for Receipts {
    fn default() -> Self {
        Receipts {
            inner: Mutex::new(Inner {
                types: Bounded::new(MAX_CHANNELS),
                last: Bounded::new(MAX_CHANNELS),
                channel_of: Bounded::new(MAX_CHANNELS),
                avatars: Bounded::new(MAX_USERS),
                dirty: Vec::new(),
                show_sent: true,
                show_avatar: true,
            }),
        }
    }
}

impl Inner {
    fn learn_user(&mut self, user: &Val) {
        let Some(id) = user.id_at(&["id"]) else {
            return;
        };
        let hash = user
            .get("avatar")
            .and_then(Val::as_str)
            .filter(|h| crate::mention_avatars::is_hash(h))
            .map(str::to_owned);
        self.avatars.insert(id, hash);
    }

    fn learn_channel(&mut self, channel: &Val) {
        let (Some(id), Some(kind)) = (
            channel.id_at(&["id"]),
            channel.get("type").and_then(Val::as_i64),
        ) else {
            return;
        };
        if kind == DM || kind == GROUP_DM {
            self.types.insert(id, kind);
        }
        if kind != DM {
            self.forget_channel(id);
        }
        for user in channel.get("recipients").map(Val::as_list).unwrap_or(&[]) {
            self.learn_user(user);
        }
    }

    fn forget_channel(&mut self, channel: u64) {
        if let Some(note) = self.last.get(&channel).copied() {
            self.last.remove(&channel);
            self.channel_of.remove(&note.message);
            self.draw_again(note.message);
        }
    }

    fn draw_again(&mut self, message: u64) {
        if self.dirty.contains(&message) {
            return;
        }
        if self.dirty.len() == MAX_DIRTY {
            self.dirty.remove(0);
        }
        self.dirty.push(message);
    }

    /// Whether a message or event of `channel` (with `guild`, and the `channel_type` it carried)
    /// is in a 1:1 DM.
    fn is_dm(&self, channel: u64, guild: Option<u64>, kind: Option<i64>) -> bool {
        if guild.is_some() {
            return false;
        }
        match kind.or_else(|| self.types.get(&channel).copied()) {
            Some(kind) => kind == DM,
            None => true,
        }
    }

    /// Your message `message` in DM `channel`: the newest one becomes the noted one.
    fn sent(&mut self, channel: u64, message: u64) {
        if self
            .last
            .get(&channel)
            .is_some_and(|n| n.message >= message)
        {
            return;
        }
        self.forget_channel(channel);
        self.last.insert(
            channel,
            Note {
                message,
                seen_by: None,
            },
        );
        self.channel_of.insert(message, channel);
        self.draw_again(message);
    }

    /// `user` showed activity in DM `channel`; `after` is the id of their message, when the
    /// activity is one, so a message older than yours does not count.
    fn active(&mut self, channel: u64, user: u64, after: Option<u64>) {
        let Some(note) = self.last.get(&channel).copied() else {
            return;
        };
        if after.is_some_and(|id| id < note.message) || note.seen_by == Some(user) {
            return;
        }
        self.draw_again(note.message);
        self.last.insert(
            channel,
            Note {
                seen_by: Some(user),
                ..note
            },
        );
    }

    fn deleted(&mut self, channel: u64, message: u64) {
        if self
            .last
            .get(&channel)
            .is_some_and(|n| n.message == message)
        {
            self.forget_channel(channel);
        }
    }
}

impl Receipts {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the row of message `id` shows: only your last message in a DM has a receipt, and
    /// "Sent" only with `showSent`.
    pub fn of_message(&self, id: u64) -> Option<Receipt> {
        let inner = self.lock();
        let channel = *inner.channel_of.get(&id)?;
        let note = inner.last.get(&channel).filter(|n| n.message == id)?;
        match note.seen_by {
            Some(user) => Some(Receipt {
                seen: true,
                avatar: inner
                    .show_avatar
                    .then(|| (user, inner.avatars.get(&user).cloned().flatten())),
            }),
            None => inner.show_sent.then_some(Receipt {
                seen: false,
                avatar: None,
            }),
        }
    }

    /// The messages whose receipt changed since the last call: a row on screen is drawn again
    /// only when the client is asked to.
    pub fn take_dirty(&self) -> Vec<u64> {
        std::mem::take(&mut self.lock().dirty)
    }

    fn set_options(&self, show_sent: bool, show_avatar: bool) {
        let mut inner = self.lock();
        inner.show_sent = show_sent;
        inner.show_avatar = show_avatar;
    }
}

/// The notes of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_receipts() -> Arc<Receipts> {
    static SHARED: OnceLock<Arc<Receipts>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// The dispatches the plugin reads.
const EVENTS: &[&str] = &[
    "READY",
    "CHANNEL_CREATE",
    "CHANNEL_UPDATE",
    "CHANNEL_DELETE",
    "MESSAGE_CREATE",
    "MESSAGE_UPDATE",
    "MESSAGE_DELETE",
    "TYPING_START",
    "MESSAGE_REACTION_ADD",
];

/// The REST answers the plugin reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// `GET /channels/{id}/messages`: the history the client loads.
    History(u64),
    /// `GET /users/@me/channels`: the DM list.
    Channels,
}

fn route_of(method: &str, route: &str) -> Option<Route> {
    if method != "GET" {
        return None;
    }
    let path = route.split('?').next().unwrap_or_default();
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["channels", channel, "messages"] => channel.parse().ok().map(Route::History),
        ["users", "@me", "channels"] => Some(Route::Channels),
        _ => None,
    }
}

fn bool_setting(host: &dyn Host, key: &str) -> bool {
    host.setting(key).and_then(|v| v.as_bool()).unwrap_or(true)
}

pub struct ReadReceipts {
    manifest: Manifest,
    receipts: Arc<Receipts>,
}

impl ReadReceipts {
    pub fn new() -> ReadReceipts {
        ReadReceipts::with_store(Arc::default())
    }

    /// A plugin that writes its notes to `receipts`.
    pub fn with_store(receipts: Arc<Receipts>) -> ReadReceipts {
        let mut manifest = Manifest::new(
            PLUGIN_ID,
            "ReadReceipts",
            env!("CARGO_PKG_VERSION"),
            "Shows Sent and Seen under your last message in a DM, estimated from the other person's activity",
        );
        manifest.authors = vec!["ibryew".into()];
        manifest.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        ReadReceipts { manifest, receipts }
    }

    fn mine(host: &dyn Host, me: Option<u64>, user: u64) -> bool {
        me == Some(user) || host.self_ids().contains(&user)
    }

    fn message(&self, host: &dyn Host, d: &Val, created: bool) {
        let (Some(id), Some(channel)) = (d.id_at(&["id"]), d.id_at(&["channel_id"])) else {
            return;
        };
        let Some(author) = d.at(&["author"]) else {
            return;
        };
        let Some(author_id) = author.id_at(&["id"]) else {
            return;
        };
        let me = host.self_id();
        let mut inner = self.receipts.lock();
        let kind = d.get("channel_type").and_then(Val::as_i64);
        if let Some(kind) = kind.filter(|k| *k == DM || *k == GROUP_DM) {
            inner.types.insert(channel, kind);
        }
        if !inner.is_dm(channel, d.id_at(&["guild_id"]), kind) {
            return;
        }
        let edited = d
            .get("edited_timestamp")
            .is_some_and(|t| t.as_str().is_some());
        if Self::mine(host, me, author_id) {
            if created {
                inner.sent(channel, id);
            }
            return;
        }
        inner.learn_user(author);
        if created {
            inner.active(channel, author_id, Some(id));
        } else if edited {
            inner.active(channel, author_id, None);
        }
    }

    /// A history page, newest first: your newest message in it, and whether the other person
    /// wrote after it.
    fn history(&self, host: &dyn Host, channel: u64, messages: &[Val]) {
        let me = host.self_id();
        let mut inner = self.receipts.lock();
        // History carries no channel type: only a channel known as a DM is read.
        if inner.types.get(&channel).copied() != Some(DM) {
            return;
        }
        let mut newest_theirs: Option<(u64, u64)> = None;
        let mut newest_mine: Option<u64> = None;
        for m in messages {
            let (Some(id), Some(author)) = (m.id_at(&["id"]), m.at(&["author"])) else {
                continue;
            };
            let Some(author_id) = author.id_at(&["id"]) else {
                continue;
            };
            if Self::mine(host, me, author_id) {
                newest_mine = newest_mine.max(Some(id));
            } else {
                inner.learn_user(author);
                if newest_theirs.is_none_or(|(n, _)| id > n) {
                    newest_theirs = Some((id, author_id));
                }
            }
        }
        if let Some(mine) = newest_mine {
            inner.sent(channel, mine);
        }
        if let Some((id, user)) = newest_theirs {
            inner.active(channel, user, Some(id));
        }
    }

    fn dispatch(&self, host: &dyn Host, name: &str, d: &Val) {
        match name {
            "READY" => {
                let mut inner = self.receipts.lock();
                for user in d.get("users").map(Val::as_list).unwrap_or(&[]) {
                    inner.learn_user(user);
                }
                for channel in d.get("private_channels").map(Val::as_list).unwrap_or(&[]) {
                    inner.learn_channel(channel);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.receipts.lock().learn_channel(d),
            "CHANNEL_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.receipts.lock().forget_channel(id);
                }
            }
            "MESSAGE_CREATE" => self.message(host, d, true),
            "MESSAGE_UPDATE" => self.message(host, d, false),
            "MESSAGE_DELETE" => {
                if let (Some(id), Some(channel)) = (d.id_at(&["id"]), d.id_at(&["channel_id"])) {
                    self.receipts.lock().deleted(channel, id);
                }
            }
            "TYPING_START" | "MESSAGE_REACTION_ADD" => {
                let (Some(channel), Some(user)) = (d.id_at(&["channel_id"]), d.id_at(&["user_id"]))
                else {
                    return;
                };
                if Self::mine(host, host.self_id(), user) {
                    return;
                }
                let mut inner = self.receipts.lock();
                if inner.is_dm(channel, d.id_at(&["guild_id"]), None) {
                    inner.active(channel, user, None);
                }
            }
            _ => {}
        }
    }
}

impl Default for ReadReceipts {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ReadReceipts {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => EVENTS.contains(name),
            EventKind::RestResponse { method, route } => route_of(method, route).is_some(),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        self.receipts.set_options(
            bool_setting(host, SHOW_SENT),
            bool_setting(host, SHOW_AVATAR),
        );
        match event {
            Event::RestResponse {
                method,
                route,
                body,
                ..
            } => match route_of(method, route) {
                Some(Route::History(channel)) => self.history(host, channel, body.as_list()),
                Some(Route::Channels) => {
                    let mut inner = self.receipts.lock();
                    for channel in body.as_list() {
                        inner.learn_channel(channel);
                    }
                }
                None => {}
            },
            Event::Dispatch { name, payload, .. } => {
                if let Some(d) = payload.get("d") {
                    self.dispatch(host, name, d);
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};

    // Made-up ids: the channel, you, the other person, and messages in order.
    const DM_CHANNEL: u64 = 500;
    const GROUP: u64 = 600;
    const ME: u64 = 10;
    const THEM: u64 = 20;
    const M1: u64 = 1_000;
    const M2: u64 = 2_000;
    const M3: u64 = 3_000;
    const HASH: &str = "0123456789abcdef0123456789abcdef";

    fn plugin() -> (ReadReceipts, Arc<Receipts>) {
        let store = Arc::new(Receipts::default());
        (ReadReceipts::with_store(store.clone()), store)
    }

    fn host() -> Cfg {
        Cfg {
            me: Some(ME),
            ..Cfg::default()
        }
    }

    fn dispatch_with(p: &ReadReceipts, host: &mut Cfg, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        assert!(p.wants(&EventKind::Dispatch { name }));
        p.on_event(
            host,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn dispatch(p: &ReadReceipts, name: &str, d: &str) {
        dispatch_with(p, &mut host(), name, d);
    }

    fn message(id: u64, channel: u64, author: u64, extra: &str) -> String {
        format!(
            r#"{{"id":"{id}","channel_id":"{channel}","channel_type":1,"author":{{"id":"{author}","avatar":"{HASH}"}}{extra}}}"#
        )
    }

    fn sent() -> Option<Receipt> {
        Some(Receipt {
            seen: false,
            avatar: None,
        })
    }

    fn seen() -> Option<Receipt> {
        Some(Receipt {
            seen: true,
            avatar: Some((THEM, Some(HASH.into()))),
        })
    }

    #[test]
    fn your_message_shows_sent_until_they_reply() {
        let (p, store) = plugin();
        dispatch(&p, "MESSAGE_CREATE", &message(M1, DM_CHANNEL, ME, ""));
        assert_eq!(store.of_message(M1), sent());
        dispatch(&p, "MESSAGE_CREATE", &message(M2, DM_CHANNEL, THEM, ""));
        assert_eq!(store.of_message(M1), seen());
    }

    #[test]
    fn only_your_last_message_has_a_receipt() {
        let (p, store) = plugin();
        dispatch(&p, "MESSAGE_CREATE", &message(M1, DM_CHANNEL, ME, ""));
        dispatch(&p, "MESSAGE_CREATE", &message(M2, DM_CHANNEL, THEM, ""));
        dispatch(&p, "MESSAGE_CREATE", &message(M3, DM_CHANNEL, ME, ""));
        assert_eq!(store.of_message(M1), None);
        // A new message starts over at "Sent".
        assert_eq!(store.of_message(M3), sent());
        // Their message is not yours: no receipt.
        assert_eq!(store.of_message(M2), None);
    }

    #[test]
    fn typing_a_reaction_and_an_edit_count_as_seen() {
        for (name, d) in [
            (
                "TYPING_START",
                format!(r#"{{"channel_id":"{DM_CHANNEL}","user_id":"{THEM}","timestamp":1}}"#),
            ),
            (
                "MESSAGE_REACTION_ADD",
                format!(
                    r#"{{"channel_id":"{DM_CHANNEL}","message_id":"{M1}","user_id":"{THEM}","emoji":{{"name":"x"}}}}"#
                ),
            ),
            (
                "MESSAGE_UPDATE",
                message(
                    M1 - 1,
                    DM_CHANNEL,
                    THEM,
                    r#","edited_timestamp":"2026-01-01T00:00:00+00:00""#,
                ),
            ),
        ] {
            let (p, store) = plugin();
            // Their avatar is known from an earlier message.
            dispatch(&p, "MESSAGE_CREATE", &message(M1 - 2, DM_CHANNEL, THEM, ""));
            dispatch(&p, "MESSAGE_CREATE", &message(M1, DM_CHANNEL, ME, ""));
            assert_eq!(store.of_message(M1), sent(), "{name}");
            dispatch(&p, name, &d);
            assert_eq!(store.of_message(M1), seen(), "{name}");
        }
    }

    #[test]
    fn your_own_activity_and_an_unedited_update_do_not() {
        let (p, store) = plugin();
        dispatch(&p, "MESSAGE_CREATE", &message(M1, DM_CHANNEL, ME, ""));
        dispatch(
            &p,
            "TYPING_START",
            &format!(r#"{{"channel_id":"{DM_CHANNEL}","user_id":"{ME}"}}"#),
        );
        dispatch(
            &p,
            "MESSAGE_UPDATE",
            &message(M1 - 1, DM_CHANNEL, THEM, r#","edited_timestamp":null"#),
        );
        assert_eq!(store.of_message(M1), sent());
    }

    #[test]
    fn group_dms_and_servers_are_left_out() {
        let (p, store) = plugin();
        dispatch(
            &p,
            "MESSAGE_CREATE",
            &format!(
                r#"{{"id":"{M1}","channel_id":"{GROUP}","channel_type":3,"author":{{"id":"{ME}"}}}}"#
            ),
        );
        dispatch(
            &p,
            "MESSAGE_CREATE",
            &format!(
                r#"{{"id":"{M2}","channel_id":"700","guild_id":"800","channel_type":0,"author":{{"id":"{ME}"}}}}"#
            ),
        );
        assert_eq!(store.of_message(M1), None);
        assert_eq!(store.of_message(M2), None);
        // A group DM known from READY stays out even when a message has no channel type.
        dispatch(
            &p,
            "READY",
            &format!(r#"{{"private_channels":[{{"id":"{GROUP}","type":3}}]}}"#),
        );
        dispatch(
            &p,
            "MESSAGE_CREATE",
            &format!(r#"{{"id":"{M3}","channel_id":"{GROUP}","author":{{"id":"{ME}"}}}}"#),
        );
        assert_eq!(store.of_message(M3), None);
    }

    #[test]
    fn deleting_your_last_message_drops_its_receipt() {
        let (p, store) = plugin();
        dispatch(&p, "MESSAGE_CREATE", &message(M1, DM_CHANNEL, ME, ""));
        dispatch(
            &p,
            "MESSAGE_DELETE",
            &format!(r#"{{"id":"{M1}","channel_id":"{DM_CHANNEL}"}}"#),
        );
        assert_eq!(store.of_message(M1), None);
    }

    #[test]
    fn the_settings_hide_sent_and_the_avatar() {
        let (p, store) = plugin();
        let mut h = host()
            .with(SHOW_SENT, Val::Bool(false))
            .with(SHOW_AVATAR, Val::Bool(false));
        dispatch_with(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            &message(M1, DM_CHANNEL, ME, ""),
        );
        assert_eq!(store.of_message(M1), None);
        dispatch_with(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            &message(M2, DM_CHANNEL, THEM, ""),
        );
        assert_eq!(
            store.of_message(M1),
            Some(Receipt {
                seen: true,
                avatar: None
            })
        );
    }

    #[test]
    fn history_of_a_known_dm_is_read_newest_first() {
        let (p, store) = plugin();
        let mut h = host();
        // The DM list says the channel is a DM, with the other person's avatar.
        let mut channels = j(&format!(
            r#"[{{"id":"{DM_CHANNEL}","type":1,"recipients":[{{"id":"{THEM}","avatar":"{HASH}"}}]}}]"#
        ));
        let mut history = j(&format!(
            "[{},{},{}]",
            message(M3, DM_CHANNEL, THEM, ""),
            message(M2, DM_CHANNEL, ME, ""),
            message(M1, DM_CHANNEL, THEM, ""),
        ));
        for (route, body) in [
            ("/users/@me/channels", &mut channels),
            (&*format!("/channels/{DM_CHANNEL}/messages"), &mut history),
        ] {
            assert!(p.wants(&EventKind::RestResponse {
                method: "GET",
                route
            }));
            p.on_event(
                &mut h,
                Event::RestResponse {
                    method: "GET",
                    route,
                    status: 200,
                    body,
                },
            );
        }
        assert_eq!(store.of_message(M2), seen());
    }

    #[test]
    fn history_of_an_unknown_channel_is_not_read() {
        let (p, store) = plugin();
        let route = "/channels/900/messages";
        let mut history = j(&format!("[{}]", message(M1, 900, ME, "")));
        p.on_event(
            &mut host(),
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body: &mut history,
            },
        );
        assert_eq!(store.of_message(M1), None);
    }

    #[test]
    fn an_older_message_of_theirs_does_not_count() {
        let (p, store) = plugin();
        dispatch(&p, "MESSAGE_CREATE", &message(M2, DM_CHANNEL, ME, ""));
        dispatch(&p, "MESSAGE_CREATE", &message(M1, DM_CHANNEL, THEM, ""));
        assert_eq!(store.of_message(M2), sent());
    }

    #[test]
    fn a_changed_receipt_has_its_row_drawn_again_once() {
        let (p, store) = plugin();
        dispatch(&p, "MESSAGE_CREATE", &message(M1, DM_CHANNEL, ME, ""));
        assert_eq!(store.take_dirty(), [M1]);
        let typing = format!(r#"{{"channel_id":"{DM_CHANNEL}","user_id":"{THEM}"}}"#);
        dispatch(&p, "TYPING_START", &typing);
        assert_eq!(store.take_dirty(), [M1]);
        // Seen already: nothing changes.
        dispatch(&p, "TYPING_START", &typing);
        assert!(store.take_dirty().is_empty());
        // A newer message of yours takes the line over from the old one.
        dispatch(&p, "MESSAGE_CREATE", &message(M2, DM_CHANNEL, ME, ""));
        assert_eq!(store.take_dirty(), [M1, M2]);
    }
}
