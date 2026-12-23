//! The chat bar (tasks 2.4.11 and 2.3.15), on the view-render wrap of 2.3.10: a row of small
//! buttons over the chat input, left of the client's own buttons.
//!
//! Where: after the render of the client's button row (gift, GIF, stickers, emoji, apps;
//! [`View::ComposerButtons`], found structurally on Discord 2.0.x) the row is put in a `div` with
//! the bar in flow before it ([`Builders::beside`]), so the bar takes width (the text field wraps
//! before it, as before the client's buttons) and follows the client's buttons:
//! on the input's first line when the text wraps, below a "Replying to" bar or an attachment row.
//! Where that render is not hooked (0.1.0.x, or its locator misses), the bar is pinned over
//! `ComposerView`'s element at [`placement`], counted from the composer's bottom: right with a
//! reply bar, over the text when it wraps. `ComposerView`'s render also gives the entity to redraw.
//!
//! - Plugin buttons (2.3.15): the entries plugins declare with `MenuKind::ChatBar`
//!   (`menu = "chat_bar"` in a package's `plugin.toml`), at most [`MAX_BUTTONS`], in chain order,
//!   asked of the [`MenuSink`] every few seconds as the context menus do. A click delivers
//!   `UiEvent::ChatBarAction` to the declaring plugin on a thread of its own. A button whose state
//!   the loader can read (the [`States`] given to [`ChatBar::new`]) is accent when on and muted
//!   when off, and a click shows the flipped state until the plugin's own catches up; any other
//!   button is drawn in the text colour.
//!
//! What a plugin does with the click is its own; changing the draft before send goes through the
//! REST hook (`POST /channels/{id}/messages`), as SilentMessageToggle's flag does.
//!
//! Needs the style functions (to pin and colour) and the click functions; without either nothing
//! is drawn. Translate has no button here since 2026-12-13 (owner's ruling): its entry is in the
//! message's right-click menu only.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Child, Composed, Placement};
use crate::hooks::hover_card::{self, Tip};
use crate::hooks::icon_colour;
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::menu_sink::MenuSink;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::chat_buttons::{self, ChatButton};
use crate::ui::kit::{Hover, ICON_BUTTON, Node, Press, Tone};
use phoecord_core::MenuKind;
use phoecord_transport::menu::MenuClick;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// The click keys of the chat bar: past the modals'.
pub const CHAT_BAR_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (3 << 20);

/// The prefix of an icon's tooltip hover group (the icon's key follows).
const TIP_GROUP: &str = "phoecord-chat-bar-tip";
/// The first plugin button's key (less [`CHAT_BAR_KEYS`]); the others follow.
const KEY_PLUGIN: usize = 0;

/// Plugin buttons shown at most: the chat input has room for few next to the client's own.
pub const MAX_BUTTONS: usize = 4;

/// How often the plugin buttons are asked for.
const REFRESH: Duration = Duration::from_secs(3);

/// How long a click's flipped state is shown at most while the plugin's own has not caught up. It
/// is dropped as soon as the plugin's read agrees with it; a fixed few seconds were too short for
/// a plugin in the proxy: its state comes with the next [`REFRESH`], after the proxy handled the
/// click (an IPC round of its own), so the icon flipped back for a moment and then on again by
/// itself, which read as "the other icon's click switched this one".
const CATCH_UP: Duration = Duration::from_secs(12);

/// The entity of the composer drawn last; 0 before.
static COMPOSER: AtomicU64 = AtomicU64::new(0);

/// Renders the chat bar's view again, after a button was switched on or off elsewhere: the
/// client keeps the composer as drawn until something in it changes.
///
/// # Safety
/// `app` is the client's `&mut App`, on its UI thread, and no draw is running.
pub unsafe fn redraw(app: usize) {
    let entity = COMPOSER.load(Ordering::Acquire);
    if entity != 0 && app != 0 {
        // SAFETY: the caller's contract; an id the client gave the composer's render.
        unsafe { crate::hooks::frames::notify(app, entity) };
    }
}

/// The plugin buttons row's element ID (element rules: `#phoecord-chat-bar-buttons`).
const ID: &str = "phoecord-chat-bar-buttons";

/// Pixels between the buttons: the client's own, 40 px from one to the next at 100 % zoom (Stable
/// 2.0.101989 and Canary 2.0.102113: a 32 px box with a 20 px icon, [`ICON_SIZE`]).
const GAP: f32 = 8.0;

/// The bell's tooltip.
const TIP_WIDTH: f32 = 176.0;

/// HideComposerButtons left the gift button out: the buttons move into its slot.
pub static GIFT_HIDDEN: AtomicBool = AtomicBool::new(false);

/// One of the client's input buttons with its gap: the width of its slot.
const SLOT: f32 = ICON_BUTTON + GAP;

/// The zoom the two lengths below were measured at, on the screen; places are at 100 %.
const SEEN_ZOOM: f32 = 0.8;
/// The client's first button's left edge from the composer's right edge.
const FIRST: f32 = 172.0 / SEEN_ZOOM;

/// Where the plugin buttons go when the client's button row is not hooked ([`ROW_WRAPPED`]): over
/// the chat input's right side, next to the client's own (gift, GIF, stickers, emoji, apps;
/// measured live on 0.1.0.2498, 2026-12-09). The row grows leftwards from here. Counted from the
/// composer's bottom edge: a "Replying to" bar (or an attachment row) grows the composer upwards,
/// and counted from the top the buttons sat on it; text of several lines still puts them over it.
pub fn placement(gift_hidden: bool) -> Placement {
    Placement {
        top: BOTTOM,
        right: FIRST - if gift_hidden { SLOT } else { 0.0 },
        from_bottom: true,
        from_left: false,
    }
}

/// The buttons' bottom edge above the composer's (measured live on Stable 2.0.101321: the
/// client's own input buttons sit 14 px above it at 80 % zoom, with or without a "Replying to" bar).
const BOTTOM: f32 = 14.0 / SEEN_ZOOM;

/// A button's tone: accent when on, muted when off, the text colour when the state is unknown.
fn tone(on: Option<bool>) -> Tone {
    match on {
        Some(true) => Tone::Accent,
        Some(false) => Tone::Muted,
        None => Tone::Text,
    }
}

/// One plugin button.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    /// The declaring plugin's id.
    pub plugin: String,
    /// Its entry id, as the click event's `entry`.
    pub entry: String,
    /// Its label, already in the user's language.
    pub label: String,
    /// The client icon it is drawn as, by name (`Eye`), its label then the tooltip; `None`: a
    /// text button.
    pub icon: Option<String>,
}

/// SilentMessageToggle's plugin id: its button is an icon, as in Vencord.
const SILENT: &str = "silent_message_toggle";
/// FakeDeafen's plugin id: headphones, with a red slash over them while on.
const DEAFEN: &str = "fake_deafen";
/// SilentTyping's plugin id: a keyboard, with a red slash over it while on.
const SILENT_TYPING: &str = "silent_typing";
/// The size of a plugin icon, and so of the slash over it: the client's own.
const ICON_SIZE: f32 = 20.0;
/// A plugin's icon while its state is on (the blurple, lightened for the dark background).
const ICON_ON: u32 = 0x0094_9cf7;

/// Whether `b` is drawn as an icon button beside the client's: the bell, the glasses, the
/// keyboard, or a plugin that names an icon.
fn is_icon(b: &Button) -> bool {
    b.plugin == SILENT
        || b.plugin == DEAFEN
        || b.plugin == SILENT_TYPING
        || b.icon
            .as_deref()
            .and_then(crate::ui::kit::icon_path)
            .is_some()
}

/// The `index`th plugin button (of the shown ones), in the state `on`.
pub fn plugin_button(index: usize, b: &Button, on: Option<bool>) -> Node {
    let press = Press {
        id: format!("chat-bar-{}-{}", b.plugin, b.entry),
        key: KEY_PLUGIN + index,
    };
    if b.plugin == DEAFEN {
        let icon = glyph(index, "icons/Headphones.svg", "\u{1F576}".into());
        return struck(icon, on == Some(true)).press(press);
    }
    if b.plugin == SILENT_TYPING {
        let icon = glyph(index, "icons/Keyboard.svg", "\u{2328}".into());
        return struck(icon, on == Some(true)).press(press);
    }
    if b.plugin != SILENT {
        // A plugin's own icon, drawn as the client's: the label is its tooltip.
        if let Some(path) = b.icon.as_deref().and_then(crate::ui::kit::icon_path) {
            let text = crate::ui::kit::icon_fallback(&b.label);
            let icon = match on {
                Some(true) => icon(path, ICON_ON, text),
                _ => glyph(index, path, text),
            };
            return Node::stack(crate::ui::kit::Axis::Row, 0.0, vec![icon])
                .surface(crate::ui::kit::Surface::IconButton)
                .press(press);
        }
        return Node::button(b.label.clone(), tone(on), press);
    }
    // The client's own bell and struck bell, both in its icons' grey, so the button looks like
    // the ones beside it in either state.
    let silent = on == Some(true);
    // Never the plugin's label: without the client's icons it is still a lone bell.
    let icon = if silent {
        glyph(index, "icons/BellSlash.svg", "\u{1F515}".into())
    } else {
        glyph(index, "icons/Bell.svg", "\u{1F514}".into())
    };
    struck(icon, false).press(press)
}

fn icon(path: &'static str, color: u32, text: String) -> Node {
    Node::Icon {
        path,
        size: ICON_SIZE,
        color,
        text,
    }
}

/// The icon of the `index`th button as the client draws its own: the theme's icon colour, and
/// the brighter hover colour (no background) while the pointer is on the button.
fn glyph(index: usize, path: &'static str, text: String) -> Node {
    let rest = icon(path, icon_colour::rest(), text.clone());
    let Some(group) = tip_group(KEY_PLUGIN + index) else {
        return rest;
    };
    let lit = Node::row(0.0, vec![icon(path, icon_colour::hover(), text)])
        .surface(crate::ui::kit::Surface::Over)
        .hover(Hover::Reveal { group, until: 0.0 });
    Node::row(0.0, vec![rest, lit])
}

/// The hover group of the button `key`, its tooltip's and its bright icon's. One each: icons
/// sharing a name share the client's hover state, and the tooltip (and the pointer) of one icon
/// answered for its neighbour.
fn tip_group(key: usize) -> Option<&'static str> {
    crate::hooks::element::intern(&format!("{TIP_GROUP}-{key}"))
}

/// An icon button holding `glyph`; with `slash` a red diagonal line over it, as Vencord draws a
/// switch that is on (no box, no fill).
fn struck(glyph: Node, slash: bool) -> Node {
    let mut layers = vec![glyph];
    if slash {
        layers.push(Node::slash(Tone::Danger, ICON_SIZE));
    }
    Node::stack(
        crate::ui::kit::Axis::Row,
        0.0,
        vec![Node::stack(crate::ui::kit::Axis::Row, 0.0, layers)],
    )
    .surface(crate::ui::kit::Surface::IconButton)
}

/// The whole row: the plugin buttons, each with its state and its index among the shown ones (a
/// hidden button keeps its index, so the keys stay put); `None` when there is nothing to show.
pub fn row(buttons: &[(usize, Button, Option<bool>)]) -> Option<Node> {
    let mut children: Vec<Node> = buttons
        .iter()
        .take(MAX_BUTTONS)
        .map(|(i, b, on)| plugin_button(*i, b, *on))
        .collect();
    match children.len() {
        0 => None,
        1 => children.pop(),
        _ => Some(Node::row(GAP, children)),
    }
}

/// The plugin buttons among a sink's menu entries, in order. [`row`] shows [`MAX_BUTTONS`] of
/// those not switched off.
pub fn buttons_of(items: Vec<crate::hooks::menu_sink::Item>) -> Vec<Button> {
    items
        .into_iter()
        .filter(|i| MenuKind::from_name(&i.menu) == Some(MenuKind::ChatBar))
        .map(|i| Button {
            plugin: i.plugin,
            entry: i.entry,
            label: i.label,
            icon: i.icon,
        })
        .collect()
}

/// The state of a plugin button the loader can read: `(plugin, entry)` to on or off, `None` for
/// a button without one. Called on the UI thread for every draw, so it must not block.
pub type States = Box<dyn Fn(&str, &str) -> Option<bool> + Send + Sync>;

/// The text of a plugin button the loader can read: `(plugin, entry)` to `None` for its own label,
/// `Some(None)` to hide it, `Some(Some(text))` for that text (QuickReply's "↩ name", 2.3.15).
/// Called on the UI thread for every draw, so it must not block.
pub type Texts = Box<dyn Fn(&str, &str) -> Option<Option<String>> + Send + Sync>;

/// An icon button of the bar, drawn on its own with a tooltip.
pub struct Icon {
    pub node: Node,
    /// `None` for the bell, whose tooltips the hook holds.
    pub tip: Option<String>,
    pub on: bool,
    /// The button's click key (less [`CHAT_BAR_KEYS`]): what its tooltip's hover group is named by,
    /// so no two icons share one.
    pub key: usize,
}

/// A click's flipped state, shown until the plugin's own catches up.
#[derive(Clone, Copy, Debug)]
struct Shown {
    on: bool,
    at: Instant,
}

/// What the bar reads and does.
pub struct ChatBar {
    sink: Option<Arc<dyn MenuSink>>,
    states: States,
    texts: Texts,
    /// The plugin buttons shown, from the last refresh.
    buttons: RwLock<Vec<Button>>,
    /// The flipped state of each button clicked lately, by its key: one per button, as the
    /// plugin's own is read only every [`REFRESH`] and the composer is drawn again on every
    /// click, so a button clicked a moment ago must keep its state when another is clicked.
    shown: Mutex<HashMap<usize, Shown>>,
    /// The composer's entity, to redraw it after a click (`0` until it is drawn).
    entity: AtomicU64,
    /// The icons and buttons last drawn, as logged (`chat bar: icons drawn: ...`): logged again
    /// only when that changes.
    drawn: Mutex<String>,
}

impl ChatBar {
    /// A bar with the plugin buttons of `sink` (when set; call [`ChatBar::refresh`] or
    /// [`ChatBar::start`] to fill them).
    pub fn new(sink: Option<Arc<dyn MenuSink>>, states: States) -> Arc<ChatBar> {
        ChatBar::with_texts(sink, states, Box::new(|_, _| None))
    }

    /// As [`ChatBar::new`], with the texts of the buttons that change theirs.
    pub fn with_texts(
        sink: Option<Arc<dyn MenuSink>>,
        states: States,
        texts: Texts,
    ) -> Arc<ChatBar> {
        Arc::new(ChatBar {
            sink,
            states,
            texts,
            buttons: RwLock::new(Vec::new()),
            shown: Mutex::new(HashMap::new()),
            entity: AtomicU64::new(0),
            drawn: Mutex::new(String::new()),
        })
    }

    /// Asks the sink for the plugin buttons. May block (IPC): never on the UI thread.
    pub fn refresh(&self) {
        let Some(sink) = &self.sink else { return };
        let Some(items) = sink.try_items() else {
            return;
        };
        crate::hooks::edit_box::offer(&items);
        let buttons = buttons_of(items);
        chat_buttons::offer(
            buttons
                .iter()
                .map(|b| ChatButton {
                    id: chat_buttons::id(&b.plugin, &b.entry),
                    label: b.label.clone(),
                })
                .collect(),
        );
        *self.buttons.write().unwrap_or_else(PoisonError::into_inner) = buttons;
    }

    /// Refreshes the plugin buttons now and every few seconds, on a thread of its own; `false`
    /// when it cannot start (the bar then has no plugin buttons).
    pub fn start(self: &Arc<ChatBar>) -> bool {
        if self.sink.is_none() {
            return true;
        }
        let bar = self.clone();
        std::thread::Builder::new()
            .name("phoecord-chat-bar".into())
            .spawn(move || {
                loop {
                    bar.refresh();
                    std::thread::sleep(REFRESH);
                }
            })
            .is_ok()
    }

    /// The state the button of `key` shows: a recent click's until the plugin's own agrees with
    /// it (or [`CATCH_UP`] passed), else the plugin's.
    fn state(&self, key: usize, read: Option<bool>) -> Option<bool> {
        let read = read?;
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        shown.retain(|_, s| s.at.elapsed() < CATCH_UP);
        match shown.get(&key) {
            // The plugin caught up: its own state is shown from now on.
            Some(s) if s.on == read => {
                shown.remove(&key);
                Some(read)
            }
            Some(s) => Some(s.on),
            None => Some(read),
        }
    }

    /// The row as it should look now; `None` when there is nothing to show. A frame never waits
    /// for a refresh: with the list being replaced, it shows no plugin buttons.
    pub fn now(&self) -> Option<Node> {
        row(&self.buttons_now())
    }

    /// [`ChatBar::now`] with the icon buttons apart, as they stand next to the client's icons and
    /// have tooltips: each as `(plugin button, its label, on)`, then the row of the others.
    pub fn split(&self) -> (Vec<Icon>, Option<Node>) {
        let (mut icons, rest): (Vec<_>, Vec<_>) = self
            .buttons_now()
            .into_iter()
            .partition(|(i, b, _)| is_icon(b) && *i < MAX_BUTTONS);
        // The bell stays nearest the client's icons.
        icons.sort_by_key(|(_, b, _)| b.plugin != SILENT);
        self.log_drawn(&icons, &rest);
        let icons = icons
            .into_iter()
            .map(|(i, b, on)| Icon {
                node: plugin_button(i, &b, on),
                // The bell's own label is not a tooltip; the hook has its two.
                tip: (b.plugin != SILENT).then_some(b.label),
                on: on == Some(true),
                key: KEY_PLUGIN + i,
            })
            .collect();
        (icons, row(&rest))
    }

    /// Logs the bar as it is drawn, left to right (the row of text buttons, then the icons, the
    /// bell last), each as `[key plugin state]`; only when that changed since the last draw.
    fn log_drawn(
        &self,
        icons: &[(usize, Button, Option<bool>)],
        rest: &[(usize, Button, Option<bool>)],
    ) {
        let one = |(i, b, on): &(usize, Button, Option<bool>)| {
            let on = match on {
                Some(true) => "on",
                Some(false) => "off",
                None => "-",
            };
            format!("[{} {} {on}]", KEY_PLUGIN + i, b.plugin)
        };
        let row: Vec<String> = rest.iter().take(MAX_BUTTONS).map(one).collect();
        let icons: Vec<String> = icons.iter().rev().map(one).collect();
        let now = format!("row {} | icons {}", row.join(" "), icons.join(" "));
        let mut drawn = self.drawn.lock().unwrap_or_else(PoisonError::into_inner);
        if *drawn != now {
            crate::log::Logger::from_env().log(&format!("chat bar: icons drawn: {now}"));
            *drawn = now;
        }
    }

    fn buttons_now(&self) -> Vec<(usize, Button, Option<bool>)> {
        match self.buttons.try_read() {
            Ok(list) => list
                .iter()
                .enumerate()
                .filter_map(|(i, b)| {
                    if chat_buttons::hidden(&chat_buttons::id(&b.plugin, &b.entry)) {
                        return None;
                    }
                    let mut b = b.clone();
                    match (self.texts)(&b.plugin, &b.entry) {
                        Some(None) => return None,
                        Some(Some(text)) => b.label = text,
                        None => {}
                    }
                    let on = self.state(KEY_PLUGIN + i, (self.states)(&b.plugin, &b.entry));
                    Some((i, b, on))
                })
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// The click of `key` (less [`CHAT_BAR_KEYS`]); the entity to notify.
    pub fn press(&self, key: usize) -> Option<u64> {
        let index = key.checked_sub(KEY_PLUGIN)?;
        let button = self
            .buttons
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(index)?
            .clone();
        let sink = self.sink.clone()?;
        let read = (self.states)(&button.plugin, &button.entry);
        let showing = self.state(key, read);
        if let Some(on) = showing {
            self.shown
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(
                    key,
                    Shown {
                        on: !on,
                        at: Instant::now(),
                    },
                );
        }
        // Where the click was (the mouse-up, window px) and what the bar thought of the button:
        // one live run tells a click routed to the wrong icon from a state shown wrong.
        let at = crate::hooks::click::last_position().map_or_else(
            || "unread".to_string(),
            |(x, y)| format!("({x:.0}, {y:.0})"),
        );
        let state = |s: Option<bool>| match s {
            Some(true) => "on",
            Some(false) => "off",
            None => "-",
        };
        crate::log::Logger::from_env().log(&format!(
            "chat bar: click {} {} (key {key}, at {at}, plugin read {}, shown {} -> {})",
            button.plugin,
            button.entry,
            state(read),
            state(showing),
            state(showing.map(|on| !on)),
        ));
        // The plugin may take its time (kv store, IPC): never on the UI thread.
        let _ = std::thread::Builder::new()
            .name("phoecord-chat-bar-click".into())
            .spawn(move || sink.click(&button.plugin, &button.entry, MenuClick::ChatBar));
        let entity = self.entity.load(Ordering::Acquire);
        (entity != 0).then_some(entity)
    }

    /// Routes the chat bar's clicks here.
    pub fn route(self: &Arc<ChatBar>) -> bool {
        let bar = self.clone();
        crate::hooks::click::route(CHAT_BAR_KEYS, move |key, app| {
            if let Some(entity) = bar.press(key) {
                // SAFETY: a click runs on the UI thread with the client's own app, outside a
                // draw.
                unsafe { crate::hooks::frames::notify(app, entity) };
            }
            // The plugin may open a window from its own thread or from the proxy.
            // SAFETY: as above.
            unsafe { crate::hooks::modal::watch(0) };
        })
    }
}

/// The chat bar surface.
/// An element that goes first in the bar's row, left of its buttons (the character counter's
/// count), built anew each draw; `None` when there is nothing to show.
pub type Lead = Arc<dyn Fn() -> Option<Child> + Send + Sync>;

static LEAD: Mutex<Option<Lead>> = Mutex::new(None);

/// Set by the bar's row hook when the lead element went into its row: whoever made it need not
/// draw it (and clears the flag).
pub static LEAD_TAKEN: AtomicBool = AtomicBool::new(false);

/// Sets the element that goes first in the bar's row.
pub fn set_lead(lead: Lead) {
    if let Ok(mut slot) = LEAD.lock() {
        *slot = Some(lead);
    }
}

pub struct ChatBarHook<M> {
    memory: M,
    builders: Builders,
    bar: Arc<ChatBar>,
    /// The bell's tooltip while a send is not silent, and while it is.
    tips: [String; 2],
    /// The lead element of this hook, else [`set_lead`]'s.
    lead: Option<Lead>,
}

impl<M: Memory + Send + Sync + 'static> ChatBarHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `ComposerView`'s render, on the thread that drew
    /// it, with the [`RenderCall`] of that render.
    pub unsafe fn new(memory: M, builders: Builders, bar: Arc<ChatBar>) -> Self {
        ChatBarHook {
            memory,
            builders,
            bar,
            tips: Default::default(),
            lead: None,
        }
    }

    /// With the element that goes first in the row ([`Lead`]).
    pub fn with_lead(mut self, lead: Lead) -> Self {
        self.lead = Some(lead);
        self
    }

    /// With the bell's tooltips: "enable" and "disable".
    pub fn with_tips(mut self, tips: [String; 2]) -> Self {
        self.tips = tips;
        self
    }

    /// The bar's elements from left to right: the row of the text buttons, then the icons with
    /// their tooltips, the bell last (nearest the client's icons).
    ///
    /// # Safety
    /// As [`ViewHook::after`] of this hook; each element is to be used once.
    unsafe fn elements(&self) -> Vec<Child> {
        let kit = KitDraw {
            builders: &self.builders,
            key_base: CHAT_BAR_KEYS,
        };
        let (icons, rest) = self.bar.split();
        let mut elements = Vec::with_capacity(icons.len() + 1);
        // SAFETY: forwarded from the caller's contract.
        if let Some(element) = rest.and_then(|node| unsafe { kit.draw(&node) }) {
            elements.push(element);
        }
        for icon in icons.into_iter().rev() {
            // SAFETY: as above.
            let Some(element) = (unsafe { kit.draw(&icon.node) }) else {
                continue;
            };
            let Some(group) = tip_group(icon.key) else {
                continue;
            };
            let tip = icon
                .tip
                .as_deref()
                .unwrap_or(&self.tips[usize::from(icon.on)]);
            // SAFETY: as above; the element is used once.
            elements.push(unsafe {
                hover_card::tipped(
                    &self.builders,
                    &self.memory,
                    element,
                    &Tip {
                        group,
                        text: tip,
                        width: TIP_WIDTH,
                        top: -34.0,
                    },
                )
            });
        }
        elements
    }

    /// Pins the bar's elements over the composer at `at`, one by one from the right: the bell
    /// nearest the client's icons, the rest left of it. The fallback when the client's button
    /// row is not hooked ([`ROW_WRAPPED`]).
    ///
    /// # Safety
    /// As [`ViewHook::after`] of this hook.
    unsafe fn pin(&self, out: usize, at: Placement) {
        let mut at = at;
        // SAFETY: forwarded from the caller's contract.
        for element in unsafe { self.elements() }.into_iter().rev() {
            // SAFETY: as above; each element is used once.
            unsafe { self.pin_one(out, element, at) };
            at.right += ICON_BUTTON + GAP;
        }
    }

    /// Puts the bar's elements in a row just left of the client's button row at `out`, so they
    /// follow it: on the input's first line however many lines the text has, below a "Replying
    /// to" bar or an attachment row.
    ///
    /// # Safety
    /// As [`ViewHook::after`] of this hook, `out` being the button row's render's.
    unsafe fn beside(&self, out: usize) {
        // SAFETY: forwarded from the caller's contract.
        let mut elements = unsafe { self.elements() };
        // The counter's count goes first, in this row: a second row beside the client's would
        // lie over this one, both ending at the client row's left edge.
        let lead = self
            .lead
            .clone()
            .or_else(|| LEAD.lock().ok().and_then(|l| l.clone()))
            .and_then(|make| make());
        let led = lead.is_some();
        if let Some(lead) = lead {
            elements.insert(0, lead);
        }
        // SAFETY: as above. A refusal leaves the client's row as it drew it.
        let placed = unsafe {
            self.builders
                .beside_named(&self.memory, out, &elements, GAP, ID)
        };
        if led && matches!(placed, Ok(true)) {
            LEAD_TAKEN.store(true, Ordering::Release);
        }
    }

    /// # Safety
    /// As [`ViewHook::after`] of this hook; `element` is used here only.
    unsafe fn pin_one(&self, out: usize, element: Child, at: Placement) {
        let children = [element];
        let composed = Composed {
            pinned: Some((&children, at)),
            ..Composed::default()
        };
        // SAFETY: the caller's contract. A refusal leaves the chat input as the client drew it.
        let _ = unsafe { self.builders.compose(&self.memory, out, &composed) };
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for ChatBarHook<M> {
    fn after(&self, call: &RenderCall) {
        if self.builders.clicks.is_none() {
            return;
        }
        match call.view {
            // The row's render takes no app where a view's does: the composer's gives the entity.
            View::ComposerButtons => {
                // SAFETY: what `new` requires of the builders and of when this runs.
                unsafe { self.beside(call.out) };
            }
            _ => {
                if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
                    self.bar.entity.store(entity, Ordering::Release);
                    COMPOSER.store(entity, Ordering::Release);
                }
                if ROW_WRAPPED.load(Ordering::Acquire) {
                    return;
                }
                let at = placement(GIFT_HIDDEN.load(Ordering::Relaxed));
                // SAFETY: what `new` requires of the builders and of when this runs.
                unsafe { self.pin(call.out, at) };
            }
        }
    }
}

/// Set once the client's button row's render is wrapped ([`View::ComposerButtons`]): the bar
/// is then drawn beside that row, and no longer pinned over the composer.
pub static ROW_WRAPPED: AtomicBool = AtomicBool::new(false);

/// Registers the surface on [`View::Composer`] (the composer's entity, and the bar pinned over
/// it while the button row is not wrapped) and on [`View::ComposerButtons`] (the bar beside the
/// client's buttons). Whoever prepares the wraps sets [`ROW_WRAPPED`] when the second is on.
///
/// # Safety
/// As [`ChatBarHook::new`], for each of the two renders.
pub unsafe fn add<M: Memory + Clone + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    bar: Arc<ChatBar>,
    tips: [String; 2],
) {
    // SAFETY: forwarded from the caller's contract.
    let row =
        unsafe { ChatBarHook::new(memory.clone(), builders, bar.clone()) }.with_tips(tips.clone());
    // SAFETY: as above.
    let hook = unsafe { ChatBarHook::new(memory, builders, bar) }.with_tips(tips);
    hooks.add(View::Composer, hook);
    hooks.add(View::ComposerButtons, row);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use crate::hooks::menu_sink::Item;
    use std::collections::HashMap;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;

    /// The process's own state the tests meet: the list of switched-off buttons
    /// ([`chat_buttons::hide`]) and the lead flag ([`LEAD_TAKEN`]). A test that changes it holds
    /// the write side, so no other test draws meanwhile; every other test holds the read side.
    static GLOBALS: std::sync::RwLock<()> = std::sync::RwLock::new(());

    fn shared() -> std::sync::RwLockReadGuard<'static, ()> {
        GLOBALS.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn exclusive() -> std::sync::RwLockWriteGuard<'static, ()> {
        GLOBALS.write().unwrap_or_else(PoisonError::into_inner)
    }

    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];

    #[derive(Clone, Default)]
    struct Words(HashMap<usize, u64>);
    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.chunks_mut(8).enumerate().all(|(i, chunk)| {
                self.0.get(&(addr + i * 8)).is_some_and(|w| {
                    chunk.copy_from_slice(&w.to_le_bytes()[..chunk.len()]);
                    true
                })
            })
        }
    }

    /// Hands out fixed entries and reports each click.
    struct Sink {
        items: Vec<Item>,
        clicks: Mutex<mpsc::Sender<(String, String, MenuClick)>>,
    }
    impl MenuSink for Sink {
        fn items(&self) -> Vec<Item> {
            self.items.clone()
        }
        fn click(&self, plugin: &str, entry: &str, click: MenuClick) {
            let _ = self
                .clicks
                .lock()
                .unwrap()
                .send((plugin.into(), entry.into(), click));
        }
    }

    fn item(plugin: &str, entry: &str, label: &str, menu: &str) -> Item {
        Item {
            plugin: plugin.into(),
            entry: entry.into(),
            label: label.into(),
            menu: menu.into(),
            icon: None,
            when: None,
        }
    }

    #[test]
    fn a_button_switched_off_leaves_the_row_and_the_rest_move_up() {
        let _guard = exclusive();
        let items = (0..=MAX_BUTTONS)
            .map(|i| item("hides", &format!("e{i}"), &format!("L{i}"), "chat_bar"))
            .collect();
        let (bar, _rx) = plugin_bar(items, Arc::default());
        let shows = |label: &str| format!("{:?}", bar.now()).contains(&format!("\"{label}\""));
        assert!(shows("L0") && !shows(&format!("L{MAX_BUTTONS}")));
        chat_buttons::hide([chat_buttons::id("hides", "e0")].into());
        assert!(!shows("L0") && shows(&format!("L{MAX_BUTTONS}")));
        // The silent bell, drawn apart, is switched off the same way. One test, as the list of
        // switched-off buttons is the process's own.
        let items = vec![item(SILENT, "toggle", "Silent", "chat_bar")];
        let (silent, _rx) = plugin_bar(items, Arc::default());
        assert_eq!(silent.split().0.len(), 1);
        chat_buttons::hide([chat_buttons::id(SILENT, "toggle")].into());
        assert!(silent.split().0.is_empty());
        let items = vec![item(DEAFEN, "toggle", "Deafen", "chat_bar")];
        let (deafen, _rx) = plugin_bar(items, Arc::default());
        assert_eq!(deafen.split().0.len(), 1);
        chat_buttons::hide(["fake_deafen/toggle".to_string()].into());
        assert!(deafen.split().0.is_empty());
        chat_buttons::hide(Default::default());
    }

    fn no_states() -> States {
        Box::new(|_, _| None)
    }

    /// A bar over a sink with `items`, its plugin state read from `silent` for
    /// `("silent", "toggle")`; the clicks come out of the receiver.
    fn plugin_bar(
        items: Vec<Item>,
        silent: Arc<AtomicBool>,
    ) -> (Arc<ChatBar>, mpsc::Receiver<(String, String, MenuClick)>) {
        let (tx, rx) = mpsc::channel();
        let sink: Arc<dyn MenuSink> = Arc::new(Sink {
            items,
            clicks: Mutex::new(tx),
        });
        let states: States = Box::new(move |p, e| {
            (p == "silent" && e == "toggle").then(|| silent.load(Ordering::SeqCst))
        });
        let bar = ChatBar::new(Some(sink), states);
        bar.refresh();
        (bar, rx)
    }

    fn draw(builders: Builders, bar: Arc<ChatBar>) -> ([u64; 4], Vec<stand_in::Call>) {
        draw_on(View::Composer, builders, bar)
    }

    fn draw_on(
        view: View,
        builders: Builders,
        bar: Arc<ChatBar>,
    ) -> ([u64; 4], Vec<stand_in::Call>) {
        draw_on_with(view, builders, bar, None)
    }

    fn draw_on_with(
        view: View,
        builders: Builders,
        bar: Arc<ChatBar>,
        lead: Option<Lead>,
    ) -> ([u64; 4], Vec<stand_in::Call>) {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        for (i, w) in ORIGINAL.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let mut hook = unsafe { ChatBarHook::new(words, builders, bar) };
        if let Some(lead) = lead {
            hook = hook.with_lead(lead);
        }
        hook.after(&RenderCall {
            view,
            out: at,
            state: 0x4000,
            window: 0,
            cx: 0,
        });
        (out, stand_in::take())
    }

    fn texts(calls: &[stand_in::Call]) -> Vec<String> {
        calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_button_shows_the_state_by_its_tone() {
        let _guard = shared();
        assert_eq!(tone(Some(true)), Tone::Accent);
        assert_eq!(tone(Some(false)), Tone::Muted);
        assert_eq!(tone(None), Tone::Text);
    }

    #[test]
    fn there_is_no_translate_button() {
        let _guard = shared();
        let bar = ChatBar::new(None, no_states());
        assert_eq!(bar.now(), None);
        assert_eq!(bar.press(0), None, "no plugin buttons");
    }

    #[test]
    fn only_chat_bar_entries_become_buttons_and_only_a_few() {
        let _guard = shared();
        let mut items = vec![
            item("a", "copy", "Copy", "message"),
            item("silent", "toggle", "🔕 Silent", "chat_bar"),
            item("b", "x", "X", "user"),
        ];
        items.extend((0..10).map(|i| item("many", &i.to_string(), "M", "chat_bar")));
        let buttons = buttons_of(items);
        // All of them: the row shows the first few of those not switched off.
        assert_eq!(buttons.len(), 11);
        let numbered: Vec<_> = buttons
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, b)| (i, b, None))
            .collect();
        let Some(Node::Box(stack)) = row(&numbered) else {
            panic!("a row");
        };
        assert_eq!(stack.children.len(), MAX_BUTTONS);
        assert_eq!(
            buttons[0],
            Button {
                plugin: "silent".into(),
                entry: "toggle".into(),
                label: "🔕 Silent".into(),
                icon: None,
            }
        );
        assert!(buttons[1..].iter().all(|b| b.plugin == "many"));
    }

    #[test]
    fn the_row_keys_the_plugin_buttons_in_order() {
        let _guard = shared();
        assert_eq!(row(&[]), None);
        let b = |e: &str| Button {
            plugin: "p".into(),
            entry: e.into(),
            label: e.to_uppercase(),
            icon: None,
        };
        let one = row(&[(0, b("x"), None)]).unwrap();
        assert_eq!(one.texts(), ["X"], "a single button is not wrapped");
        let all = row(&[(0, b("x"), Some(true)), (1, b("y"), None)]).unwrap();
        assert_eq!(all.texts(), ["X", "Y"]);
        let keys: Vec<usize> = all.presses().iter().map(|p| p.key).collect();
        assert_eq!(keys, [KEY_PLUGIN, KEY_PLUGIN + 1]);
        // A hidden first button: the second keeps its key.
        let second = row(&[(1, b("y"), None)]).unwrap();
        let keys: Vec<usize> = second.presses().iter().map(|p| p.key).collect();
        assert_eq!(keys, [KEY_PLUGIN + 1]);
    }

    #[test]
    fn a_button_can_be_hidden_or_relabelled_by_its_text() {
        let _guard = shared();
        let (tx, _rx) = mpsc::channel();
        let sink: Arc<dyn MenuSink> = Arc::new(Sink {
            items: vec![
                item("reply", "cancel", "Cancel", "chat_bar"),
                item("other", "go", "Go", "chat_bar"),
            ],
            clicks: Mutex::new(tx),
        });
        let shown = Arc::new(Mutex::new(None::<String>));
        let read = shown.clone();
        let texts: Texts =
            Box::new(move |p, _| (p == "reply").then(|| read.lock().unwrap().clone()));
        let bar = ChatBar::with_texts(Some(sink), no_states(), texts);
        bar.refresh();
        assert_eq!(bar.now().unwrap().texts(), ["Go"], "hidden");
        let keys: Vec<usize> = bar.now().unwrap().presses().iter().map(|p| p.key).collect();
        assert_eq!(keys, [KEY_PLUGIN + 1], "Go keeps its key");
        *shown.lock().unwrap() = Some("↩ ann".into());
        assert_eq!(bar.now().unwrap().texts(), ["↩ ann", "Go"]);
    }

    #[test]
    fn a_plugin_click_goes_to_its_plugin_and_shows_the_flip_at_once() {
        let _guard = shared();
        let silent = Arc::new(AtomicBool::new(false));
        let (bar, clicks) = plugin_bar(
            vec![
                item("silent", "toggle", "🔕 Silent", "chat_bar"),
                item("other", "go", "Go", "chat_bar"),
            ],
            silent.clone(),
        );
        let before = bar.now().unwrap();
        assert_eq!(before.texts(), ["🔕 Silent", "Go"]);
        assert_eq!(bar.state(KEY_PLUGIN, Some(false)), Some(false));

        bar.entity.store(9, Ordering::SeqCst);
        assert_eq!(bar.press(KEY_PLUGIN), Some(9));
        let got = clicks.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, ("silent".into(), "toggle".into(), MenuClick::ChatBar));
        // The plugin has not flipped its state yet: the button shows the flip anyway.
        assert_eq!(bar.state(KEY_PLUGIN, Some(false)), Some(true));
        assert_ne!(bar.now().unwrap(), before);

        // A button without a readable state is clicked through and keeps the text colour.
        assert_eq!(bar.press(KEY_PLUGIN + 1), Some(9));
        let got = clicks.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(got, ("other".into(), "go".into(), MenuClick::ChatBar));
        assert_eq!(bar.state(KEY_PLUGIN + 1, None), None);
        // A key past the buttons does nothing.
        assert_eq!(bar.press(KEY_PLUGIN + 2), None);
        assert!(clicks.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_click_on_one_icon_leaves_the_flipped_state_of_the_other_alone() {
        // The plugins run in the proxy and the bar reads their state only every few seconds, while
        // the composer is drawn again on every click: the bell clicked, then the glasses within
        // that time, must not take the bell's shown state back to the stale read.
        let _guard = shared();
        let (tx, clicks) = mpsc::channel();
        let sink: Arc<dyn MenuSink> = Arc::new(Sink {
            items: vec![
                item("silent", "toggle", "Silent", "chat_bar"),
                item(DEAFEN, "toggle", "Deafen", "chat_bar"),
            ],
            clicks: Mutex::new(tx),
        });
        // Both read off, as the proxy's flipped state has not come yet.
        let states: States = Box::new(|_, _| Some(false));
        let bar = ChatBar::new(Some(sink), states);
        bar.refresh();
        bar.entity.store(9, Ordering::SeqCst);
        assert_eq!(bar.press(KEY_PLUGIN), Some(9));
        clicks.recv_timeout(Duration::from_secs(5)).unwrap();
        // The glasses' click must not take the bell's shown state back.
        assert_eq!(bar.press(KEY_PLUGIN + 1), Some(9));
        clicks.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(bar.state(KEY_PLUGIN, Some(false)), Some(true), "the bell");
        assert_eq!(
            bar.state(KEY_PLUGIN + 1, Some(false)),
            Some(true),
            "the glasses"
        );
        // A button never clicked shows what the plugin says.
        assert_eq!(bar.state(KEY_PLUGIN + 2, Some(false)), Some(false));
        assert_eq!(bar.state(KEY_PLUGIN + 2, Some(true)), Some(true));
    }

    #[test]
    fn it_registers_on_the_composer_and_its_button_row_only() {
        let _guard = shared();
        let mut hooks = ViewHooks::new();
        let bar = ChatBar::new(None, no_states());
        // SAFETY: stand-in builders, nothing runs the hook.
        unsafe {
            add(
                &mut hooks,
                Words::default(),
                stand_in::BUILDERS,
                bar,
                Default::default(),
            )
        };
        assert_eq!(hooks.views(), [View::Composer, View::ComposerButtons]);
    }

    #[test]
    fn on_the_button_row_the_bar_sits_left_of_the_clients_buttons_bell_last() {
        let _guard = shared();
        let (bar, _clicks) = plugin_bar(
            vec![
                item(SILENT, "toggle", "Silent", "chat_bar"),
                item("other", "go", "Go", "chat_bar"),
            ],
            Arc::new(AtomicBool::new(false)),
        );
        stand_in::take_looks();
        let (out, calls) = draw_on(View::ComposerButtons, stand_in::BUILDERS, bar);
        assert_ne!(out, ORIGINAL, "the row was wrapped");
        let looks = stand_in::take_looks();
        assert!(
            looks
                .iter()
                .filter(|l| l.layout.position == crate::hooks::element::ABSOLUTE)
                // Only an icon's bright copy, right over the icon.
                .all(|l| (l.layout.top, l.layout.left) == ((1, 0.0), (1, 0.0))),
            "the bar is in the row's flow, taking width (the text field wraps before it)"
        );
        assert!(
            looks
                .iter()
                .any(|l| l.layout.display == crate::hooks::element::FLEX_DISPLAY),
            "the root and the bar's row are flex rows"
        );
        // The text button comes first, the bell last: nearest the client's icons.
        let order = texts(&calls);
        let go = order.iter().position(|t| t == "Go").expect("Go drawn");
        let bell = order
            .iter()
            .position(|t| t == "\u{1F514}")
            .expect("the bell");
        assert!(go < bell, "{order:?}");
        // The client's row is the root's first child, and it keeps its words.
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Push { child, .. } if *child == ORIGINAL)),
            "{calls:?}"
        );
    }

    #[test]
    fn a_lead_element_goes_first_in_the_same_row_left_of_the_bar() {
        let _guard = exclusive();
        let (bar, _clicks) = plugin_bar(
            vec![item("other", "go", "Go", "chat_bar")],
            Arc::new(AtomicBool::new(false)),
        );
        LEAD_TAKEN.store(false, Ordering::Release);
        stand_in::take_looks();
        let lead: Lead = Arc::new(|| Some(Child::Text("17/4000")));
        let (_, calls) = draw_on_with(View::ComposerButtons, stand_in::BUILDERS, bar, Some(lead));
        // The row's children, in the order they were pushed: the count's text first.
        // A text element: its tag and its length (7 bytes).
        let pushes: Vec<(usize, [u64; 4])> = calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Push { children, child } => Some((*children, *child)),
                _ => None,
            })
            .collect();
        let at = pushes
            .iter()
            .position(|(_, child)| child[0] == 126 && child[2] == 7)
            .expect("the count is a child");
        let row = pushes[at].0;
        let siblings = pushes.iter().filter(|(c, _)| *c == row).count();
        assert!(siblings >= 2, "the bar is in the same row: {pushes:?}");
        assert_eq!(
            pushes.iter().position(|(c, _)| *c == row),
            Some(at),
            "the count is the row's first child: {pushes:?}"
        );
        assert!(LEAD_TAKEN.swap(false, Ordering::AcqRel));
        assert!(
            stand_in::take_looks()
                .iter()
                .all(|l| l.layout.position != crate::hooks::element::ABSOLUTE),
            "the count and the bar share one in-flow row"
        );
    }

    #[test]
    fn on_the_button_row_with_nothing_to_show_the_row_is_left_alone() {
        let _guard = shared();
        let (out, calls) = draw_on(
            View::ComposerButtons,
            stand_in::BUILDERS,
            ChatBar::new(None, no_states()),
        );
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
    }

    #[test]
    fn hiding_the_gift_button_never_hides_the_plugins_buttons() {
        let _guard = exclusive();
        let items = || {
            vec![
                item(SILENT, "toggle", "Silent", "chat_bar"),
                item(DEAFEN, "toggle", "Deafen", "chat_bar"),
                item("other", "go", "Go", "chat_bar"),
            ]
        };
        for gift_hidden in [false, true] {
            GIFT_HIDDEN.store(gift_hidden, Ordering::Relaxed);
            for view in [View::ComposerButtons, View::Composer] {
                let (bar, _clicks) = plugin_bar(items(), Arc::default());
                let (out, calls) = draw_on(view, stand_in::BUILDERS, bar);
                assert_ne!(out, ORIGINAL, "{view:?}, gift hidden {gift_hidden}");
                let shown = texts(&calls);
                for want in ["\u{1F514}", "\u{1F576}", "Go"] {
                    assert!(
                        shown.iter().any(|t| t == want),
                        "{want:?} missing on {view:?} with the gift hidden {gift_hidden}: {shown:?}"
                    );
                }
            }
        }
        GIFT_HIDDEN.store(false, Ordering::Relaxed);
    }

    #[test]
    fn with_the_gift_button_hidden_its_empty_render_still_carries_the_bar() {
        // HideComposerButtons' patch makes the gift button's render (which this hook wraps as the
        // button row) return an empty element; the bar must still be drawn in its place.
        let _guard = exclusive();
        let empty = [0u64, 0xdead, 0xbeef, 0x1234];
        let mut out = empty;
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        for (i, w) in empty.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        let (bar, _clicks) = plugin_bar(
            vec![
                item(SILENT, "toggle", "Silent", "chat_bar"),
                item(DEAFEN, "toggle", "Deafen", "chat_bar"),
            ],
            Arc::new(AtomicBool::new(false)),
        );
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe { ChatBarHook::new(words, stand_in::BUILDERS, bar) };
        hook.after(&RenderCall {
            view: View::ComposerButtons,
            out: at,
            state: 0x4000,
            window: 0,
            cx: 0,
        });
        assert_ne!(out, empty, "the bar took the empty element's place");
        let shown = texts(&stand_in::take());
        assert!(shown.contains(&"\u{1F514}".to_string()), "{shown:?}");
        assert!(shown.contains(&"\u{1F576}".to_string()), "{shown:?}");
    }

    #[test]
    fn the_fallback_placement_counts_from_the_composers_bottom() {
        let _guard = shared();
        let at = placement(false);
        assert!(at.from_bottom && !at.from_left);
        assert_eq!(placement(true).right, at.right - SLOT);
    }

    #[test]
    fn the_silent_toggle_is_a_bell_apart_without_its_label() {
        let _guard = shared();
        let (bar, _clicks) = plugin_bar(
            vec![
                item(SILENT, "toggle", "Silent", "chat_bar"),
                item("silent", "toggle", "Other", "chat_bar"),
            ],
            Arc::new(AtomicBool::new(false)),
        );
        let (bell, rest) = bar.split();
        let [
            Icon {
                node: bell,
                tip: None,
                on: false,
                ..
            },
        ] = &bell[..]
        else {
            panic!("the bell");
        };
        assert!(rest.is_some());
        let shown = format!("{bell:?}");
        assert!(shown.contains("icons/Bell.svg"), "{shown}");
        assert!(!shown.contains("Silent\""), "{shown}");
    }

    #[test]
    fn the_bell_is_the_clients_grey_icon_struck_while_on_and_typing_gets_a_red_slash() {
        let button = |plugin: &str| Button {
            plugin: plugin.into(),
            entry: "toggle".into(),
            label: "Silent".into(),
            icon: None,
        };
        let bell = |on| format!("{:?}", plugin_button(0, &button(SILENT), Some(on)));
        assert!(bell(false).contains("icons/Bell.svg"), "{}", bell(false));
        assert!(bell(true).contains("icons/BellSlash.svg"), "{}", bell(true));
        for on in [false, true] {
            assert!(
                bell(on).contains(&format!("color: {},", icon_colour::rest())),
                "{}",
                bell(on)
            );
            assert!(!bell(on).contains("Danger"), "{}", bell(on));
        }
        for (plugin, icon) in [(SILENT_TYPING, "icons/Keyboard.svg")] {
            let off = format!("{:?}", plugin_button(0, &button(plugin), Some(false)));
            let on = format!("{:?}", plugin_button(0, &button(plugin), Some(true)));
            for shown in [&off, &on] {
                assert!(shown.contains(icon), "{shown}");
                assert!(shown.contains("IconButton"), "{shown}");
                assert!(
                    shown.contains(&format!("color: {},", icon_colour::rest())),
                    "{shown}"
                );
                assert!(
                    !shown.contains("IconSwitch") && !shown.contains("Border"),
                    "{shown}"
                );
            }
            assert!(!off.contains("Slash"), "{off}");
            assert!(on.contains("Slash") && on.contains("Danger"), "{on}");
            // Only the slash is red: the glyph keeps its grey while on.
            assert_eq!(
                on.matches(&format!("color: {},", icon_colour::rest()))
                    .count(),
                1,
                "{on}"
            );
        }
    }

    #[test]
    fn an_icon_has_the_clients_size_and_gap_and_brightens_under_the_pointer() {
        let b = Button {
            plugin: SILENT.into(),
            entry: "toggle".into(),
            label: "Silent".into(),
            icon: None,
        };
        let shown = format!("{:?}", plugin_button(1, &b, Some(false)));
        assert_eq!(shown.matches("size: 20.0").count(), 2, "{shown}");
        assert!(
            shown.contains(&format!("color: {},", icon_colour::hover())),
            "{shown}"
        );
        // The bright icon waits for the group the button's tooltip names.
        let group = tip_group(1).unwrap();
        assert!(
            shown.contains(&format!("Reveal {{ group: {group:?}")),
            "{shown}"
        );
        assert_eq!(ICON_BUTTON + GAP, 40.0);
    }

    #[test]
    fn silent_typing_is_a_keyboard_icon_with_its_label_as_tooltip() {
        let _guard = shared();
        let (bar, _clicks) = plugin_bar(
            vec![item(SILENT_TYPING, "toggle", "Silent typing", "chat_bar")],
            Arc::new(AtomicBool::new(false)),
        );
        let (icons, rest) = bar.split();
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].tip.as_deref(), Some("Silent typing"));
        assert!(rest.is_none(), "it is not in the row too");
    }

    #[test]
    fn a_plugin_that_names_an_icon_gets_an_icon_button_with_its_label_as_tooltip() {
        let _guard = shared();
        let mut named = item("preview_message", "preview", "Preview Message", "chat_bar");
        named.icon = Some("Eye".into());
        let plain = item("other", "x", "Other", "chat_bar");
        let (bar, _clicks) = plugin_bar(vec![named, plain], Arc::new(AtomicBool::new(false)));
        let (icons, rest) = bar.split();
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[0].tip.as_deref(), Some("Preview Message"));
        let shown = format!("{:?}", icons[0].node);
        assert!(shown.contains("icons/Eye.svg"), "{shown}");
        assert!(shown.contains("IconButton"), "{shown}");
        assert!(!shown.contains("Preview Message"), "no text pill: {shown}");
        // The fallback where the client lacks the icon is a letter, not the words.
        assert!(shown.contains("\"P\""), "{shown}");
        // The text button stays in the row.
        assert_eq!(rest.unwrap().texts(), ["Other"]);
        // A name that is no icon path leaves a text button.
        let mut odd = item("p", "x", "Odd", "chat_bar");
        odd.icon = Some("../x".into());
        let (bar, _clicks) = plugin_bar(vec![odd], Arc::new(AtomicBool::new(false)));
        let (icons, rest) = bar.split();
        assert!(icons.is_empty());
        assert_eq!(rest.unwrap().texts(), ["Odd"]);
    }

    #[test]
    fn fake_deafen_is_an_icon_with_its_label_as_tooltip_red_only_while_on() {
        let _guard = shared();
        for on in [false, true] {
            let button = Button {
                plugin: DEAFEN.into(),
                entry: "toggle".into(),
                label: "Turn it".into(),
                icon: None,
            };
            let shown = format!("{:?}", plugin_button(0, &button, Some(on)));
            assert!(!shown.contains("Turn it"), "{shown}");
            assert_eq!(shown.contains("Danger"), on, "{shown}");
            assert_eq!(shown.contains("Slash {"), on, "{shown}");
            assert!(shown.contains("icons/Headphones.svg"), "{shown}");
            assert!(
                shown.contains(&format!("color: {},", icon_colour::rest())),
                "grey: {shown}"
            );
            // The old glyph only where the client's icon cannot be built.
            assert!(shown.contains("text: \"\u{1F576}\""), "{shown}");
        }
        let (bar, _clicks) = plugin_bar(
            vec![item(DEAFEN, "toggle", "Turn it", "chat_bar")],
            Arc::new(AtomicBool::new(false)),
        );
        let (icons, rest) = bar.split();
        assert_eq!(icons[0].tip.as_deref(), Some("Turn it"));
        assert!(rest.is_none(), "it is not in the row too");
    }

    #[test]
    fn a_switch_that_is_on_is_the_grey_icon_with_a_red_slash_and_no_box() {
        let _guard = shared();
        let keys = Button {
            plugin: SILENT_TYPING.into(),
            entry: "toggle".into(),
            label: "Silent typing".into(),
            icon: None,
        };
        let off = format!("{:?}", plugin_button(0, &keys, Some(false)));
        let on = format!("{:?}", plugin_button(0, &keys, Some(true)));
        assert!(!off.contains("Slash") && !off.contains("Danger"), "{off}");
        assert!(on.contains("Slash") && on.contains("Danger"), "{on}");
        for shown in [&off, &on] {
            assert!(shown.contains("IconButton"), "{shown}");
            assert!(!shown.contains("IconSwitch"), "no fill: {shown}");
            assert!(
                shown.contains(&format!("color: {},", icon_colour::rest())),
                "grey glyph: {shown}"
            );
        }
        let shown = format!("{:?}", plugin_button(0, &keys, Some(true)));
        assert!(shown.contains("icons/Keyboard.svg"), "{shown}");
        assert!(is_icon(&keys));
    }

    #[test]
    fn the_buttons_are_pinned_over_the_chat_input() {
        let _guard = shared();
        let (bar, _clicks) = plugin_bar(
            vec![item("silent", "toggle", "🔕 Silent", "chat_bar")],
            Arc::new(AtomicBool::new(true)),
        );
        let (out, calls) = draw(stand_in::BUILDERS, bar);
        assert_ne!(out, ORIGINAL);
        assert_eq!(texts(&calls), ["🔕 Silent"]);
    }

    #[test]
    fn with_nothing_to_show_or_without_clicks_the_chat_input_is_left_alone() {
        let _guard = shared();
        let (out, calls) = draw(stand_in::BUILDERS, ChatBar::new(None, no_states()));
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());

        let (bar, _clicks) = plugin_bar(
            vec![item("silent", "toggle", "🔕 Silent", "chat_bar")],
            Arc::new(AtomicBool::new(true)),
        );
        let builders = Builders {
            clicks: None,
            ..stand_in::BUILDERS
        };
        let (out, calls) = draw(builders, bar);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
    }

    #[test]
    fn each_icon_has_a_tooltip_group_of_its_own() {
        let _guard = shared();
        let (bar, _clicks) = plugin_bar(
            vec![
                item(SILENT, "toggle", "Silent", "chat_bar"),
                item(DEAFEN, "toggle", "Turn it", "chat_bar"),
            ],
            Arc::new(AtomicBool::new(false)),
        );
        let (icons, _) = bar.split();
        let keys: Vec<usize> = icons.iter().map(|i| i.key).collect();
        assert_eq!(keys.len(), 2);
        // The tooltip group is named from the key (`elements`), so distinct keys give distinct
        // groups; the stand-in builders do not record the hover card's group.
        assert_ne!(keys[0], keys[1]);
    }
}
