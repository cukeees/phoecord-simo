//! GreetStickerPicker: greet with the sticker you choose, not the client's pick (Vencord:
//! GreetStickerPicker, P.34).
//!
//! Ported from Vencord `src/plugins/greetStickerPicker/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) Vendicated and contributors; author Ven). The client's "Wave to say hi!" button under a
//! member's join message (and in a new DM) greets with one of Discord's six welcome stickers,
//! picked from the user's and the message's ids. On the wire that is
//! `POST /channels/{id}/greet` with `sticker_ids: [one id]`, a `message_reference` and
//! `allowed_mentions`. This plugin rewrites that request:
//!
//! - `sticker` (`client`, default: leave the client's pick; or `wumpus`, `nelly`, `clyde`,
//!   `choco`, `doggo`, `peach`): the welcome sticker sent instead;
//! - `greet_mode` (Vencord's `greetMode`): `greet` (default) keeps the greet call, which Discord
//!   allows three times per message; `message` sends the sticker as a normal reply
//!   (`POST /channels/{id}/messages` with the same reference and mentions), with no such limit,
//!   and answers the client's greet with the message Discord created;
//! - `multi_greet` (Vencord's "Unholy Multi-Greet"): up to three of the names above. When it holds
//!   any, the greet becomes one normal message with all of them, whatever `greet_mode` says (a
//!   greet carries one sticker only).
//!
//! The six stickers and their order are the client's own (its welcome list: "Wumpus waves hello",
//! "Nelly peeks around a wall and waves hello", "Clyde cheerfully waving", "Choco waves in
//! greeting", "Doggo spins and greets you", "Peach raising her arms in distress").
//!
//! Differences: Vencord picks the sticker in a right-click menu on the button, per click; here it
//! is a setting, and the button still shows the client's own sticker. The menu needs the welcome
//! button located in Phoenix's UI and is not done yet. Not checked live.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

pub const PLUGIN_ID: &str = "greet_sticker_picker";

/// The client's welcome stickers: setting name and sticker id, in the client's order.
pub const STICKERS: [(&str, &str); 6] = [
    ("wumpus", "749054660769218631"),
    ("nelly", "751606379340365864"),
    ("clyde", "754108890559283200"),
    ("choco", "781291131828699156"),
    ("doggo", "816087792291282944"),
    ("peach", "819128604311027752"),
];

/// The most stickers one message carries (Discord's limit, and Vencord's for multi-greet).
const MAX_STICKERS: usize = 3;

pub struct GreetStickerPicker {
    manifest: Manifest,
}

impl GreetStickerPicker {
    pub fn new() -> GreetStickerPicker {
        GreetStickerPicker {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "GreetStickerPicker",
                    env!("CARGO_PKG_VERSION"),
                    "Greet with the welcome sticker you choose",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("GreetStickerPicker".into());
                m
            },
        }
    }
}

impl Default for GreetStickerPicker {
    fn default() -> Self {
        Self::new()
    }
}

/// The channel of `POST /channels/{id}/greet`.
fn greet_channel<'a>(method: &str, route: &'a str) -> Option<&'a str> {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    match (method, seg.as_slice()) {
        ("POST", ["channels", id, "greet"]) if id.bytes().all(|b| b.is_ascii_digit()) => Some(id),
        _ => None,
    }
}

/// The id of a welcome sticker by its setting name.
pub fn sticker_id(name: &str) -> Option<&'static str> {
    let name = name.trim().to_ascii_lowercase();
    STICKERS.iter().find(|(n, _)| *n == name).map(|(_, id)| *id)
}

/// The stickers to send instead of the client's, and whether they must go as a normal message;
/// `None` to leave the greet alone.
fn plan(host: &dyn Host) -> Option<(Vec<&'static str>, bool)> {
    let multi = match host.setting("multi_greet") {
        Some(Val::Str(s)) => s
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter_map(sticker_id)
            .collect::<Vec<_>>(),
        Some(v) => v
            .as_list()
            .iter()
            .filter_map(|v| v.as_str().and_then(sticker_id))
            .collect(),
        None => Vec::new(),
    };
    let mut multi = multi.into_iter().fold(Vec::new(), |mut all, id| {
        if !all.contains(&id) {
            all.push(id);
        }
        all
    });
    multi.truncate(MAX_STICKERS);
    if !multi.is_empty() {
        return Some((multi, true));
    }
    let as_message = host
        .setting("greet_mode")
        .and_then(|v| v.as_str().map(str::to_owned))
        .is_some_and(|m| m == "message");
    let chosen = host
        .setting("sticker")
        .and_then(|v| v.as_str().and_then(sticker_id));
    match chosen {
        Some(id) => Some((vec![id], as_message)),
        // The client's own pick, sent as a normal message.
        None if as_message => Some((Vec::new(), true)),
        None => None,
    }
}

fn id_list(ids: &[&str]) -> Val {
    Val::List(ids.iter().map(|id| Val::Str((*id).into())).collect())
}

impl Plugin for GreetStickerPicker {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method, route } if greet_channel(method, route).is_some())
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
        let Some(channel) = greet_channel(method, route) else {
            return Verdict::Pass;
        };
        let Some((stickers, as_message)) = plan(host) else {
            return Verdict::Pass;
        };
        let stickers = if stickers.is_empty() {
            // The client's pick, kept as it sent it.
            body.get("sticker_ids")
                .cloned()
                .unwrap_or_else(|| id_list(&[]))
        } else {
            id_list(&stickers)
        };
        if stickers.as_list().is_empty() {
            host.log("greet_sticker_picker: greet without sticker_ids, left alone");
            return Verdict::Pass;
        }
        if !as_message {
            body.set("sticker_ids", stickers);
            host.log("greet_sticker_picker: greet sticker replaced");
            return Verdict::Changed;
        }
        let mut message = Val::map();
        message.set("content", Val::Str(String::new()));
        message.set("tts", Val::Bool(false));
        message.set("sticker_ids", stickers.clone());
        for key in ["message_reference", "allowed_mentions", "nonce"] {
            if let Some(v) = body.get(key) {
                message.set(key, v.clone());
            }
        }
        let route = format!("/channels/{channel}/messages");
        match host.rest("POST", &route, Some(&message)) {
            Ok(r) if (200..300).contains(&r.status) => {
                host.log(&format!(
                    "greet_sticker_picker: greet sent as a message ({} stickers)",
                    stickers.as_list().len()
                ));
                Verdict::Reply {
                    status: r.status,
                    body: r.body,
                }
            }
            Ok(r) => {
                host.log(&format!(
                    "greet_sticker_picker: message send answered {}; the greet goes as the client sent it",
                    r.status
                ));
                Verdict::Pass
            }
            Err(e) => {
                host.log(&format!(
                    "greet_sticker_picker: message send failed ({e}); the greet goes as the client sent it"
                ));
                Verdict::Pass
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const GREET: &str = r#"{"sticker_ids":["754108890559283200"],
        "message_reference":{"guild_id":"1","channel_id":"2","message_id":"3"},
        "allowed_mentions":{"parse":["users"],"replied_user":true}}"#;

    fn greet(host: &mut Rec, route: &str) -> (Verdict, Val) {
        let mut body = j(GREET);
        let verdict = GreetStickerPicker::new().on_event(
            host,
            Event::RestRequest {
                method: "POST",
                route,
                body: Some(&mut body),
            },
        );
        (verdict, body)
    }

    fn s(v: &str) -> Val {
        Val::Str(v.into())
    }

    #[test]
    fn only_the_greet_call_is_wanted() {
        let p = GreetStickerPicker::new();
        let wants = |method: &str, route: &str| p.wants(&EventKind::RestRequest { method, route });
        assert!(wants("POST", "/channels/2/greet"));
        assert!(!wants("POST", "/channels/2/messages"));
        assert!(!wants("GET", "/channels/2/greet"));
        assert!(!wants("POST", "/channels/x/greet"));
    }

    #[test]
    fn the_default_leaves_the_greet_alone() {
        let mut h = Rec::default();
        let (verdict, body) = greet(&mut h, "/channels/2/greet");
        assert_eq!(verdict, Verdict::Pass);
        assert_eq!(body, j(GREET));
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn a_chosen_sticker_replaces_the_clients() {
        let mut h = Rec::default().with("sticker", s("Doggo"));
        let (verdict, body) = greet(&mut h, "/channels/2/greet");
        assert_eq!(verdict, Verdict::Changed);
        assert_eq!(
            body.get("sticker_ids"),
            Some(&j(r#"["816087792291282944"]"#))
        );
        assert_eq!(
            body.get("message_reference"),
            j(GREET).get("message_reference")
        );
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn message_mode_sends_a_reply_and_answers_the_greet_with_it() {
        let mut h = Rec::default()
            .with("sticker", s("peach"))
            .with("greet_mode", s("message"))
            .answer(
                "POST",
                "/channels/2/messages",
                200,
                r#"{"id":"9","type":19}"#,
            );
        let (verdict, _) = greet(&mut h, "/channels/2/greet");
        assert_eq!(
            verdict,
            Verdict::Reply {
                status: 200,
                body: Some(j(r#"{"id":"9","type":19}"#)),
            }
        );
        let (call, sent) = &h.rest_calls[0];
        assert_eq!(call, "POST /channels/2/messages");
        let sent = sent.as_ref().unwrap();
        assert_eq!(
            sent.get("sticker_ids"),
            Some(&j(r#"["819128604311027752"]"#))
        );
        assert_eq!(
            sent.get("message_reference"),
            j(GREET).get("message_reference")
        );
        assert_eq!(
            sent.get("allowed_mentions"),
            j(GREET).get("allowed_mentions")
        );
        assert_eq!(sent.get("content"), Some(&s("")));
    }

    #[test]
    fn message_mode_without_a_choice_keeps_the_clients_sticker() {
        let mut h = Rec::default().with("greet_mode", s("message")).answer(
            "POST",
            "/channels/2/messages",
            200,
            r#"{"id":"9"}"#,
        );
        greet(&mut h, "/channels/2/greet");
        let sent = h.rest_calls[0].1.as_ref().unwrap();
        assert_eq!(
            sent.get("sticker_ids"),
            Some(&j(r#"["754108890559283200"]"#))
        );
    }

    #[test]
    fn multi_greet_sends_up_to_three_stickers_as_one_message() {
        let mut h = Rec::default()
            .with(
                "multi_greet",
                j(r#"["wumpus","nelly","wumpus","nope","choco","doggo"]"#),
            )
            .answer("POST", "/channels/2/messages", 200, r#"{"id":"9"}"#);
        let (verdict, _) = greet(&mut h, "/channels/2/greet");
        assert!(matches!(verdict, Verdict::Reply { status: 200, .. }));
        let sent = h.rest_calls[0].1.as_ref().unwrap();
        assert_eq!(
            sent.get("sticker_ids"),
            Some(&j(
                r#"["749054660769218631","751606379340365864","781291131828699156"]"#
            ))
        );
    }

    #[test]
    fn a_refused_message_lets_the_greet_through() {
        let mut h = Rec::default()
            .with("sticker", s("clyde"))
            .with("greet_mode", s("message"))
            .answer("POST", "/channels/2/messages", 403, r#"{"code":50013}"#);
        let (verdict, body) = greet(&mut h, "/channels/2/greet");
        assert_eq!(verdict, Verdict::Pass);
        assert_eq!(body, j(GREET));
    }

    #[test]
    fn sticker_names_are_the_clients_six() {
        assert_eq!(sticker_id(" Wumpus "), Some("749054660769218631"));
        assert_eq!(sticker_id("client"), None);
        assert_eq!(STICKERS.len(), 6);
    }
}
