//! BiggerStreamPreview: see a stream's preview at a large size (Vencord: BiggerStreamPreview).
//!
//! Adapted from Vencord `src/plugins/biggerStreamPreview/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) 2022 Vendicated and contributors; author phil). Vencord adds "View Stream Preview" to the
//! menus of a user and of a stream and opens the picture in an image window. Here (task 2.3.18)
//! the entry is in a user's menu; there is no stream menu to add to. Vencord asks the client's
//! stores who streams and for the picture; this plugin notes the voice states with `self_stream`
//! (`READY`, `READY_SUPPLEMENTAL`, `GUILD_CREATE`, `CALL_CREATE`, `VOICE_STATE_UPDATE`) and asks
//! Discord's `GET /streams/{key}/preview` for the picture's link. Traffic is never changed.
//!
//! The entry is in every user's menu (an entry cannot be hidden per user): for someone who is not
//! known to stream, or whose stream has no preview yet, a notification says so. Where no window
//! can be drawn (through the proxy), the picture's link is opened or shown.

use crate::outside;
use crate::state::dispatch_data;
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton, Plugin,
    UiEvent, Val, Verdict,
};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

const PLUGIN_ID: &str = "bigger_stream_preview";
/// The user menu entry.
const MENU_PREVIEW: &str = "view_stream_preview";
/// The window's id and its button.
const WINDOW: &str = "stream_preview";
const BUTTON_CLOSE: &str = "close";
/// How big the window shows the preview: 16:9, as wide as a window gets.
const SIZE: (u32, u32) = (960, 540);

/// Where a stream is: the server (`None` in a call) and the voice channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stream {
    guild: Option<u64>,
    channel: u64,
}

/// Discord's name for the stream of `user`.
fn key(stream: Stream, user: u64) -> String {
    match stream.guild {
        Some(guild) => format!("guild:{guild}:{}:{user}", stream.channel),
        None => format!("call:{}:{user}", stream.channel),
    }
}

/// Who is streaming, by user id.
#[derive(Default)]
struct Streams(HashMap<u64, Stream>);

impl Streams {
    /// One voice state of `guild`: it starts, moves or ends its user's stream.
    fn state(&mut self, guild: Option<u64>, state: &Val) {
        let Some(user) = state.id_at(&["user_id"]) else {
            return;
        };
        let streams = state.at(&["self_stream"]).and_then(Val::as_bool) == Some(true);
        match state.id_at(&["channel_id"]) {
            Some(channel) if streams => {
                self.0.insert(user, Stream { guild, channel });
            }
            _ => {
                self.0.remove(&user);
            }
        }
    }

    fn list(&mut self, guild: Option<u64>, of: &Val) {
        for state in of.get("voice_states").map(Val::as_list).unwrap_or(&[]) {
            self.state(guild, state);
        }
    }

    /// One dispatch; `only` when the client has no other account signed in.
    fn observe(&mut self, name: &str, d: &Val, only: bool) {
        match name {
            "READY" | "READY_SUPPLEMENTAL" => {
                let guilds = d.get("guilds").map(Val::as_list).unwrap_or(&[]);
                if name == "READY" {
                    // A stream anywhere else is one the other account sees.
                    self.0.retain(|_, stream| {
                        !only && guilds.iter().all(|g| g.id_at(&["id"]) != stream.guild)
                    });
                }
                for guild in guilds {
                    self.list(guild.id_at(&["id"]), guild);
                }
            }
            "GUILD_CREATE" => self.list(d.id_at(&["id"]), d),
            "CALL_CREATE" => self.list(None, d),
            "VOICE_STATE_UPDATE" => self.state(d.id_at(&["guild_id"]), d),
            "VOICE_STATE_UPDATE_BATCH" => self.list(d.id_at(&["guild_id"]), d),
            // Changes in servers that are not open, as deltas.
            "PASSIVE_UPDATE_V2" => {
                let guild = d.id_at(&["guild_id"]);
                for state in d
                    .get("updated_voice_states")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                {
                    self.state(guild, state);
                }
                for user in d
                    .get("removed_voice_states")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                    .iter()
                    .filter_map(Val::snowflake)
                {
                    self.0.remove(&user);
                }
            }
            _ => {}
        }
    }
}

const EVENTS: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "GUILD_CREATE",
    "CALL_CREATE",
    "VOICE_STATE_UPDATE",
    "VOICE_STATE_UPDATE_BATCH",
    "PASSIVE_UPDATE_V2",
];

/// The link of the preview of the stream `key`, from Discord.
fn preview(host: &mut dyn Host, key: &str) -> Option<String> {
    let route = format!("/streams/{key}/preview");
    match host.rest("GET", &route, None).ok()? {
        HostResponse {
            status: 200..=299,
            body: Some(body),
            ..
        } => body
            .str_at(&["url"])
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned),
        _ => None,
    }
}

pub struct BiggerStreamPreview {
    manifest: Manifest,
    streams: Mutex<Streams>,
}

impl BiggerStreamPreview {
    pub fn new() -> BiggerStreamPreview {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BiggerStreamPreview",
            env!("CARGO_PKG_VERSION"),
            "This plugin allows you to enlarge stream previews",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["phil".into()];
        m.vencord = Some("BiggerStreamPreview".into());
        m.menu = vec![
            MenuEntry::new(MENU_PREVIEW, "menu-stream-preview")
                .with_icon("ScreenStream")
                .in_menu(MenuKind::User),
        ];
        BiggerStreamPreview {
            manifest: m,
            streams: Mutex::default(),
        }
    }

    fn streams(&self) -> MutexGuard<'_, Streams> {
        self.streams.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn show(&self, host: &mut dyn Host, user: u64) {
        let title = host.t("menu-stream-preview", &[]);
        // The lock is not held over the request.
        let stream = self.streams().0.get(&user).copied();
        let Some(stream) = stream else {
            let body = host.t("notice-not-streaming", &[]);
            host.notify(&title, &body);
            return;
        };
        let Some(url) = preview(host, &key(stream, user)) else {
            let body = host.t("notice-no-preview", &[]);
            host.notify(&title, &body);
            return;
        };
        let window = Modal::new(WINDOW, title.clone())
            .image(url.clone(), SIZE.0, SIZE.1)
            .button(
                ModalButton::new(BUTTON_CLOSE, host.t("stream-preview-close", &[]))
                    .tone(ButtonTone::Primary),
            );
        if host.open_modal(window).is_err() {
            outside::open_or_tell(host, &title, &url);
        }
    }
}

impl Default for BiggerStreamPreview {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BiggerStreamPreview {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => EVENTS.contains(name),
            EventKind::Ui { name } => *name == "user_menu_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } => {
                let only = host.self_ids().len() < 2;
                self.streams().observe(name, dispatch_data(payload), only);
            }
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_PREVIEW,
                user_id,
                ..
            }) => self.show(host, user_id),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::ModalItem;

    const URL: &str = "https://images-ext-1.discordapp.net/stream/preview.jpg";

    fn dispatch(p: &BiggerStreamPreview, h: &mut Rec, name: &str, d: &str) {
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

    fn click(p: &BiggerStreamPreview, h: &mut Rec, user: u64) {
        p.on_event(
            h,
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_PREVIEW,
                user_id: user,
                guild_id: None,
                channel_id: None,
            }),
        );
    }

    fn host(route: &str, draws: bool) -> Rec {
        let mut host = Rec {
            draws_modals: draws,
            ..Rec::default()
        };
        let mut ok = HostResponse::new(200);
        ok.body = Some(j(&format!(r#"{{"url":"{URL}"}}"#)));
        host.rest_answers.insert(format!("GET {route}"), ok);
        host
    }

    #[test]
    fn a_second_accounts_login_keeps_the_first_ones_streams() {
        let p = BiggerStreamPreview::new();
        let mut h = host("/streams/guild:1:20:7/preview", true);
        h.self_id = Some(3);
        h.other_accounts = vec![4];
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"guild_id":"1","channel_id":"20","user_id":"7","self_stream":true}"#,
        );
        dispatch(&p, &mut h, "READY", r#"{"guilds":[{"id":"2"}]}"#);
        click(&p, &mut h, 7);
        assert_eq!(h.modals.len(), 1);
        // The first account again, with nobody streaming.
        dispatch(&p, &mut h, "READY", r#"{"guilds":[{"id":"1"}]}"#);
        click(&p, &mut h, 7);
        assert_eq!(h.modals.len(), 1);
    }

    #[test]
    fn a_stream_in_a_server_opens_its_preview_in_a_window() {
        let p = BiggerStreamPreview::new();
        assert_eq!(p.manifest().menu[0].menu, MenuKind::User);
        let mut h = host("/streams/guild:1:20:7/preview", true);
        dispatch(
            &p,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"guild_id":"1","channel_id":"20","user_id":"7","self_stream":true}"#,
        );
        click(&p, &mut h, 7);
        assert_eq!(h.modals.len(), 1);
        assert_eq!(h.modals[0].check(), Ok(()));
        assert!(h.modals[0].body.iter().any(|i| matches!(
            i,
            ModalItem::Image { url, width: 960, height: 540 } if url == URL
        )));
        assert!(h.notes.is_empty());
    }

    #[test]
    fn streams_are_known_from_ready_guild_create_and_calls() {
        for (name, d, route) in [
            (
                "READY",
                r#"{"guilds":[{"id":"1","voice_states":[{"user_id":"7","channel_id":"20","self_stream":true}]}]}"#,
                "/streams/guild:1:20:7/preview",
            ),
            (
                "READY_SUPPLEMENTAL",
                r#"{"guilds":[{"id":"2","voice_states":[{"user_id":"7","channel_id":"21","self_stream":true}]}]}"#,
                "/streams/guild:2:21:7/preview",
            ),
            (
                "GUILD_CREATE",
                r#"{"id":"3","voice_states":[{"user_id":"7","channel_id":"22","self_stream":true}]}"#,
                "/streams/guild:3:22:7/preview",
            ),
            (
                "CALL_CREATE",
                r#"{"channel_id":"23","voice_states":[{"user_id":"7","channel_id":"23","self_stream":true}]}"#,
                "/streams/call:23:7/preview",
            ),
        ] {
            let p = BiggerStreamPreview::new();
            let mut h = host(route, true);
            dispatch(&p, &mut h, name, d);
            click(&p, &mut h, 7);
            assert_eq!(h.modals.len(), 1, "{name}");
        }
    }

    #[test]
    fn passive_updates_and_batches_start_and_end_streams() {
        let p = BiggerStreamPreview::new();
        let mut h = host("/streams/guild:4:24:7/preview", true);
        dispatch(
            &p,
            &mut h,
            "PASSIVE_UPDATE_V2",
            r#"{"guild_id":"4","updated_voice_states":[{"user_id":"7","channel_id":"24","self_stream":true}]}"#,
        );
        click(&p, &mut h, 7);
        assert_eq!(h.modals.len(), 1);
        dispatch(
            &p,
            &mut h,
            "PASSIVE_UPDATE_V2",
            r#"{"guild_id":"4","removed_voice_states":["7"]}"#,
        );
        click(&p, &mut h, 7);
        assert_eq!(h.modals.len(), 1, "ended");
    }

    #[test]
    fn a_stream_that_ended_or_never_was_gives_a_notice_and_no_request() {
        let p = BiggerStreamPreview::new();
        let mut h = host("/streams/guild:1:20:7/preview", true);
        let on = r#"{"guild_id":"1","channel_id":"20","user_id":"7","self_stream":true}"#;
        for end in [
            r#"{"guild_id":"1","channel_id":"20","user_id":"7","self_stream":false}"#,
            r#"{"guild_id":"1","channel_id":null,"user_id":"7"}"#,
        ] {
            dispatch(&p, &mut h, "VOICE_STATE_UPDATE", on);
            dispatch(&p, &mut h, "VOICE_STATE_UPDATE", end);
            click(&p, &mut h, 7);
        }
        dispatch(&p, &mut h, "VOICE_STATE_UPDATE", on);
        dispatch(&p, &mut h, "READY", r#"{"guilds":[]}"#);
        click(&p, &mut h, 7);
        click(&p, &mut h, 8);
        assert!(h.rest_calls.is_empty());
        assert!(h.modals.is_empty());
        assert_eq!(h.notes.len(), 4);
        assert_ne!(h.notes[0].1, "notice-not-streaming", "the notice has text");
    }

    #[test]
    fn without_a_preview_a_notice_and_without_a_window_the_link() {
        let p = BiggerStreamPreview::new();
        let state = r#"{"channel_id":"23","user_id":"7","self_stream":true}"#;

        let mut h = Rec {
            draws_modals: true,
            ..Rec::default()
        };
        dispatch(&p, &mut h, "VOICE_STATE_UPDATE", state);
        click(&p, &mut h, 7);
        assert!(h.modals.is_empty());
        assert_eq!(h.notes.len(), 1);
        assert_ne!(h.notes[0].1, "notice-no-preview", "the notice has text");

        let mut h = host("/streams/call:23:7/preview", false);
        click(&p, &mut h, 7);
        assert_eq!(h.notes.len(), 1);
        assert_eq!(h.notes[0].1, URL);
    }
}
