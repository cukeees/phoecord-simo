//! ReplyTimestamp: the time of the message a reply answers (Vencord: ReplyTimestamp).
//!
//! Ported from Vencord `src/plugins/replyTimestamp/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; author Kyuuhachi). Vencord adds the replied-to message's
//! time in brackets to the reply preview, as a short time when both messages are from the same
//! day and a date and time otherwise. It shows nothing when the replied-to message is not loaded
//! or was deleted.
//!
//! Here the plugin learns, from new and edited messages and from loaded history, which messages
//! carry a loaded `referenced_message` and keeps the two times ([`shared_replies`]); a UI hook in
//! the same process (task 2.4.13) draws the line on the reply's row. The times come from the
//! messages' snowflakes, which is when Discord made them. The plugin has no settings, as
//! Vencord's has none.

use crate::bounded::Bounded;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// The most replies kept; the oldest go first.
const MAX_MESSAGES: usize = 20_000;
/// Milliseconds from the Unix epoch to the start of Discord's snowflakes (2015-01-01).
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;

/// When a snowflake was made, in milliseconds since the Unix epoch.
pub fn snowflake_ms(id: u64) -> i64 {
    (id >> 22) as i64 + DISCORD_EPOCH_MS
}

/// The times of a reply and of the message it answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply {
    pub referenced_ms: i64,
    pub base_ms: i64,
}

/// The replies seen, by the id of the replying message.
pub struct Replies {
    map: Mutex<Bounded<u64, Reply>>,
}

impl Default for Replies {
    fn default() -> Self {
        Replies {
            map: Mutex::new(Bounded::new(MAX_MESSAGES)),
        }
    }
}

impl Replies {
    fn lock(&self) -> MutexGuard<'_, Bounded<u64, Reply>> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, message: u64) -> Option<Reply> {
        self.lock().get(&message).copied()
    }

    fn set(&self, message: u64, reply: Reply) {
        self.lock().insert(message, reply);
    }

    fn remove(&self, message: u64) {
        self.lock().remove(&message);
    }
}

/// The notes of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_replies() -> Arc<Replies> {
    static SHARED: OnceLock<Arc<Replies>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct ReplyTimestamp {
    manifest: Manifest,
    replies: Arc<Replies>,
}

impl ReplyTimestamp {
    pub fn new() -> ReplyTimestamp {
        ReplyTimestamp::with_store(Arc::default())
    }

    /// A plugin that writes its notes to `replies`.
    pub fn with_store(replies: Arc<Replies>) -> ReplyTimestamp {
        let mut manifest = Manifest::new(
            "reply_timestamp",
            "ReplyTimestamp",
            env!("CARGO_PKG_VERSION"),
            "Shows a timestamp on replied-message previews",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec!["Kyuuhachi".into()];
        manifest.vencord = Some("ReplyTimestamp".into());
        ReplyTimestamp { manifest, replies }
    }

    /// Notes or forgets one message. `whole` says every field is there; an edit may carry only
    /// some, and then an absent `referenced_message` says nothing.
    fn see(&self, message: &Val, whole: bool) {
        let Some(id) = message.id_at(&["id"]) else {
            return;
        };
        match message.at(&["referenced_message"]) {
            // Loaded: Vencord's `ReferencedMessageState.LOADED`.
            Some(referenced) if referenced.id_at(&["id"]).is_some() => {
                if let Some(referenced) = referenced.id_at(&["id"]) {
                    self.replies.set(
                        id,
                        Reply {
                            referenced_ms: snowflake_ms(referenced),
                            base_ms: snowflake_ms(id),
                        },
                    );
                }
            }
            // Not loaded or deleted: nothing to show.
            Some(_) => self.replies.remove(id),
            None if whole => self.replies.remove(id),
            None => {}
        }
    }
}

impl Default for ReplyTimestamp {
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

impl Plugin for ReplyTimestamp {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => matches!(*name, "MESSAGE_CREATE" | "MESSAGE_UPDATE"),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, _host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestResponse {
                method,
                route,
                body,
                ..
            } if is_history(method, route) => {
                body.as_list().iter().for_each(|m| self.see(m, true));
            }
            Event::Dispatch { name, payload, .. } => {
                if let Some(d) = payload.get("d") {
                    match name {
                        "MESSAGE_CREATE" => self.see(d, true),
                        "MESSAGE_UPDATE" => self.see(d, false),
                        _ => {}
                    }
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

    // 2026-12-02 about 10:00 UTC, and a minute earlier.
    const REPLY: u64 = 1_576_002_719_922_262_037;
    const EARLIER: u64 = REPLY - (60_000 << 22);

    fn dispatch(p: &ReplyTimestamp, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        assert!(p.wants(&EventKind::Dispatch { name }));
        p.on_event(
            &mut Rec::default(),
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn plugin() -> (ReplyTimestamp, Arc<Replies>) {
        let store = Arc::new(Replies::default());
        (ReplyTimestamp::with_store(store.clone()), store)
    }

    #[test]
    fn a_snowflake_is_when_discord_made_it() {
        // The first snowflake of 2015-01-01T00:00:00Z.
        assert_eq!(snowflake_ms(0), 1_420_070_400_000);
        assert_eq!(snowflake_ms(1 << 22), 1_420_070_400_001);
    }

    #[test]
    fn a_loaded_reference_is_noted_with_both_times() {
        let (p, store) = plugin();
        dispatch(
            &p,
            "MESSAGE_CREATE",
            &format!(r#"{{"id":"{REPLY}","referenced_message":{{"id":"{EARLIER}"}}}}"#),
        );
        let reply = store.get(REPLY).unwrap();
        assert_eq!(reply.base_ms - reply.referenced_ms, 60_000);
    }

    #[test]
    fn a_reference_that_is_not_loaded_shows_nothing() {
        let (p, store) = plugin();
        dispatch(
            &p,
            "MESSAGE_CREATE",
            &format!(
                r#"{{"id":"{REPLY}","referenced_message":null,"message_reference":{{"message_id":"{EARLIER}"}}}}"#
            ),
        );
        assert_eq!(store.get(REPLY), None);
        dispatch(&p, "MESSAGE_CREATE", &format!(r#"{{"id":"{REPLY}"}}"#));
        assert_eq!(store.get(REPLY), None);
    }

    #[test]
    fn an_edit_without_the_reference_keeps_the_note_and_a_null_one_drops_it() {
        let (p, store) = plugin();
        dispatch(
            &p,
            "MESSAGE_CREATE",
            &format!(r#"{{"id":"{REPLY}","referenced_message":{{"id":"{EARLIER}"}}}}"#),
        );
        dispatch(
            &p,
            "MESSAGE_UPDATE",
            &format!(r#"{{"id":"{REPLY}","content":"x"}}"#),
        );
        assert!(store.get(REPLY).is_some());
        dispatch(
            &p,
            "MESSAGE_UPDATE",
            &format!(r#"{{"id":"{REPLY}","referenced_message":null}}"#),
        );
        assert!(store.get(REPLY).is_none());
    }

    #[test]
    fn loaded_history_is_read() {
        let (p, store) = plugin();
        let route = "/channels/2/messages?limit=50";
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route
        }));
        assert!(!is_history("POST", route));
        assert!(!is_history("GET", "/channels/2/messages/5"));
        let mut body = j(&format!(
            r#"[{{"id":"{REPLY}","referenced_message":{{"id":"{EARLIER}"}}}}]"#
        ));
        p.on_event(
            &mut Rec::default(),
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body: &mut body,
            },
        );
        assert!(store.get(REPLY).is_some());
    }
}
