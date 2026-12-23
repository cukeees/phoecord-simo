//! JumpToTop: get to a channel's first message (Vencord: JumpToTop).
//!
//! Ported from Vencord `src/plugins/jumpToTop/index.tsx` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; author Kaerion). Vencord adds a "Jump to Top" button to the
//! channel header's toolbar; it asks the client to jump to the message whose id is the channel's
//! (nothing is older), which shows the channel from its first message. Forum posts get no button.
//!
//! Here (task P.60) Phoenix's header toolbar and its jump are not reachable, so "Jump to Top" is
//! a button over the chat input (for the channel you last typed in or opened) and an entry of the
//! channel menu. It asks Discord for the channel's first message and shows, in that channel, a
//! local message only you see with the link to it (`https://discord.com/channels/…`); clicking
//! the link is the client's own jump to a message. Not ported: the header button and the jump
//! without a click on a link.

use crate::commands::local_message;
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::sync::Mutex;

const PLUGIN_ID: &str = "jump_to_top";
/// The button over the chat input.
const BUTTON: &str = "jump_to_top";
/// The channel menu entry.
const MENU: &str = "jump_to_top_channel";

/// The channel of `GET /channels/{id}/messages` or `POST /channels/{id}/typing`: the one shown.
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

/// The link to message `id` of `channel` (in `guild`, or a DM).
pub fn message_link(guild: Option<u64>, channel: u64, id: u64) -> String {
    let place = guild.map_or_else(|| "@me".to_string(), |g| g.to_string());
    format!("https://discord.com/channels/{place}/{channel}/{id}")
}

pub struct JumpToTop {
    manifest: Manifest,
    /// The channel last typed in or opened.
    shown: Mutex<Option<u64>>,
}

impl JumpToTop {
    pub fn new() -> JumpToTop {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "JumpToTop",
            env!("CARGO_PKG_VERSION"),
            "Adds a button to jump to the first message in a channel",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Kaerion".into()];
        m.vencord = Some("JumpToTop".into());
        m.menu = vec![
            MenuEntry::new(BUTTON, "jump-to-top")
                .with_icon("ArrowLargeUp")
                .in_menu(MenuKind::ChatBar),
            MenuEntry::new(MENU, "jump-to-top")
                .with_icon("ArrowLargeUp")
                .in_menu(MenuKind::Channel),
        ];
        JumpToTop {
            manifest: m,
            shown: Mutex::new(None),
        }
    }

    fn shown(&self) -> std::sync::MutexGuard<'_, Option<u64>> {
        self.shown.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The id of `channel`'s first message: Discord's oldest after id 0, else the channel's own
    /// id (Vencord's: nothing is older).
    fn first(&self, host: &mut dyn Host, channel: u64) -> u64 {
        let route = format!("/channels/{channel}/messages?after=0&limit=1");
        match host.rest("GET", &route, None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(page),
                ..
            }) => page
                .as_list()
                .iter()
                .filter_map(|m| m.id_at(&["id"]))
                .min()
                .unwrap_or(channel),
            _ => channel,
        }
    }

    fn jump(&self, host: &mut dyn Host, channel: Option<u64>, guild: Option<u64>) {
        let Some(channel) = channel else {
            let title = host.t("jump-to-top", &[]);
            let body = host.t("jump-to-top-no-channel", &[]);
            host.notify(&title, &body);
            return;
        };
        let guild = guild.or_else(|| host.channel_guild(channel));
        let id = self.first(host, channel);
        let link = message_link(guild, channel, id);
        let text = host.t("jump-to-top-link", &[("link", &link)]);
        let mut frame = local_message(channel, &text);
        if let (Some(d), Some(g)) = (frame.get_mut("d"), guild) {
            d.set("guild_id", Val::Str(g.to_string()));
        }
        host.emit_dispatch(frame);
    }
}

impl Default for JumpToTop {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for JumpToTop {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => channel_of(method, route).is_some(),
            EventKind::Ui { name } => {
                matches!(*name, "chat_bar_action" | "channel_menu_action")
            }
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest { method, route, .. } => {
                if let Some(c) = channel_of(method, route) {
                    *self.shown() = Some(c);
                }
            }
            Event::Ui(UiEvent::ChatBarAction { entry: BUTTON }) => {
                let channel = *self.shown();
                self.jump(host, channel, None);
            }
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU,
                channel_id,
                guild_id,
            }) => self.jump(host, Some(channel_id), guild_id),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rec;

    #[test]
    fn links_name_the_server_or_a_dm() {
        assert_eq!(
            message_link(Some(1), 2, 3),
            "https://discord.com/channels/1/2/3"
        );
        assert_eq!(
            message_link(None, 2, 3),
            "https://discord.com/channels/@me/2/3"
        );
    }

    #[test]
    fn the_button_links_the_first_message_of_the_channel_shown() {
        let p = JumpToTop::new();
        let mut host = Rec::default().answer(
            "GET",
            "/channels/5/messages?after=0&limit=1",
            200,
            r#"[{"id":"77"}]"#,
        );
        host.channel_guilds.insert(5, 9);
        p.on_event(
            &mut host,
            Event::RestRequest {
                method: "GET",
                route: "/channels/5/messages?limit=50",
                body: None,
            },
        );
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ChatBarAction { entry: BUTTON }),
        );
        let frame = &host.dispatched[0];
        assert_eq!(frame.str_at(&["d", "channel_id"]), Some("5"));
        assert_eq!(frame.str_at(&["d", "guild_id"]), Some("9"));
        assert!(
            frame
                .str_at(&["d", "content"])
                .unwrap()
                .contains("https://discord.com/channels/9/5/77")
        );
    }

    #[test]
    fn the_channel_menu_falls_back_to_the_channel_id_and_no_channel_is_said() {
        let p = JumpToTop::new();
        let mut host = Rec::default();
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU,
                channel_id: 6,
                guild_id: None,
            }),
        );
        assert!(
            host.dispatched[0]
                .str_at(&["d", "content"])
                .unwrap()
                .contains("https://discord.com/channels/@me/6/6")
        );
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ChatBarAction { entry: BUTTON }),
        );
        assert_eq!(host.dispatched.len(), 1);
        assert!(host.notes[0].1.starts_with("Open a channel"));
    }
}
