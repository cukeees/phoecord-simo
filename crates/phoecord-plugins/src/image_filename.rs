//! ImageFilename: an image's file name (Vencord: ImageFilename).
//!
//! Ported from Vencord `src/plugins/imageFilename/index.ts` (GPL-3.0-or-later, Copyright (c) 2025
//! Vendicated and contributors; author Ven). Vencord gives each image in chat a tooltip: its file
//! name, the last part of its link's path, when the path ends in `.png`, `.jpg`, `.jpeg`, `.gif`,
//! `.webp` or `.avif`; the whole link with `showFullUrl` on, and always for a GIF of Tenor, Giphy
//! or Imgur, whose file names say nothing.
//!
//! Here (task P.52) Phoenix has no tooltip layer a plugin can use, so the message menu gets
//! "Image File Names": it asks Discord for the message and shows the same text Vencord's tooltip
//! would for each of its images (attachments, then embed pictures), one per line, in a window
//! over the client. A desktop notification is only the fallback: on the proxy transport it is a
//! Windows toast of an app that is not registered, which does not show (found live on Stable
//! 2.0.101321, 2026-12-13). A message that could not be read says so, in the log and in the
//! window, instead of "no images". Not ported: the tooltip itself (no hook on hovering an image
//! yet).

use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Modal, ModalButton,
    ModalItem, Plugin, UiEvent, Val, Verdict,
};

const PLUGIN_ID: &str = "image_filename";
/// The message menu entry.
const MENU_NAMES: &str = "image_filenames";
/// The window's id and its Close button.
const WINDOW: &str = "image_filenames";
/// Vencord's `ImageExtensionRe`.
const EXTENSIONS: [&str; 6] = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif"];
/// Vencord's `GifHostRegex`: these hosts and their subdomains.
const GIF_HOSTS: [&str; 3] = ["tenor.com", "giphy.com", "imgur.com"];

fn host_and_path(url: &str) -> Option<(&str, &str)> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..end].rsplit('@').next().unwrap_or("");
    let host = host.split(':').next().unwrap_or("");
    let tail = &rest[end..];
    let path = tail.split(['?', '#']).next().unwrap_or("");
    (!host.is_empty()).then_some((host, path))
}

fn is_gif_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    GIF_HOSTS
        .iter()
        .any(|g| host == *g || host.ends_with(&format!(".{g}")))
}

/// Vencord's `getTitle` for the image at `src`: its file name, or `src` itself for a GIF host or
/// with `full` (`showFullUrl`); `None` when the link does not end in an image's extension.
pub fn title(src: &str, full: bool) -> Option<String> {
    let (host, path) = host_and_path(src)?;
    let gif = is_gif_host(host);
    let lower = path.to_ascii_lowercase();
    if !gif && !EXTENSIONS.iter().any(|e| lower.ends_with(e)) {
        return None;
    }
    if gif || full {
        Some(src.to_string())
    } else {
        path.rsplit('/').next().map(str::to_string)
    }
}

/// The links of `message`'s images: attachments, then each embed's link, picture and thumbnail.
pub fn image_links(message: &Val) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |u: Option<&str>| {
        if let Some(u) = u
            && !out.iter().any(|o| o == u)
        {
            out.push(u.to_string());
        }
    };
    for a in message.get("attachments").map(Val::as_list).unwrap_or(&[]) {
        add(a.str_at(&["url"]).or_else(|| a.str_at(&["proxy_url"])));
    }
    for e in message.get("embeds").map(Val::as_list).unwrap_or(&[]) {
        if matches!(e.str_at(&["type"]), Some("image" | "gifv")) {
            add(e.str_at(&["url"]));
        }
        add(e.str_at(&["image", "url"]));
        add(e.str_at(&["thumbnail", "url"]));
    }
    out
}

fn fetch(host: &mut dyn Host, channel: u64, id: u64) -> Option<Val> {
    let route = format!("/channels/{channel}/messages?limit=1&around={id}");
    match host.rest("GET", &route, None).ok()? {
        HostResponse {
            status: 200..=299,
            body: Some(page),
            ..
        } => page
            .as_list()
            .iter()
            .find(|m| m.id_at(&["id"]) == Some(id))
            .cloned(),
        _ => None,
    }
}

pub struct ImageFilename {
    manifest: Manifest,
}

impl ImageFilename {
    pub fn new() -> ImageFilename {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ImageFilename",
            env!("CARGO_PKG_VERSION"),
            "Display the file name of images & GIFs as a tooltip when hovering over them",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Ven".into()];
        m.vencord = Some("ImageFilename".into());
        m.menu = vec![
            MenuEntry::new(MENU_NAMES, "menu-image-filenames")
                .with_icon("ImageText")
                .when(MenuWhen::HasImages),
        ];
        ImageFilename { manifest: m }
    }

    fn show(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let full = host
            .setting("showFullUrl")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let head = host.t("menu-image-filenames", &[]);
        let lines: Vec<String> = match fetch(host, channel, id) {
            Some(m) => image_links(&m)
                .iter()
                .filter_map(|u| title(u, full))
                .collect(),
            None => {
                host.log(&format!(
                    "image_filename: message {id} in channel {channel} could not be read \
                     (GET /channels/{channel}/messages?limit=1&around={id} failed or did not list it)"
                ));
                let body = host.t("image-filename-unreadable", &[]);
                return Self::window(host, &head, &[body]);
            }
        };
        host.log(&format!(
            "image_filename: message {id}: {} image name(s)",
            lines.len()
        ));
        if lines.is_empty() {
            let body = host.t("image-filename-none", &[]);
            return Self::window(host, &head, &[body]);
        }
        Self::window(host, &head, &lines);
    }

    /// `lines` in a window over the client; a notification when no window can be drawn.
    fn window(host: &mut dyn Host, head: &str, lines: &[String]) {
        let mut modal = Modal::new(WINDOW, head);
        for line in lines {
            modal = modal.with(ModalItem::Text(line.clone()));
        }
        let close = host.t("image-filename-close", &[]);
        modal = modal.button(ModalButton::new("close", close).tone(ButtonTone::Primary));
        if let Err(e) = host.open_modal(modal) {
            host.log(&format!("image_filename: no window ({e}); notifying"));
            host.notify(head, &lines.join("\n"));
        }
    }
}

impl Default for ImageFilename {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ImageFilename {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Ui { name } if *name == "menu_action")
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::MenuAction {
            entry: MENU_NAMES,
            channel_id,
            message_id,
        }) = event
        {
            self.show(host, channel_id, message_id);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    #[test]
    fn titles_are_made_as_vencord_makes_them() {
        let png = "https://cdn.discordapp.com/attachments/1/2/Cat%20Photo.PNG?ex=1";
        assert_eq!(title(png, false).as_deref(), Some("Cat%20Photo.PNG"));
        assert_eq!(title(png, true).as_deref(), Some(png));
        let tenor = "https://media.tenor.com/abc/tenor.mp4";
        assert_eq!(title(tenor, false).as_deref(), Some(tenor));
        assert_eq!(
            title("https://i.imgur.com/x", false).as_deref(),
            Some("https://i.imgur.com/x")
        );
        assert_eq!(
            title("https://cdn.discordapp.com/a/b/file.zip", false),
            None
        );
        assert_eq!(title("https://nottenor.com/a.txt", false), None);
        assert_eq!(title("not a link", false), None);
    }

    fn host_with(message: &str) -> Rec {
        let mut host = Rec {
            draws_modals: true,
            ..Rec::default()
        };
        let mut ok = HostResponse::new(200);
        ok.body = Some(j(&format!("[{message}]")));
        host.rest_answers
            .insert("GET /channels/10/messages?limit=1&around=20".into(), ok);
        host
    }

    fn click(host: &mut Rec) {
        ImageFilename::new().on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_NAMES,
                channel_id: 10,
                message_id: 20,
            }),
        );
    }

    fn lines(host: &Rec) -> Vec<String> {
        host.modals[0]
            .body
            .iter()
            .filter_map(|i| match i {
                ModalItem::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_entry_lists_the_names_of_the_messages_images() {
        let message = r#"{"id":"20","attachments":[
            {"url":"https://cdn.discordapp.com/attachments/1/2/a.png?ex=1"},
            {"url":"https://cdn.discordapp.com/attachments/1/3/notes.txt"}],
            "embeds":[{"type":"gifv","url":"https://tenor.com/view/cat-123"},
                      {"type":"rich","image":{"url":"https://example.org/i/b.webp"}}]}"#;
        let mut host = host_with(message);
        click(&mut host);
        assert_eq!(host.modals[0].title, "Image File Names");
        assert_eq!(
            lines(&host),
            ["a.png", "https://tenor.com/view/cat-123", "b.webp"]
        );
        assert!(host.notes.is_empty());
        let mut full = host_with(message);
        full.settings.insert("showFullUrl".into(), Val::Bool(true));
        click(&mut full);
        assert!(lines(&full)[0].starts_with("https://cdn.discordapp.com/attachments/1/2/a.png"));
        let mut none = host_with(r#"{"id":"20","content":"hi"}"#);
        click(&mut none);
        assert_eq!(lines(&none), ["This message has no images."]);
    }

    #[test]
    fn without_a_window_the_names_go_to_a_notification() {
        let mut host = host_with(r#"{"id":"20","attachments":[{"url":"https://x.org/a.png"}]}"#);
        host.draws_modals = false;
        click(&mut host);
        assert_eq!(host.notes, [("Image File Names".into(), "a.png".into())]);
    }

    #[test]
    fn an_unreadable_message_is_not_reported_as_having_no_images() {
        let mut host = Rec {
            draws_modals: true,
            ..Rec::default()
        };
        click(&mut host);
        assert_eq!(lines(&host), ["The message could not be read."]);
        assert!(host.logs.iter().any(|l| l.contains("could not be read")));
    }
}
