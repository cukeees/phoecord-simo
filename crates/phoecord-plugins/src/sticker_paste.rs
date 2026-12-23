//! StickerPaste: a sticker you pick waits for your next message instead of going out alone
//! (Vencord: StickerPaste, P.44).
//!
//! Inspired by Vencord `src/plugins/stickerPaste/index.ts` (GPL-3.0-or-later, Copyright (c)
//! Vendicated and contributors), which makes a picked sticker go into the chat box, so it is sent
//! with what you type. Phoenix has no such path: its sticker pick (`pane_pickers.rs:1470`) always
//! sends at once through `chat_send_sticker_now` (static probes v13/v14 in `phoecord-recon` #19).
//! So, by the owner's ruling (2026-12-17, "hold and attach"), the proxy does it:
//!
//! - the pick's send, `POST /channels/{id}/messages` with `sticker_ids` and nothing else (no
//!   text, no files, no poll), is not sent to Discord. Its stickers are held for that channel and
//!   the client gets a notice only you see saying so, as the answer to its call and as a gateway
//!   message;
//! - the client's own copy of the pick, which it draws as a sent message before Discord answers, is
//!   taken off with a local `MESSAGE_DELETE`;
//! - your next message in that channel (text or files) goes out with the held stickers added to
//!   its `sticker_ids`, at most three in all; the channel's hold is cleared and its notice goes;
//! - picking again in the same channel replaces what is held, and the notice with it.
//!
//! Why the copy needs deleting (#1210; read statically on Windows Stable 2.0.101989): Phoenix keeps
//! the copy under the send's nonce as its message id, and an arriving message takes its place only
//! with the same nonce **and the same author**. The notice's author is PhoeCord, so it never did,
//! whatever nonce it carried. A deletion goes by the id alone.
//!
//! Differences: no sticker chip in the chat box (the notice stands in for it), and the hold lives
//! in the proxy's memory only, so a restart drops it (the notice is the client's memory only too).

use crate::state::Shared;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::HashMap;

pub const PLUGIN_ID: &str = "sticker_paste";

/// What waits for the next message in a channel.
struct Held {
    stickers: Vec<Val>,
    /// The id of the notice that says so.
    notice: Option<u64>,
}

/// The most stickers one message carries (Discord's limit).
const MAX_STICKERS: usize = 3;

pub struct StickerPaste {
    manifest: Manifest,
    /// By channel id.
    held: Shared<HashMap<u64, Held>>,
}

impl StickerPaste {
    pub fn new() -> StickerPaste {
        StickerPaste {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "StickerPaste",
                    env!("CARGO_PKG_VERSION"),
                    "A picked sticker goes with your next message instead of on its own",
                );
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("StickerPaste".into());
                m
            },
            held: Shared::default(),
        }
    }
}

impl Default for StickerPaste {
    fn default() -> Self {
        Self::new()
    }
}

/// Takes a message off the client's screen; one it does not have is a no-op.
fn take_off(host: &mut dyn Host, channel: u64, message: Option<u64>) {
    if let Some(message) = message {
        host.emit_dispatch(crate::message_click_actions::delete_logged(
            channel, message,
        ));
    }
}

/// The channel of `POST /channels/{id}/messages`.
fn send_channel(method: &str, route: &str) -> Option<u64> {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    match (method, seg.as_slice()) {
        ("POST", ["channels", id, "messages"]) => id.parse().ok(),
        _ => None,
    }
}

fn is_empty(v: Option<&Val>) -> bool {
    match v {
        None | Some(Val::Null) => true,
        Some(Val::Str(s)) => s.is_empty(),
        Some(v) => v.as_list().is_empty(),
    }
}

/// The stickers of a send that carries nothing else: the client's sticker pick.
fn sticker_only(body: &Val) -> Option<Vec<Val>> {
    let stickers = body.get("sticker_ids")?.as_list().to_vec();
    let alone = ["content", "attachments", "embeds"]
        .iter()
        .all(|k| is_empty(body.get(k)))
        && body.get("poll").is_none();
    (alone && !stickers.is_empty()).then_some(stickers)
}

/// A message Discord refuses with anything added to it: a forward (`message_reference.type` 1) or a
/// voice message. Its stickers would lose the message, so they wait for the next one.
fn takes_nothing(body: &Val) -> bool {
    const VOICE_MESSAGE: i64 = 1 << 13;
    let flags = body.get("flags").and_then(Val::as_i64).unwrap_or(0);
    let kind = body.at(&["message_reference", "type"]);
    kind.and_then(Val::as_i64) == Some(1) || flags & VOICE_MESSAGE != 0
}

impl Plugin for StickerPaste {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method, route } if send_channel(method, route).is_some())
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::RestRequest {
            method,
            route,
            body: Some(body),
        } = event
        else {
            return Verdict::Pass;
        };
        let Some(channel) = send_channel(method, route) else {
            return Verdict::Pass;
        };
        if let Some(stickers) = sticker_only(body) {
            let count = stickers.len();
            let text = host.t("sticker_paste-held", &[]);
            let mut frame = crate::commands::local_message(channel, &text);
            let mut reply = frame.get("d").cloned().unwrap_or_else(Val::map);
            if let Some(nonce) = body.get("nonce") {
                reply.set("nonce", nonce.clone());
            }
            frame.set("d", reply.clone());
            let before = self.held.lock().insert(
                channel,
                Held {
                    stickers,
                    notice: reply.id_at(&["id"]),
                },
            );
            take_off(host, channel, body.id_at(&["nonce"]));
            take_off(host, channel, before.and_then(|h| h.notice));
            host.emit_dispatch(frame);
            host.log(&format!(
                "sticker_paste: {count} sticker(s) held for the next message in the channel"
            ));
            return Verdict::Reply {
                status: 200,
                body: Some(reply),
            };
        }
        if takes_nothing(body) {
            return Verdict::Pass;
        }
        // Its own statement: the lock is not held while the host is called.
        let held = self.held.lock().remove(&channel);
        let Some(Held {
            mut stickers,
            notice,
        }) = held
        else {
            return Verdict::Pass;
        };
        take_off(host, channel, notice);
        for s in body
            .get("sticker_ids")
            .map(|v| v.as_list().to_vec())
            .unwrap_or_default()
        {
            if !stickers.contains(&s) {
                stickers.push(s);
            }
        }
        stickers.truncate(MAX_STICKERS);
        let count = stickers.len();
        body.set("sticker_ids", Val::List(stickers));
        host.log(&format!(
            "sticker_paste: {count} held sticker(s) added to the message"
        ));
        Verdict::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn send(p: &StickerPaste, host: &mut Rec, route: &str, body: &str) -> (Verdict, Val) {
        let mut body = j(body);
        let verdict = p.on_event(
            host,
            Event::RestRequest {
                method: "POST",
                route,
                body: Some(&mut body),
            },
        );
        (verdict, body)
    }

    const PICK: &str = r#"{"content":"","nonce":"77","sticker_ids":["111"],"tts":false}"#;

    fn id(message: &Val) -> String {
        message.str_at(&["id"]).unwrap().to_string()
    }

    /// `(event, message id)` of every frame the client was given.
    fn events(h: &Rec) -> Vec<(String, String)> {
        h.dispatched
            .iter()
            .map(|f| (f.str_at(&["t"]).unwrap().into(), id(f.get("d").unwrap())))
            .collect()
    }

    #[test]
    fn a_pick_without_a_nonce_only_shows_the_notice() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        send(
            &p,
            &mut h,
            "/channels/2/messages",
            r#"{"sticker_ids":["1"]}"#,
        );
        assert_eq!(h.dispatched.len(), 1);
        assert_eq!(h.dispatched[0].str_at(&["t"]), Some("MESSAGE_CREATE"));
    }

    #[test]
    fn a_second_pick_takes_its_own_copy_and_the_first_notice_away() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        send(&p, &mut h, "/channels/2/messages", PICK);
        let first = id(h.dispatched[1].get("d").unwrap());
        h.dispatched.clear();
        let second = r#"{"nonce":78,"sticker_ids":["222"]}"#;
        send(&p, &mut h, "/channels/2/messages", second);
        let seen = events(&h);
        assert_eq!(seen.len(), 3, "{seen:?}");
        assert_eq!(seen[0], ("MESSAGE_DELETE".into(), "78".into()));
        assert_eq!(seen[1], ("MESSAGE_DELETE".into(), first.clone()));
        assert_eq!(seen[2].0, "MESSAGE_CREATE");
        assert_ne!(seen[2].1, first);
    }

    #[test]
    fn the_notice_goes_when_the_sticker_does() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        send(&p, &mut h, "/channels/2/messages", PICK);
        let notice = id(h.dispatched[1].get("d").unwrap());
        h.dispatched.clear();
        // Another channel's message leaves it.
        send(&p, &mut h, "/channels/3/messages", r#"{"content":"a"}"#);
        assert!(h.dispatched.is_empty());
        let body = r#"{"content":"hi","nonce":"80"}"#;
        send(&p, &mut h, "/channels/2/messages", body);
        // The message's own copy stays: Discord answers it.
        assert_eq!(events(&h), [("MESSAGE_DELETE".into(), notice)]);
        assert_eq!(h.dispatched[0].str_at(&["d", "channel_id"]), Some("2"));
        send(&p, &mut h, "/channels/2/messages", body);
        assert_eq!(h.dispatched.len(), 1, "once");
    }

    #[test]
    fn only_message_sends_are_wanted() {
        let p = StickerPaste::new();
        let wants = |method: &str, route: &str| p.wants(&EventKind::RestRequest { method, route });
        assert!(wants("POST", "/channels/2/messages"));
        assert!(!wants("PATCH", "/channels/2/messages/3"));
        assert!(!wants("POST", "/channels/2/greet"));
        assert!(!wants("POST", "/channels/x/messages"));
    }

    #[test]
    fn a_pick_is_held_and_answered_with_a_notice() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        let (verdict, _) = send(&p, &mut h, "/channels/2/messages", PICK);
        let Verdict::Reply {
            status: 200,
            body: Some(reply),
        } = verdict
        else {
            panic!("not answered: {verdict:?}");
        };
        assert_eq!(reply.get("nonce"), Some(&Val::Str("77".into())));
        assert_eq!(reply.get("channel_id"), Some(&Val::Str("2".into())));
        // The client's own copy of the pick goes (its id is the nonce), then the notice comes.
        assert_eq!(
            events(&h),
            [
                ("MESSAGE_DELETE".into(), "77".into()),
                ("MESSAGE_CREATE".into(), id(&reply)),
            ]
        );
        assert_eq!(h.dispatched[0].str_at(&["d", "channel_id"]), Some("2"));
        assert_eq!(h.dispatched[1].get("d"), Some(&reply));
        assert!(
            reply
                .get("content")
                .and_then(Val::as_str)
                .is_some_and(|t| t.starts_with("Sticker held")),
            "{reply:?}"
        );
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn the_next_message_in_the_channel_carries_the_sticker() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        send(&p, &mut h, "/channels/2/messages", PICK);
        let (verdict, body) = send(
            &p,
            &mut h,
            "/channels/3/messages",
            r#"{"content":"elsewhere"}"#,
        );
        assert_eq!(verdict, Verdict::Pass, "another channel");
        assert_eq!(body.get("sticker_ids"), None);
        let (verdict, body) = send(&p, &mut h, "/channels/2/messages", r#"{"content":"hi"}"#);
        assert_eq!(verdict, Verdict::Changed);
        assert_eq!(body.get("sticker_ids"), Some(&j(r#"["111"]"#)));
        assert_eq!(body.get("content"), Some(&Val::Str("hi".into())));
        let (verdict, _) = send(&p, &mut h, "/channels/2/messages", r#"{"content":"again"}"#);
        assert_eq!(verdict, Verdict::Pass, "the hold is used once");
    }

    #[test]
    fn picking_again_replaces_the_held_sticker() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        send(&p, &mut h, "/channels/2/messages", PICK);
        send(
            &p,
            &mut h,
            "/channels/2/messages",
            r#"{"sticker_ids":["222"]}"#,
        );
        let (_, body) = send(
            &p,
            &mut h,
            "/channels/2/messages",
            r#"{"content":"","attachments":[{"id":"0","filename":"a.png"}]}"#,
        );
        assert_eq!(body.get("sticker_ids"), Some(&j(r#"["222"]"#)));
    }

    #[test]
    fn sends_with_more_than_stickers_are_not_picks() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        for body in [
            r#"{"content":"hey","sticker_ids":["1"]}"#,
            r#"{"sticker_ids":["1"],"attachments":[{"id":"0"}]}"#,
            r#"{"sticker_ids":["1"],"poll":{}}"#,
            r#"{"content":"plain"}"#,
            r#"{"sticker_ids":[]}"#,
        ] {
            let (verdict, after) = send(&p, &mut h, "/channels/2/messages", body);
            assert_eq!(verdict, Verdict::Pass, "{body}");
            assert_eq!(after, j(body));
        }
        assert!(h.dispatched.is_empty());
    }

    #[test]
    fn held_and_own_stickers_stay_within_three() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        send(
            &p,
            &mut h,
            "/channels/2/messages",
            r#"{"sticker_ids":["1","2"]}"#,
        );
        let (_, body) = send(
            &p,
            &mut h,
            "/channels/2/messages",
            r#"{"content":"x","sticker_ids":["2","3","4"]}"#,
        );
        assert_eq!(body.get("sticker_ids"), Some(&j(r#"["1","2","3"]"#)));
    }

    #[test]
    fn a_forward_or_a_voice_message_leaves_the_sticker_waiting() {
        let p = StickerPaste::new();
        let mut h = Rec::default();
        send(&p, &mut h, "/channels/2/messages", PICK);
        h.dispatched.clear();
        for body in [
            r#"{"content":"","message_reference":{"type":1,"channel_id":"3","message_id":"4"}}"#,
            r#"{"flags":8192,"attachments":[{"id":"0","waveform":"AA=="}]}"#,
        ] {
            let (verdict, sent) = send(&p, &mut h, "/channels/2/messages", body);
            assert_eq!((verdict, sent), (Verdict::Pass, j(body)));
        }
        assert!(h.dispatched.is_empty(), "the notice stays");
        let (_, sent) = send(&p, &mut h, "/channels/2/messages", r#"{"content":"hi"}"#);
        assert_eq!(sent.get("sticker_ids"), Some(&j(r#"["111"]"#)));
    }
}
