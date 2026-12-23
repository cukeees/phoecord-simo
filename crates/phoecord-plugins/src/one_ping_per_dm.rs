//! OnePingPerDM: one ping per DM until it is read (Vencord: OnePingPerDM).
//!
//! Ported from Vencord `src/plugins/onePingPerDM/index.ts` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; author ProffDea). In Vencord a message in a DM or group DM only
//! notifies (sound and desktop notification) when it is the oldest unread message of its channel:
//! once a DM has unread messages, the next ones are quiet until you read it. Settings:
//! `channelToAffect` (`both_dms`, `user_dm`, `group_dm`), `allowMentions` (a message that mentions
//! you still pings), `allowEveryone` (`@everyone` / `@here` in a group DM still pings).
//!
//! Here (task P.65) the client's notification code is not reachable, so the plugin works on the
//! gateway: it keeps which DMs have unread messages (from `READY`'s read states, then each
//! `MESSAGE_CREATE` from someone else, until the client acks the channel, a `MESSAGE_ACK` comes,
//! or you write in it), and
//! gives each further message of such a DM Discord's `SUPPRESS_NOTIFICATIONS` flag (`@silent`),
//! so the client neither plays the sound nor shows the notification for it. Phoenix draws a bell
//! for that flag, though, and the message was not sent `@silent`. Quiet first, bell second: the
//! plugin keeps the forced flag while the DM is unread (a restoring `MESSAGE_UPDATE` right after
//! the create made Phoenix ping again), and only once the DM is read (the client acks it, a
//! `MESSAGE_ACK` comes, or you write in it) gives the client one `MESSAGE_UPDATE` per quiet
//! message with its original flags and nothing else (the text or the embeds may have changed since),
//! so nothing can notify and the bell goes. Only the client's
//! copy changes; nothing is sent to Discord, and the real `MESSAGE_UPDATE`s and REST history are
//! Discord's own, without the forced flag. Unlike Vencord, the mobile push of a quiet message
//! is Discord's, not the client's, so it is not affected.

use crate::state::{dispatch_data, dispatch_data_mut, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const PLUGIN_ID: &str = "one_ping_per_dm";
/// Discord's message flag `SUPPRESS_NOTIFICATIONS` (`1 << 12`), as `@silent` sets it.
pub const SUPPRESS_NOTIFICATIONS: i64 = 1 << 12;
/// Discord's channel types.
const DM: i64 = 1;
const GROUP_DM: i64 = 3;

/// What the plugin keeps.
#[derive(Default)]
struct Track {
    /// DM and group DM channel ids with their type.
    types: HashMap<u64, i64>,
    /// DMs that have unread messages.
    unread: HashSet<u64>,
    /// Per DM, the quiet messages and the flags Discord gave them, to put back once the DM is read.
    pending: HashMap<u64, Vec<(u64, i64)>>,
}

/// The most quiet messages kept per DM (the oldest bells stay beyond it).
const PENDING_CAP: usize = 200;

/// The channel's type from the message (`channel_type`, sent with `MESSAGE_CREATE`), else as kept.
fn channel_type(message: &Val, kept: &HashMap<u64, i64>, channel: u64) -> Option<i64> {
    message
        .get("channel_type")
        .and_then(Val::as_i64)
        .or_else(|| kept.get(&channel).copied())
}

/// Whether the setting `channelToAffect` covers this channel type.
fn affects(setting: &str, kind: i64) -> bool {
    match kind {
        DM => setting != "group_dm",
        GROUP_DM => setting != "user_dm",
        _ => false,
    }
}

/// Whether `message` mentions `me`.
fn mentions(message: &Val, me: Option<u64>) -> bool {
    let Some(me) = me else { return false };
    message
        .get("mentions")
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .any(|m| m.id_at(&["id"]) == Some(me))
}

/// The channel a `POST /channels/{id}/messages/{id}/ack` reads (the client acks itself this way;
/// Discord's `MESSAGE_ACK` dispatch may only reach the other sessions).
pub fn acked_channel(method: &str, route: &str) -> Option<u64> {
    if method != "POST" {
        return None;
    }
    let route = route.split('?').next().unwrap_or(route);
    let parts: Vec<&str> = route.trim_matches('/').split('/').collect();
    match parts.as_slice() {
        ["channels", channel, "messages", _, "ack"] => channel.parse().ok(),
        _ => None,
    }
}

/// The read state entries of `READY`, whichever shape they come in.
fn read_states(ready: &Val) -> &[Val] {
    match ready.get("read_state") {
        Some(Val::List(list)) => list,
        Some(map) => map.get("entries").map(Val::as_list).unwrap_or(&[]),
        None => &[],
    }
}

/// The client-only `MESSAGE_UPDATE` that gives the message its flags back, and only them, as
/// Discord's own partial updates carry only what they change.
pub(crate) fn restore_flags(channel: u64, message: u64, flags: i64) -> Val {
    let mut d = Val::map();
    d.set("id", Val::Str(message.to_string()));
    d.set("channel_id", Val::Str(channel.to_string()));
    d.set("flags", Val::Int(flags));
    let mut p = Val::map();
    p.set("op", Val::Int(0));
    p.set("s", Val::Null);
    p.set("t", Val::Str("MESSAGE_UPDATE".into()));
    p.set("d", d);
    p
}

pub struct OnePingPerDm {
    manifest: Manifest,
    track: Mutex<Track>,
}

impl OnePingPerDm {
    pub fn new() -> OnePingPerDm {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "OnePingPerDM",
            env!("CARGO_PKG_VERSION"),
            "If unread messages are sent by a user in DMs multiple times, you'll only receive one audio ping. Read the messages to reset the limit",
        );
        m.authors = vec!["ProffDea".into()];
        m.vencord = Some("OnePingPerDM".into());
        OnePingPerDm {
            manifest: m,
            track: Mutex::new(Track::default()),
        }
    }

    fn track(&self) -> std::sync::MutexGuard<'_, Track> {
        self.track.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `READY`: the DMs, and which of them already have unread messages.
    fn ready(&self, d: &Val) {
        let mut t = self.track();
        *t = Track::default();
        let mut last: HashMap<u64, u64> = HashMap::new();
        for c in d.get("private_channels").map(Val::as_list).unwrap_or(&[]) {
            let (Some(id), Some(kind)) = (c.id_at(&["id"]), c.get("type").and_then(Val::as_i64))
            else {
                continue;
            };
            t.types.insert(id, kind);
            if let Some(m) = c.id_at(&["last_message_id"]) {
                last.insert(id, m);
            }
        }
        for r in read_states(d) {
            if let (Some(id), Some(read)) = (r.id_at(&["id"]), r.id_at(&["last_message_id"]))
                && last.get(&id).is_some_and(|&newest| newest > read)
            {
                t.unread.insert(id);
            }
        }
    }

    /// The DM is read: the client gets the original flags of its quiet messages back.
    fn flush(&self, host: &mut dyn Host, channel: u64) {
        let originals = {
            let mut t = self.track();
            t.unread.remove(&channel);
            t.pending.remove(&channel)
        };
        let Some(originals) = originals else { return };
        host.log(&format!(
            "{PLUGIN_ID}: read {channel}, restoring {} messages",
            originals.len()
        ));
        for (message, flags) in originals {
            host.emit_dispatch(restore_flags(channel, message, flags));
        }
    }

    /// An edit of a quiet message: the flags it carries are the ones to put back.
    fn edited(&self, d: &Val) {
        let (Some(channel), Some(id), Some(flags)) = (
            d.id_at(&["channel_id"]),
            d.id_at(&["id"]),
            d.get("flags").and_then(Val::as_i64),
        ) else {
            return;
        };
        let mut t = self.track();
        let kept = t.pending.get_mut(&channel).into_iter().flatten();
        for message in kept.filter(|(kept, _)| *kept == id) {
            message.1 = flags;
        }
    }

    /// Deleted messages (`MESSAGE_DELETE`'s `id`, `MESSAGE_DELETE_BULK`'s `ids`) get nothing back.
    fn deleted(&self, d: &Val) {
        let Some(channel) = d.id_at(&["channel_id"]) else {
            return;
        };
        let many = d.get("ids").map(Val::as_list).unwrap_or_default();
        let gone: Vec<u64> = many
            .iter()
            .filter_map(Val::snowflake)
            .chain(d.id_at(&["id"]))
            .collect();
        if let Some(kept) = self.track().pending.get_mut(&channel) {
            kept.retain(|(id, _)| !gone.contains(id));
        }
    }

    /// A new message; `Some` when it was made quiet (its original is kept for the restore).
    fn message(&self, host: &mut dyn Host, message: &mut Val) -> Option<()> {
        let channel = message.id_at(&["channel_id"])?;
        if message.get("guild_id").is_some() {
            return None;
        }
        let me = host.self_id();
        let mut t = self.track();
        let kind = channel_type(message, &t.types, channel)?;
        if kind != DM && kind != GROUP_DM {
            return None;
        }
        t.types.insert(channel, kind);
        let author = message.id_at(&["author", "id"]);
        if author.is_some() && (author == me || host.self_ids().contains(&author.unwrap_or(0))) {
            // Sending a message reads the channel. The client may hold several accounts: a message
            // of any of them is never made quiet, even when this dispatch's connection is unknown.
            drop(t);
            if author == me {
                self.flush(host, channel);
            }
            return None;
        }
        let first = t.unread.insert(channel);
        drop(t);
        if first {
            return None;
        }
        let setting = host
            .setting("channelToAffect")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "both_dms".into());
        let on = |key: &str| host.setting(key).and_then(|v| v.as_bool()).unwrap_or(false);
        if !affects(&setting, kind)
            || (on("allowMentions") && mentions(message, me))
            || (on("allowEveryone")
                && message.get("mention_everyone").and_then(Val::as_bool) == Some(true))
        {
            return None;
        }
        let flags = message.get("flags").and_then(Val::as_i64).unwrap_or(0);
        if flags & SUPPRESS_NOTIFICATIONS != 0 {
            return None;
        }
        message.set("flags", Val::Int(flags | SUPPRESS_NOTIFICATIONS));
        let id = message.id_at(&["id"]).unwrap_or(0);
        host.log(&format!("{PLUGIN_ID}: quiet {channel} {id}"));
        let mut t = self.track();
        let list = t.pending.entry(channel).or_default();
        if list.len() >= PENDING_CAP {
            list.remove(0);
        }
        list.push((id, flags));
        Some(())
    }
}

impl Default for OnePingPerDm {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for OnePingPerDm {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(
                name,
                &[
                    "READY",
                    "MESSAGE_CREATE",
                    "MESSAGE_UPDATE",
                    "MESSAGE_DELETE",
                    "MESSAGE_DELETE_BULK",
                    "MESSAGE_ACK",
                    "CHANNEL_CREATE",
                    "CHANNEL_DELETE",
                ],
            ),
            EventKind::RestRequest { method, route } => acked_channel(method, route).is_some(),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let (name, payload) = match event {
            Event::Dispatch { name, payload, .. } => (name, payload),
            Event::RestRequest { method, route, .. } => {
                if let Some(c) = acked_channel(method, route) {
                    self.flush(host, c);
                }
                return Verdict::Pass;
            }
            _ => return Verdict::Pass,
        };
        match name {
            "READY" => self.ready(dispatch_data(payload)),
            "MESSAGE_CREATE" => {
                if self.message(host, dispatch_data_mut(payload)).is_some() {
                    return Verdict::Changed;
                }
            }
            "MESSAGE_UPDATE" => self.edited(dispatch_data(payload)),
            "MESSAGE_DELETE" | "MESSAGE_DELETE_BULK" => self.deleted(dispatch_data(payload)),
            "MESSAGE_ACK" => {
                if let Some(c) = dispatch_data(payload).id_at(&["channel_id"]) {
                    self.flush(host, c);
                }
            }
            "CHANNEL_CREATE" => {
                let d = dispatch_data(payload);
                if let (Some(id), Some(kind)) =
                    (d.id_at(&["id"]), d.get("type").and_then(Val::as_i64))
                    && (kind == DM || kind == GROUP_DM)
                {
                    self.track().types.insert(id, kind);
                }
            }
            "CHANNEL_DELETE" => {
                if let Some(id) = dispatch_data(payload).id_at(&["id"]) {
                    let mut t = self.track();
                    t.types.remove(&id);
                    t.unread.remove(&id);
                    t.pending.remove(&id);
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
    use crate::testutil::{Rec, j};

    const ME: u64 = 1;
    const FRIEND: u64 = 2;

    fn host() -> Rec {
        Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
    }

    fn dispatch(p: &OnePingPerDm, host: &mut Rec, name: &str, d: &str) -> (Verdict, Val) {
        let (v, payload, _) = dispatch_x(p, host, name, d);
        (v, payload)
    }

    fn dispatch_x(
        p: &OnePingPerDm,
        host: &mut Rec,
        name: &str,
        d: &str,
    ) -> (Verdict, Val, Vec<Val>) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        let mut extra = Vec::new();
        let v = p.on_event(
            host,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        (v, payload, extra)
    }

    fn message(id: u64, channel: u64, kind: i64, author: u64) -> String {
        format!(
            r#"{{"id":"{id}","channel_id":"{channel}","channel_type":{kind},"author":{{"id":"{author}"}},"content":"hi","flags":0,"mentions":[]}}"#
        )
    }

    fn quiet(payload: &Val) -> bool {
        payload
            .at(&["d", "flags"])
            .and_then(Val::as_i64)
            .unwrap_or(0)
            & SUPPRESS_NOTIFICATIONS
            != 0
    }

    fn ack(p: &OnePingPerDm, host: &mut Rec, route: &str) {
        p.on_event(
            host,
            Event::RestRequest {
                method: "POST",
                route,
                body: None,
            },
        );
    }

    #[test]
    fn only_the_first_unread_message_pings_until_the_dm_is_read() {
        let p = OnePingPerDm::new();
        let mut h = host();
        let (v, first) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(10, 5, DM, FRIEND));
        assert_eq!(v, Verdict::Pass);
        assert!(!quiet(&first));
        let (v, second) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(11, 5, DM, FRIEND));
        assert_eq!(v, Verdict::Changed);
        assert!(quiet(&second));
        // Another DM has its own first ping.
        let (_, other) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(12, 6, DM, FRIEND));
        assert!(!quiet(&other));
        // The client reads DM 5: the next message pings again.
        ack(&p, &mut h, "/channels/5/messages/11/ack");
        let (_, again) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(13, 5, DM, FRIEND));
        assert!(!quiet(&again));
        // A MESSAGE_ACK from another session, and writing in the DM, read it too.
        dispatch(
            &p,
            &mut h,
            "MESSAGE_ACK",
            r#"{"channel_id":"5","message_id":"13"}"#,
        );
        let (_, after_ack) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(14, 5, DM, FRIEND));
        assert!(!quiet(&after_ack));
        dispatch(&p, &mut h, "MESSAGE_CREATE", &message(15, 5, DM, ME));
        let (_, after_mine) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(16, 5, DM, FRIEND));
        assert!(!quiet(&after_mine));
    }

    #[test]
    fn a_message_of_any_own_account_is_never_quiet_whichever_connection_it_came_on() {
        const ALT: u64 = 3;
        let p = OnePingPerDm::new();
        // The dispatch's connection is the alt account's (or unknown): ME is only another account.
        let mut h = Rec {
            self_id: Some(ALT),
            other_accounts: vec![ME],
            ..Rec::default()
        };
        dispatch(&p, &mut h, "MESSAGE_CREATE", &message(10, 5, DM, FRIEND));
        for id in [11, 12] {
            let (v, m) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(id, 5, DM, ME));
            assert_eq!(v, Verdict::Pass);
            assert!(!quiet(&m));
        }
        // Nothing known about the sender's connection at all: the account list still protects.
        let mut h = Rec {
            self_id: None,
            other_accounts: vec![ME],
            ..Rec::default()
        };
        let (_, m) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(13, 5, DM, ME));
        assert!(!quiet(&m));
        // A friend's second message is still quiet.
        let (_, m) = dispatch(&p, &mut h, "MESSAGE_CREATE", &message(14, 5, DM, FRIEND));
        assert!(quiet(&m));
    }

    #[test]
    fn quiet_messages_keep_the_flag_until_the_dm_is_read_then_get_their_originals() {
        let p = OnePingPerDm::new();
        let mut h = host();
        let (_, _, extra) = dispatch_x(&p, &mut h, "MESSAGE_CREATE", &message(10, 5, DM, FRIEND));
        assert!(extra.is_empty());
        for id in [11, 12] {
            let (v, m, extra) =
                dispatch_x(&p, &mut h, "MESSAGE_CREATE", &message(id, 5, DM, FRIEND));
            assert_eq!(v, Verdict::Changed);
            assert!(quiet(&m));
            // No update while unread: that is what made Phoenix ping.
            assert!(extra.is_empty());
        }
        assert!(h.dispatched.is_empty());
        assert!(h.logs.iter().any(|l| l == "one_ping_per_dm: quiet 5 11"));
        // The client reads the DM: one update per quiet message, original flags.
        ack(&p, &mut h, "/channels/5/messages/12/ack");
        assert_eq!(h.dispatched.len(), 2);
        for (up, id) in h.dispatched.iter().zip([11, 12]) {
            assert_eq!(up.at(&["t"]).and_then(Val::as_str), Some("MESSAGE_UPDATE"));
            assert_eq!(up.id_at(&["d", "id"]), Some(id));
            assert_eq!(up.at(&["d", "flags"]).and_then(Val::as_i64), Some(0));
        }
        // Nothing is restored twice.
        ack(&p, &mut h, "/channels/5/messages/12/ack");
        assert_eq!(h.dispatched.len(), 2);
        // A message the sender sent @silent keeps its flag and is not tracked.
        let silent =
            r#"{"id":"13","channel_id":"5","channel_type":1,"author":{"id":"2"},"flags":0}"#;
        dispatch(&p, &mut h, "MESSAGE_CREATE", silent);
        let silent =
            r#"{"id":"14","channel_id":"5","channel_type":1,"author":{"id":"2"},"flags":4096}"#;
        let (v, _, _) = dispatch_x(&p, &mut h, "MESSAGE_CREATE", silent);
        assert_eq!(v, Verdict::Pass);
        ack(&p, &mut h, "/channels/5/messages/14/ack");
        assert_eq!(h.dispatched.len(), 2);
    }

    #[test]
    fn reading_the_dm_brings_back_only_flags_never_an_older_text_or_a_deleted_message() {
        let p = OnePingPerDm::new();
        let mut h = host();
        for id in [10, 11, 12, 13, 14] {
            dispatch(&p, &mut h, "MESSAGE_CREATE", &message(id, 5, DM, FRIEND));
        }
        // 11 was edited and its embeds hidden (flag 4); 12 and 13 were deleted.
        let edit = r#"{"id":"11","channel_id":"5","content":"new","flags":4}"#;
        dispatch(&p, &mut h, "MESSAGE_UPDATE", edit);
        // An embed's update carries no flags: nothing to change.
        let embed = r#"{"id":"14","channel_id":"5","embeds":[{"title":"x"}]}"#;
        dispatch(&p, &mut h, "MESSAGE_UPDATE", embed);
        let gone = r#"{"id":"12","channel_id":"5"}"#;
        dispatch(&p, &mut h, "MESSAGE_DELETE", gone);
        let gone = r#"{"ids":["13"],"channel_id":"5"}"#;
        dispatch(&p, &mut h, "MESSAGE_DELETE_BULK", gone);
        ack(&p, &mut h, "/channels/5/messages/14/ack");
        let sent: Vec<&Val> = h.dispatched.iter().filter_map(|f| f.get("d")).collect();
        assert_eq!(
            sent,
            [
                &j(r#"{"id":"11","channel_id":"5","flags":4}"#),
                &j(r#"{"id":"14","channel_id":"5","flags":0}"#),
            ]
        );
    }

    #[test]
    fn a_message_ack_or_writing_in_the_dm_restores_too() {
        let p = OnePingPerDm::new();
        let mut h = host();
        for id in [10, 11, 12] {
            dispatch(&p, &mut h, "MESSAGE_CREATE", &message(id, 5, DM, FRIEND));
        }
        dispatch(
            &p,
            &mut h,
            "MESSAGE_ACK",
            r#"{"channel_id":"5","message_id":"12"}"#,
        );
        assert_eq!(h.dispatched.len(), 2);
        for id in [20, 21] {
            dispatch(&p, &mut h, "MESSAGE_CREATE", &message(id, 5, DM, FRIEND));
        }
        dispatch(&p, &mut h, "MESSAGE_CREATE", &message(22, 5, DM, ME));
        assert_eq!(h.dispatched.len(), 3);
        assert!(h.logs.iter().any(|l| l.contains("restoring 1 messages")));
    }

    #[test]
    fn real_updates_and_history_are_left_alone() {
        let p = OnePingPerDm::new();
        let mut h = host();
        dispatch(&p, &mut h, "MESSAGE_CREATE", &message(10, 5, DM, FRIEND));
        let (v, upd, extra) = dispatch_x(&p, &mut h, "MESSAGE_UPDATE", &message(10, 5, DM, FRIEND));
        assert_eq!(v, Verdict::Pass);
        assert!(!quiet(&upd));
        assert!(extra.is_empty());
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/5/messages"
        }));
    }

    #[test]
    fn servers_and_unaffected_dm_kinds_keep_their_pings() {
        let p = OnePingPerDm::new();
        let mut h = host();
        let guild = r#"{"id":"1","channel_id":"7","guild_id":"3","author":{"id":"2"},"flags":0}"#;
        dispatch(&p, &mut h, "MESSAGE_CREATE", guild);
        let (v, _) = dispatch(&p, &mut h, "MESSAGE_CREATE", guild);
        assert_eq!(v, Verdict::Pass);

        let mut users_only = host().with("channelToAffect", Val::Str("user_dm".into()));
        dispatch(
            &p,
            &mut users_only,
            "MESSAGE_CREATE",
            &message(1, 8, GROUP_DM, FRIEND),
        );
        let (_, group) = dispatch(
            &p,
            &mut users_only,
            "MESSAGE_CREATE",
            &message(2, 8, GROUP_DM, FRIEND),
        );
        assert!(!quiet(&group));
    }

    #[test]
    fn mentions_and_everyone_ping_when_allowed() {
        let p = OnePingPerDm::new();
        let mut h = host()
            .with("allowMentions", Val::Bool(true))
            .with("allowEveryone", Val::Bool(true));
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            &message(1, 9, GROUP_DM, FRIEND),
        );
        let mention = r#"{"id":"2","channel_id":"9","channel_type":3,"author":{"id":"2"},"flags":0,"mentions":[{"id":"1"}]}"#;
        let (_, m) = dispatch(&p, &mut h, "MESSAGE_CREATE", mention);
        assert!(!quiet(&m));
        let everyone = r#"{"id":"3","channel_id":"9","channel_type":3,"author":{"id":"2"},"flags":0,"mention_everyone":true}"#;
        let (_, e) = dispatch(&p, &mut h, "MESSAGE_CREATE", everyone);
        assert!(!quiet(&e));
        let (_, plain) = dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            &message(4, 9, GROUP_DM, FRIEND),
        );
        assert!(quiet(&plain));
    }

    #[test]
    fn ready_knows_the_dms_already_unread_and_their_kind() {
        let p = OnePingPerDm::new();
        let mut h = host();
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"private_channels":[{"id":"5","type":1,"last_message_id":"30"},{"id":"6","type":1,"last_message_id":"20"}],
                "read_state":{"entries":[{"id":"5","last_message_id":"25"},{"id":"6","last_message_id":"20"}]}}"#,
        );
        // DM 5 is unread: its next message (no `channel_type`) is quiet; DM 6 was read.
        let no_type = |id: u64, channel: u64| {
            format!(r#"{{"id":"{id}","channel_id":"{channel}","author":{{"id":"2"}},"flags":0}}"#)
        };
        let (_, five) = dispatch(&p, &mut h, "MESSAGE_CREATE", &no_type(31, 5));
        assert!(quiet(&five));
        let (_, six) = dispatch(&p, &mut h, "MESSAGE_CREATE", &no_type(21, 6));
        assert!(!quiet(&six));
    }

    #[test]
    fn only_post_acks_are_acks() {
        assert_eq!(acked_channel("POST", "/channels/5/messages/9/ack"), Some(5));
        assert_eq!(acked_channel("GET", "/channels/5/messages/9/ack"), None);
        assert_eq!(acked_channel("POST", "/channels/5/messages"), None);
    }
}
