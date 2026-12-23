//! ShowTimeoutDuration: how much longer a user's timeout lasts (Vencord: ShowTimeoutDuration).
//!
//! Ported from Vencord `src/plugins/showTimeoutDuration/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) 2023 Vendicated and contributors; authors Ven and Sqaaakoi). Vencord counts down the
//! `communicationDisabledUntil` of a message author's server member next to the timeout icon of
//! their message, or in that icon's tooltip (`displayStyle`: `tooltip` or `ssalggnikool`, the
//! default, which is Vencord's own spelling of "inline").
//!
//! Here the plugin learns the end of each member's timeout from `MESSAGE_CREATE`,
//! `GUILD_MEMBER_UPDATE` and `GUILD_MEMBERS_CHUNK`, and which server member wrote each message,
//! and keeps them ([`shared_timeouts`]); a UI hook in the same process (task 2.4.13) draws the
//! time left on the message's row, counting down. Phoenix has no timeout icon that PhoeCord can
//! reach, so the line stands under the message and `tooltip` shows it only while the row is
//! hovered.

use crate::bounded::Bounded;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// Vencord's `DisplayStyle.Tooltip`.
pub const STYLE_TOOLTIP: &str = "tooltip";
/// Vencord's `DisplayStyle.Inline` (spelt as it is there).
pub const STYLE_INLINE: &str = "ssalggnikool";

const MAX_MESSAGES: usize = 20_000;
const MAX_MEMBERS: usize = 50_000;

/// What the row of one message shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeout {
    /// When the author's timeout ends, in milliseconds since the Unix epoch.
    pub until_ms: i64,
    /// `displayStyle` was `tooltip`: shown while the row is hovered only.
    pub hover_only: bool,
}

/// The settings snapshot and the notes of the plugin.
struct Notes {
    /// (guild, user) -> the end of the timeout; absent for a member not timed out.
    members: Bounded<(u64, u64), i64>,
    /// message -> (guild, author).
    authors: Bounded<u64, (u64, u64)>,
    hover_only: bool,
}

pub struct Timeouts {
    notes: Mutex<Notes>,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            notes: Mutex::new(Notes {
                members: Bounded::new(MAX_MEMBERS),
                authors: Bounded::new(MAX_MESSAGES),
                hover_only: false,
            }),
        }
    }
}

impl Timeouts {
    fn lock(&self) -> MutexGuard<'_, Notes> {
        self.notes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The timeout of `message`'s author, when it has not ended by `now_ms`.
    pub fn of_message(&self, message: u64, now_ms: i64) -> Option<Timeout> {
        let notes = self.lock();
        let key = *notes.authors.get(&message)?;
        let until_ms = *notes.members.get(&key)?;
        (until_ms > now_ms).then_some(Timeout {
            until_ms,
            hover_only: notes.hover_only,
        })
    }

    fn set_style(&self, hover_only: bool) {
        self.lock().hover_only = hover_only;
    }

    fn member(&self, guild: u64, user: u64, until: Option<i64>) {
        let mut notes = self.lock();
        match until {
            Some(ms) => notes.members.insert((guild, user), ms),
            None => notes.members.remove(&(guild, user)),
        }
    }

    fn author(&self, message: u64, guild: u64, user: u64) {
        self.lock().authors.insert(message, (guild, user));
    }
}

/// The notes of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_timeouts() -> Arc<Timeouts> {
    static SHARED: OnceLock<Arc<Timeouts>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct ShowTimeoutDuration {
    manifest: Manifest,
    timeouts: Arc<Timeouts>,
}

impl ShowTimeoutDuration {
    pub fn new() -> ShowTimeoutDuration {
        ShowTimeoutDuration::with_store(Arc::default())
    }

    /// A plugin that writes its notes to `timeouts`.
    pub fn with_store(timeouts: Arc<Timeouts>) -> ShowTimeoutDuration {
        let mut manifest = Manifest::new(
            "show_timeout_duration",
            "ShowTimeoutDuration",
            env!("CARGO_PKG_VERSION"),
            "Shows how much longer a user's timeout will last",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec!["Ven".into(), "Sqaaakoi".into()];
        manifest.vencord = Some("ShowTimeoutDuration".into());
        ShowTimeoutDuration { manifest, timeouts }
    }

    /// The end of a timeout from a member object: `None` for no timeout (absent or `null`).
    fn until(member: &Val) -> Option<i64> {
        let iso = member.str_at(&["communication_disabled_until"])?;
        crate::friend_invites::iso_unix(iso).map(|secs| secs * 1000)
    }

    /// A message with its member, from a new message or from history.
    fn see_message(&self, host: &dyn Host, message: &Val) {
        let (Some(id), Some(author)) = (message.id_at(&["id"]), message.id_at(&["author", "id"]))
        else {
            return;
        };
        let guild = message.id_at(&["guild_id"]).or_else(|| {
            message
                .id_at(&["channel_id"])
                .and_then(|c| host.channel_guild(c))
        });
        let Some(guild) = guild else {
            return;
        };
        self.timeouts.author(id, guild, author);
        // Only a message that carries its member says anything about the timeout.
        if let Some(member) = message.at(&["member"]) {
            self.timeouts.member(guild, author, Self::until(member));
        }
    }
}

impl Default for ShowTimeoutDuration {
    fn default() -> Self {
        Self::new()
    }
}

/// `GET /channels/{id}/messages`: the history the client loads.
fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or_default();
    let mut parts = path.trim_matches('/').split('/');
    method == "GET"
        && parts.next() == Some("channels")
        && parts.next().is_some()
        && parts.next() == Some("messages")
        && parts.next().is_none()
}

impl Plugin for ShowTimeoutDuration {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => matches!(
                *name,
                "MESSAGE_CREATE" | "GUILD_MEMBER_UPDATE" | "GUILD_MEMBERS_CHUNK"
            ),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let style = host.setting("displayStyle");
        self.timeouts
            .set_style(style.as_ref().and_then(Val::as_str) == Some(STYLE_TOOLTIP));
        match event {
            Event::RestResponse {
                method,
                route,
                body,
                ..
            } if is_history(method, route) => {
                body.as_list()
                    .iter()
                    .for_each(|m| self.see_message(host, m));
            }
            Event::Dispatch { name, payload, .. } => {
                let Some(d) = payload.get("d") else {
                    return Verdict::Pass;
                };
                match name {
                    "MESSAGE_CREATE" => self.see_message(host, d),
                    "GUILD_MEMBER_UPDATE" => {
                        if let (Some(guild), Some(user)) =
                            (d.id_at(&["guild_id"]), d.id_at(&["user", "id"]))
                        {
                            self.timeouts.member(guild, user, Self::until(d));
                        }
                    }
                    "GUILD_MEMBERS_CHUNK" => {
                        if let Some(guild) = d.id_at(&["guild_id"]) {
                            for member in d.at(&["members"]).map(Val::as_list).unwrap_or_default() {
                                if let Some(user) = member.id_at(&["user", "id"]) {
                                    self.timeouts.member(guild, user, Self::until(member));
                                }
                            }
                        }
                    }
                    _ => {}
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

    // 2026-12-04T12:00:00Z in milliseconds, and an hour after it.
    const NOON: i64 = 1_796_385_600_000;
    const LATER: &str = "2026-12-04T13:00:00.000000+00:00";

    fn plugin() -> (ShowTimeoutDuration, Arc<Timeouts>) {
        let store = Arc::new(Timeouts::default());
        (ShowTimeoutDuration::with_store(store.clone()), store)
    }

    fn dispatch(p: &ShowTimeoutDuration, h: &mut Rec, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        assert!(p.wants(&EventKind::Dispatch { name }));
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn message(p: &ShowTimeoutDuration, h: &mut Rec, id: u64, member: &str) {
        let d =
            format!(r#"{{"id":"{id}","guild_id":"1","author":{{"id":"7"}},"member":{member}}}"#);
        dispatch(p, h, "MESSAGE_CREATE", &d);
    }

    #[test]
    fn the_end_of_a_timeout_is_read_from_the_authors_member() {
        let (p, store) = plugin();
        let mut h = Rec::default();
        message(
            &p,
            &mut h,
            10,
            &format!(r#"{{"communication_disabled_until":"{LATER}"}}"#),
        );
        let t = store.of_message(10, NOON).unwrap();
        assert_eq!(t.until_ms - NOON, 3_600_000);
        assert!(!t.hover_only);
        // Ended: nothing to show.
        assert_eq!(store.of_message(10, t.until_ms), None);
        // Another message of the same member, with no member object, shares the note.
        dispatch(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"11","guild_id":"1","author":{"id":"7"}}"#,
        );
        assert!(store.of_message(11, NOON).is_some());
    }

    #[test]
    fn a_member_update_sets_and_clears_it() {
        let (p, store) = plugin();
        let mut h = Rec::default();
        message(&p, &mut h, 10, r#"{"communication_disabled_until":null}"#);
        assert_eq!(store.of_message(10, NOON), None);
        dispatch(
            &p,
            &mut h,
            "GUILD_MEMBER_UPDATE",
            &format!(
                r#"{{"guild_id":"1","user":{{"id":"7"}},"communication_disabled_until":"{LATER}"}}"#
            ),
        );
        assert!(store.of_message(10, NOON).is_some());
        dispatch(
            &p,
            &mut h,
            "GUILD_MEMBER_UPDATE",
            r#"{"guild_id":"1","user":{"id":"7"},"communication_disabled_until":null}"#,
        );
        assert_eq!(store.of_message(10, NOON), None);
    }

    #[test]
    fn a_member_chunk_is_read_and_tooltip_is_hover_only() {
        let (p, store) = plugin();
        let mut h = Rec::default().with("displayStyle", Val::Str(STYLE_TOOLTIP.into()));
        dispatch(
            &p,
            &mut h,
            "GUILD_MEMBERS_CHUNK",
            &format!(
                r#"{{"guild_id":"1","members":[{{"user":{{"id":"7"}},"communication_disabled_until":"{LATER}"}},{{"user":{{"id":"8"}}}}]}}"#
            ),
        );
        let d = r#"{"id":"20","guild_id":"1","author":{"id":"7"}}"#;
        dispatch(&p, &mut h, "MESSAGE_CREATE", d);
        assert!(store.of_message(20, NOON).unwrap().hover_only);
    }

    #[test]
    fn history_finds_its_server_through_the_channel() {
        struct Guilds(Rec);
        impl Host for Guilds {
            fn setting(&self, key: &str) -> Option<Val> {
                self.0.setting(key)
            }
            fn kv_get(&self, _: &str) -> Option<Val> {
                None
            }
            fn kv_set(&mut self, _: &str, _: Val) {}
            fn self_id(&self) -> Option<u64> {
                None
            }
            fn notify(&mut self, _: &str, _: &str) {}
            fn log(&mut self, _: &str) {}
            fn t(&self, key: &str, _: &[(&str, &str)]) -> String {
                key.into()
            }
            fn emit_send(&mut self, _: i64, _: Val) {}
            fn guild_emojis(&self, _: u64) -> Vec<u64> {
                Vec::new()
            }
            fn channel_guild(&self, channel: u64) -> Option<u64> {
                (channel == 5).then_some(1)
            }
            fn plugin_enabled(&self, _: &str) -> Option<bool> {
                None
            }
        }
        impl phoecord_core::ChainHost for Guilds {}
        let (p, store) = plugin();
        let mut h = Guilds(Rec::default());
        let mut body = j(r#"[{"id":"30","channel_id":"5","author":{"id":"7"}}]"#);
        p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/channels/5/messages?limit=50",
                status: 200,
                body: &mut body,
            },
        );
        // No timeout is known, but the author is: the member update then shows it.
        let mut payload = j(&format!(
            r#"{{"d":{{"guild_id":"1","user":{{"id":"7"}},"communication_disabled_until":"{LATER}"}}}}"#
        ));
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "GUILD_MEMBER_UPDATE",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert!(store.of_message(30, NOON).is_some());
    }
}
