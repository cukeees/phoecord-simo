//! Buttons on the account panel, next to the client's mute, deafen and settings buttons (#1159):
//! a small API any built-in plugin can put a switch there with, the way Vencord's
//! GameActivityToggle puts its controller there. GameActivityToggle's controller is the first.
//!
//! **Where the row is.** The client builds the account row (`account-row`: the avatar and name
//! trigger, then `account-input-pair`, `account-output-pair` and `settings`) inside the user
//! panel's stack (`user-panels-host` > `user-panels`), the `Div` the panel stack hooks already
//! hand PhoeCord once per render ([`crate::hooks::user_stack`]: the wrapper of the render's last
//! call, or the returned stack on builds without one, Stable 2.0.101989 among them). The row's own
//! render is not hooked: the buttons are pinned onto that stack ([`StackPin`]), from its bottom
//! and right edges, at the place the client's own buttons leave free on their left. The place is
//! read from the element ID recorder's dump of Stable 2.0.101989 (`element-ids.json`, serial 18,
//! taken at 80 % zoom, [`SEEN_ZOOM`]): the stack `user-panels-host` ends at x 337.75 and y
//! 178.04; `mute-button` is 25.3 px square at x 209.45, y 142.25, so its left edge is 128.3 px
//! from the stack's right edge and its bottom 10.5 px above the stack's bottom; the client's pairs
//! are 6 px apart. A button here is [`ICON_BUTTON`] px square, its icon centred, one more pair's width ([`PAIR`]) left of
//! the mute button's centre.
//!
//! **Themes and zoom.** That fixed place is the default layout's at 100 %: a theme that moves the
//! row (Midnight pads the stack, so the mute button sits further left) or another zoom put the
//! button on the mute button. So the place is measured: while a button is shown, the container
//! layout and (Windows) the layout bounds are hooked for two boxes, the very stack the row is
//! pinned onto and the account row's `mute-button` laid out inside it
//! ([`crate::hooks::element_ids::want_anchors`], [`crate::hooks::element_ids::mark_pin_box`]):
//! both from the same layout, so in the same space (GPUI's layout bounds are relative to the
//! root of their layout tree, and a `LayoutId` names another node the next frame). Each render
//! pins the row one pair (at the zoom the mute button's width tells) left of the mute button as
//! last laid out ([`placement_from`]); boxes of odd sizes are not believed, and the last good
//! place is kept instead ([`choose`]). Until a good pair was seen, or where bounds are not read
//! (Linux), the fixed place is used, written in rems so it follows the zoom. The mute
//! button's pair (`account-input-pair`) gets [`ROOM`] of left margin, so the name and status
//! beside it end (ellipsized by the client) before the button; a theme's own rule for the pair
//! wins. The button stops the pointer: a click on it never reaches the profile under it.
//! `loader.log` says which place is used, with the measured boxes, each time the place changes.
//!
//! **What a click does.** Each button stands for a plugin's on/off switch, the settings page's
//! own (`Toggles`, the settings host): a click flips it, so it goes through the same edit as
//! the switch there and `phoecord toggle <id>` (the proxy, or the engine in-process, applies the
//! new set of plugins at once; GameActivityToggle's presence is sent again with it). While the
//! plugin is on, the icon is struck through with a red line, as the client draws a muted
//! microphone. Every click flips the state drawn, at once, and is sent; clicks less than
//! [`COALESCE`] after a send are sent once, as the last one's state, when that time is up.
//!
//! **Fallback.** Without the panel stack hooks (the locators missed, a hook refused) or the
//! element, style, icon or click functions, nothing is drawn and `loader.log` says why once
//! (`panel buttons: off (...)`). The account panel's quick toggles (`[plugins.quick_toggles]`,
//! 2.3.17) and `/phoecord toggle` stay the way to flip the plugin.
//!
//! **Adding a button.** One more [`PanelButton`] in [`BUTTONS`]: its plugin's id, the client
//! icon it is drawn with and the glyph drawn where the icon cannot be built. At most
//! [`MAX_BUTTONS`] are drawn; they grow leftwards from the mute button in the order listed.
//! A plugin's `showButton = false` (`[plugins.<id>]`) leaves its button out, and the settings
//! page's switch applies at once ([`crate::ui::show_button`]): the row is set up either way.

use crate::element_ids::Bounds;
use crate::hooks::element::{Builders, Child, Placement};
use crate::hooks::guard::LogFn;
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::user_stack::StackPin;
use crate::ui::kit::{Axis, Node, Press, Surface, Tone};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The click keys of the account panel's buttons: past the GIF picker's and the hover bar's.
pub const PANEL_BUTTON_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (17 << 20);

/// The most buttons drawn: the name and the status need the rest of the row.
pub const MAX_BUTTONS: usize = 2;

/// One button: a plugin's on/off switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelButton {
    /// The plugin's id, as in `config.toml` and `phoecord toggle`.
    pub plugin: &'static str,
    /// The client icon it is drawn with (`icons/GameController.svg`).
    pub icon: &'static str,
    /// What is drawn where the icon cannot be built.
    pub glyph: &'static str,
}

/// GameActivityToggle (#1159): the client's controller, struck while the game is hidden.
pub const GAME_ACTIVITY: PanelButton = PanelButton {
    plugin: "game_activity_toggle",
    icon: "icons/GameController.svg",
    glyph: "\u{1F3AE}",
};

/// The buttons, nearest the mute button first.
pub const BUTTONS: &[PanelButton] = &[GAME_ACTIVITY];

/// A button's box at 100 % zoom: the client's own on 2.0.101989 (`25.6px` in its style at 80 %).
pub const ICON_BUTTON: f32 = crate::ui::kit::ICON_BUTTON;
/// The icon's size at 100 % zoom: the client's own panel icons (`LottieIcon`, 15.7 px at 80 %).
const ICON_SIZE: f32 = 20.0;

/// The zoom the client's sizes below were read at.
const SEEN_ZOOM: f32 = 0.8;

/// The mute button's left edge from the stack's right edge, and its bottom edge from the stack's
/// bottom edge, on Stable 2.0.101989 (see the module's notes), at 100 % zoom.
const MUTE_LEFT: f32 = 128.3 / SEEN_ZOOM;
const MUTE_BOTTOM: f32 = 10.5 / SEEN_ZOOM;
/// The client's button as drawn there.
const CLIENT_BUTTON: f32 = 25.3 / SEEN_ZOOM;
/// From one button's centre to the next one's on the left: one client button and the 6 px the
/// client leaves between its pairs.
const PAIR: f32 = CLIENT_BUTTON + 6.0 / SEEN_ZOOM;
/// Between two of PhoeCord's buttons.
const GAP: f32 = 0.0;

/// Where the row is pinned: its right edge so that the first button's centre is [`PAIR`] left
/// of the mute button's, vertically centred on the mute button. More buttons grow the row
/// leftwards from there.
pub fn placement() -> Placement {
    let mute_centre = MUTE_LEFT - CLIENT_BUTTON / 2.0;
    let mute_middle = MUTE_BOTTOM + CLIENT_BUTTON / 2.0;
    Placement {
        top: (mute_middle - ICON_BUTTON / 2.0).max(0.0),
        right: mute_centre + PAIR - ICON_BUTTON / 2.0,
        from_bottom: true,
        from_left: false,
    }
}

/// The left margin given to the mute button's pair (`account-input-pair`) while a button is
/// shown, in pixels at 100 % zoom: room for one button and a little gap, so the name and status
/// beside it end before the button instead of running under it.
pub const ROOM: f32 = ICON_BUTTON + 4.0;

/// The zooms a measured place is believed at (the client's own range is 50 % to 200 %).
const ZOOMS: std::ops::RangeInclusive<f32> = 0.4..=3.0;

/// Where the row is pinned when the client's own boxes were measured: `stack`, the panel stack
/// the row is pinned onto (`user-panels-host`), and `mute`, the account row's mute button, as
/// laid out in the window. The first button's centre is one client button and the client's
/// gap (at the zoom the mute button's width tells) left of the mute button's centre, vertically
/// on the mute button's middle, whatever a theme or the zoom did to the row. `None` when the two
/// do not make sense together (the mute button not inside the stack, not a button's size and
/// shape, a stack that is not a panel's size beside it): the last good place is kept then.
pub fn placement_from(stack: Bounds, mute: Bounds) -> Option<Placement> {
    let zoom = mute.width / CLIENT_BUTTON;
    let inside = mute.x >= stack.x - 1.0
        && mute.y >= stack.y - 1.0
        && mute.x + mute.width <= stack.x + stack.width + 1.0
        && mute.y + mute.height <= stack.y + stack.height + 1.0;
    let button = ZOOMS.contains(&zoom)
        && ZOOMS.contains(&(mute.height / CLIENT_BUTTON))
        && (mute.width - mute.height).abs() <= 0.25 * mute.width;
    // The panel: a few buttons wide at least (the account row is 13 of them at 100 %), never
    // the window's width (the channel list can be dragged wider, not that wide), and as tall as
    // a row up to a voice panel's and an activity's above it.
    let panel = stack.width >= PANEL_WIDTHS.start() * mute.width
        && stack.width <= PANEL_WIDTHS.end() * mute.width
        && stack.height >= mute.height
        && stack.height <= PANEL_HEIGHTS * mute.height;
    if !inside || !button || !panel {
        return None;
    }
    let centre = mute.x + mute.width / 2.0 - PAIR * zoom;
    let middle = mute.y + mute.height / 2.0;
    // The button follows the zoom too.
    let side = ICON_BUTTON * zoom;
    let right = stack.x + stack.width - centre - side / 2.0;
    let bottom = stack.y + stack.height - middle - side / 2.0;
    (right >= 0.0 && right + side <= stack.width && bottom >= 0.0).then_some(Placement {
        top: bottom,
        right,
        from_bottom: true,
        from_left: false,
    })
}

/// The panel stack's width, in mute buttons' widths, believed.
const PANEL_WIDTHS: std::ops::RangeInclusive<f32> = 6.0..=30.0;
/// The panel stack's most height, in mute buttons' heights, believed.
const PANEL_HEIGHTS: f32 = 25.0;

/// Where the row goes, given what was `measured` this time (the place and the boxes it is from,
/// `None` when nothing new or nothing good was measured) and the `last` good place, which it
/// updates: the new measure, else the last good one (no jump back to the fixed place on a frame
/// that measured nothing good), else the fixed place.
fn choose(measured: Option<Measured>, last: &mut Option<Measured>) -> (Placed, Measured) {
    if let Some(m) = measured {
        *last = Some(m);
    }
    match *last {
        Some(m) => (Placed::Measured, m),
        None => (
            Placed::Fixed,
            Measured {
                at: placement(),
                boxes: None,
            },
        ),
    }
}

/// A place and the boxes it was measured from.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Measured {
    at: Placement,
    boxes: Option<[Bounds; 2]>,
}

/// Whether the row moved from `before` to `now` (what is logged).
fn moved(before: Option<(Placed, Placement)>, now: (Placed, Placement)) -> bool {
    match before {
        None => true,
        Some((how, at)) => {
            how != now.0
                || (at.top - now.1.top).abs() >= 0.01
                || (at.right - now.1.right).abs() >= 0.01
        }
    }
}

/// Whether `[plugins.<id>] showButton = false` leaves the button of `b` out.
pub fn hidden(config: &phoecord_transport::config::Config, b: &PanelButton) -> bool {
    crate::ui::show_button::off_in(config, b.plugin)
}

/// The buttons shown with `config`, in order, at most [`MAX_BUTTONS`].
pub fn wanted(config: &phoecord_transport::config::Config) -> Vec<PanelButton> {
    BUTTONS
        .iter()
        .filter(|b| !hidden(config, b))
        .take(MAX_BUTTONS)
        .copied()
        .collect()
}

/// The plugins' switches: the settings page's.
pub trait Toggles: Send + Sync + 'static {
    /// Whether `plugin` is on now; `None` when it is not known (not loaded, the proxy not asked
    /// yet). Called on the UI thread for every draw: it must not block for long.
    fn enabled(&self, plugin: &str) -> Option<bool>;
    /// Switches `plugin` on or off, as the settings page's switch does: on the UI thread in the
    /// click's dispatch, or on a thread of PhoeCord's for clicks coalesced after it.
    fn set_enabled(&self, plugin: &str, on: bool);
    /// Whether the button of `plugin` is shown now (`showButton`). Called for every draw.
    fn shown(&self, _plugin: &str) -> bool {
        true
    }
}

/// The `index`th button in the state `on` (`None`: not known, drawn unstruck).
pub fn button_node(index: usize, b: &PanelButton, on: Option<bool>) -> Node {
    let icon = Node::Icon {
        path: b.icon,
        size: ICON_SIZE,
        color: super::icon_colour::rest(),
        text: b.glyph.into(),
    };
    let mut layers = vec![icon];
    if on == Some(true) {
        layers.push(Node::slash(Tone::Danger, ICON_SIZE));
    }
    Node::stack(Axis::Row, 0.0, vec![Node::stack(Axis::Row, 0.0, layers)])
        .surface(Surface::IconButton)
        .occlude()
        .press(Press {
            id: format!("phoecord-panel-{}", b.plugin),
            key: index,
        })
}

/// The row of `buttons`, each with its state; the first is drawn rightmost (nearest the mute
/// button). `None` for none.
pub fn row(buttons: &[(PanelButton, Option<bool>)]) -> Option<Node> {
    let indexed: Vec<(usize, PanelButton, Option<bool>)> = buttons
        .iter()
        .enumerate()
        .map(|(i, (b, on))| (i, *b, *on))
        .collect();
    row_of(&indexed)
}

/// [`row`] with each button's own index (its click key).
fn row_of(buttons: &[(usize, PanelButton, Option<bool>)]) -> Option<Node> {
    let mut children: Vec<Node> = buttons
        .iter()
        .take(MAX_BUTTONS)
        .map(|(i, b, on)| button_node(*i, b, *on))
        .collect();
    match children.len() {
        0 => None,
        1 => children.pop(),
        _ => {
            children.reverse();
            Some(Node::row(GAP, children))
        }
    }
}

/// How long a click's flipped state is shown at most while the plugin's own has not caught up
/// (the proxy answers with the next refresh of the settings items).
const CATCH_UP: Duration = Duration::from_secs(12);
/// How long a click's state is shown whatever the plugin's own says: a read in this time may
/// still be the state from before an earlier click (the proxy applies edits in order, a refresh
/// later), and a click must never seem to be undone by it.
const SETTLE: Duration = Duration::from_secs(2);
/// Clicks this close after a change was sent are coalesced: the last one's state is sent once
/// the time is up, and only if it differs from what was sent.
const COALESCE: Duration = Duration::from_millis(400);

/// What a button has sent and still has to send.
#[derive(Clone, Copy, Debug, Default)]
struct Sending {
    /// The state the last click asked for.
    wanted: Option<bool>,
    /// The last state handed to [`Toggles::set_enabled`], and when.
    sent: Option<(bool, Instant)>,
    /// A later send of `wanted` is waiting for [`COALESCE`] to pass.
    scheduled: bool,
}

/// What to do with a click's state now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dispatch {
    /// Send it at once.
    Now(bool),
    /// Send what is wanted after this long (a send was made lately).
    After(Duration),
    /// A later send is already waiting; it will send this click's state.
    Waiting,
}

impl Sending {
    /// A click asking for `on` at `now`.
    fn click(&mut self, on: bool, now: Instant) -> Dispatch {
        self.wanted = Some(on);
        if self.scheduled {
            return Dispatch::Waiting;
        }
        match self.sent {
            Some((_, at)) if now.saturating_duration_since(at) < COALESCE => {
                self.scheduled = true;
                Dispatch::After(COALESCE - now.saturating_duration_since(at))
            }
            _ => {
                self.sent = Some((on, now));
                Dispatch::Now(on)
            }
        }
    }

    /// The waiting send is due at `now`: what is to be sent, if anything differs from the last.
    fn due(&mut self, now: Instant) -> Option<bool> {
        self.scheduled = false;
        let wanted = self.wanted?;
        if self.sent.is_some_and(|(sent, _)| sent == wanted) {
            return None;
        }
        self.sent = Some((wanted, now));
        Some(wanted)
    }
}

/// The buttons, what they read and what they draw with.
pub struct PanelButtons<T> {
    builders: Builders,
    toggles: T,
    buttons: Vec<PanelButton>,
    /// The flipped state of each button clicked lately, by its index.
    shown: Mutex<HashMap<usize, (bool, Instant)>>,
    /// What each button has sent, by its index.
    sending: Mutex<HashMap<usize, Sending>>,
    /// The entity of the account panel's view, to draw it again after a click (0: not known).
    entity: AtomicU64,
    log: LogFn,
    failed: AtomicBool,
    /// The last good measured place ([`choose`]).
    last: Mutex<Option<Measured>>,
    /// How and where the row was last placed, to log each change.
    placed: Mutex<Option<(Placed, Placement)>>,
    /// The boxes measured last did not fit, and that was said (said again after a good pair).
    rejected: AtomicBool,
}

impl<T: Toggles> PanelButtons<T> {
    /// # Safety
    /// `builders`, with their styling, layout, icon and click functions, are the client's own.
    pub unsafe fn new(
        builders: Builders,
        toggles: T,
        buttons: Vec<PanelButton>,
        log: LogFn,
    ) -> Arc<PanelButtons<T>> {
        Arc::new(PanelButtons {
            builders,
            toggles,
            buttons,
            shown: Mutex::new(HashMap::new()),
            sending: Mutex::new(HashMap::new()),
            entity: AtomicU64::new(0),
            log,
            failed: AtomicBool::new(false),
            last: Mutex::new(None),
            placed: Mutex::new(None),
            rejected: AtomicBool::new(false),
        })
    }

    /// The state button `index` is drawn in: the last click's for [`SETTLE`], then until the
    /// plugin's own agrees with it (or [`CATCH_UP`] passed), else the plugin's own.
    fn state(&self, index: usize) -> Option<bool> {
        let b = self.buttons.get(index)?;
        let read = self.toggles.enabled(b.plugin);
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        match shown.get(&index).copied() {
            Some((on, at)) if at.elapsed() < SETTLE => Some(on),
            Some((on, at)) if read != Some(on) && at.elapsed() < CATCH_UP => Some(on),
            Some(_) => {
                shown.remove(&index);
                read
            }
            None => read,
        }
    }

    /// A click on button `index`: flips it from the state it is drawn in, at once, and sends the
    /// change; clicks in quick succession send only the last one's state ([`COALESCE`]). No click
    /// is ever dropped. On the UI thread, in the click's dispatch.
    pub fn click(self: &Arc<Self>, index: usize, app: usize) {
        let Some(b) = self.buttons.get(index).copied() else {
            return;
        };
        let on = !self.state(index).unwrap_or(false);
        let now = Instant::now();
        self.shown
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(index, (on, now));
        let send = self
            .sending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(index)
            .or_default()
            .click(on, now);
        match send {
            Dispatch::Now(on) => self.send(&b, on),
            Dispatch::After(wait) => {
                let me = self.clone();
                let spawned = std::thread::Builder::new()
                    .name("phoecord-panel-button".into())
                    .spawn(move || {
                        std::thread::sleep(wait);
                        me.send_due(index);
                    });
                if spawned.is_err() {
                    // No thread: send it now rather than lose it.
                    self.send_due(index);
                }
            }
            Dispatch::Waiting => {}
        }
        (self.log)(&format!(
            "panel buttons: {} clicked {}",
            b.plugin,
            if on { "on" } else { "off" }
        ));
        self.redraw(app);
    }

    /// Sends what button `index` waits to send, if it differs from what was sent.
    fn send_due(&self, index: usize) {
        let Some(b) = self.buttons.get(index).copied() else {
            return;
        };
        let due = self
            .sending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(index)
            .or_default()
            .due(Instant::now());
        if let Some(on) = due {
            self.send(&b, on);
        }
    }

    fn send(&self, b: &PanelButton, on: bool) {
        self.toggles.set_enabled(b.plugin, on);
        (self.log)(&format!(
            "panel buttons: {} {}",
            b.plugin,
            if on { "on" } else { "off" }
        ));
    }

    /// Asks the client to draw the account panel again (GPUI may already do it after a click;
    /// this is for the builds where it does not).
    fn redraw(&self, app: usize) {
        let entity = self.entity.load(Ordering::Acquire);
        if entity != 0 && app != 0 {
            // SAFETY: called from a click, on the UI thread with the client's own app, outside a
            // draw; the id is one the client gave the panel's render.
            unsafe { crate::hooks::frames::notify(app, entity) };
        }
        crate::hooks::account::redraw(app);
    }

    /// Routes the buttons' clicks here. `false` when the route could not be made.
    pub fn route(self: &Arc<Self>) -> bool {
        let me = self.clone();
        crate::hooks::click::route(PANEL_BUTTON_KEYS, move |key, app| me.click(key, app))
    }

    fn fail(&self, why: String) {
        if !self.failed.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("panel buttons: off ({why})"));
        }
    }
}

impl<T: Toggles> StackPin for PanelButtons<T> {
    unsafe fn pin(&self, stack: usize) {
        if self.failed.load(Ordering::Acquire) {
            return;
        }
        // A button switched off leaves its place in the row; the others keep their click keys.
        let states: Vec<(usize, PanelButton, Option<bool>)> = (0..self.buttons.len())
            .filter(|&i| self.toggles.shown(self.buttons[i].plugin))
            .map(|i| (i, self.buttons[i], self.state(i)))
            .collect();
        // No room beside the mute button while nothing stands there.
        set_room(if states.is_empty() { 0.0 } else { ROOM });
        let Some(node) = row_of(&states) else {
            return;
        };
        let kit = KitDraw {
            builders: &self.builders,
            key_base: PANEL_BUTTON_KEYS,
        };
        // SAFETY: the trait's contract: the live stack `Div` of the running render, on the UI
        // thread; the builders are the client's own (`new`). The element is used once, here.
        let Some(element) = (unsafe { kit.draw(&node) }) else {
            if crate::hooks::element::strings_full() {
                return;
            }
            return self.fail("the row could not be built".into());
        };
        let elements: [Child; 1] = [element];
        // SAFETY: the trait's contract: the live stack `Div` of the running render.
        unsafe { mark_pin_box(stack) };
        let anchors = anchors();
        let measured = anchors.and_then(|boxes @ [stack, mute]| {
            placement_from(stack, mute).map(|at| Measured {
                at,
                boxes: Some(boxes),
            })
        });
        if let (Some([stack, mute]), None) = (anchors, measured) {
            if !self.rejected.swap(true, Ordering::AcqRel) {
                (self.log)(&format!(
                    "panel buttons: measured boxes that do not fit kept out (stack {stack:?}, mute {mute:?}); the last good place stays"
                ));
            }
        } else if measured.is_some() {
            self.rejected.store(false, Ordering::Release);
        }
        let (how, Measured { at, boxes }) = choose(
            measured,
            &mut self.last.lock().unwrap_or_else(PoisonError::into_inner),
        );
        // SAFETY: as above. The fixed place is written in rems, so it follows the zoom.
        let pinned = unsafe {
            match how {
                Placed::Measured => self.builders.pin_into_drawn(stack, &elements, at),
                Placed::Fixed => self.builders.pin_into(stack, &elements, at),
            }
        };
        match pinned {
            Ok(true) => {
                let mut placed = self.placed.lock().unwrap_or_else(PoisonError::into_inner);
                if moved(*placed, (how, at)) {
                    *placed = Some((how, at));
                    (self.log)(&match (how, boxes) {
                        (Placed::Measured, Some([stack, mute])) => format!(
                            "panel buttons: {} pinned left of the mute button at bottom {:.2} right {:.2} (stack {stack:?}, mute {mute:?})",
                            states.len(),
                            at.top,
                            at.right
                        ),
                        _ => format!(
                            "panel buttons: {} pinned at the fixed place, bottom {} right {} at 100 % zoom ({})",
                            states.len(),
                            at.top,
                            at.right,
                            match anchors {
                                Some([stack, mute]) => format!(
                                    "the measured boxes do not fit: stack {stack:?}, mute {mute:?}"
                                ),
                                None => anchors_off().unwrap_or_else(|| {
                                    "the client's boxes not measured yet".into()
                                }),
                            }
                        ),
                    });
                }
            }
            Ok(false) => self.fail("the stack cannot be pinned onto in this client".into()),
            Err(e) => self.fail(format!("nothing added: {e:?}")),
        }
    }
}

/// The panel stack's and the mute button's laid-out bounds, once measured
/// ([`crate::hooks::element_ids::want_anchors`]).
#[cfg(native_hooks)]
fn anchors() -> Option<[Bounds; 2]> {
    crate::hooks::element_ids::anchors()
}

#[cfg(not(native_hooks))]
fn anchors() -> Option<[Bounds; 2]> {
    None
}

/// Marks `stack` as the stack the row is pinned onto in this render.
///
/// # Safety
/// As [`StackPin::pin`].
#[cfg(native_hooks)]
unsafe fn mark_pin_box(stack: usize) {
    // SAFETY: forwarded.
    unsafe { crate::hooks::element_ids::mark_pin_box(stack) }
}

#[cfg(not(native_hooks))]
unsafe fn mark_pin_box(_stack: usize) {}

#[cfg(native_hooks)]
fn set_room(room: f32) {
    crate::hooks::element_ids::set_room(room);
}

#[cfg(not(native_hooks))]
fn set_room(_room: f32) {}

#[cfg(native_hooks)]
fn anchors_off() -> Option<String> {
    crate::hooks::element_ids::anchors_off()
}

#[cfg(not(native_hooks))]
fn anchors_off() -> Option<String> {
    Some("no native hooks".into())
}

/// How the row was placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Placed {
    /// Left of the mute button as measured ([`placement_from`]).
    Measured = 1,
    /// At the fixed place of the default layout ([`placement`]), in rems.
    Fixed = 2,
}

/// Keeps the account panel's entity for [`PanelButtons::redraw`]: `PanelView`'s render.
pub struct Entity<T>(pub Arc<PanelButtons<T>>);

impl<T: Toggles> crate::hooks::view_wrap::ViewHook for Entity<T> {
    fn after(&self, call: &crate::hooks::view_wrap::RenderCall) {
        if let Some(entity) = crate::hooks::frames::entity_of(&crate::hooks::ProcessMemory, call.cx)
        {
            self.0.entity.store(entity, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use phoecord_transport::config::Config;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn the_controller_is_shown_unless_show_button_is_off() {
        assert_eq!(wanted(&Config::default()), vec![GAME_ACTIVITY]);
        assert_eq!(
            wanted(&config(
                "[plugins.game_activity_toggle]\nenabled = true\nshowButton = true"
            )),
            vec![GAME_ACTIVITY]
        );
        assert!(
            wanted(&config(
                "[plugins.game_activity_toggle]\nenabled = true\nshowButton = false"
            ))
            .is_empty()
        );
    }

    #[test]
    fn the_button_sits_left_of_the_mute_button_on_its_line() {
        let at = placement();
        assert!(at.from_bottom && !at.from_left);
        // Its centre one pair left of the mute button's centre.
        let centre = at.right + ICON_BUTTON / 2.0;
        assert!((centre - (MUTE_LEFT - CLIENT_BUTTON / 2.0 + PAIR)).abs() < 0.01);
        // Its middle on the mute button's middle.
        let middle = at.top + ICON_BUTTON / 2.0;
        assert!((middle - (MUTE_BOTTOM + CLIENT_BUTTON / 2.0)).abs() < 0.01);
        // Clear of the mute button: its right edge left of the mute button's left edge.
        assert!(at.right > MUTE_LEFT);
    }

    /// The default layout of Stable 2.0.101989 at 80 % (the recorder's dump): the stack ends at
    /// x 337.75, y 178.04; the mute button is 25.3 px square at x 209.45, y 142.25.
    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds {
        Bounds {
            x,
            y,
            width,
            height,
        }
    }

    const STACK: (f32, f32) = (337.75, 178.04);

    fn stack_ending_at(right: f32, bottom: f32, width: f32) -> Bounds {
        bounds(right - width, bottom - 120.0, width, 120.0)
    }

    /// The button's centre and middle in the window for `at` pinned on `stack` at `zoom`.
    fn centre(stack: Bounds, at: Placement, zoom: f32) -> (f32, f32) {
        (
            stack.x + stack.width - at.right - ICON_BUTTON * zoom / 2.0,
            stack.y + stack.height - at.top - ICON_BUTTON * zoom / 2.0,
        )
    }

    /// The client's button as it was in the dump, and half of one of PhoeCord's there.
    const SEEN: f32 = CLIENT_BUTTON * SEEN_ZOOM;
    const HALF: f32 = ICON_BUTTON * SEEN_ZOOM / 2.0;

    fn drawn(at: Placement) -> Placement {
        Placement {
            top: at.top * SEEN_ZOOM,
            right: at.right * SEEN_ZOOM,
            ..at
        }
    }

    #[test]
    fn measured_in_the_default_layout_it_is_the_fixed_place() {
        let stack = stack_ending_at(STACK.0, STACK.1, 330.0);
        let mute = bounds(209.45, 142.25, SEEN, SEEN);
        let at = placement_from(stack, mute).expect("fits");
        let fixed = drawn(placement());
        assert!((at.right - fixed.right).abs() < 0.01, "{at:?} {fixed:?}");
        // The fixed place rounds the dump to 10.5 px.
        assert!((at.top - fixed.top).abs() < 0.02, "{at:?} {fixed:?}");
        assert!(at.from_bottom && !at.from_left);
    }

    /// Midnight: the stack is padded (46 px on the right), so the card is narrower and the
    /// mute button sits 46 px further left than in the default layout. The fixed place lands on
    /// the mute button there; the measured one stays one pair left of it.
    #[test]
    fn measured_with_a_narrower_card_it_follows_the_mute_button() {
        let stack = stack_ending_at(STACK.0, STACK.1, 330.0);
        let mute = bounds(209.45 - 46.0, 142.25, SEEN, SEEN);
        let at = placement_from(stack, mute).expect("fits");
        let (x, y) = centre(stack, at, SEEN_ZOOM);
        assert!((x - (mute.x + SEEN / 2.0 - PAIR * SEEN_ZOOM)).abs() < 0.01);
        assert!((y - (mute.y + SEEN / 2.0)).abs() < 0.01);
        // Clear of the mute button.
        assert!(x + HALF <= mute.x);
        // The fixed place would cover it.
        let (fixed, _) = centre(stack, drawn(placement()), SEEN_ZOOM);
        assert!(fixed + HALF > mute.x);
    }

    /// 125 % zoom: the client's buttons and gaps grow by a quarter; the button keeps one pair
    /// (grown too) left of the mute button, on its middle.
    #[test]
    fn measured_at_125_percent_the_pair_grows_with_the_zoom() {
        let zoom = 1.25;
        let stack = stack_ending_at(420.0, 220.0, 410.0);
        let side = CLIENT_BUTTON * zoom;
        let mute = bounds(260.0, 175.0, side, side);
        let at = placement_from(stack, mute).expect("fits");
        let (x, y) = centre(stack, at, zoom);
        assert!(
            (x - (mute.x + side / 2.0 - PAIR * zoom)).abs() < 0.01,
            "{x}"
        );
        assert!((y - (mute.y + side / 2.0)).abs() < 0.01, "{y}");
        assert!(
            x + ICON_BUTTON * zoom / 2.0 <= mute.x,
            "clear of the mute button"
        );
    }

    #[test]
    fn boxes_that_do_not_fit_together_give_no_place() {
        let stack = stack_ending_at(STACK.0, STACK.1, 330.0);
        // The mute button outside the stack.
        let outside = bounds(500.0, 142.25, SEEN, SEEN);
        assert_eq!(placement_from(stack, outside), None);
        // An odd size.
        let tiny = bounds(209.45, 142.25, 2.0, 2.0);
        assert_eq!(placement_from(stack, tiny), None);
        // No room left of it for a button.
        let leftmost = bounds(stack.x + 2.0, 142.25, SEEN, SEEN);
        assert_eq!(placement_from(stack, leftmost), None);
    }

    /// The live log of the default layout on Windows Stable 2.0.101989 (80 %): the pinned stack
    /// and the mute button from one layout, relative to its root.
    const DEFAULT_STACK: Bounds = Bounds {
        x: 7.85,
        y: 0.0,
        width: 329.89,
        height: 46.25,
    };
    const DEFAULT_MUTE: Bounds = Bounds {
        x: 209.45,
        y: 10.47,
        width: 25.31,
        height: 25.31,
    };
    /// The live log with Midnight (`themes/midnight.toml`): the stack padded and moved, the mute
    /// button at its layout root's top. On screen the mute button's left edge is at x 223.
    const MIDNIGHT_STACK: Bounds = Bounds {
        x: 33.16,
        y: -10.47,
        width: 329.89,
        height: 46.25,
    };
    const MIDNIGHT_MUTE: Bounds = Bounds {
        x: 198.11,
        y: 0.0,
        width: 25.31,
        height: 25.31,
    };
    const MIDNIGHT_MUTE_ON_SCREEN: f32 = 223.0;
    /// How much of the button's old 32 px each side gives up at 80 %.
    const SMALLER: f32 = ICON_BUTTON / 2.0 - HALF;

    #[test]
    fn the_live_default_boxes_put_it_left_of_the_mute_button() {
        let at = placement_from(DEFAULT_STACK, DEFAULT_MUTE).expect("fits");
        // The log said bottom 7.13 right 130.95 for a button drawn 32 px at every zoom.
        assert!(
            (at.top - 7.13 - SMALLER).abs() < 0.02 && (at.right - 130.95 - SMALLER).abs() < 0.02,
            "{at:?}"
        );
        let (x, y) = centre(DEFAULT_STACK, at, SEEN_ZOOM);
        assert!(x + HALF <= DEFAULT_MUTE.x, "clear of the mute button: {x}");
        assert!((y - (DEFAULT_MUTE.y + DEFAULT_MUTE.height / 2.0)).abs() < 0.01);
    }

    #[test]
    fn the_live_midnight_boxes_put_it_left_of_the_mic_on_screen() {
        let at = placement_from(MIDNIGHT_STACK, MIDNIGHT_MUTE).expect("fits");
        // The log said bottom 7.13 right 167.60 for a button drawn 32 px at every zoom.
        assert!(
            (at.top - 7.13 - SMALLER).abs() < 0.02 && (at.right - 167.60 - SMALLER).abs() < 0.02,
            "{at:?}"
        );
        // Both boxes are in one space; the screen is that space moved by the root's offset.
        let offset = MIDNIGHT_MUTE_ON_SCREEN - MIDNIGHT_MUTE.x;
        let (x, y) = centre(MIDNIGHT_STACK, at, SEEN_ZOOM);
        let (left, right) = (x - HALF + offset, x + HALF + offset);
        // Left of the mic (its left edge at 223), where one more client button would sit: 6 px
        // and a button's width left of it (223 - 6 - 25).
        assert!(right <= MIDNIGHT_MUTE_ON_SCREEN, "{left}..{right}");
        let client = MIDNIGHT_MUTE_ON_SCREEN - 6.0 - SEEN;
        assert!(
            ((left + right) / 2.0 - (client + SEEN / 2.0)).abs() < 1.0,
            "{left}..{right}"
        );
        assert!((y - (MIDNIGHT_MUTE.y + MIDNIGHT_MUTE.height / 2.0)).abs() < 0.01);
    }

    /// The boxes the live log flapped to: another element under the stack's old `LayoutId`, and
    /// window-sized ones. Not believed; the last good place is kept.
    #[test]
    fn odd_boxes_are_not_believed_and_the_last_good_place_stays() {
        let small = bounds(54.1, 26.18, 48.0, 13.96);
        assert_eq!(placement_from(small, DEFAULT_MUTE), None);
        let window = bounds(345.6, 25.3, 981.8, 699.9);
        assert_eq!(
            placement_from(window, bounds(0.0, 0.0, 1327.4, 725.2)),
            None
        );
        assert_eq!(placement_from(window, DEFAULT_MUTE), None);
        // A mute "button" that is not square.
        assert_eq!(
            placement_from(DEFAULT_STACK, bounds(209.45, 10.47, 25.31, 12.0)),
            None
        );

        let mut last = None;
        let (how, first) = choose(None, &mut last);
        assert_eq!((how, first.at), (Placed::Fixed, placement()));
        let good = Measured {
            at: placement_from(DEFAULT_STACK, DEFAULT_MUTE).unwrap(),
            boxes: Some([DEFAULT_STACK, DEFAULT_MUTE]),
        };
        assert_eq!(choose(Some(good), &mut last), (Placed::Measured, good));
        // A frame whose boxes do not fit (or that measured nothing): the same place.
        let rejected = placement_from(small, DEFAULT_MUTE).map(|at| Measured { at, boxes: None });
        let (how, kept) = choose(rejected, &mut last);
        assert_eq!((how, kept), (Placed::Measured, good));
        assert!(
            !moved(Some((Placed::Measured, good.at)), (how, kept.at)),
            "nothing logged"
        );
        assert!(moved(Some((Placed::Fixed, placement())), (how, kept.at)));
        assert!(moved(None, (how, kept.at)));
    }

    #[test]
    fn without_measured_boxes_the_fixed_place_is_written_in_rems() {
        use crate::hooks::element::{ABSOLUTE, REMS};
        stand_in::take();
        stand_in::take_looks();
        let (buttons, _) = buttons(Some(false));
        let stack = Box::leak(Box::new([0u64; 0x90 / 8]));
        let location = [0u64; 4];
        // SAFETY: the stand-in `div` fills the slot and reads the location's line.
        unsafe {
            (stand_in::BUILDERS.div)(stack.as_mut_ptr() as usize, location.as_ptr() as usize)
        };
        // SAFETY: the stand-in builders over a stand-in stack.
        unsafe { buttons.pin(stack.as_ptr() as usize) };
        let looks = stand_in::take_looks();
        let pinned = looks
            .iter()
            .find(|l| l.layout.position == ABSOLUTE)
            .expect("the row is pinned");
        let at = placement();
        assert_eq!(pinned.layout.bottom, (REMS, at.top / 16.0));
        assert_eq!(pinned.layout.right, (REMS, at.right / 16.0));
    }

    #[test]
    fn a_button_switched_off_is_not_pinned_and_comes_back_without_a_restart() {
        use crate::hooks::element::ABSOLUTE;
        stand_in::take();
        stand_in::take_looks();
        let (buttons, switch) = buttons(Some(false));
        let stack = Box::leak(Box::new([0u64; 0x90 / 8]));
        let location = [0u64; 4];
        // SAFETY: the stand-in `div` fills the slot and reads the location's line.
        unsafe {
            (stand_in::BUILDERS.div)(stack.as_mut_ptr() as usize, location.as_ptr() as usize)
        };
        for hidden in [true, false] {
            switch.hidden.store(hidden, Ordering::Relaxed);
            stand_in::take_looks();
            // SAFETY: the stand-in builders over a stand-in stack.
            unsafe { buttons.pin(stack.as_ptr() as usize) };
            let pinned = stand_in::take_looks()
                .iter()
                .any(|l| l.layout.position == ABSOLUTE);
            assert_eq!(pinned, !hidden);
        }
    }

    #[test]
    fn the_icon_is_struck_only_while_the_plugin_is_on() {
        let slashed = |on| format!("{:?}", button_node(0, &GAME_ACTIVITY, on)).contains("Slash");
        assert!(slashed(Some(true)));
        assert!(!slashed(Some(false)));
        assert!(!slashed(None));
        let shown = format!("{:?}", button_node(0, &GAME_ACTIVITY, Some(false)));
        assert!(shown.contains("icons/GameController.svg"), "{shown}");
        assert!(
            shown.contains("phoecord-panel-game_activity_toggle"),
            "{shown}"
        );
    }

    #[test]
    fn no_button_no_row() {
        assert_eq!(row(&[]), None);
        assert!(row(&[(GAME_ACTIVITY, Some(true))]).is_some());
    }

    /// A plugin switch that remembers what it was set to.
    #[derive(Default)]
    struct Switch {
        on: Mutex<Option<bool>>,
        set: Mutex<Vec<(String, bool)>>,
        hidden: AtomicBool,
    }

    impl Toggles for Arc<Switch> {
        fn shown(&self, _plugin: &str) -> bool {
            !self.hidden.load(Ordering::Relaxed)
        }

        fn enabled(&self, _plugin: &str) -> Option<bool> {
            *self.on.lock().unwrap()
        }

        fn set_enabled(&self, plugin: &str, on: bool) {
            self.set.lock().unwrap().push((plugin.into(), on));
        }
    }

    fn buttons(on: Option<bool>) -> (Arc<PanelButtons<Arc<Switch>>>, Arc<Switch>) {
        let switch = Arc::new(Switch::default());
        *switch.on.lock().unwrap() = on;
        let log: LogFn = Arc::new(|_: &str| {});
        // SAFETY: the stand-in builders; nothing is pinned into a client.
        let buttons = unsafe {
            PanelButtons::new(stand_in::BUILDERS, switch.clone(), vec![GAME_ACTIVITY], log)
        };
        (buttons, switch)
    }

    #[test]
    fn a_click_flips_the_plugin_and_shows_the_flip_until_it_catches_up() {
        let (buttons, switch) = buttons(Some(false));
        buttons.click(0, 0);
        assert_eq!(
            *switch.set.lock().unwrap(),
            [("game_activity_toggle".to_string(), true)]
        );
        // The plugin still reads off: the click's state is shown.
        assert_eq!(buttons.state(0), Some(true));
        // A stale read right after the click does not undo it.
        *switch.on.lock().unwrap() = Some(false);
        assert_eq!(buttons.state(0), Some(true));
        // Past the settling time, once it caught up: its own state from then on.
        let past = Instant::now() - SETTLE;
        buttons.shown.lock().unwrap().insert(0, (true, past));
        *switch.on.lock().unwrap() = Some(true);
        assert_eq!(buttons.state(0), Some(true));
        *switch.on.lock().unwrap() = Some(false);
        assert_eq!(buttons.state(0), Some(false));
    }

    /// The live report: a second click 8 s after the first, while the plugin's state had not
    /// caught up, must still switch it back.
    #[test]
    fn a_second_click_before_the_state_caught_up_is_not_lost() {
        let (buttons, switch) = buttons(Some(false));
        buttons.click(0, 0);
        // 8 s later, the proxy still reads the old state.
        let earlier = Instant::now() - Duration::from_secs(8);
        buttons.shown.lock().unwrap().insert(0, (true, earlier));
        buttons.sending.lock().unwrap().get_mut(&0).unwrap().sent = Some((true, earlier));
        buttons.click(0, 0);
        assert_eq!(
            *switch.set.lock().unwrap(),
            [
                ("game_activity_toggle".to_string(), true),
                ("game_activity_toggle".to_string(), false)
            ]
        );
        assert_eq!(buttons.state(0), Some(false));
    }

    #[test]
    fn rapid_clicks_send_the_first_at_once_and_the_last_after() {
        let t = Instant::now();
        let mut s = Sending::default();
        assert_eq!(s.click(true, t), Dispatch::Now(true));
        let ms = Duration::from_millis;
        assert_eq!(
            s.click(false, t + ms(100)),
            Dispatch::After(COALESCE - ms(100))
        );
        assert_eq!(s.click(true, t + ms(150)), Dispatch::Waiting);
        assert_eq!(s.click(false, t + ms(200)), Dispatch::Waiting);
        // The last click wanted off, which differs from the on sent: sent.
        assert_eq!(s.due(t + COALESCE), Some(false));
        // Clicks that come back to what was sent send nothing more.
        let t = t + COALESCE;
        assert_eq!(
            s.click(true, t + ms(10)),
            Dispatch::After(COALESCE - ms(10))
        );
        assert_eq!(s.click(false, t + ms(20)), Dispatch::Waiting);
        assert_eq!(s.due(t + COALESCE), None);
        // A click well after is sent at once.
        assert_eq!(s.click(true, t + COALESCE * 3), Dispatch::Now(true));
    }

    #[test]
    fn coalesced_clicks_reach_the_plugin_in_the_end() {
        let (buttons, switch) = buttons(Some(false));
        buttons.click(0, 0);
        buttons.click(0, 0);
        buttons.click(0, 0);
        // Shown at once: on, off, on.
        assert_eq!(buttons.state(0), Some(true));
        assert_eq!(switch.set.lock().unwrap().len(), 1, "the first, at once");
        std::thread::sleep(COALESCE + Duration::from_millis(300));
        // The last state (on) was already sent: nothing more.
        assert_eq!(switch.set.lock().unwrap().len(), 1);
        buttons.click(0, 0);
        std::thread::sleep(COALESCE + Duration::from_millis(300));
        let set = switch.set.lock().unwrap();
        assert_eq!(
            set.last(),
            Some(&("game_activity_toggle".to_string(), false))
        );
    }

    #[test]
    fn a_click_on_an_unknown_state_switches_the_plugin_on() {
        let (buttons, switch) = buttons(None);
        buttons.click(0, 0);
        assert_eq!(
            *switch.set.lock().unwrap(),
            [("game_activity_toggle".to_string(), true)]
        );
        buttons.click(7, 0);
        assert_eq!(switch.set.lock().unwrap().len(), 1, "no such button");
    }
}
