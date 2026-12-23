//! PictureInPicture: play a message's video in a small window over the others (Vencord:
//! PictureInPicture, by Lumap).
//!
//! Vencord adds a button next to a video's Download button that clones the page's `<video>` and
//! asks the browser for picture-in-picture. Phoenix draws its videos itself, with no browser
//! element to hand over, so here (task 2.3.18) "Picture in Picture" is an entry of the message
//! menu: the message's first video goes to the loader's player ([`outside::play`]), which opens
//! a small window of its own, always on top, that can be moved and resized and plays the video
//! from Discord's CDN with the browser's own controls. `loop` (Vencord's setting, on by default)
//! starts it again at the end.
//!
//! Not as in Vencord: the button on the video itself (no element of the client's player is
//! reachable yet), and handing over the playback: the window starts at the beginning and the
//! client's own player is not paused (its position and pause are not located, `VideoPlayer`'s
//! methods have no names yet). Where no window can be opened (through the proxy, or without the
//! WebView2 runtime) the video's link is opened in the browser, or shown.

use crate::outside::{self, Video};
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Plugin, UiEvent, Val, Verdict,
};

pub const PLUGIN_ID: &str = "picture_in_picture";
/// The message menu entry.
const MENU_PIP: &str = "picture_in_picture";
/// Vencord's setting.
pub const SETTING_LOOP: &str = "loop";

fn is_video_type(content_type: &str) -> bool {
    content_type.starts_with("video/")
}

fn has_video_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or("");
    [".mp4", ".webm", ".mov", ".m4v"]
        .iter()
        .any(|ext| path.ends_with(ext))
}

fn size_of(v: &Val) -> Option<(u32, u32)> {
    let side = |k| {
        v.get(k)
            .and_then(Val::as_i64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n > 0)
    };
    Some((side("width")?, side("height")?))
}

/// The first video of `message`, `(url, size)`: a video attachment (by its type, else its name),
/// else the video of a video or GIF embed, as Discord's media proxy serves it (`proxy_url`; a
/// site's own player page is not a video). Only `https` links.
pub fn video_of(message: &Val) -> Option<(String, Option<(u32, u32)>)> {
    for a in message.get("attachments").map(Val::as_list).unwrap_or(&[]) {
        let typed = a.str_at(&["content_type"]).is_some_and(is_video_type);
        let named = a.str_at(&["filename"]).is_some_and(has_video_name);
        if (typed || named)
            && let Some(url) = a
                .str_at(&["url"])
                .or_else(|| a.str_at(&["proxy_url"]))
                .filter(|u| u.starts_with("https://"))
        {
            return Some((url.to_string(), size_of(a)));
        }
    }
    for e in message.get("embeds").map(Val::as_list).unwrap_or(&[]) {
        if let Some(video) = e.get("video")
            && let Some(url) = video
                .str_at(&["proxy_url"])
                .filter(|u| u.starts_with("https://"))
        {
            return Some((url.to_string(), size_of(video)));
        }
    }
    None
}

/// The message at `message` in `channel`, from Discord.
fn message(host: &mut dyn Host, channel: u64, message: u64) -> Option<Val> {
    let route = format!("/channels/{channel}/messages?limit=1&around={message}");
    match host.rest("GET", &route, None).ok()? {
        HostResponse {
            status: 200..=299,
            body: Some(page),
            ..
        } => page
            .as_list()
            .iter()
            .find(|m| m.id_at(&["id"]) == Some(message))
            .cloned(),
        _ => None,
    }
}

pub struct PictureInPicture {
    manifest: Manifest,
}

impl PictureInPicture {
    pub fn new() -> PictureInPicture {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "PictureInPicture",
            env!("CARGO_PKG_VERSION"),
            "Adds picture in picture to videos",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Lumap".into()];
        m.vencord = Some("PictureInPicture".into());
        m.menu = vec![
            MenuEntry::new(MENU_PIP, "menu-picture-in-picture")
                .with_icon("WindowTop")
                .when(MenuWhen::HasVideos),
        ];
        PictureInPicture { manifest: m }
    }

    fn start(&self, host: &mut dyn Host, channel: u64, message_id: u64) {
        let title = host.t("menu-picture-in-picture", &[]);
        let Some((url, size)) = message(host, channel, message_id)
            .as_ref()
            .and_then(video_of)
        else {
            let body = host.t("notice-no-video", &[]);
            host.notify(&title, &body);
            return;
        };
        let looping = host
            .setting(SETTING_LOOP)
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let video = Video {
            url,
            size,
            looping,
            title: title.clone(),
        };
        if !outside::play(&video) {
            outside::open_or_tell(host, &title, &video.url);
        }
    }
}

impl Default for PictureInPicture {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for PictureInPicture {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Ui { name } if *name == "menu_action")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::MenuAction {
            entry: MENU_PIP,
            channel_id,
            message_id,
        }) = event
        {
            self.start(host, channel_id, message_id);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const CHANNEL: u64 = 10;
    const MESSAGE: u64 = 20;
    const MP4: &str = "https://cdn.discordapp.com/attachments/10/30/clip.mp4";

    fn host_with(message: &str) -> Rec {
        let mut host = Rec::default();
        let mut ok = HostResponse::new(200);
        ok.body = Some(j(&format!("[{message}]")));
        host.rest_answers.insert(
            format!("GET /channels/{CHANNEL}/messages?limit=1&around={MESSAGE}"),
            ok,
        );
        host
    }

    fn click(p: &PictureInPicture, host: &mut Rec) {
        p.on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_PIP,
                channel_id: CHANNEL,
                message_id: MESSAGE,
            }),
        );
    }

    #[test]
    fn the_first_video_is_an_attachment_then_an_embeds_proxied_video() {
        let typed = j(&format!(
            r#"{{"attachments":[{{"filename":"a.png","content_type":"image/png","url":"https://cdn.discordapp.com/a.png"}},{{"filename":"clip","content_type":"video/mp4","url":"{MP4}","width":1280,"height":720}}]}}"#
        ));
        assert_eq!(video_of(&typed), Some((MP4.to_string(), Some((1280, 720)))));
        let named = j(
            r#"{"attachments":[{"filename":"Clip.WEBM","proxy_url":"https://media.discordapp.net/x/Clip.WEBM"}]}"#,
        );
        assert_eq!(
            video_of(&named),
            Some(("https://media.discordapp.net/x/Clip.WEBM".to_string(), None))
        );
        let embed = j(
            r#"{"attachments":[],"embeds":[{"type":"gifv","url":"https://tenor.com/view/x","video":{"url":"https://media.tenor.com/x.mp4","proxy_url":"https://images-ext-1.discordapp.net/external/x/x.mp4","width":498,"height":280}}]}"#,
        );
        assert_eq!(
            video_of(&embed),
            Some((
                "https://images-ext-1.discordapp.net/external/x/x.mp4".to_string(),
                Some((498, 280))
            ))
        );
        let none = j(
            r#"{"attachments":[{"filename":"a.png","url":"https://cdn.discordapp.com/a.png"}],"embeds":[{"type":"video","video":{"url":"https://www.youtube.com/embed/x"}}]}"#,
        );
        assert_eq!(video_of(&none), None, "a site's player is not a video");
        let plain =
            j(r#"{"attachments":[{"filename":"c.mp4","url":"http://cdn.discordapp.com/c.mp4"}]}"#);
        assert_eq!(video_of(&plain), None, "https only");
    }

    #[test]
    fn without_a_player_the_link_is_shown_and_without_a_video_a_notice() {
        // No player is set in this test binary: the link goes to the notification.
        let p = PictureInPicture::new();
        assert_eq!(p.manifest().menu[0].id, MENU_PIP);
        assert!(p.wants(&EventKind::Ui {
            name: "menu_action"
        }));
        let mut host = host_with(&format!(
            r#"{{"id":"{MESSAGE}","attachments":[{{"filename":"clip.mp4","url":"{MP4}"}}]}}"#
        ));
        click(&p, &mut host);
        assert_eq!(host.notes.len(), 1);
        assert_eq!(host.notes[0].1, MP4);

        let mut host = host_with(&format!(r#"{{"id":"{MESSAGE}","attachments":[]}}"#));
        click(&p, &mut host);
        assert_eq!(host.notes.len(), 1);
        assert_eq!(host.notes[0].1, "This message has no video to play.");
    }
}
