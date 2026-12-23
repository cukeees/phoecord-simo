//! ImageZoom: zoom an image of a message (Vencord: ImageZoom).
//!
//! Vencord's plugin zooms the image in the client's own viewer: the wheel changes the zoom, the
//! mouse moves a lens over it (settings: zoom, size, speed, nearest neighbour). On Phoenix this
//! plugin has two ways in (task 2.3.18):
//!
//! - **the client's own viewer**, on 0.1.0.2498: the loader hooks `Viewer`'s render and reads
//!   and writes its zoom (`phoecord_loader::ui::image_zoom` decides, `hooks::image_zoom`
//!   applies), with this plugin's settings (Vencord's names, [`crate::settings`]). It stays off
//!   until a probe confirms a zoom written from outside is taken; the wheel, a held button and
//!   the lens have no event source or element yet, so only `saveZoomValues` (a new opening starts
//!   at the last zoom) can act. See that module for what is not wired and why;
//! - **this menu window**, kept as the fallback for every build and transport: "Zoom image" is
//!   an entry of the message menu that opens the image in a window ([`Host::open_modal`]) with
//!   "−", "+" and "Reset" buttons that stay open: each press opens the window again, with the
//!   same id, at the next step of [`ZOOMS`]. A picture larger than the window scrolls in it.
//!   Where no window can be drawn (through the proxy), the image's link is opened or shown.
//!
//! The image is the message's first ([`crate::reverse_image_search::image_of`]); one without a
//! size from Discord is not zoomed (the window needs to know it). The window has no lens, no
//! wheel and does not read the settings.

use crate::outside;
use crate::reverse_image_search::{Image, image_of};
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    ButtonTone, CloseReason, Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Modal,
    ModalButton, ModalItem, Plugin, UiEvent, Val, Verdict,
};
use std::sync::Mutex;

const PLUGIN_ID: &str = "image_zoom";
/// The message menu entry.
const MENU_ZOOM: &str = "zoom_image";
/// The window's id, and its buttons.
const WINDOW: &str = "zoom_image";
const BUTTON_OUT: &str = "zoom-out";
const BUTTON_IN: &str = "zoom-in";
const BUTTON_RESET: &str = "zoom-reset";
const BUTTON_CLOSE: &str = "close";
/// The longest side of the picture at 100 %, in pixels; a smaller picture keeps its own size.
const BASE: u32 = 400;
/// The zooms, in percent, and the one a window opens at ([`START`], an index of [`ZOOMS`]).
pub const ZOOMS: [u32; 7] = [50, 75, 100, 150, 200, 300, 400];
const START: usize = 2;

/// `size` scaled down to fit a [`BASE`] square.
fn base((w, h): (u32, u32)) -> (u32, u32) {
    let side = w.max(h);
    if side <= BASE {
        return (w, h);
    }
    let scale = |n: u32| ((u64::from(n) * u64::from(BASE)) / u64::from(side)).max(1) as u32;
    (scale(w), scale(h))
}

/// The size to draw `size` at, at `percent`.
pub fn zoomed(size: (u32, u32), percent: u32) -> (u32, u32) {
    let (w, h) = base(size);
    let by = |n: u32| (u64::from(n) * u64::from(percent) / 100).max(1) as u32;
    (by(w), by(h))
}

/// The image in the open window, and its step in [`ZOOMS`].
struct Zoom {
    url: String,
    size: (u32, u32),
    step: usize,
}

fn window(host: &dyn Host, zoom: &Zoom) -> Modal {
    let percent = ZOOMS[zoom.step];
    let (w, h) = zoomed(zoom.size, percent);
    let mut out = ModalButton::new(BUTTON_OUT, "\u{2212}").keep_open();
    let mut inn = ModalButton::new(BUTTON_IN, "+")
        .tone(ButtonTone::Primary)
        .keep_open();
    // At an end the button stays, and a press there changes nothing.
    if zoom.step == 0 {
        out = out.tone(ButtonTone::Plain);
    }
    if zoom.step + 1 == ZOOMS.len() {
        inn = inn.tone(ButtonTone::Plain);
    }
    Modal::new(WINDOW, host.t("menu-zoom-image", &[]))
        .image(zoom.url.clone(), w, h)
        .with(ModalItem::Muted(
            host.t("zoom-level", &[("percent", &percent.to_string())]),
        ))
        .button(out)
        .button(inn)
        .button(ModalButton::new(BUTTON_RESET, host.t("zoom-reset", &[])).keep_open())
        .button(ModalButton::new(BUTTON_CLOSE, host.t("zoom-close", &[])))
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

pub struct ImageZoom {
    manifest: Manifest,
    open: Mutex<Option<Zoom>>,
}

impl ImageZoom {
    pub fn new() -> ImageZoom {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ImageZoom",
            env!("CARGO_PKG_VERSION"),
            "Lets you zoom in to images",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Aria".into()];
        m.vencord = Some("ImageZoom".into());
        m.menu = vec![
            MenuEntry::new(MENU_ZOOM, "menu-zoom-image")
                .with_icon("MagnifyingGlassPlus")
                .when(MenuWhen::HasImages),
        ];
        ImageZoom {
            manifest: m,
            open: Mutex::new(None),
        }
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Option<Zoom>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn start(&self, host: &mut dyn Host, channel: u64, message_id: u64) {
        let title = host.t("menu-zoom-image", &[]);
        let found = message(host, channel, message_id)
            .as_ref()
            .and_then(image_of)
            .filter(|i| i.url.starts_with("https://"));
        let Some(Image {
            url,
            size: Some(size),
        }) = found
        else {
            let body = host.t("notice-no-image", &[]);
            host.notify(&title, &body);
            return;
        };
        let zoom = Zoom {
            url,
            size,
            step: START,
        };
        if host.open_modal(window(host, &zoom)).is_ok() {
            *self.kept() = Some(zoom);
        } else {
            outside::open_or_tell(host, &title, &zoom.url);
        }
    }

    fn button(&self, host: &mut dyn Host, action: &str) {
        let mut kept = self.kept();
        let Some(zoom) = kept.as_mut() else {
            return;
        };
        let step = match action {
            BUTTON_IN => (zoom.step + 1).min(ZOOMS.len() - 1),
            BUTTON_OUT => zoom.step.saturating_sub(1),
            BUTTON_RESET => START,
            _ => return,
        };
        if step == zoom.step {
            return;
        }
        zoom.step = step;
        // The same id: the open window is replaced by the one at the new zoom.
        if host.open_modal(window(host, zoom)).is_err() {
            *kept = None;
        }
    }
}

impl Default for ImageZoom {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ImageZoom {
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
                entry: MENU_ZOOM,
                channel_id,
                message_id,
            }) => self.start(host, channel_id, message_id),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.button(host, action),
            // "Replaced" is this plugin's own next zoom step: the window is still open.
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
    const PNG: &str = "https://cdn.discordapp.com/attachments/10/30/cat.png";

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

    fn picture(width: u32, height: u32) -> String {
        format!(
            r#"{{"id":"{MESSAGE}","attachments":[{{"filename":"cat.png","url":"{PNG}","width":{width},"height":{height}}}]}}"#
        )
    }

    fn click(p: &ImageZoom, host: &mut Rec) {
        p.on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_ZOOM,
                channel_id: CHANNEL,
                message_id: MESSAGE,
            }),
        );
    }

    fn press(p: &ImageZoom, host: &mut Rec, action: &str) {
        p.on_event(
            host,
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }),
        );
    }

    fn drawn_size(modal: &Modal) -> (u32, u32) {
        modal
            .body
            .iter()
            .find_map(|i| match i {
                ModalItem::Image { width, height, .. } => Some((*width, *height)),
                _ => None,
            })
            .expect("the window holds the picture")
    }

    #[test]
    fn a_picture_is_fitted_to_the_base_and_then_scaled_by_the_zoom() {
        assert_eq!(base((1200, 600)), (400, 200));
        assert_eq!(base((100, 50)), (100, 50));
        assert_eq!(zoomed((1200, 600), 100), (400, 200));
        assert_eq!(zoomed((1200, 600), 50), (200, 100));
        assert_eq!(zoomed((1200, 600), 400), (1600, 800));
        assert_eq!(zoomed((1, 1), 50), (1, 1), "never a side of nothing");
        assert!(ZOOMS.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(ZOOMS[START], 100);
        let biggest = zoomed((10_000, 10_000), ZOOMS[ZOOMS.len() - 1]);
        assert!(biggest.0 <= phoecord_core::modal::MAX_IMAGE_SIDE);
    }

    #[test]
    fn a_click_opens_the_picture_and_the_buttons_step_the_zoom() {
        let p = ImageZoom::new();
        assert_eq!(p.manifest().menu[0].id, MENU_ZOOM);
        let mut host = host_with(&picture(1200, 600), true);
        click(&p, &mut host);
        assert_eq!(host.modals.len(), 1);
        assert_eq!(host.modals[0].check(), Ok(()));
        assert_eq!(drawn_size(&host.modals[0]), (400, 200));
        let ids: Vec<&str> = host.modals[0]
            .buttons
            .iter()
            .map(|b| b.id.as_str())
            .collect();
        assert_eq!(ids, ["zoom-out", "zoom-in", "zoom-reset", "close"]);
        assert!(host.modals[0].buttons[..3].iter().all(|b| b.keep_open));
        assert!(!host.modals[0].buttons[3].keep_open);

        press(&p, &mut host, BUTTON_IN);
        assert_eq!(drawn_size(&host.modals[1]), (600, 300));
        press(&p, &mut host, BUTTON_IN);
        assert_eq!(drawn_size(&host.modals[2]), (800, 400));
        press(&p, &mut host, BUTTON_RESET);
        assert_eq!(drawn_size(&host.modals[3]), (400, 200));
        press(&p, &mut host, BUTTON_OUT);
        assert_eq!(drawn_size(&host.modals[4]), (300, 150));
        assert!(host.modals.iter().all(|m| m.id == WINDOW));
        assert!(host.modals.iter().all(|m| m.check().is_ok()));
    }

    #[test]
    fn at_an_end_of_the_zooms_a_press_changes_nothing() {
        let p = ImageZoom::new();
        let mut host = host_with(&picture(400, 400), true);
        click(&p, &mut host);
        for _ in 0..10 {
            press(&p, &mut host, BUTTON_IN);
        }
        assert_eq!(host.modals.len(), 1 + (ZOOMS.len() - 1 - START));
        assert_eq!(
            drawn_size(host.modals.last().unwrap()),
            (1600, 1600),
            "the largest step"
        );
        for _ in 0..10 {
            press(&p, &mut host, BUTTON_OUT);
        }
        assert_eq!(drawn_size(host.modals.last().unwrap()), (200, 200));
    }

    /// The loader reports the window a new zoom step takes the place of as replaced.
    #[test]
    fn the_buttons_work_after_the_window_was_drawn_again() {
        let p = ImageZoom::new();
        let mut host = host_with(&picture(800, 800), true);
        click(&p, &mut host);
        for _ in 0..2 {
            press(&p, &mut host, BUTTON_IN);
            p.on_event(
                &mut host,
                Event::Ui(UiEvent::ModalClosed {
                    modal: WINDOW,
                    reason: CloseReason::Replaced,
                }),
            );
        }
        assert_eq!(host.modals.len(), 3);
        assert_eq!(drawn_size(host.modals.last().unwrap()), (800, 800));
    }

    #[test]
    fn a_closed_window_has_no_buttons_that_work() {
        let p = ImageZoom::new();
        let mut host = host_with(&picture(800, 800), true);
        click(&p, &mut host);
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Escape,
            }),
        );
        press(&p, &mut host, BUTTON_IN);
        assert_eq!(host.modals.len(), 1);
    }

    #[test]
    fn without_a_window_the_link_without_a_size_or_image_a_notice() {
        let p = ImageZoom::new();
        let mut host = host_with(&picture(800, 800), false);
        click(&p, &mut host);
        assert!(host.modals.is_empty());
        assert_eq!(host.notes.len(), 1);
        assert_eq!(host.notes[0].1, PNG);

        for message in [
            format!(
                r#"{{"id":"{MESSAGE}","attachments":[{{"filename":"cat.png","url":"{PNG}"}}]}}"#
            ),
            format!(r#"{{"id":"{MESSAGE}","content":"no picture"}}"#),
        ] {
            let mut host = host_with(&message, true);
            click(&p, &mut host);
            assert!(host.modals.is_empty());
            assert_eq!(host.notes.len(), 1);
            assert_ne!(
                host.notes[0].1, "notice-no-image",
                "the notice has its text"
            );
        }
    }
}
