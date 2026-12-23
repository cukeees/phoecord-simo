//! PreviewMessage: see a message before sending it (Vencord: PreviewMessage).
//!
//! Ported from Vencord `src/plugins/previewMessage/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; author Aria). Vencord adds an eye button to the chat bar
//! while the input has text or uploads; a click shows the draft in the channel as a local message
//! from you, drawn as the client draws messages (markdown, emojis, mentions), that only you see
//! and that is never sent.
//!
//! Here (task P.41) a click on the chat bar button "Preview Message" shows what is in the message
//! box, in the channel on screen, as a local message from you (`EPHEMERAL`, only you see it;
//! nothing is sent to Discord). The loader reads the draft from the client's memory (Windows x64,
//! `hooks::draft`) and hands it over as a field of the window [`DRAFT`], which is never drawn.
//! With an empty message box, or where the draft is not read, the button opens a window with a
//! field to paste or type the message in; it shows in the channel you last typed in or opened.
//! Each signed-in account has its own channel and author. Not ported: the draft's uploads, and
//! the button hiding while the input is empty.

use crate::commands::local_message;
use crate::state::dispatch_data;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton, ModalItem, Plugin,
    UiEvent, Val, Verdict,
};
use std::collections::HashMap;
use std::sync::Mutex;

pub const PLUGIN_ID: &str = "preview_message";
/// The chat bar button.
pub const BUTTON: &str = "preview_message";
/// The window, its field and buttons.
const WINDOW: &str = "preview_message";
/// The window that is never drawn: the loader's `ModalField` for it carries the message box's
/// text (`value`) and the channel on screen (`field`, an id; empty when unknown).
pub const DRAFT: &str = "draft";
const FIELD: &str = "message";
const PREVIEW: &str = "preview";
const CLOSE: &str = "close";

/// The channel a client request is about, when it is one the user is writing in or looking at:
/// `POST /channels/{id}/typing` or `GET /channels/{id}/messages`.
pub fn channel_of(method: &str, route: &str) -> Option<u64> {
    let path = route.split('?').next().unwrap_or(route);
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    match (method, parts.as_slice()) {
        ("POST", ["channels", id, "typing"]) | ("GET", ["channels", id, "messages"]) => {
            id.parse().ok()
        }
        _ => None,
    }
}

/// The account an event belongs to; 0 while none is known.
fn account(host: &dyn Host) -> u64 {
    host.self_id().unwrap_or(0)
}

#[derive(Default)]
struct State {
    /// The channel last typed in or opened, by account.
    channels: HashMap<u64, u64>,
    /// You, from `READY` (`user`), as the preview's author, by account.
    me: HashMap<u64, Val>,
    /// What the window's field held at the last button press.
    text: String,
}

pub struct PreviewMessage {
    manifest: Manifest,
    state: Mutex<State>,
}

impl PreviewMessage {
    pub fn new() -> PreviewMessage {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "PreviewMessage",
            env!("CARGO_PKG_VERSION"),
            "Lets you preview your message before sending it.",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Aria".into()];
        m.vencord = Some("PreviewMessage".into());
        m.menu = vec![
            MenuEntry::new(BUTTON, "preview-message")
                .with_icon("Eye")
                .in_menu(MenuKind::ChatBar),
        ];
        PreviewMessage {
            manifest: m,
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn open(&self, host: &mut dyn Host) {
        self.state().text.clear();
        let title = host.t("preview-message", &[]);
        let window = Modal::new(WINDOW, title.clone())
            .with(ModalItem::Muted(host.t("preview-message-hint", &[])))
            .field(FIELD, host.t("preview-message-field", &[]))
            .button(ModalButton::new(PREVIEW, host.t("preview-message", &[])).keep_open())
            .button(ModalButton::new(
                CLOSE,
                host.t("preview-message-close", &[]),
            ));
        if host.open_modal(window).is_err() {
            let body = host.t("preview-message-no-window", &[]);
            host.notify(&title, &body);
        }
    }

    /// Shows `text` in `channel` (none: the account's last one) as a local message from you.
    fn preview(&self, host: &mut dyn Host, channel: Option<u64>, text: &str) {
        let account = account(host);
        let (channel, me) = {
            let s = self.state();
            let last = s.channels.get(&account).copied();
            (channel.or(last), s.me.get(&account).cloned())
        };
        let title = host.t("preview-message", &[]);
        if text.trim().is_empty() {
            let body = host.t("preview-message-empty", &[]);
            host.notify(&title, &body);
            return;
        }
        let Some(channel) = channel else {
            let body = host.t("preview-message-no-channel", &[]);
            host.notify(&title, &body);
            return;
        };
        let mut frame = local_message(channel, text);
        if let Some(d) = frame.get_mut("d") {
            if let Some(me) = me {
                d.set("author", me);
            }
            if let Some(guild) = host.channel_guild(channel) {
                d.set("guild_id", Val::Str(guild.to_string()));
            }
        }
        host.emit_dispatch(frame);
    }
}

impl Default for PreviewMessage {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for PreviewMessage {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => channel_of(method, route).is_some(),
            EventKind::Dispatch { name } => *name == "READY",
            EventKind::Ui { name } => matches!(
                *name,
                "chat_bar_action" | "modal_field" | "modal_action" | "modal_closed"
            ),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest { method, route, .. } => {
                if let Some(c) = channel_of(method, route) {
                    self.state().channels.insert(account(host), c);
                }
            }
            Event::Dispatch { payload, .. } => {
                if let Some(user) = dispatch_data(payload).get("user") {
                    self.state().me.insert(account(host), user.clone());
                }
            }
            Event::Ui(UiEvent::ChatBarAction { entry: BUTTON }) => self.open(host),
            Event::Ui(UiEvent::ModalField {
                modal: DRAFT,
                field: channel,
                value,
            }) => self.preview(host, channel.parse().ok(), value),
            Event::Ui(UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD,
                value,
            }) => self.state().text = value.to_string(),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => {
                // Taken: a field left empty sends no `ModalField`, so the last text must go.
                let text = std::mem::take(&mut self.state().text);
                if action == PREVIEW {
                    self.preview(host, None, &text);
                }
            }
            Event::Ui(UiEvent::ModalClosed { modal: WINDOW, .. }) => self.state().text.clear(),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn ui(p: &PreviewMessage, host: &mut Rec, e: UiEvent<'_>) {
        p.on_event(host, Event::Ui(e));
    }

    fn typed(p: &PreviewMessage, host: &mut Rec, channel: u64) {
        let route = format!("/channels/{channel}/typing");
        p.on_event(
            host,
            Event::RestRequest {
                method: "POST",
                route: &route,
                body: None,
            },
        );
    }

    fn ready(p: &PreviewMessage, host: &mut Rec) {
        let mut payload =
            j(r#"{"op":0,"t":"READY","d":{"user":{"id":"1","username":"me","global_name":"Me"}}}"#);
        p.on_event(
            host,
            Event::Dispatch {
                name: "READY",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn preview_with(p: &PreviewMessage, host: &mut Rec, text: &str) {
        ui(
            p,
            host,
            UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD,
                value: text,
            },
        );
        ui(
            p,
            host,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: PREVIEW,
            },
        );
    }

    #[test]
    fn the_channels_written_in_or_opened_are_known() {
        assert_eq!(channel_of("POST", "/channels/5/typing"), Some(5));
        assert_eq!(channel_of("GET", "/channels/6/messages?limit=50"), Some(6));
        assert_eq!(channel_of("POST", "/channels/6/messages"), None);
        assert_eq!(channel_of("GET", "/users/@me"), None);
    }

    #[test]
    fn the_button_opens_the_window_and_preview_shows_a_local_message_from_you() {
        let p = PreviewMessage::new();
        let mut host = Rec {
            draws_modals: true,
            ..Rec::default()
        };
        host.channel_guilds.insert(5, 9);
        ready(&p, &mut host);
        typed(&p, &mut host, 5);
        ui(&p, &mut host, UiEvent::ChatBarAction { entry: BUTTON });
        assert_eq!(host.modals[0].id, WINDOW);
        preview_with(&p, &mut host, "**bold** <:e:1>");
        let frame = &host.dispatched[0];
        assert_eq!(frame.str_at(&["t"]), Some("MESSAGE_CREATE"));
        assert_eq!(frame.str_at(&["d", "content"]), Some("**bold** <:e:1>"));
        assert_eq!(frame.str_at(&["d", "channel_id"]), Some("5"));
        assert_eq!(frame.str_at(&["d", "guild_id"]), Some("9"));
        assert_eq!(frame.str_at(&["d", "author", "username"]), Some("me"));
        assert_eq!(
            frame.at(&["d", "flags"]).and_then(Val::as_i64),
            Some(1 << 6)
        );
        assert!(host.rest_calls.is_empty());
    }

    #[test]
    fn the_draft_is_previewed_at_once_as_the_account_on_screen() {
        let p = PreviewMessage::new();
        let mut host = Rec {
            draws_modals: true,
            ..Rec::default()
        };
        for (id, channel) in [(1u64, 5u64), (2, 6)] {
            host.self_id = Some(id);
            let mut payload = j(&format!(
                r#"{{"op":0,"t":"READY","d":{{"user":{{"id":"{id}"}}}}}}"#
            ));
            p.on_event(
                &mut host,
                Event::Dispatch {
                    name: "READY",
                    payload: &mut payload,
                    extra: &mut Vec::new(),
                },
            );
            typed(&p, &mut host, channel);
        }
        // The first account is in front again; its channel is known, or the loader names one.
        host.self_id = Some(1);
        for (field, want) in [("", "5"), ("77", "77")] {
            ui(
                &p,
                &mut host,
                UiEvent::ModalField {
                    modal: DRAFT,
                    field,
                    value: "a *draft*",
                },
            );
            let frame = host.dispatched.pop().unwrap();
            assert_eq!(frame.str_at(&["d", "content"]), Some("a *draft*"));
            assert_eq!(frame.str_at(&["d", "channel_id"]), Some(want));
            assert_eq!(frame.str_at(&["d", "author", "id"]), Some("1"));
        }
        assert!(host.modals.is_empty() && host.notes.is_empty());
        assert!(host.rest_calls.is_empty());
    }

    #[test]
    fn an_empty_field_or_no_channel_is_said() {
        let p = PreviewMessage::new();
        let mut host = Rec::default();
        preview_with(&p, &mut host, "hi");
        assert!(host.dispatched.is_empty());
        assert!(host.notes[0].1.starts_with("Open a channel"));
        typed(&p, &mut host, 5);
        // The last press's text is forgotten: an empty field sends no `ModalField`.
        ui(
            &p,
            &mut host,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: PREVIEW,
            },
        );
        assert_eq!(host.notes[1].1, "Type the message to preview first.");
        // No window on this host.
        ui(&p, &mut host, UiEvent::ChatBarAction { entry: BUTTON });
        assert_eq!(
            host.notes[2].1,
            "This build cannot open the preview window."
        );
    }
}
