//! ActiveAccountNotifications: with several accounts signed in, only the one on screen notifies.
//! PhoeCord's own plugin.
//!
//! Phoenix keeps a gateway connection for every account of its account switcher, and each of them
//! pops up and plays the message sound. Here a new message of an account that no client window
//! shows gets Discord's `SUPPRESS_NOTIFICATIONS` flag (`@silent`) on its way to the client, as
//! [`one_ping_per_dm`](crate::one_ping_per_dm) does: no pop-up and no sound, while the message
//! still counts as unread, with its mention, in the client's own badges.
//!
//! The client draws a bell for that flag. It goes once the channel is read on that account (the
//! client acks it, a `MESSAGE_ACK` comes, or you write there): the client then gets the message's
//! real flags back. Until then an edit keeps the flag too, since Discord sends one with the real
//! flags a moment after a message with a link. Nothing of this is sent to Discord.
//!
//! Which account is on screen is the host's answer for each message ([`Host::shown_accounts`]),
//! so a switch counts from the next message on. While nobody knows it, nothing is silenced.
//!
//! Settings: `keep` (what the other accounts still notify about: `nothing`, or `mentions_dms`:
//! direct messages, and mentions of you, your roles or everyone) and `alwaysNotify` (ids of
//! accounts that always notify). Calls, reactions and friend requests are not messages and notify
//! as before.

use crate::names::{Names, shared_names};
use crate::one_ping_per_dm::{SUPPRESS_NOTIFICATIONS, acked_channel, restore_flags};
use crate::state::{dispatch_data, dispatch_data_mut, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub const PLUGIN_ID: &str = "active_account_notifications";
/// The setting with what the accounts off screen still notify about.
pub const KEEP: &str = "keep";
/// The value of [`KEEP`] that lets direct messages and mentions through.
pub const MENTIONS_DMS: &str = "mentions_dms";
/// The setting with the accounts that always notify.
pub const ALWAYS: &str = "alwaysNotify";

/// The most silenced messages kept for their real flags; the oldest keep their bells.
const KEPT: usize = 2000;

/// Whether `message` mentions `me`: by name, by `@everyone` / `@here`, or by a role of theirs.
pub fn mentions(message: &Val, me: u64, names: &Names) -> bool {
    let list = |key: &str| message.get(key).map(Val::as_list).unwrap_or_default();
    if message.get("mention_everyone").and_then(Val::as_bool) == Some(true)
        || list("mentions")
            .iter()
            .any(|m| m.id_at(&["id"]) == Some(me))
    {
        return true;
    }
    let roles: Vec<u64> = list("mention_roles")
        .iter()
        .filter_map(Val::snowflake)
        .collect();
    let guild = message.id_at(&["guild_id"]);
    !roles.is_empty() && guild.is_some_and(|g| names.has_any_role(g, me, &roles))
}

/// The accounts the `alwaysNotify` list names.
fn always(host: &dyn Host) -> Vec<u64> {
    let Some(value) = host.setting(ALWAYS) else {
        return Vec::new();
    };
    value.as_list().iter().filter_map(Val::snowflake).collect()
}

/// A silenced message and the flags Discord gave it.
struct Quiet {
    account: Option<u64>,
    channel: u64,
    id: u64,
    flags: i64,
}

pub struct ActiveAccountNotifications {
    manifest: Manifest,
    names: Arc<Names>,
    quiet: Mutex<VecDeque<Quiet>>,
}

impl ActiveAccountNotifications {
    pub fn new() -> ActiveAccountNotifications {
        ActiveAccountNotifications::with_model(shared_names())
    }

    fn with_model(names: Arc<Names>) -> ActiveAccountNotifications {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ActiveAccountNotifications",
            env!("CARGO_PKG_VERSION"),
            "With several accounts signed in, only the one on screen shows and plays message notifications",
        );
        m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        ActiveAccountNotifications {
            manifest: m,
            names,
            quiet: Mutex::default(),
        }
    }

    fn quiet(&self) -> MutexGuard<'_, VecDeque<Quiet>> {
        self.quiet.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `message`, told to the account of this event, is to be silent.
    fn silences(&self, host: &dyn Host, message: &Val) -> bool {
        let Some(me) = host.self_id() else {
            return false;
        };
        if host.self_ids().len() < 2 || message.id_at(&["author", "id"]) == Some(me) {
            return false;
        }
        let shown = host.shown_accounts();
        if shown.is_empty() || shown.contains(&me) || always(host).contains(&me) {
            return false;
        }
        let keep = host.setting(KEEP);
        let keeps = keep.as_ref().and_then(Val::as_str) == Some(MENTIONS_DMS);
        let direct = message.get("guild_id").is_none();
        !(keeps && (direct || mentions(message, me, &self.names)))
    }

    /// A new message; whether it was silenced.
    fn message(&self, host: &mut dyn Host, message: &mut Val) -> bool {
        let (Some(channel), Some(id)) = (message.id_at(&["channel_id"]), message.id_at(&["id"]))
        else {
            return false;
        };
        let account = host.self_id();
        if account.is_some() && message.id_at(&["author", "id"]) == account {
            // Writing in a channel reads it.
            self.flush(host, channel);
            return false;
        }
        let flags = message.get("flags").and_then(Val::as_i64).unwrap_or(0);
        if flags & SUPPRESS_NOTIFICATIONS != 0 || !self.silences(host, message) {
            return false;
        }
        message.set("flags", Val::Int(flags | SUPPRESS_NOTIFICATIONS));
        let mut quiet = self.quiet();
        if quiet.len() >= KEPT {
            quiet.pop_front();
        }
        quiet.push_back(Quiet {
            account,
            channel,
            id,
            flags,
        });
        drop(quiet);
        host.log(&format!(
            "{PLUGIN_ID}: a message of an account not on screen is silent"
        ));
        true
    }

    /// An edit of a silenced message: its flags are the ones to put back later, and the edit
    /// itself stays silent. Whether it was changed.
    fn edited(&self, host: &dyn Host, message: &mut Val) -> bool {
        let (Some(id), Some(flags)) = (
            message.id_at(&["id"]),
            message.get("flags").and_then(Val::as_i64),
        ) else {
            return false;
        };
        let account = host.self_id();
        let mut quiet = self.quiet();
        let Some(kept) = quiet
            .iter_mut()
            .find(|q| q.id == id && q.account == account)
        else {
            return false;
        };
        kept.flags = flags;
        message.set("flags", Val::Int(flags | SUPPRESS_NOTIFICATIONS));
        true
    }

    /// `channel` was read on the account of this event: the client gets the real flags back.
    fn flush(&self, host: &mut dyn Host, channel: u64) {
        let account = host.self_id();
        let mut read = Vec::new();
        self.quiet().retain(|q| {
            let here = q.channel == channel && q.account == account;
            if here {
                read.push((q.id, q.flags));
            }
            !here
        });
        for (id, flags) in read {
            host.emit_dispatch(restore_flags(channel, id, flags));
        }
    }

    fn deleted(&self, d: &Val) {
        let many = d.get("ids").map(Val::as_list).unwrap_or_default();
        let gone: Vec<u64> = many
            .iter()
            .filter_map(Val::snowflake)
            .chain(d.id_at(&["id"]))
            .collect();
        self.quiet().retain(|q| !gone.contains(&q.id));
    }
}

impl Default for ActiveAccountNotifications {
    fn default() -> Self {
        Self::new()
    }
}

const EVENTS: &[&str] = &[
    "MESSAGE_CREATE",
    "MESSAGE_UPDATE",
    "MESSAGE_DELETE",
    "MESSAGE_DELETE_BULK",
    "MESSAGE_ACK",
];

impl Plugin for ActiveAccountNotifications {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                is_one_of(name, EVENTS) || is_one_of(name, crate::names::EVENTS)
            }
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
                if let Some(channel) = acked_channel(method, route) {
                    self.flush(host, channel);
                }
                return Verdict::Pass;
            }
            _ => return Verdict::Pass,
        };
        let changed = match name {
            "MESSAGE_CREATE" => self.message(host, dispatch_data_mut(payload)),
            "MESSAGE_UPDATE" => self.edited(host, dispatch_data_mut(payload)),
            "MESSAGE_DELETE" | "MESSAGE_DELETE_BULK" => {
                self.deleted(dispatch_data(payload));
                false
            }
            "MESSAGE_ACK" => {
                if let Some(channel) = dispatch_data(payload).id_at(&["channel_id"]) {
                    self.flush(host, channel);
                }
                false
            }
            // Your roles, for the mentions of them.
            _ => {
                self.names.observe(name, payload);
                false
            }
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

    const MAIN: u64 = 1;
    const ALT: u64 = 2;
    const FRIEND: u64 = 9;

    fn plugin() -> ActiveAccountNotifications {
        ActiveAccountNotifications::with_model(Arc::new(Names::default()))
    }

    /// The host of an event on `me`'s connection, with [`MAIN`] on screen.
    fn on(me: u64) -> Rec {
        Rec {
            self_id: Some(me),
            other_accounts: vec![if me == MAIN { ALT } else { MAIN }],
            shown: vec![MAIN],
            ..Rec::default()
        }
    }

    fn send(
        p: &ActiveAccountNotifications,
        h: &mut Rec,
        name: &str,
        d: &str,
    ) -> (Verdict, Option<i64>) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        let verdict = p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        let flags = payload.at(&["d", "flags"]).and_then(Val::as_i64);
        (verdict, flags)
    }

    fn message(id: u64, more: &str) -> String {
        format!(
            r#"{{"id":"{id}","channel_id":"5","author":{{"id":"{FRIEND}"}},"content":"hi","flags":4{more}}}"#
        )
    }

    fn silent(p: &ActiveAccountNotifications, h: &mut Rec, more: &str) -> bool {
        let (verdict, flags) = send(p, h, "MESSAGE_CREATE", &message(10, more));
        let silent = flags == Some(4 | SUPPRESS_NOTIFICATIONS);
        assert_eq!(silent, verdict == Verdict::Changed);
        assert!(silent || flags == Some(4));
        silent
    }

    #[test]
    fn only_the_account_on_screen_notifies_and_a_switch_counts_at_once() {
        let p = plugin();
        assert!(!silent(&p, &mut on(MAIN), ""));
        assert!(silent(&p, &mut on(ALT), ""));
        assert!(silent(&p, &mut on(ALT), r#","guild_id":"7""#));
        let mut switched = on(ALT);
        switched.shown = vec![ALT];
        assert!(!silent(&p, &mut switched, ""));
        let mut behind = on(MAIN);
        behind.shown = vec![ALT];
        assert!(silent(&p, &mut behind, ""));
        // Stable shows one account and Canary the other.
        let mut both = on(ALT);
        both.shown = vec![MAIN, ALT];
        assert!(!silent(&p, &mut both, ""));
    }

    #[test]
    fn nothing_is_silent_with_one_account_or_while_nobody_knows_which_is_on_screen() {
        let p = plugin();
        let mut one = on(ALT);
        one.other_accounts.clear();
        assert!(!silent(&p, &mut one, ""));
        let mut unknown = on(ALT);
        unknown.shown.clear();
        assert!(!silent(&p, &mut unknown, ""));
        unknown.shown = vec![MAIN];
        unknown.self_id = None;
        assert!(!silent(&p, &mut unknown, ""));
    }

    #[test]
    fn direct_messages_and_mentions_can_stay() {
        let p = plugin();
        for (name, d) in [
            (
                "GUILD_CREATE",
                r#"{"id":"7","roles":[{"id":"70","color":0,"position":1}]}"#,
            ),
            (
                "GUILD_MEMBER_UPDATE",
                r#"{"guild_id":"7","user":{"id":"2","username":"alt"},"roles":["70"]}"#,
            ),
        ] {
            send(&p, &mut on(ALT), name, d);
        }
        let mut h = on(ALT);
        h.settings
            .insert(KEEP.into(), Val::Str(MENTIONS_DMS.into()));
        assert!(!silent(&p, &mut h, ""), "a direct message");
        for (more, is_silent) in [
            (r#","guild_id":"7""#, true),
            (r#","guild_id":"7","mentions":[{"id":"2"}]"#, false),
            // The other account's mention is not this one's.
            (r#","guild_id":"7","mentions":[{"id":"1"}]"#, true),
            (r#","guild_id":"7","mention_everyone":true"#, false),
            (r#","guild_id":"7","mention_roles":["70"]"#, false),
            (r#","guild_id":"7","mention_roles":["71"]"#, true),
        ] {
            assert_eq!(silent(&p, &mut h, more), is_silent, "{more}");
        }
        h.settings.insert(KEEP.into(), Val::Str("nothing".into()));
        assert!(silent(&p, &mut h, r#","mentions":[{"id":"2"}]"#));
    }

    #[test]
    fn a_chosen_account_always_notifies() {
        let p = plugin();
        let mut h = on(ALT);
        let list = |id: &str| Val::List(vec![Val::Str(id.into())]);
        h.settings.insert(ALWAYS.into(), list("2"));
        assert!(!silent(&p, &mut h, ""));
        h.settings.insert(ALWAYS.into(), list("1"));
        assert!(silent(&p, &mut h, ""));
    }

    #[test]
    fn the_real_flags_come_back_when_that_account_reads_the_channel() {
        let p = plugin();
        assert!(silent(&p, &mut on(ALT), ""));
        // The edit with the link's preview stays silent, and its flags are the real ones now.
        let edit = r#"{"id":"10","channel_id":"5","flags":0}"#;
        assert_eq!(
            send(&p, &mut on(ALT), "MESSAGE_UPDATE", edit),
            (Verdict::Changed, Some(SUPPRESS_NOTIFICATIONS))
        );
        // The same message on the account on screen is not touched.
        assert_eq!(
            send(&p, &mut on(MAIN), "MESSAGE_UPDATE", edit),
            (Verdict::Pass, Some(0))
        );
        let ack = |h: &mut Rec| {
            p.on_event(
                h,
                Event::RestRequest {
                    method: "POST",
                    route: "/channels/5/messages/10/ack",
                    body: None,
                },
            );
            h.dispatched.len()
        };
        assert_eq!(ack(&mut on(MAIN)), 0, "the other account read it");
        let mut h = on(ALT);
        assert_eq!(ack(&mut h), 1);
        let d = &h.dispatched[0];
        assert_eq!(d.str_at(&["t"]), Some("MESSAGE_UPDATE"));
        assert_eq!(d.at(&["d", "flags"]).and_then(Val::as_i64), Some(0));
        assert_eq!(ack(&mut h), 1, "once");
    }

    #[test]
    fn your_own_and_already_silent_messages_are_left_alone() {
        let p = plugin();
        let own = r#"{"id":"11","channel_id":"5","author":{"id":"2"},"flags":0}"#;
        assert_eq!(
            send(&p, &mut on(ALT), "MESSAGE_CREATE", own),
            (Verdict::Pass, Some(0))
        );
        let sent_silent = r#"{"id":"12","channel_id":"5","author":{"id":"9"},"flags":4096}"#;
        let (verdict, _) = send(&p, &mut on(ALT), "MESSAGE_CREATE", sent_silent);
        assert_eq!(verdict, Verdict::Pass);
        let mut h = on(ALT);
        send(&p, &mut h, "MESSAGE_ACK", r#"{"channel_id":"5"}"#);
        assert!(h.dispatched.is_empty(), "it keeps its own bell");
    }

    #[test]
    fn deleted_messages_are_forgotten_and_the_rest_is_bounded() {
        let p = plugin();
        for id in 0..KEPT as u64 + 5 {
            send(&p, &mut on(ALT), "MESSAGE_CREATE", &message(100 + id, ""));
        }
        assert_eq!(p.quiet().len(), KEPT);
        let d = r#"{"channel_id":"5","ids":["500","501"]}"#;
        send(&p, &mut on(ALT), "MESSAGE_DELETE_BULK", d);
        assert_eq!(p.quiet().len(), KEPT - 2);
    }
}
