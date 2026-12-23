//! ReverseImageSearch: search an image of a message with a reverse image search engine (Vencord:
//! ReverseImageSearch).
//!
//! Ported from Vencord `src/plugins/reverseImageSearch/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; authors Ven, Nuckyz). Vencord adds "Search Image" to the
//! message menu of an image and to the image menu, with a submenu of seven engines ([`ENGINES`])
//! and "All"; an engine opens its page with the image's link appended, as
//! `encodeURIComponent` writes it. The link is the image's own (its `href`, else its `src`),
//! unchanged. No settings.
//!
//! Here (task 2.4.14) Phoenix has no image menu (task 2.3.11's menus are the message, user,
//! channel and server ones), so "Search Image" is in the message menu. A click reads the message
//! (`GET /channels/{id}/messages?limit=1&around={id}`) and takes its first image ([`image_of`]):
//! an image attachment, else an image embed. The submenu is a window ([`Host::open_modal`]) with
//! a button per engine and "All"; a button opens the engine's page in the browser
//! ([`crate::outside`]). Where no window can be drawn (through the proxy), the first engine's
//! link is opened or shown. A message without an image says so.
//!
//! Not ported: the image menu itself, and choosing among several images of one message (the first
//! is searched).

use crate::outside::{self, encode_uri_component};
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    ButtonTone, CloseReason, Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Modal,
    ModalButton, Plugin, UiEvent, Val, Verdict,
};
use std::sync::Mutex;

const PLUGIN_ID: &str = "reverse_image_search";
/// The message menu entry (Vencord's item id is `search-image`).
const MENU_SEARCH: &str = "search_image";
/// The window that stands for Vencord's submenu.
const WINDOW: &str = "search_image";
/// Its "All" button (Vencord's `search-image-all`), and its close button.
const BUTTON_ALL: &str = "search-image-all";
const BUTTON_CLOSE: &str = "close";
/// The preview's largest side in the window.
const PREVIEW: u32 = 320;

/// Vencord's engines, in its order: the name shown and the page the image's link is appended to.
pub const ENGINES: [(&str, &str); 7] = [
    ("Google", "https://lens.google.com/uploadbyurl?url="),
    (
        "Yandex",
        "https://yandex.com/images/search?rpt=imageview&url=",
    ),
    ("SauceNAO", "https://saucenao.com/search.php?url="),
    ("IQDB", "https://iqdb.org/?url="),
    (
        "Bing",
        "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:",
    ),
    ("TinEye", "https://www.tineye.com/search?url="),
    ("ImgOps", "https://imgops.com/start?url="),
];

/// The page `engine` opens for the image at `image` (Vencord's `search`).
pub fn search_url(engine: &str, image: &str) -> String {
    format!("{engine}{}", encode_uri_component(image))
}

/// The button of the engine called `name` (Vencord's item ids, `search-image-<name>`).
fn button_id(name: &str) -> String {
    format!("search-image-{name}")
}

/// An image of a message: its link, and its size when Discord gave one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub url: String,
    pub size: Option<(u32, u32)>,
}

fn is_image_type(content_type: &str) -> bool {
    content_type.starts_with("image/")
}

fn has_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or("");
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".bmp"]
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

/// The first image of `message`: an image attachment (by its type, else its name), else an image
/// embed's link (a linked picture: its `url`; a rich embed: its `image`, else its picture
/// thumbnail).
pub fn image_of(message: &Val) -> Option<Image> {
    for a in message.get("attachments").map(Val::as_list).unwrap_or(&[]) {
        let typed = a.str_at(&["content_type"]).is_some_and(is_image_type);
        let named = a.str_at(&["filename"]).is_some_and(has_image_name);
        if (typed || named)
            && let Some(url) = a.str_at(&["url"]).or_else(|| a.str_at(&["proxy_url"]))
        {
            return Some(Image {
                url: url.to_string(),
                size: size_of(a),
            });
        }
    }
    for e in message.get("embeds").map(Val::as_list).unwrap_or(&[]) {
        let kind = e.str_at(&["type"]).unwrap_or("rich");
        let found = match kind {
            "image" => e
                .str_at(&["url"])
                .map(|u| (u, e.get("thumbnail")))
                .or_else(|| {
                    e.str_at(&["thumbnail", "url"])
                        .map(|u| (u, e.get("thumbnail")))
                }),
            "video" | "gifv" => None,
            _ => e.str_at(&["image", "url"]).map(|u| (u, e.get("image"))),
        };
        if let Some((url, sized)) = found {
            return Some(Image {
                url: url.to_string(),
                size: sized.and_then(size_of),
            });
        }
    }
    None
}

/// `(width, height)` scaled down to fit a `PREVIEW` square.
fn fit((w, h): (u32, u32)) -> (u32, u32) {
    let side = w.max(h);
    if side <= PREVIEW {
        return (w, h);
    }
    let scale = |n: u32| ((n as u64 * PREVIEW as u64) / side as u64).max(1) as u32;
    (scale(w), scale(h))
}

/// The window standing for Vencord's submenu: the image, a button per engine, "All", "Close".
fn window(host: &dyn Host, image: &Image) -> Modal {
    let mut modal = Modal::new(WINDOW, host.t("menu-search-image", &[]));
    if let Some(size) = image.size.filter(|_| image.url.starts_with("https://")) {
        let (w, h) = fit(size);
        modal = modal.image(image.url.clone(), w, h);
    }
    for (name, _) in ENGINES {
        modal = modal.button(ModalButton::new(button_id(name), name).keep_open());
    }
    modal
        .button(
            ModalButton::new(BUTTON_ALL, host.t("search-image-all", &[]))
                .tone(ButtonTone::Primary)
                .keep_open(),
        )
        .button(ModalButton::new(
            BUTTON_CLOSE,
            host.t("search-image-close", &[]),
        ))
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

pub struct ReverseImageSearch {
    manifest: Manifest,
    /// The link of the image in the open window.
    window: Mutex<Option<String>>,
}

impl ReverseImageSearch {
    pub fn new() -> ReverseImageSearch {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ReverseImageSearch",
            env!("CARGO_PKG_VERSION"),
            "Adds ImageSearch to image context menus",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Ven".into(), "Nuckyz".into()];
        m.vencord = Some("ReverseImageSearch".into());
        m.menu = vec![
            MenuEntry::new(MENU_SEARCH, "menu-search-image")
                .with_icon("ImageSparkle")
                .when(MenuWhen::HasImages),
        ];
        ReverseImageSearch {
            manifest: m,
            window: Mutex::new(None),
        }
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.window.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn search(&self, host: &mut dyn Host, channel: u64, message_id: u64) {
        let title = host.t("menu-search-image", &[]);
        let Some(image) = message(host, channel, message_id)
            .as_ref()
            .and_then(image_of)
        else {
            let body = host.t("notice-no-image", &[]);
            host.notify(&title, &body);
            return;
        };
        if host.open_modal(window(host, &image)).is_ok() {
            *self.kept() = Some(image.url);
            return;
        }
        // No window here: the first engine, as the submenu's first item.
        outside::open_or_tell(host, &title, &search_url(ENGINES[0].1, &image.url));
    }

    fn button(&self, host: &mut dyn Host, action: &str) {
        let Some(image) = self.kept().clone() else {
            return;
        };
        let title = host.t("menu-search-image", &[]);
        if action == BUTTON_ALL {
            for (_, engine) in ENGINES {
                outside::open_or_tell(host, &title, &search_url(engine, &image));
            }
        } else if let Some((_, engine)) = ENGINES.iter().find(|(n, _)| button_id(n) == action) {
            outside::open_or_tell(host, &title, &search_url(engine, &image));
        }
    }
}

impl Default for ReverseImageSearch {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ReverseImageSearch {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(
            event,
            EventKind::Ui { name } if matches!(*name, "menu_action" | "modal_action" | "modal_closed")
        )
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_SEARCH,
                channel_id,
                message_id,
            }) => self.search(host, channel_id, message_id),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.button(host, action),
            // Two clicks on the entry while Discord answers open it twice: the second replaces the
            // first, and stays open.
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason,
            }) if reason != CloseReason::Replaced => *self.kept() = None,
            _ => {}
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
    const PNG: &str = "https://cdn.discordapp.com/attachments/10/30/cat.png?ex=1&is=2&hm=3";

    fn host_with(message: &str, draws: bool) -> Rec {
        let mut host = Rec {
            draws_modals: draws,
            ..Rec::default()
        };
        let mut ok = HostResponse::new(200);
        ok.body = Some(j(&format!("[{message}]")));
        host.rest_answers.insert(
            format!("GET /channels/{CHANNEL}/messages?limit=1&around={MESSAGE}"),
            ok,
        );
        host
    }

    fn click(p: &ReverseImageSearch, host: &mut Rec) {
        p.on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_SEARCH,
                channel_id: CHANNEL,
                message_id: MESSAGE,
            }),
        );
    }

    fn press(p: &ReverseImageSearch, host: &mut Rec, action: &str) {
        p.on_event(
            host,
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }),
        );
    }

    #[test]
    fn engines_get_the_link_as_encode_uri_component_writes_it() {
        assert_eq!(
            search_url(ENGINES[0].1, PNG),
            "https://lens.google.com/uploadbyurl?url=https%3A%2F%2Fcdn.discordapp.com%2Fattachments%2F10%2F30%2Fcat.png%3Fex%3D1%26is%3D2%26hm%3D3"
        );
        assert_eq!(
            search_url(ENGINES[4].1, "https://a.b/c.png"),
            "https://www.bing.com/images/search?view=detailv2&iss=sbi&q=imgurl:https%3A%2F%2Fa.b%2Fc.png"
        );
        let names: Vec<&str> = ENGINES.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names,
            [
                "Google", "Yandex", "SauceNAO", "IQDB", "Bing", "TinEye", "ImgOps"
            ]
        );
    }

    #[test]
    fn the_first_image_of_a_message_is_found() {
        let m = j(&format!(
            r#"{{"attachments":[{{"filename":"a.txt","content_type":"text/plain","url":"https://x/a.txt"}},
                                {{"filename":"cat.png","url":"{PNG}","width":1200,"height":600}}],
               "embeds":[{{"type":"image","url":"https://i.imgur.com/b.jpg"}}]}}"#
        ));
        assert_eq!(
            image_of(&m),
            Some(Image {
                url: PNG.into(),
                size: Some((1200, 600))
            })
        );
        let linked = j(
            r#"{"attachments":[],"embeds":[{"type":"image","url":"https://i.imgur.com/b.jpg",
                           "thumbnail":{"url":"https://media/b.jpg","width":100,"height":50}}]}"#,
        );
        assert_eq!(
            image_of(&linked).map(|i| (i.url, i.size)),
            Some(("https://i.imgur.com/b.jpg".into(), Some((100, 50))))
        );
        let rich = j(
            r#"{"embeds":[{"type":"video","url":"https://v"},{"type":"rich","image":{"url":"https://r/i.webp"}}]}"#,
        );
        assert_eq!(
            image_of(&rich).map(|i| i.url),
            Some("https://r/i.webp".into())
        );
        assert_eq!(
            image_of(&j(r#"{"content":"hi","attachments":[],"embeds":[]}"#)),
            None
        );
        assert_eq!(fit((1200, 600)), (320, 160));
        assert_eq!(fit((100, 50)), (100, 50));
    }

    #[test]
    fn a_click_opens_the_engines_window_and_its_buttons_search() {
        let p = ReverseImageSearch::new();
        assert_eq!(p.manifest().menu[0].id, MENU_SEARCH);
        let mut host = host_with(
            &format!(
                r#"{{"id":"{MESSAGE}","attachments":[{{"filename":"cat.png","url":"{PNG}","width":640,"height":640}}]}}"#
            ),
            true,
        );
        click(&p, &mut host);
        assert_eq!(host.modals.len(), 1);
        let modal = &host.modals[0];
        assert_eq!(modal.id, WINDOW);
        assert_eq!(modal.check(), Ok(()));
        let ids: Vec<&str> = modal.buttons.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "search-image-Google",
                "search-image-Yandex",
                "search-image-SauceNAO",
                "search-image-IQDB",
                "search-image-Bing",
                "search-image-TinEye",
                "search-image-ImgOps",
                "search-image-all",
                "close"
            ]
        );
        // No opener in tests: each page is shown instead.
        press(&p, &mut host, "search-image-TinEye");
        assert_eq!(host.notes.len(), 1);
        assert_eq!(host.notes[0].1, search_url(ENGINES[5].1, PNG));
        press(&p, &mut host, BUTTON_ALL);
        assert_eq!(host.notes.len(), 8);
        // Closed: the buttons do nothing any more.
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason: phoecord_core::CloseReason::Escape,
            }),
        );
        press(&p, &mut host, "search-image-Google");
        assert_eq!(host.notes.len(), 8);
    }

    #[test]
    fn a_window_opened_twice_still_answers() {
        let p = ReverseImageSearch::new();
        let mut host = host_with(
            &format!(
                r#"{{"id":"{MESSAGE}","attachments":[{{"filename":"cat.png","url":"{PNG}"}}]}}"#
            ),
            true,
        );
        click(&p, &mut host);
        click(&p, &mut host);
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Replaced,
            }),
        );
        press(&p, &mut host, "search-image-TinEye");
        assert_eq!(host.notes.len(), 1);
    }

    #[test]
    fn without_a_window_the_first_engine_and_without_an_image_a_notice() {
        let p = ReverseImageSearch::new();
        let mut host = host_with(
            &format!(
                r#"{{"id":"{MESSAGE}","attachments":[{{"filename":"cat.png","url":"{PNG}"}}]}}"#
            ),
            false,
        );
        click(&p, &mut host);
        assert_eq!(host.notes.len(), 1);
        assert_eq!(host.notes[0].1, search_url(ENGINES[0].1, PNG));

        let mut host = host_with(
            &format!(r#"{{"id":"{MESSAGE}","content":"no picture"}}"#),
            true,
        );
        click(&p, &mut host);
        assert!(host.modals.is_empty());
        assert_eq!(host.notes.len(), 1);
        assert_ne!(
            host.notes[0].1, "notice-no-image",
            "the notice has its text"
        );
    }
}
