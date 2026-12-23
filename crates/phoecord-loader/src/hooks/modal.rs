//! The modals plugins open (task 2.3.12), drawn over the client's layer stack.
//!
//! **Where.** On the window's root view, `DiscordApp` ([`View::App`]): its render returns the
//! window's content element at [`APP_CONTENT`] of its output, and after the render the open modal
//! is covered over that element ([`Builders::cover`]): a scrim that dims the window and takes
//! the click outside, and the panel on it, whose own hits do not reach the scrim (a click in the
//! panel is not outside). The client's own layer stack ([`mana_gpui::components::layers::Layers`]
//! in the private recon notes) is not used: pushing a layer needs its spec and a body view of
//! PhoeCord's own, neither of which can be made from outside. So a PhoeCord modal is not one of
//! its layers, and the client does not know it is there.
//!
//! **Escape.** The client's key dispatch is not reached either; [`ModalClient::escape_pressed`]
//! reads the key's state once per render of the root view, and a press while a modal is open
//! closes the top one. While one is open the host is asked for another frame after each draw
//! ([`ModalClient::keep_drawing`]), so the key is seen without any other input.
//!
//! **Click.** A button and the scrim report a key ([`crate::ui::modal::click_key`] plus
//! [`KEYS`]) through [`crate::hooks::click`]; [`Surface::click`] acts on it.
//!
//! **What the plugin hears** leaves through [`Deliver`], off the UI thread (a plugin's handler
//! may take its time and may open another modal).
//!
//! **Run on Phoenix 0.1.0.2208** (2.4.10, ken's sandbox): the first plan, a hook on
//! `nav::overlays::LayerHost`'s render, drew nothing there: the client renders it only while one
//! of its own layers (the user settings) is open, so with none open a plugin's modal never showed. On the root view a
//! modal shows, its buttons, Escape and a click outside close it, and its pictures load. The
//! content's new parent is a flex column, as its own is, so it keeps its height under the scrim.
//! Known limit: a panel taller than the window is cut off (no scrolling).
//!
//! **Redraw.** A plugin opens a modal on its own thread, where the client cannot be told to draw
//! again; the opening only raises a flag ([`crate::ui::modal::take_redraw`]). A click on the UI
//! thread that may lead to one ([`watch`]) asks for the next frames, and [`redraw_if_wanted`]
//! marks the root view dirty once the flag is up.

mod listing;
mod scrollbar;

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, Child, Click, intern};
use crate::hooks::guard::LogFn;
use crate::hooks::input::{self, Fields};
use crate::hooks::style::{Align, Border, Direction, Edges, Hsla, Justify, Length, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::modal::{DrawnItem, ModalView, Modals, Outgoing, Slot, click_key};
use phoecord_core::{ButtonTone, CloseReason, ModalItem};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The clicks of the modals are routed from this key up (`click::route`): above the message rows'
/// and the profile's.
pub const KEYS: usize = crate::hooks::click::ROUTED_KEYS + (2 << 20);
/// The next surface's keys start here: a modal's click must not reach it.
const _: () = assert!(KEYS + crate::ui::modal::KEY_SPAN <= crate::hooks::chat_bar::CHAT_BAR_KEYS);

/// Where what a modal says goes: to the plugin that opened it, off the UI thread.
pub type Deliver = Arc<dyn Fn(Vec<Outgoing>) + Send + Sync>;

/// What the hook asks of the running client, on its UI thread during the root view's render.
pub trait ModalClient: Send + Sync + 'static {
    /// Whether Escape is down now, and the window is the one the user is in.
    fn escape_pressed(&self) -> bool;
    /// Covers the root view's element with `view`. `typed` is told each field's text when it
    /// changed. `Err` says why nothing was drawn.
    fn draw(
        &self,
        call: &RenderCall,
        view: &ModalView,
        typed: &mut Vec<(String, String)>,
    ) -> Result<(), String>;
    /// Asks for the root view to be rendered again after this frame.
    fn keep_drawing(&self, call: &RenderCall);
    /// Asks the same from outside a render (after a click): `app` is the client's `&mut App`.
    fn redraw(&self, app: usize);
    /// The entity id of the view whose render `call` is; `None` when unreadable.
    fn entity(&self, call: &RenderCall) -> Option<u64> {
        let _ = call;
        None
    }
}

/// The [`ViewHook`] of [`View::LayerHost`].
pub struct ModalHook<C> {
    surface: Surface<C>,
    escape_down: AtomicBool,
    refused: AtomicBool,
    /// The first render and the first drawn modal were logged (a live check on a new build).
    ran: AtomicBool,
    drew: AtomicBool,
    log: LogFn,
}

/// What the hook and the click route share.
pub struct Surface<C> {
    modals: Arc<Mutex<Modals>>,
    client: Arc<C>,
    deliver: Deliver,
}

impl<C> Clone for Surface<C> {
    fn clone(&self) -> Self {
        Surface {
            modals: self.modals.clone(),
            client: self.client.clone(),
            deliver: self.deliver.clone(),
        }
    }
}

impl<C: ModalClient> Surface<C> {
    pub fn new(modals: Arc<Mutex<Modals>>, client: Arc<C>, deliver: Deliver) -> Surface<C> {
        Surface {
            modals,
            client,
            deliver,
        }
    }

    fn modals(&self) -> std::sync::MutexGuard<'_, Modals> {
        self.modals.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A click reported with `key` (less [`KEYS`]), `app` being the client's `&mut App`: acts on
    /// the modals, hands what they say to [`Deliver`] and asks for a new frame.
    pub fn click(&self, key: usize, app: usize) {
        let (changed, said) = {
            let mut modals = self.modals();
            (modals.click(key), modals.take_outgoing())
        };
        if !said.is_empty() {
            // A button may change PinDMs' categories in the plugin's process (Delete, Save).
            crate::hooks::lists::expect_change();
            (self.deliver)(said);
        }
        if changed {
            self.client.redraw(app);
        }
        // A button's plugin may open another modal on its own thread.
        // SAFETY: a click runs on the client's UI thread, outside a draw.
        unsafe { watch(0) };
    }
}

impl<C: ModalClient> ModalHook<C> {
    pub fn new(surface: Surface<C>, log: LogFn) -> ModalHook<C> {
        ModalHook {
            surface,
            escape_down: AtomicBool::new(false),
            refused: AtomicBool::new(false),
            ran: AtomicBool::new(false),
            drew: AtomicBool::new(false),
            log,
        }
    }
}

impl<C: ModalClient> ViewHook for ModalHook<C> {
    fn before(&self, _: &RenderCall) {
        // A press counts when the key goes down while a modal is open; one held from before the
        // modal opened does not close it.
        let down = self.surface.client.escape_pressed();
        let was = self.escape_down.swap(down, Ordering::Relaxed);
        if down && !was {
            self.surface.modals().dismiss_top(CloseReason::Escape);
        }
    }

    fn after(&self, call: &RenderCall) {
        LAYER_WINDOW.store(call.window, Ordering::Relaxed);
        let entity = self.surface.client.entity(call);
        if let Some(entity) = entity {
            LAYER_ENTITY.store(entity, Ordering::Relaxed);
        }
        if !self.ran.swap(true, Ordering::Relaxed) {
            (self.log)(&format!(
                "modal: the root view's render ran (window {}, entity {})",
                if call.window == 0 { "none" } else { "known" },
                entity.map_or_else(|| "none".to_owned(), |e| format!("{e:#x}"))
            ));
        }
        let (view, said) = {
            let mut modals = self.surface.modals();
            (modals.top(), modals.take_outgoing())
        };
        if !said.is_empty() {
            (self.surface.deliver)(said);
        }
        let Some(view) = view else {
            return;
        };
        let mut typed = Vec::new();
        match self.surface.client.draw(call, &view, &mut typed) {
            Err(e) if !self.refused.swap(true, Ordering::Relaxed) => {
                (self.log)(&format!("modal: the root view is left as it is ({e})"));
            }
            Ok(()) if !self.drew.swap(true, Ordering::Relaxed) => {
                (self.log)("modal: a modal was drawn on the root view (first)");
            }
            _ => {}
        }
        if !typed.is_empty() {
            let mut modals = self.surface.modals();
            for (field, text) in &typed {
                modals.typed(view.seq, field, text);
            }
        }
        self.surface.client.keep_drawing(call);
    }
}

/// The root view's window and entity id, from its last render: what a plugin's modal wakes.
/// The client's app, the first word of the context of that render.
pub(crate) static LAYER_APP: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
pub(crate) static LAYER_WINDOW: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);
static LAYER_ENTITY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many frames a click waits for a plugin to open or close a modal on its own thread: two
/// seconds at 60 frames a second.
const WATCH_FRAMES: u64 = 120;

/// How many frames a plugin's settings page waits for its window: the plugin may ask Discord
/// first (fifteen seconds at 60 frames a second).
const PAGE_FRAMES: u64 = 900;

/// For [`crate::hooks::frames::set_poller`]: marks the root view dirty once a plugin opened or
/// closed a modal ([`crate::ui::modal::take_redraw`]); `true` then.
pub fn redraw_if_wanted(app: usize) -> bool {
    // A dialog's Save changes PinDMs' categories on the plugin's thread: the DM list shows them
    // as soon as it is applied, not at the next unrelated repaint.
    // SAFETY: the poll runs on the client's UI thread after its draw, with its own app.
    unsafe { crate::hooks::lists::repaint_if_changed(app) };
    if !crate::ui::modal::take_redraw() {
        return false;
    }
    let entity = LAYER_ENTITY.load(Ordering::Relaxed);
    static SAID: AtomicBool = AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        crate::log::Logger::from_env().log(&format!(
            "modal: a plugin's modal asks for a redraw (root view entity {})",
            if entity == 0 {
                "not known yet: the root view has not rendered".to_owned()
            } else {
                format!("{entity:#x}")
            }
        ));
    }
    if entity != 0 {
        // SAFETY: the poll runs on the client's UI thread after its draw, with its own app; the
        // id is the one the root view's render was given.
        unsafe { crate::hooks::frames::notify(app, entity) };
    }
    // The settings view renders its page only when asked: a plugin's page waits for this.
    #[cfg(all(windows, target_arch = "x86_64"))]
    crate::hooks::settings_page::redraw(app);
    true
}

/// After a click on the UI thread whose plugin may open or close a modal on its own thread:
/// watches the next frames of `window` (when `0`, the clicked one, else the root view's) for it
/// (2.4.10).
///
/// # Safety
/// On the client's UI thread, outside a draw; `window` is the client's own or `0`.
pub unsafe fn watch(window: usize) {
    // SAFETY: forwarded from the caller's contract.
    unsafe { watch_frames(window, WATCH_FRAMES) };
}

/// [`watch`] for a click on a plugin's settings page or its sidebar row.
///
/// # Safety
/// As [`watch`].
pub unsafe fn watch_page(window: usize) {
    // SAFETY: forwarded from the caller's contract.
    unsafe { watch_frames(window, PAGE_FRAMES) };
}

/// # Safety
/// As [`watch`].
unsafe fn watch_frames(window: usize, frames: u64) {
    let window = match window {
        // The poll marks the root view dirty by its entity, whichever window's frames it is on.
        0 => crate::hooks::click::window_or(LAYER_WINDOW.load(Ordering::Relaxed)),
        w => w,
    };
    if window != 0 {
        // SAFETY: the caller's contract.
        unsafe { crate::hooks::frames::poll(window, frames) };
    }
}

/// Where `DiscordApp`'s render puts the window's content element in its output (the overlay's
/// [`crate::hooks::overlay::APP_CONTENT`]). [`Builders::cover`] checks its shape and refuses
/// anything else.
pub const APP_CONTENT: usize = crate::hooks::overlay::APP_CONTENT;

/// Registers the hook for every render of the root view.
pub fn add<C: ModalClient>(hooks: &mut ViewHooks, surface: Surface<C>, log: LogFn) {
    hooks.add(View::App, ModalHook::new(surface, log));
}

const PANEL_WIDTH: f32 = 440.0;
const PANEL_GAP: f32 = 14.0;
/// The panel's width with a side pane.
const TWO_PANES_WIDTH: f32 = 760.0;
/// The side pane's width, and the gap between the panes.
const SIDE_WIDTH: f32 = 230.0;
const PANE_GAP: f32 = 16.0;
/// The element id the scrolling side pane keeps its offset under.
const SIDE_ID: &str = "phoecord-modal-side";
/// The side of an entry's small picture.
const ICON_SIDE: u32 = 20;
const GREEN: u32 = 0x23A55A;
/// The most of the window's height a panel takes; a longer body scrolls (2.4.10).
const PANEL_MAX_HEIGHT: f32 = 0.9;
const _: () = assert!(PANEL_MAX_HEIGHT > 0.0 && PANEL_MAX_HEIGHT < 1.0);
/// The most of the window's width a panel takes.
const PANEL_MOST: f32 = 0.95;
/// The element id the scrolling body keeps its offset under.
const BODY_ID: &str = "phoecord-modal-body";
/// The widest a panel gets for a picture (2.4.10).
const PANEL_MAX_WIDTH: f32 = 1000.0;
/// The panel's padding on each side.
const PANEL_PADDING: f32 = 20.0;
const PANEL_BACKGROUND: u32 = 0x313338;
const PANEL_TEXT: u32 = 0xDBDEE1;
const MUTED_TEXT: u32 = 0x949BA4;
const ALERT_TEXT: u32 = 0xF0B232;
const BLURPLE: u32 = 0x5865F2;
const RED: u32 = 0xDA373C;
const GREY: u32 = 0x808080;

fn column(gap: f32) -> Style {
    Style {
        flex: Some(Direction::Column),
        gap: Some(gap),
        ..Style::default()
    }
}

/// The panel's items between the title and the buttons: allowed to shrink below their own
/// height (a flex item's least height is its content's unless set to 0) and to scroll what is
/// left over.
fn body_style() -> Style {
    Style {
        min_height: Some(Length::Px(0.0)),
        shrink: Some(1.0),
        scroll_y: true,
        ..column(PANEL_GAP)
    }
}

fn title_style() -> Style {
    Style {
        shrink: Some(1.0),
        ..text_style(20.0, PANEL_TEXT)
    }
}

fn text_style(size: f32, color: u32) -> Style {
    Style {
        text_size: Some(size),
        text_color: Some(Hsla::rgb(color, 1.0)),
        ..Style::default()
    }
}

fn button_style(tone: ButtonTone) -> Style {
    let (background, text) = match tone {
        ButtonTone::Primary => (Hsla::rgb(BLURPLE, 1.0), 0xFFFFFF),
        ButtonTone::Danger => (Hsla::rgb(RED, 1.0), 0xFFFFFF),
        _ => (Hsla::rgb(GREY, 0.3), PANEL_TEXT),
    };
    Style {
        padding: Some(Edges::xy(16.0, 8.0)),
        background: Some(background),
        text_color: Some(Hsla::rgb(text, 1.0)),
        text_size: Some(14.0),
        radius: Some(4.0),
        ..Style::default()
    }
}

/// The client's text fields of the modals being drawn.
pub struct InputDraw<'a> {
    pub at: input::Draw,
    pub fields: &'a mut Fields,
    /// `(field id, text)` of each field whose text changed since the last draw.
    pub typed: &'a mut Vec<(String, String)>,
}

/// The scrim and the panel for `view`, as one element: `None` when it cannot be drawn.
///
/// # Safety
/// The builders' functions must be the client's own, and the call made on its UI thread inside a
/// draw; the result is used once, in that draw.
pub unsafe fn scrim(
    builders: &Builders,
    mem: &dyn Memory,
    view: &ModalView,
    inputs: Option<InputDraw<'_>>,
) -> Option<Child> {
    // SAFETY (both calls): forwarded from the caller's contract.
    let panel = if listing::fits(view) {
        unsafe { listing::panel(builders, view) }
    } else {
        unsafe { form(builders, mem, view, inputs) }
    }?;
    let key = KEYS + click_key(view.seq, Slot::Outside);
    let click = Click {
        id: "phoecord-modal-outside",
        key,
    };
    let shade = Style {
        width: Some(Length::Fraction(1.0)),
        height: Some(Length::Fraction(1.0)),
        background: Some(Hsla::rgb(0x000000, 0.7)),
        align: Some(Align::Center),
        justify: Some(Justify::Center),
        blocks_hits: true,
        ..Style {
            flex: Some(Direction::Column),
            ..Style::default()
        }
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { block(builders, shade, Some(click), &[panel]) }
}

/// The panel of any other modal than a [`listing`].
///
/// # Safety
/// As [`scrim`].
unsafe fn form(
    builders: &Builders,
    mem: &dyn Memory,
    view: &ModalView,
    mut inputs: Option<InputDraw<'_>>,
) -> Option<Child> {
    let mut parts: Vec<Child> = Vec::new();
    // The title, and a Corner button (the ✕) at its right.
    let mut head: Vec<Child> = Vec::new();
    // SAFETY (every call below): forwarded from the caller's contract.
    head.extend(unsafe { text(builders, &view.title, title_style()) });
    for (n, button) in view.buttons.iter().enumerate() {
        if button.tone == ButtonTone::Corner {
            head.extend(unsafe { button_block(builders, view.seq, n, button) });
        }
    }
    let head_style = Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        justify: Some(Justify::SpaceBetween),
        gap: Some(PANEL_GAP),
        ..Style::default()
    };
    parts.extend(unsafe { block(builders, head_style, None, &head) });
    // The numbering of the lines that take clicks: the side pane first, then the body.
    let mut clickable = 0;
    let side = unsafe {
        items(
            builders,
            mem,
            &mut inputs,
            &view.side,
            view.seq,
            &mut clickable,
        )
    };
    let body = unsafe {
        items(
            builders,
            mem,
            &mut inputs,
            &view.body,
            view.seq,
            &mut clickable,
        )
    };
    // The body scrolls when the panel would be taller than the window: the title and the
    // buttons stay in sight. With a side pane the two scroll on their own, side by side.
    let scrolling = |style: Style, id, children: &[Child]| {
        if children.is_empty() {
            return None;
        }
        let block = Block {
            style,
            children,
            id: Some(id),
            ..Block::default()
        };
        // SAFETY: forwarded from the caller's contract.
        unsafe { builders.block(&block) }.ok().map(|b| b.element)
    };
    if view.side.is_empty() {
        parts.extend(scrolling(body_style(), BODY_ID, &body));
    } else {
        let left = Style {
            width: Some(Length::Px(SIDE_WIDTH)),
            shrink: Some(0.0),
            gap: Some(2.0),
            ..body_style()
        };
        let right = Style {
            grow: Some(1.0),
            min_width: Some(Length::Px(0.0)),
            gap: Some(4.0),
            ..body_style()
        };
        let panes: Vec<Child> = scrolling(left, SIDE_ID, &side)
            .into_iter()
            .chain(scrolling(right, BODY_ID, &body))
            .collect();
        let row = Style {
            flex: Some(Direction::Row),
            gap: Some(PANE_GAP),
            grow: Some(1.0),
            min_height: Some(Length::Px(0.0)),
            ..Style::default()
        };
        parts.extend(unsafe { block(builders, row, None, &panes) });
    }
    let mut buttons = Vec::new();
    for (n, button) in view.buttons.iter().enumerate() {
        if button.tone != ButtonTone::Corner {
            buttons.extend(unsafe { button_block(builders, view.seq, n, button) });
        }
    }
    if !buttons.is_empty() {
        let style = Style {
            flex: Some(Direction::Row),
            wrap: true,
            justify: Some(Justify::FlexEnd),
            gap: Some(8.0),
            ..Style::default()
        };
        // SAFETY: forwarded from the caller's contract.
        parts.extend(unsafe { block(builders, style, None, &buttons) });
    }
    let panel = Style {
        width: Some(Length::Px(panel_width(view))),
        padding: Some(Edges::all(PANEL_PADDING)),
        background: Some(Hsla::rgb(PANEL_BACKGROUND, 1.0)),
        border: Some(Border {
            width: 1.0,
            color: Hsla::rgb(GREY, 0.4),
        }),
        radius: Some(8.0),
        text_color: Some(Hsla::rgb(PANEL_TEXT, 1.0)),
        blocks_hits: true,
        // A zoomed panel can be wider than a small window.
        max_width: Some(Length::Fraction(PANEL_MOST)),
        max_height: Some(Length::Fraction(PANEL_MAX_HEIGHT)),
        // Two panes need room to scroll in: a tall panel, not one as high as its content.
        height: (!view.side.is_empty()).then_some(Length::Fraction(PANEL_MAX_HEIGHT)),
        ..column(PANEL_GAP)
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { block(builders, panel, None, &parts) }
}

/// A button of the panel: a block with its click; the ✕ of a Corner button.
///
/// # Safety
/// As [`scrim`].
unsafe fn button_block(
    builders: &Builders,
    seq: u64,
    n: usize,
    button: &phoecord_core::ModalButton,
) -> Option<Child> {
    let corner = button.tone == ButtonTone::Corner;
    let label = Child::Text(intern(if corner { "\u{2715}" } else { &button.label })?);
    let click = Click {
        id: intern(&format!("phoecord-modal-b{n}"))?,
        key: KEYS + click_key(seq, Slot::Button(n)),
    };
    let style = if corner {
        Style {
            padding: Some(Edges::xy(8.0, 2.0)),
            text_color: Some(Hsla::rgb(MUTED_TEXT, 1.0)),
            text_size: Some(18.0),
            radius: Some(4.0),
            ..Style::default()
        }
    } else {
        button_style(button.tone)
    };
    let block = Block {
        style,
        click: Some(click),
        children: &[label],
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { builders.block(&block) }.ok().map(|b| b.element)
}

/// The items of one pane. `clickable` counts the lines that take clicks across both panes.
///
/// # Safety
/// As [`scrim`].
unsafe fn items(
    builders: &Builders,
    mem: &dyn Memory,
    inputs: &mut Option<InputDraw<'_>>,
    items: &[DrawnItem],
    seq: u64,
    clickable: &mut usize,
) -> Vec<Child> {
    let mut out: Vec<Child> = Vec::new();
    for DrawnItem {
        item,
        typed,
        field_key,
    } in items
    {
        // The slot this item's click names, when it takes one.
        let slot = item.click_action().map(|_| {
            *clickable += 1;
            Slot::Item(*clickable - 1)
        });
        // SAFETY (every call below): forwarded from the caller's contract.
        let part = match item {
            ModalItem::Text(t) => unsafe { text(builders, t, text_style(14.0, PANEL_TEXT)) },
            ModalItem::Muted(t) => unsafe { text(builders, t, text_style(13.0, MUTED_TEXT)) },
            ModalItem::Alert(t) => unsafe { text(builders, t, text_style(14.0, ALERT_TEXT)) },
            ModalItem::Field { id, label } => unsafe {
                field(builders, mem, inputs.as_mut(), id, label, typed, *field_key)
            },
            ModalItem::Image { url, width, height } => unsafe {
                image(builders, url, *width, *height)
            },
            // The settings pages' items: a modal says what they say.
            ModalItem::Row { title, .. } => unsafe {
                text(builders, title, text_style(14.0, PANEL_TEXT))
            },
            ModalItem::Choice { label, .. } => unsafe {
                text(builders, label, text_style(14.0, PANEL_TEXT))
            },
            ModalItem::Entry {
                label,
                color,
                icon,
                selected,
                ..
            } => unsafe {
                entry(
                    builders,
                    seq,
                    slot,
                    label,
                    *color,
                    icon.as_deref(),
                    *selected,
                )
            },
            ModalItem::Flag {
                label,
                state,
                info,
                note,
            } => unsafe {
                flag(
                    builders,
                    seq,
                    info.as_ref().and(slot),
                    label,
                    *state,
                    note.as_deref(),
                )
            },
            _ => None,
        };
        out.extend(part);
    }
    out
}

/// A click on the n-th clickable line.
fn item_click(seq: u64, slot: Option<Slot>, what: &str) -> Option<Click> {
    let Slot::Item(n) = slot? else {
        return None;
    };
    Some(Click {
        id: intern(&format!("phoecord-modal-{what}{n}"))?,
        key: KEYS + click_key(seq, Slot::Item(n)),
    })
}

/// A line of the side pane: a dot, a small picture, the label; highlighted when selected.
///
/// # Safety
/// As [`scrim`].
unsafe fn entry(
    builders: &Builders,
    seq: u64,
    slot: Option<Slot>,
    label: &str,
    color: Option<u32>,
    icon: Option<&str>,
    selected: bool,
) -> Option<Child> {
    let mut children: Vec<Child> = Vec::new();
    if let Some(rgb) = color {
        let dot = Style {
            width: Some(Length::Px(10.0)),
            height: Some(Length::Px(10.0)),
            shrink: Some(0.0),
            radius: Some(5.0),
            background: Some(Hsla::rgb(rgb, 1.0)),
            ..Style::default()
        };
        // SAFETY (every call below): forwarded from the caller's contract.
        children.extend(unsafe { block(builders, dot, None, &[]) });
    }
    if let Some(url) = icon {
        let side = ICON_SIDE as f32;
        children.extend(unsafe { builders.image(url, side, side) });
    }
    let label_style = Style {
        shrink: Some(1.0),
        min_width: Some(Length::Px(0.0)),
        ..text_style(14.0, PANEL_TEXT)
    };
    children.extend(unsafe { text(builders, label, label_style) });
    let style = Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        gap: Some(8.0),
        padding: Some(Edges::xy(10.0, 6.0)),
        radius: Some(4.0),
        background: selected.then(|| Hsla::rgb(GREY, 0.3)),
        pointer: true,
        ..Style::default()
    };
    unsafe { block(builders, style, item_click(seq, slot, "e"), &children) }
}

/// A line of permissions: a box (✓ green, ✕ red, empty), the label, an ⓘ at the right; the note
/// under the line.
///
/// # Safety
/// As [`scrim`].
unsafe fn flag(
    builders: &Builders,
    seq: u64,
    slot: Option<Slot>,
    label: &str,
    state: Option<bool>,
    note: Option<&str>,
) -> Option<Child> {
    let (mark, fill) = match state {
        Some(true) => ("\u{2713}", Some(GREEN)),
        Some(false) => ("\u{2715}", Some(RED)),
        None => ("", None),
    };
    let mark_child = (!mark.is_empty())
        .then(|| intern(mark).map(Child::Text))
        .flatten();
    let boxed = Style {
        width: Some(Length::Px(20.0)),
        height: Some(Length::Px(20.0)),
        shrink: Some(0.0),
        radius: Some(4.0),
        align: Some(Align::Center),
        justify: Some(Justify::Center),
        background: fill.map(|rgb| Hsla::rgb(rgb, 1.0)),
        border: fill.is_none().then(|| Border {
            width: 2.0,
            color: Hsla::rgb(MUTED_TEXT, 1.0),
        }),
        text_color: Some(Hsla::rgb(0xFFFFFF, 1.0)),
        text_size: Some(14.0),
        ..column(0.0)
    };
    let marks: Vec<Child> = mark_child.into_iter().collect();
    // SAFETY (every call below): forwarded from the caller's contract.
    let mut line: Vec<Child> = Vec::new();
    line.extend(unsafe { block(builders, boxed, None, &marks) });
    let label_style = Style {
        grow: Some(1.0),
        shrink: Some(1.0),
        min_width: Some(Length::Px(0.0)),
        ..text_style(14.0, PANEL_TEXT)
    };
    line.extend(unsafe { text(builders, label, label_style) });
    if let Some(click) = item_click(seq, slot, "i") {
        let info = Style {
            padding: Some(Edges::xy(6.0, 0.0)),
            shrink: Some(0.0),
            radius: Some(10.0),
            pointer: true,
            ..text_style(16.0, MUTED_TEXT)
        };
        let glyph: Vec<Child> = intern("\u{24D8}").map(Child::Text).into_iter().collect();
        line.extend(unsafe { block(builders, info, Some(click), &glyph) });
    }
    let row = Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        gap: Some(10.0),
        padding: Some(Edges::xy(4.0, 4.0)),
        ..Style::default()
    };
    let mut lines: Vec<Child> = Vec::new();
    lines.extend(unsafe { block(builders, row, None, &line) });
    if let Some(note) = note {
        let style = Style {
            padding: Some(Edges {
                left: 34.0,
                right: 4.0,
                ..Edges::default()
            }),
            ..text_style(13.0, MUTED_TEXT)
        };
        lines.extend(unsafe { text(builders, note, style) });
    }
    unsafe { block(builders, column(2.0), None, &lines) }
}

/// The panel's width: [`PANEL_WIDTH`], or wide enough for its widest picture and the padding,
/// up to [`PANEL_MAX_WIDTH`].
fn panel_width(view: &ModalView) -> f32 {
    let base = if view.side.is_empty() {
        PANEL_WIDTH
    } else {
        TWO_PANES_WIDTH
    };
    let widest = view
        .body
        .iter()
        .filter_map(|drawn| match &drawn.item {
            ModalItem::Image { width, .. } => Some(*width as f32 + 2.0 * PANEL_PADDING),
            _ => None,
        })
        .fold(base, f32::max);
    widest.min(PANEL_MAX_WIDTH)
}

/// A picture, scaled down to fit the widest panel; its link as text when it cannot be built.
///
/// # Safety
/// As [`scrim`].
unsafe fn image(builders: &Builders, url: &str, width: u32, height: u32) -> Option<Child> {
    let room = PANEL_MAX_WIDTH - 2.0 * PANEL_PADDING;
    let (mut w, mut h) = (width as f32, height as f32);
    if w > room {
        h *= room / w;
        w = room;
    }
    // SAFETY (both calls): forwarded from the caller's contract.
    match unsafe { builders.image(url, w, h) } {
        Some(picture) => unsafe { block(builders, Style::default(), None, &[picture]) },
        None => unsafe { text(builders, url, text_style(13.0, MUTED_TEXT)) },
    }
}

/// # Safety
/// As [`scrim`].
unsafe fn block(
    builders: &Builders,
    style: Style,
    click: Option<Click>,
    children: &[Child],
) -> Option<Child> {
    let block = Block {
        style,
        click,
        children,
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { builders.block(&block) }.ok().map(|b| b.element)
}

/// # Safety
/// As [`scrim`].
unsafe fn text(builders: &Builders, text: &str, style: Style) -> Option<Child> {
    if text.is_empty() {
        return None;
    }
    let child = Child::Text(intern(text)?);
    // SAFETY: forwarded from the caller's contract.
    unsafe { block(builders, style, None, &[child]) }
}

/// A label over the client's text field; the label alone when the field cannot be drawn.
///
/// # Safety
/// As [`scrim`].
unsafe fn field(
    builders: &Builders,
    mem: &dyn Memory,
    inputs: Option<&mut InputDraw<'_>>,
    id: &str,
    label: &str,
    typed: &str,
    key: Option<crate::ui::modal::FieldKey>,
) -> Option<Child> {
    // SAFETY (every call below): forwarded from the caller's contract.
    let label = unsafe { text(builders, label, text_style(13.0, MUTED_TEXT)) };
    let input = match (inputs, key) {
        (Some(inputs), Some(key)) => {
            let mut said = None;
            inputs.fields.opened(key.state, key.opening);
            let field = unsafe {
                builders.text_input(
                    mem,
                    &mut *inputs.fields,
                    inputs.at,
                    key.state,
                    typed,
                    "",
                    |text| said = Some(text.to_string()),
                )
            };
            if let Some(text) = said {
                inputs.typed.push((id.to_string(), text));
            }
            field
        }
        _ => None,
    };
    let children: Vec<Child> = label.into_iter().chain(input).collect();
    unsafe { block(builders, column(6.0), None, &children) }
}

/// The running client: its builders cover the root view's element with the modal.
pub struct WrapClient<M, R> {
    builders: Builders,
    memory: M,
    redraw: R,
    fields: Mutex<Fields>,
    escape: fn() -> bool,
}

/// How a frame is asked for (`hooks::frames` once the client's functions for it are located).
pub trait Redraw: Send + Sync + 'static {
    /// The root view whose render `call` is, again after this frame.
    fn next_frame(&self, call: &RenderCall);
    /// Marks the view last drawn dirty from a click: `app` is the client's `&mut App`.
    fn notify(&self, app: usize);
}

/// No way to ask for a frame: a modal is drawn on whatever renders the root view, and Escape is
/// seen at the next one.
pub struct NoFrames;

impl Redraw for NoFrames {
    fn next_frame(&self, _: &RenderCall) {}
    fn notify(&self, _: usize) {}
}

impl<M: Memory + Send + Sync + 'static, R: Redraw> WrapClient<M, R> {
    /// # Safety
    /// `builders` are the running client's, and every [`RenderCall`] this client is given comes
    /// from the view-render wrap, after the root view's render, on the client's UI thread.
    pub unsafe fn new(
        builders: Builders,
        memory: M,
        redraw: R,
        escape: fn() -> bool,
    ) -> WrapClient<M, R> {
        WrapClient {
            builders,
            memory,
            redraw,
            fields: Mutex::new(Fields::default()),
            escape,
        }
    }
}

impl<M: Memory + Send + Sync + 'static, R: Redraw> ModalClient for WrapClient<M, R> {
    fn escape_pressed(&self) -> bool {
        (self.escape)()
    }

    fn draw(
        &self,
        call: &RenderCall,
        view: &ModalView,
        typed: &mut Vec<(String, String)>,
    ) -> Result<(), String> {
        let mut fields = self.fields.lock().unwrap_or_else(PoisonError::into_inner);
        let at = self
            .memory
            .word(call.cx)
            .map(|app| input::Draw {
                app,
                window: call.window,
            })
            .filter(|_| self.builders.inputs.is_some());
        let inputs = at.map(|at| InputDraw {
            at,
            fields: &mut fields,
            typed,
        });
        // SAFETY: the contract of `new`: `call` is the root view's render that just returned.
        let cover = unsafe { scrim(&self.builders, &self.memory, view, inputs) }
            .ok_or("the modal could not be built")?;
        // SAFETY: as above; the cover is used here only.
        match unsafe {
            self.builders
                .cover(&self.memory, call.out + APP_CONTENT, &[cover])
        } {
            Ok(true) => Ok(()),
            Ok(false) => Err("no style functions, or an unexpected fresh div".into()),
            Err(e) => Err(format!("{e:?}")),
        }
    }

    fn keep_drawing(&self, call: &RenderCall) {
        self.redraw.next_frame(call);
    }

    fn redraw(&self, app: usize) {
        self.redraw.notify(app);
    }

    fn entity(&self, call: &RenderCall) -> Option<u64> {
        let app = call.cx.wrapping_add(crate::hooks::frames::CX_APP);
        LAYER_APP.store(self.memory.word(app).unwrap_or(0), Ordering::Relaxed);
        crate::hooks::frames::entity_of(&self.memory, call.cx)
    }
}

/// Asks for frames through the client's own next-frame list ([`crate::hooks::frames`]).
pub struct FrameRedraw<M> {
    frames: crate::hooks::frames::Frames,
    memory: M,
    /// The root view's entity id, from its last render (0 before the first).
    entity: std::sync::atomic::AtomicU64,
}

impl<M: Memory + Send + Sync + 'static> FrameRedraw<M> {
    pub fn new(frames: crate::hooks::frames::Frames, memory: M) -> FrameRedraw<M> {
        FrameRedraw {
            frames,
            memory,
            entity: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl<M: Memory + Send + Sync + 'static> Redraw for FrameRedraw<M> {
    fn next_frame(&self, call: &RenderCall) {
        if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
            self.entity.store(entity, Ordering::Relaxed);
        }
        // SAFETY: `call` is the root view's render that has just returned, on the client's UI
        // thread, and the frames are the client's own (`entry::modal_surface`).
        let _ = unsafe { self.frames.request(&self.memory, call.window, call.cx) };
    }

    fn notify(&self, app: usize) {
        let entity = self.entity.load(Ordering::Relaxed);
        if entity != 0 {
            // SAFETY: a click runs on the UI thread with the client's own app, outside a draw.
            unsafe { crate::hooks::frames::notify(app, entity) };
        }
    }
}

/// Routes the modals' clicks to `surface`.
pub fn route<C: ModalClient>(surface: Surface<C>) -> bool {
    crate::hooks::click::route(KEYS, move |key, app| surface.click(key, app))
}

/// Whether Escape is down in a window of this process that has the focus.
#[cfg(windows)]
pub fn escape_down() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    // SAFETY: plain queries with no pointers but the process id out parameter.
    unsafe {
        let mut process = 0u32;
        let window = GetForegroundWindow();
        if window.is_null() {
            return false;
        }
        GetWindowThreadProcessId(window, &mut process);
        process == GetCurrentProcessId()
            && (GetAsyncKeyState(i32::from(VK_ESCAPE)) as u16) & 0x8000 != 0
    }
}

/// The height of the client's window in logical pixels (its client area over the DPI scale),
/// while the window in front is this process's.
#[cfg(windows)]
pub fn client_height() -> Option<f32> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClientRect, GetForegroundWindow, GetWindowThreadProcessId,
    };
    // SAFETY: plain queries; the out parameters are locals.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() {
            return None;
        }
        let mut process = 0u32;
        GetWindowThreadProcessId(window, &mut process);
        let mut rect: RECT = std::mem::zeroed();
        if process != GetCurrentProcessId() || GetClientRect(window, &mut rect) == 0 {
            return None;
        }
        let dpi = GetDpiForWindow(window).max(96);
        Some((rect.bottom - rect.top) as f32 * 96.0 / dpi as f32)
    }
}

#[cfg(not(windows))]
pub fn client_height() -> Option<f32> {
    None
}

#[cfg(not(windows))]
pub fn escape_down() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in::{BUILDERS, Call, take, take_looks};
    use phoecord_core::{Modal, ModalButton};
    use std::sync::atomic::AtomicUsize;

    /// What the stand-in client saw.
    #[derive(Default)]
    struct Seen {
        drawn: Mutex<Vec<String>>,
        frames: AtomicUsize,
        redraws: AtomicUsize,
        escape: AtomicBool,
    }

    struct Fake(Arc<Seen>);

    impl ModalClient for Fake {
        fn escape_pressed(&self) -> bool {
            self.0.escape.load(Ordering::Relaxed)
        }
        fn draw(
            &self,
            _: &RenderCall,
            view: &ModalView,
            typed: &mut Vec<(String, String)>,
        ) -> Result<(), String> {
            self.0.drawn.lock().unwrap().push(view.title.clone());
            typed.push(("note".into(), "typed".into()));
            Ok(())
        }
        fn keep_drawing(&self, _: &RenderCall) {
            self.0.frames.fetch_add(1, Ordering::Relaxed);
        }
        fn redraw(&self, _: usize) {
            self.0.redraws.fetch_add(1, Ordering::Relaxed);
        }
    }

    struct Rig {
        seen: Arc<Seen>,
        modals: Arc<Mutex<Modals>>,
        heard: Arc<Mutex<Vec<Outgoing>>>,
        hook: ModalHook<Fake>,
        surface: Surface<Fake>,
    }

    fn rig() -> Rig {
        let seen = Arc::new(Seen::default());
        let modals = Arc::new(Mutex::new(Modals::new()));
        let heard = Arc::new(Mutex::new(Vec::new()));
        let sink = heard.clone();
        let deliver: Deliver = Arc::new(move |said| sink.lock().unwrap().extend(said));
        let surface = Surface::new(modals.clone(), Arc::new(Fake(seen.clone())), deliver);
        let log: LogFn = Arc::new(|_: &str| ());
        Rig {
            seen,
            modals,
            heard,
            hook: ModalHook::new(surface.clone(), log),
            surface,
        }
    }

    fn call() -> RenderCall {
        RenderCall {
            view: View::App,
            out: 0x1000,
            state: 0x2000,
            window: 0x3000,
            cx: 0x4000,
        }
    }

    fn form() -> Modal {
        Modal::new("m", "Raw")
            .field("note", "Note")
            .button(ModalButton::new("ok", "OK"))
    }

    #[test]
    fn nothing_is_drawn_while_no_modal_is_open() {
        let r = rig();
        r.hook.before(&call());
        r.hook.after(&call());
        assert!(r.seen.drawn.lock().unwrap().is_empty());
        assert_eq!(r.seen.frames.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn an_open_modal_is_drawn_with_a_frame_asked_for_and_its_typing_kept() {
        let r = rig();
        r.modals.lock().unwrap().open("p", form()).unwrap();
        r.hook.after(&call());
        assert_eq!(*r.seen.drawn.lock().unwrap(), ["Raw"]);
        assert_eq!(r.seen.frames.load(Ordering::Relaxed), 1);
        let seq = r.modals.lock().unwrap().top().unwrap().seq;
        r.surface.click(click_key(seq, Slot::Button(0)), 0x5000);
        let heard = r.heard.lock().unwrap().clone();
        assert!(matches!(&heard[0], Outgoing::Field { value, .. } if value == "typed"));
        assert!(matches!(&heard[1], Outgoing::Action { action, .. } if action == "ok"));
        assert_eq!(r.seen.redraws.load(Ordering::Relaxed), 1);
    }

    /// The root view's last window may be closed by the time a click elsewhere starts the watch:
    /// the clicked window's frames are watched.
    #[cfg(native_hooks)]
    #[test]
    fn a_click_watches_the_window_it_was_made_in() {
        use crate::hooks::{click, frames::tests as stand_in};
        stand_in::stand_in_poller();
        let (clicked, asked) = stand_in::kept_window();
        let surface = rig().surface;
        let base = click::ROUTED_KEYS + (201 << 20);
        assert!(click::route(base, move |key, app| surface.click(key, app)));
        click::stand_in::press(base, clicked, 0xA9);
        assert_eq!(asked(), 1);
    }

    #[test]
    fn escape_closes_the_top_modal_when_pressed_not_when_held_from_before() {
        let r = rig();
        r.seen.escape.store(true, Ordering::Relaxed);
        r.hook.before(&call());
        r.modals.lock().unwrap().open("p", form()).unwrap();
        r.hook.before(&call());
        assert!(r.modals.lock().unwrap().is_open(), "held since before");
        r.seen.escape.store(false, Ordering::Relaxed);
        r.hook.before(&call());
        r.seen.escape.store(true, Ordering::Relaxed);
        r.hook.before(&call());
        assert!(!r.modals.lock().unwrap().is_open());
        r.hook.after(&call());
        let heard = r.heard.lock().unwrap().clone();
        assert!(matches!(
            heard.as_slice(),
            [Outgoing::Closed {
                reason: CloseReason::Escape,
                ..
            }]
        ));
    }

    #[test]
    fn a_click_outside_closes_it_and_a_stale_click_asks_for_nothing() {
        let r = rig();
        r.modals.lock().unwrap().open("p", form()).unwrap();
        let seq = r.modals.lock().unwrap().top().unwrap().seq;
        r.surface.click(click_key(seq + 5, Slot::Outside), 0);
        assert_eq!(r.seen.redraws.load(Ordering::Relaxed), 0);
        r.surface.click(click_key(seq, Slot::Outside), 0);
        assert_eq!(r.seen.redraws.load(Ordering::Relaxed), 1);
        assert!(matches!(
            r.heard.lock().unwrap().as_slice(),
            [Outgoing::Closed {
                reason: CloseReason::Outside,
                ..
            }]
        ));
    }

    struct Words([u64; 4]);

    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let bytes: Vec<u8> = self.0.iter().flat_map(|w| w.to_le_bytes()).collect();
            let base = (&raw const self.0) as usize;
            addr.checked_sub(base)
                .and_then(|off| bytes.get(off..off + buf.len()))
                .map(|src| buf.copy_from_slice(src))
                .is_some()
        }
    }

    #[test]
    fn the_scrim_holds_the_panel_and_both_report_their_clicks() {
        let mut modals = Modals::new();
        modals
            .open(
                "p",
                Modal::new("m", "Title")
                    .text("Some text")
                    .button(ModalButton::new("ok", "OK")),
            )
            .unwrap();
        let view = modals.top().unwrap();
        take();
        take_looks();
        let mem = Words([0; 4]);
        // SAFETY: the stand-in builders over stand-in memory.
        let cover = unsafe { scrim(&BUILDERS, &mem, &view, None) };
        assert!(matches!(cover, Some(Child::Ready(_))));
        let calls = take();
        let texts: Vec<String> = calls
            .iter()
            .filter_map(|c| match c {
                Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["Title", "Some text", "OK"]);
        // The text, the button's block, the panel and the scrim: more than the three strings.
        let pushes = calls
            .iter()
            .filter(|c| matches!(c, Call::Push { .. }))
            .count();
        assert!(pushes >= 5, "{pushes} children moved");
        assert!(
            take_looks().iter().any(|l| l.layout.width.0 > 1),
            "the scrim and the panel are sized"
        );
    }

    fn image_modal(width: u32) -> ModalView {
        let mut modals = Modals::new();
        modals
            .open(
                "p",
                Modal::new("m", "Avatar").image("https://cdn.discordapp.com/a.png", width, 300),
            )
            .unwrap();
        modals.top().unwrap()
    }

    #[test]
    fn a_picture_is_the_clients_image_element_in_the_panel() {
        let view = image_modal(300);
        let builders = Builders {
            images: Some(crate::hooks::image::stand_in::IMAGES),
            ..BUILDERS
        };
        take();
        crate::hooks::image::stand_in::take();
        let mem = Words([0; 4]);
        // SAFETY: the stand-in builders over stand-in memory.
        let cover = unsafe { scrim(&builders, &mem, &view, None) };
        assert!(matches!(cover, Some(Child::Ready(_))));
        let seen = crate::hooks::image::stand_in::take();
        assert_eq!(seen.urls, ["https://cdn.discordapp.com/a.png"]);
        assert_eq!(seen.built[0].3, [300.0 / 16.0; 2]);
        let pushed_picture = take()
            .iter()
            .any(|c| matches!(c, Call::Push { child, .. } if child[0] == 0xa7e4a));
        assert!(pushed_picture, "the picture is a child of the panel");
    }

    #[test]
    fn without_the_image_functions_the_link_is_shown() {
        let view = image_modal(300);
        take();
        let mem = Words([0; 4]);
        // SAFETY: the stand-in builders over stand-in memory.
        let cover = unsafe { scrim(&BUILDERS, &mem, &view, None) };
        assert!(matches!(cover, Some(Child::Ready(_))));
        let texts: Vec<String> = take()
            .iter()
            .filter_map(|c| match c {
                Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["Avatar", "https://cdn.discordapp.com/a.png"]);
    }

    #[test]
    fn only_the_body_scrolls_and_the_panel_is_capped_below_the_window() {
        let body = body_style();
        assert!(body.scroll_y);
        assert_eq!(
            (body.min_height, body.shrink),
            (Some(Length::Px(0.0)), Some(1.0))
        );
        assert!(
            !column(PANEL_GAP).scroll_y,
            "the panel itself does not scroll"
        );
    }

    #[test]
    fn the_panel_widens_for_a_picture_and_a_huge_one_is_scaled_down() {
        assert_eq!(panel_width(&image_modal(100)), PANEL_WIDTH);
        assert_eq!(panel_width(&image_modal(600)), 600.0 + 2.0 * PANEL_PADDING);
        assert_eq!(panel_width(&image_modal(2048)), PANEL_MAX_WIDTH);
        let builders = Builders {
            images: Some(crate::hooks::image::stand_in::IMAGES),
            ..BUILDERS
        };
        crate::hooks::image::stand_in::take();
        let mem = Words([0; 4]);
        // SAFETY: the stand-in builders over stand-in memory.
        unsafe { scrim(&builders, &mem, &image_modal(2048), None) };
        let built = crate::hooks::image::stand_in::take().built;
        let room = PANEL_MAX_WIDTH - 2.0 * PANEL_PADDING;
        assert_eq!(built[0].3, [room / 16.0, 300.0 * room / 2048.0 / 16.0]);
    }

    fn two_pane_view() -> ModalView {
        let mut modals = Modals::new();
        let entry = |n: usize, selected| ModalItem::Entry {
            action: format!("pick:{n}"),
            label: format!("Role {n}"),
            color: Some(0xff0000),
            icon: None,
            selected,
        };
        let flag = |label: &str, state, info: Option<&str>, note: Option<&str>| ModalItem::Flag {
            label: label.into(),
            state,
            info: info.map(String::from),
            note: note.map(String::from),
        };
        modals
            .open(
                "p",
                Modal::new("m", "general Permissions")
                    .with_side(entry(0, true))
                    .with_side(entry(1, false))
                    .with(flag(
                        "Send Messages",
                        Some(true),
                        Some("info:11"),
                        Some("why"),
                    ))
                    .with(flag("Kick Members", Some(false), Some("info:1"), None))
                    .with(flag("View Channel", None, None, None))
                    .button(ModalButton::new("close", "Close").tone(ButtonTone::Corner)),
            )
            .unwrap();
        modals.top().unwrap()
    }

    #[test]
    fn two_panes_draw_the_entries_the_flags_their_marks_and_a_corner_close() {
        let view = two_pane_view();
        take();
        let mem = Words([0; 4]);
        // SAFETY: the stand-in builders over stand-in memory.
        let cover = unsafe { scrim(&BUILDERS, &mem, &view, None) };
        assert!(matches!(cover, Some(Child::Ready(_))));
        let texts: Vec<String> = take()
            .iter()
            .filter_map(|c| match c {
                Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            [
                "general Permissions",
                "\u{2715}",
                "Role 0",
                "Role 1",
                "\u{2713}",
                "Send Messages",
                "\u{24D8}",
                "why",
                "\u{2715}",
                "Kick Members",
                "\u{24D8}",
                "View Channel",
            ],
            "title and the corner close, the side pane, then the body"
        );
        // A modal with a side pane is wide and tall; one without is neither.
        assert_eq!(panel_width(&view), TWO_PANES_WIDTH);
        assert_eq!(panel_width(&image_modal(100)), PANEL_WIDTH);
    }

    #[test]
    fn the_corner_close_is_not_in_the_foot() {
        let view = two_pane_view();
        assert_eq!(view.buttons.len(), 1);
        assert_eq!(view.buttons[0].tone, ButtonTone::Corner);
        // Every click is the modal's own: the entries and the ⓘ number 0..3 side first.
        let mut modals = Modals::new();
        modals
            .open(
                "p",
                Modal::new("m", "t").with_side(ModalItem::Entry {
                    action: "pick".into(),
                    label: "l".into(),
                    color: None,
                    icon: None,
                    selected: false,
                }),
            )
            .unwrap();
        let seq = modals.top().unwrap().seq;
        assert!(modals.click(click_key(seq, Slot::Item(0))));
    }
}
