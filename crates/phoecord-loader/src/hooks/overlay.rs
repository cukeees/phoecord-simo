//! The overlay's hook (task 2.3.21): after `DiscordApp`'s render, show what [`Overlay`] holds,
//! through the view-render wrap of 2.3.10.
//!
//! The loader registers the hook with [`WrapClient`] over the process's one overlay ([`shared`]):
//! when there is something to show, the cards are pinned over the window's bottom-right corner
//! ([`Builders::overlay_column`]): each a dark rounded card with its title over its body, in a
//! column, the "more" line under them. Without the client's style functions the cards' text goes
//! under the content instead ([`Builders::append`]).
//!
//! **What feeds it:** `Host::notify` of a plugin, in an in-process launch only
//! ([`notifier`], put in front of the desktop notification, which stays). A plugin's
//! `outside::toast_or_notify` on both transports ([`toaster`]; through the proxy it comes as
//! `modal.op` `toast`): it looks like Discord's own toast, at the top of the window, and there is
//! no desktop notification beside it.
//!
//! **TODO(2.3.21):** the "features off" notice has no source: [`Overlay::set_features_off`] has no
//! caller, because the degradation plan reports every UI feature as off. Also open: styles and
//! a dismiss button
//! that calls [`Overlay::dismiss`] (so its label is not written).
//!
//! **When it is drawn:** a toast shows at the root view's next render. On Phoenix 2.0.x the root
//! view renders only when it is notified, not when the mouse moves over the window (seen live on
//! Stable 2.0.101321: the update toast was added and never drawn). So once the root view has
//! rendered, a chain on the window's next-frame list ([`frames::start_watch`]) looks at the
//! overlay after every frame and notifies the root view when a toast was added from any thread
//! or the time of one on screen is up ([`on_frame`]). Where the chain cannot run, the client is
//! asked for a frame after each draw while a toast is on screen ([`WrapClient::with_frames`]),
//! so it leaves on time, as on 0.1.0.2208.
//!
//! **Run on Phoenix 0.1.0.2208** (ken's sandbox): the root view's output starts with no element,
//! so the cards are appended to its content element at [`APP_CONTENT`]; before that every toast
//! was refused (`NotAnElement`). The new parent of the content is a flex column, as its own
//! parent is: in a plain `div` the content came out shorter while a toast showed.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, Child, Placement, intern};
use crate::hooks::frames;
use crate::hooks::guard::LogFn;
use crate::hooks::style::{Align, Border, Direction, Edges, Hsla, Length, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::overlay::{Banner, Overlay, OverlayView};
use phoecord_i18n::Localizer;
use phoecord_plugins::outside::{Toast, ToastKind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, TryLockError};
use std::time::Instant;

/// What the hook asks of the running client, on its UI thread during the root view's render.
pub trait OverlayClient: Send + Sync + 'static {
    /// Draws `view` with the element the client's render wrote into [`RenderCall::out`].
    fn draw(&self, call: &RenderCall, view: &OverlayView);
    /// Asks the client to render the root view again at `at`, when a toast leaves.
    fn render_at(&self, call: &RenderCall, at: Instant);
    /// Makes sure the overlay is looked at after every frame, between the root view's renders
    /// ([`on_frame`]); whether it is. Then [`OverlayClient::render_at`] is not needed.
    fn watch(&self, _call: &RenderCall) -> bool {
        false
    }
}

/// The one overlay of the process: the hook shows it, [`notifier`] feeds it.
pub fn shared() -> Arc<Mutex<Overlay>> {
    static SHARED: OnceLock<Arc<Mutex<Overlay>>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// A `Host::notify` handler: adds the notification to `overlay` as a toast, then passes it to
/// `then` (the desktop notification, which does not wait for a render).
pub fn notifier(
    overlay: Arc<Mutex<Overlay>>,
    then: impl Fn(&str, &str) + Send + Sync + 'static,
) -> impl Fn(&str, &str) + Send + Sync + 'static {
    move |title, body| {
        overlay
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .toast(title, body);
        then(title, body);
    }
}

/// Whether the root view's output refused the overlay: nothing added is seen.
static REFUSED: AtomicBool = AtomicBool::new(false);

/// The [`phoecord_plugins::outside::Toaster`] of the client's process: `false` when the overlay is
/// not drawn here (the root view is not hooked, or cannot be drawn on between its renders).
pub fn toaster(_account: Option<u64>, toast: &Toast) -> bool {
    if ROOT.load(Ordering::Acquire) == 0 || REFUSED.load(Ordering::Relaxed) {
        return false;
    }
    shared()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .banner(toast.kind, &toast.text);
    true
}

/// Where `DiscordApp`'s render puts the window's content element in its output: one
/// `AnyElement` of four words (ken's live run, 0.1.0.2208). The start of the output is not an
/// element: appending there was refused as `NotAnElement`, and no toast was ever shown.
pub const APP_CONTENT: usize = 0x40;

/// The [`ViewHook`] of [`View::App`].
pub struct OverlayHook<C> {
    overlay: Arc<Mutex<Overlay>>,
    tr: Localizer,
    client: C,
}

impl<C: OverlayClient> OverlayHook<C> {
    pub fn new(overlay: Arc<Mutex<Overlay>>, tr: Localizer, client: C) -> OverlayHook<C> {
        OverlayHook {
            overlay,
            tr,
            client,
        }
    }
}

impl<C: OverlayClient> ViewHook for OverlayHook<C> {
    fn after(&self, call: &RenderCall) {
        let watched = self.client.watch(call);
        // The lock ends with this block: drawing never holds up a plugin that adds a toast.
        let (view, next) = {
            let mut overlay = self.overlay.lock().unwrap_or_else(PoisonError::into_inner);
            let view = overlay.view(Instant::now(), &self.tr);
            (view, overlay.next_change())
        };
        if !view.is_empty() {
            self.client.draw(call, &view);
        }
        if let Some(at) = next
            && !watched
        {
            self.client.render_at(call, at);
        }
    }
}

/// The root view's entity id, from its last render: what [`on_frame`] notifies.
static ROOT: AtomicU64 = AtomicU64::new(0);
/// Whether the root view's redraw after a theme was logged (once).
#[cfg(native_hooks)]
static THEME_REDRAW_LOGGED: AtomicBool = AtomicBool::new(false);
/// When [`on_frame`] last notified the root view ([`frames::now_ms`], never 0).
static NOTIFIED: AtomicU32 = AtomicU32::new(0);
/// How long [`on_frame`] waits for the render it asked for before it asks again.
pub const RENOTIFY_MS: u32 = 250;

/// Whether [`on_frame`] notifies the root view: the overlay `wants` a render, and the last notice
/// (`last`, 0 for none) was at least [`RENOTIFY_MS`] before `now`.
fn notify_due(wants: bool, now: u32, last: u32) -> bool {
    wants && (last == 0 || frames::has_come(now, last.wrapping_add(RENOTIFY_MS)))
}

/// The watch's function ([`frames::set_watch`]), after every frame with the client's `&mut App`:
/// notifies the root view when the process's overlay ([`shared`]) wants a render, so a toast
/// added from any thread is drawn within a frame or two and leaves on time without input. Never
/// waits for the overlay's lock.
pub fn on_frame(app: usize) {
    // PinDMs' categories, re-read on a thread that cannot draw: the DM rows are marked dirty
    // here, within a frame of the change, not only in the two seconds after a click.
    // SAFETY: the frame callback runs on the client's UI thread, outside a draw, with its app.
    unsafe { crate::hooks::lists::repaint_if_changed(app) };
    // MessageLogger's marks the proxy pushed (a deletion, an edit): the rows are drawn again
    // within a frame, not after the plugin's delayed bare update.
    // SAFETY: as above.
    unsafe { crate::hooks::row_ui::repaint_marked(app) };
    // A theme from the live reload goes in here: the client's overlay render, where it used to
    // wait, is not drawn on an idle window. The root view then draws again, and with it every
    // view under it that is not cached: views draw from the painted tables only when they draw.
    #[cfg(native_hooks)]
    if crate::hooks::mana_theme::on_frame(app) {
        let root = ROOT.load(Ordering::Acquire);
        if root != 0 {
            // SAFETY: called by the frame callback, outside a draw, with the client's `&mut App`;
            // the id is the one the root view's render was given.
            unsafe { frames::notify(app, root) };
            if !THEME_REDRAW_LOGGED.swap(true, Ordering::Relaxed) {
                crate::hooks::mana_theme::log_line("theme: the root view asked to draw again");
            }
        }
    }
    let wants = match shared().try_lock() {
        Ok(overlay) => overlay.wants_render(Instant::now()),
        Err(TryLockError::Poisoned(p)) => p.into_inner().wants_render(Instant::now()),
        Err(TryLockError::WouldBlock) => return,
    };
    let now = frames::now_ms();
    let root = ROOT.load(Ordering::Acquire);
    if root == 0 || !notify_due(wants, now, NOTIFIED.load(Ordering::Acquire)) {
        return;
    }
    NOTIFIED.store(now.max(1), Ordering::Release);
    // SAFETY: called by the frame callback, outside a draw, with the client's `&mut App`; the id
    // is the one the root view's render was given.
    unsafe { frames::notify(app, root) };
}

/// The running client: its builders put an element of PhoeCord's next to the root view's.
pub struct WrapClient<M> {
    builders: Builders,
    memory: M,
    log: LogFn,
    refused: AtomicBool,
    /// The client's next-frame list (2.4.9), when located: how a toast is drawn and leaves on
    /// time.
    frames: Option<frames::Frames>,
    frames_refused: AtomicBool,
    /// Whether the watch chain's start, its refusal and the first draw have been logged.
    watch_logged: AtomicBool,
    drawn_logged: AtomicBool,
    banner_logged: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> WrapClient<M> {
    /// # Safety
    /// `builders` are the running client's, and every [`RenderCall`] this client is given comes
    /// from the view-render wrap, after the render, on the client's UI thread.
    pub unsafe fn new(builders: Builders, memory: M, log: LogFn) -> WrapClient<M> {
        WrapClient {
            builders,
            memory,
            log,
            refused: AtomicBool::new(false),
            frames: None,
            frames_refused: AtomicBool::new(false),
            watch_logged: AtomicBool::new(false),
            drawn_logged: AtomicBool::new(false),
            banner_logged: AtomicBool::new(false),
        }
    }

    /// Looks at the overlay after every frame ([`on_frame`]), so a toast added from any thread
    /// is drawn and leaves on time without input; where that chain cannot run, asks for a frame
    /// after each draw while a toast is on screen.
    ///
    /// # Safety
    /// `frames` are the running client's own.
    pub unsafe fn with_frames(mut self, frames: frames::Frames) -> WrapClient<M> {
        frames::set_watch(frames, on_frame);
        self.frames = Some(frames);
        self
    }
}

impl<M: Memory + Send + Sync + 'static> WrapClient<M> {
    /// Draws `banner` over the top of the window, or under the content without the styles.
    fn draw_banner(&self, at: usize, banner: &Banner) {
        // SAFETY: the contract of `new`: this is within the root view's render that just
        // returned; the element is used once, right here.
        let drawn = unsafe {
            if self.builders.styling.is_some() && self.builders.layout {
                self::banner(&self.builders, banner)
                    .map(|top| self.builders.cover(&self.memory, at, &[top]))
            } else {
                intern(&banner.text)
                    .map(|line| self.builders.append(&self.memory, at, &[Child::Text(line)]))
                    .map(|appended| appended.map(|()| true))
            }
        };
        let shown = matches!(drawn, Some(Ok(true)));
        if shown && !self.banner_logged.swap(true, Ordering::Relaxed) {
            (self.log)("overlay: first toast drawn at the top of the window");
        }
        if !shown && !self.refused.swap(true, Ordering::Relaxed) {
            REFUSED.store(true, Ordering::Relaxed);
            (self.log)(&format!("overlay: a toast is not drawn ({drawn:?})"));
        }
    }
}

impl<M: Memory + Send + Sync + 'static> OverlayClient for WrapClient<M> {
    fn draw(&self, call: &RenderCall, view: &OverlayView) {
        let at = call.out + APP_CONTENT;
        // Nothing is built for an output that holds no element there: what is built and not
        // used would only stay in the frame's arena.
        if !is_element(&self.memory, at) {
            REFUSED.store(true, Ordering::Relaxed);
            if !self.refused.swap(true, Ordering::Relaxed) {
                (self.log)("overlay: the root view is left as it is (NotAnElement)");
            }
            return;
        }
        if let Some(banner) = &view.banner {
            self.draw_banner(at, banner);
        }
        if view.cards.is_empty() && view.more.is_none() {
            return;
        }
        // Cards pinned over the content where the client's styles are known; plain lines under
        // it where they are not.
        let pinned = if self.builders.styling.is_some() && self.builders.layout {
            // SAFETY: the contract of `new`: `call` is the root view's render that just
            // returned; the stack is used once, right here.
            unsafe { stack(&self.builders, view) }.map(|stack| unsafe {
                self.builders
                    .overlay_column_named(&self.memory, at, &[stack], CORNER, ID)
            })
        } else {
            None
        };
        let as_cards = matches!(pinned, Some(Ok(true)));
        let wrapped = match pinned {
            Some(Ok(true)) => Ok(()),
            Some(Err(e)) => Err(e),
            // SAFETY: as above.
            _ => unsafe { self.builders.append(&self.memory, at, &lines(view)) },
        };
        match wrapped {
            Err(e) => {
                if !self.refused.swap(true, Ordering::Relaxed) {
                    (self.log)(&format!("overlay: the root view is left as it is ({e:?})"));
                }
            }
            Ok(()) => {
                if !self.drawn_logged.swap(true, Ordering::Relaxed) {
                    let how = if as_cards {
                        "pinned at the bottom right"
                    } else {
                        "as lines under the content"
                    };
                    (self.log)(&format!(
                        "overlay: first drawn on the root view ({} card(s), {how})",
                        view.cards.len()
                    ));
                }
            }
        }
    }

    fn watch(&self, call: &RenderCall) -> bool {
        if self.frames.is_none() {
            return false;
        }
        if let Some(root) = frames::entity_of(&self.memory, call.cx) {
            ROOT.store(root, Ordering::Release);
        }
        if frames::watching(frames::now_ms()) {
            return true;
        }
        // SAFETY: the contract of `new` and `with_frames`: `call` is the root view's render that
        // just returned, on the client's UI thread, with its own window.
        let started = unsafe { frames::start_watch(call.window) };
        if !self.watch_logged.swap(true, Ordering::Relaxed) {
            (self.log)(if started {
                "overlay: looked at after every frame, so a toast shows without input"
            } else {
                "overlay: not looked at between frames; a toast waits for the root view's next \
                 render"
            });
        }
        started
    }

    fn render_at(&self, call: &RenderCall, _: Instant) {
        let Some(frames) = &self.frames else {
            return;
        };
        // SAFETY: the contract of `new` and `with_frames`: `call` is the root view's render that
        // just returned, on the client's UI thread, and the frames are the client's own.
        let asked = unsafe { frames.request(&self.memory, call.window, call.cx) };
        if let Err(e) = asked
            && !self.frames_refused.swap(true, Ordering::Relaxed)
        {
            (self.log)(&format!(
                "overlay: no frame asked for, a toast waits for a redraw ({e:?})"
            ));
        }
    }
}

/// The overlay's text, one element a line: each card's title and body, then the line about the
/// waiting ones. Empty parts are left out, and so is a string [`intern`] has no more room for.
/// The four words of an `AnyElement` at `at`, as [`Builders::append`] checks them.
fn is_element(mem: &dyn Memory, at: usize) -> bool {
    let word = |i: usize| mem.word(at + 8 * i);
    matches!(
        (word(0), word(1), word(2), word(3)),
        (Some(a), Some(d), Some(v), Some(0))
            if a != 0 && d != 0 && v != 0 && super::in_image(v)
    )
}

/// The notification stack's element ID (element rules: `#phoecord-notifications`).
const ID: &str = "phoecord-notifications";

/// Where the cards are pinned: the window's bottom-right corner, above the chat input.
const CORNER: Placement = Placement {
    top: 88.0,
    right: 24.0,
    from_bottom: true,
    from_left: false,
};
const CARD_WIDTH: f32 = 320.0;
const CARD_BACKGROUND: u32 = 0x2B2D31;
const CARD_BORDER: u32 = 0x1E1F22;
const TITLE_TEXT: u32 = 0xF2F3F5;
const BODY_TEXT: u32 = 0xB5BAC1;
const MORE_TEXT: u32 = 0x949BA4;

/// A banner's distance from the window's top: the title bar and Discord's 8 pixels.
const BANNER_TOP: f32 = 40.0;
/// The most a banner is wide, as Discord's toast: longer texts wrap.
const BANNER_WIDTH: f32 = 280.0;

/// Discord's toast (its style sheet, 2026-12-23, and a shot of Vencord's): the icon left of the
/// text in a rounded box, in the middle of the window's top. The boxes take no clicks, so what is
/// under them stays usable. `None` when nothing could be built.
///
/// # Safety
/// As [`Builders::block`].
unsafe fn banner(builders: &Builders, banner: &Banner) -> Option<Child> {
    let (icon, size, color, background, border) = match banner.kind {
        ToastKind::Wait => ("icons/Clock.svg", 24.0, 0xEFEFF1, 0x2C2D32, 0x414248),
        ToastKind::Success => ("icons/CircleCheck.svg", 18.0, 0x43A25A, 0x1D2A24, 0x2B5138),
        ToastKind::Critical => ("icons/CircleError.svg", 18.0, 0xDA3E44, 0x2E1F23, 0x65292F),
    };
    let words = Style {
        text_size: Some(16.0),
        text_color: Some(Hsla::rgb(0xFBFBFB, 1.0)),
        // Without this a flex item is never narrower than its text on one line.
        min_width: Some(Length::Px(0.0)),
        ..Style::default()
    };
    // SAFETY: forwarded from the caller's contract; each part is used once.
    let words = unsafe { block(builders, words, &[Child::Text(intern(&banner.text)?)]) }?;
    // SAFETY: as above.
    let parts: Vec<Child> = unsafe { builders.icon(icon, size, color) }
        .into_iter()
        .chain([words])
        .collect();
    let card = Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        gap: Some(8.0),
        padding: Some(Edges::xy(12.0, 12.0)),
        max_width: Some(Length::Px(BANNER_WIDTH)),
        background: Some(Hsla::rgb(background, 1.0)),
        border: Some(Border {
            width: 1.0,
            color: Hsla::rgb(border, 1.0),
        }),
        radius: Some(12.0),
        ..Style::default()
    };
    let row = Style {
        flex: Some(Direction::Column),
        align: Some(Align::Center),
        width: Some(Length::Fraction(1.0)),
        padding: Some(Edges {
            top: BANNER_TOP,
            right: 8.0,
            bottom: 0.0,
            left: 8.0,
        }),
        ..Style::default()
    };
    // SAFETY: as above.
    unsafe {
        let card = block(builders, card, &parts)?;
        block(builders, row, &[card])
    }
}

/// The cards in a column, newest at the bottom, with the "more" line under them: Discord's dark
/// colours, a fixed width, the title over the body. `None` when nothing could be built.
///
/// # Safety
/// As [`Builders::block`].
unsafe fn stack(builders: &Builders, view: &OverlayView) -> Option<Child> {
    let mut cards = Vec::new();
    for card in &view.cards {
        let parts: Vec<Child> = [
            (card.title.as_str(), 14.0, TITLE_TEXT),
            (card.body.as_str(), 13.0, BODY_TEXT),
        ]
        .into_iter()
        // SAFETY: forwarded from the caller's contract.
        .filter_map(|(line, size, color)| unsafe { text(builders, line, size, color) })
        .collect();
        if parts.is_empty() {
            continue;
        }
        let style = Style {
            flex: Some(Direction::Column),
            gap: Some(4.0),
            padding: Some(Edges::xy(16.0, 12.0)),
            width: Some(Length::Px(CARD_WIDTH)),
            background: Some(Hsla::rgb(CARD_BACKGROUND, 0.98)),
            border: Some(Border {
                width: 1.0,
                color: Hsla::rgb(CARD_BORDER, 1.0),
            }),
            radius: Some(8.0),
            ..Style::default()
        };
        // SAFETY: as above; each part is used once.
        cards.extend(unsafe { block(builders, style, &parts) });
    }
    if let Some(more) = view.more.as_deref() {
        // SAFETY: as above.
        cards.extend(unsafe { text(builders, more, 12.0, MORE_TEXT) });
    }
    if cards.is_empty() {
        return None;
    }
    let style = Style {
        flex: Some(Direction::Column),
        align: Some(Align::End),
        gap: Some(8.0),
        ..Style::default()
    };
    // SAFETY: as above.
    unsafe { block(builders, style, &cards) }
}

/// # Safety
/// As [`Builders::block`].
unsafe fn text(builders: &Builders, line: &str, size: f32, color: u32) -> Option<Child> {
    if line.is_empty() {
        return None;
    }
    let style = Style {
        text_size: Some(size),
        text_color: Some(Hsla::rgb(color, 1.0)),
        ..Style::default()
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { block(builders, style, &[Child::Text(intern(line)?)]) }
}

/// # Safety
/// As [`Builders::block`].
unsafe fn block(builders: &Builders, style: Style, children: &[Child]) -> Option<Child> {
    let block = Block {
        style,
        children,
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract.
    unsafe { builders.block(&block) }
        .ok()
        .map(|built| built.element)
}

/// The plain lines drawn when the client's styles are not known.
fn lines(view: &OverlayView) -> Vec<Child> {
    view.cards
        .iter()
        .flat_map(|card| [card.title.as_str(), card.body.as_str()])
        .chain(view.more.as_deref())
        .filter(|line| !line.is_empty())
        .filter_map(intern)
        .map(Child::Text)
        .collect()
}

/// Registers the hook for every render of the root view.
pub fn add<C: OverlayClient>(
    hooks: &mut ViewHooks,
    overlay: Arc<Mutex<Overlay>>,
    tr: Localizer,
    client: C,
) {
    hooks.add(View::App, OverlayHook::new(overlay, tr, client));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::CHILDREN;
    use crate::hooks::element::stand_in::{BUILDERS, Call, take, text_element};
    use crate::ui::overlay::{TOAST_LIFETIME, VISIBLE_TOASTS};

    /// A stand-in client that writes down what it was asked to do.
    #[derive(Clone, Default)]
    struct Window {
        drawn: Arc<Mutex<Vec<(usize, OverlayView)>>>,
        wakes: Arc<Mutex<Vec<Instant>>>,
        /// Set to check that the overlay is free while the client works.
        overlay: Option<Arc<Mutex<Overlay>>>,
        /// What `watch` answers: whether a frame chain looks at the overlay.
        watching: bool,
        watched: Arc<Mutex<usize>>,
    }

    impl Window {
        fn check_free(&self) {
            if let Some(overlay) = &self.overlay {
                assert!(overlay.try_lock().is_ok(), "the overlay is locked");
            }
        }
    }

    impl OverlayClient for Window {
        fn draw(&self, call: &RenderCall, view: &OverlayView) {
            self.check_free();
            self.drawn.lock().unwrap().push((call.out, view.clone()));
        }

        fn render_at(&self, _: &RenderCall, at: Instant) {
            self.check_free();
            self.wakes.lock().unwrap().push(at);
        }

        fn watch(&self, _: &RenderCall) -> bool {
            self.check_free();
            *self.watched.lock().unwrap() += 1;
            self.watching
        }
    }

    fn call() -> RenderCall {
        RenderCall {
            view: View::App,
            out: 0x10,
            window: 0x20,
            state: 0x30,
            cx: 0x40,
        }
    }

    fn setup() -> (Arc<Mutex<Overlay>>, Window, OverlayHook<Window>) {
        let overlay = Arc::new(Mutex::new(Overlay::default()));
        let window = Window {
            overlay: Some(overlay.clone()),
            ..Window::default()
        };
        let hook = OverlayHook::new(overlay.clone(), Localizer::new("en"), window.clone());
        (overlay, window, hook)
    }

    #[test]
    fn it_registers_on_the_root_view_only() {
        let (overlay, window, _) = setup();
        let mut hooks = ViewHooks::new();
        add(&mut hooks, overlay, Localizer::new("en"), window);
        assert_eq!(hooks.views(), [View::App]);
    }

    /// The log lines, and a `LogFn` that adds to them.
    fn journal() -> (Arc<Mutex<Vec<String>>>, LogFn) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let into = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| into.lock().unwrap().push(line.into()));
        (lines, log)
    }

    /// Reads the test's own memory.
    struct Direct;

    impl Memory for Direct {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            // SAFETY: the tests pass addresses of their own live buffers.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len());
            }
            true
        }
    }

    /// The hook over the real wrap, with stand-ins for the client's builders.
    struct Wrapping {
        overlay: Arc<Mutex<Overlay>>,
        lines: Arc<Mutex<Vec<String>>>,
        hook: OverlayHook<WrapClient<Direct>>,
    }

    fn wrapping() -> Wrapping {
        wrapping_with(Builders {
            styling: None,
            layout: false,
            ..BUILDERS
        })
    }

    /// With the style functions: the cards are pinned.
    fn wrapping_with(builders: Builders) -> Wrapping {
        let overlay = Arc::new(Mutex::new(Overlay::default()));
        let (lines, log) = journal();
        // SAFETY: the builders are stand-ins and every `out` below is a live buffer.
        let client = unsafe { WrapClient::new(builders, Direct, log) };
        let hook = OverlayHook::new(overlay.clone(), Localizer::new("en"), client);
        Wrapping {
            overlay,
            lines,
            hook,
        }
    }

    /// A render of the root view that left `out`.
    /// A render whose content element (at [`APP_CONTENT`] of its output) is `element`; the
    /// words before it are never read.
    fn call_on(element: &mut [u64; 4]) -> RenderCall {
        RenderCall {
            out: std::ptr::from_mut(element) as usize - APP_CONTENT,
            ..call()
        }
    }

    /// The texts made, in order.
    fn texts(calls: &[Call]) -> Vec<&str> {
        calls
            .iter()
            .filter_map(|c| match c {
                Call::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The children pushed, in order.
    fn pushed(calls: &[Call]) -> Vec<[u64; 4]> {
        calls
            .iter()
            .filter_map(|c| match c {
                Call::Push { child, .. } => Some(*child),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn with_styles_a_toast_is_a_card_pinned_over_the_clients_element() {
        let w = wrapping_with(BUILDERS);
        let original = [0x10, 0x20, 0x30, 0];
        let mut out = original;
        let call = call_on(&mut out);
        w.overlay
            .lock()
            .unwrap()
            .toast("Quest done", "Claim it in the quest tab");
        take();
        w.hook.after(&call);
        let calls = take();
        assert_eq!(texts(&calls), ["Quest done", "Claim it in the quest tab"]);
        assert!(
            pushed(&calls).contains(&original),
            "the client's element is kept: {calls:?}"
        );
        let Some(Call::IntoAny { out: last, .. }) = calls.last() else {
            panic!("{calls:?}");
        };
        assert_eq!(*last, call.out + APP_CONTENT);
        assert_eq!(
            *w.lines.lock().unwrap(),
            ["overlay: first drawn on the root view (1 card(s), pinned at the bottom right)"],
            "nothing refused"
        );
    }

    #[test]
    fn a_banner_is_drawn_over_the_clients_element_with_and_without_a_card() {
        for card in [false, true] {
            let w = wrapping_with(BUILDERS);
            let original = [0x10, 0x20, 0x30, 0];
            let mut out = original;
            let call = call_on(&mut out);
            {
                let mut overlay = w.overlay.lock().unwrap();
                overlay.banner(ToastKind::Wait, "Uploading");
                if card {
                    overlay.toast("Quest done", "");
                }
            }
            take();
            w.hook.after(&call);
            let calls = take();
            let expected: &[&str] = if card {
                &["Uploading", "Quest done"]
            } else {
                &["Uploading"]
            };
            assert_eq!(texts(&calls), expected);
            assert!(
                pushed(&calls).contains(&original),
                "the client's element is kept"
            );
            assert_eq!(
                w.lines.lock().unwrap()[0],
                "overlay: first toast drawn at the top of the window"
            );
        }
    }

    #[test]
    fn without_styles_a_banner_is_a_line_under_the_content() {
        let w = wrapping();
        w.overlay
            .lock()
            .unwrap()
            .banner(ToastKind::Critical, "Too many files");
        let mut out = [0x10, 0x20, 0x30, 0];
        take();
        w.hook.after(&call_on(&mut out));
        assert_eq!(texts(&take()), ["Too many files"]);
    }

    #[test]
    fn a_toast_is_written_under_the_clients_element() {
        let w = wrapping();
        let original = [0x10, 0x20, 0x30, 0];
        let mut out = original;
        let call = call_on(&mut out);
        take();
        w.hook.after(&call);
        assert!(take().is_empty(), "an empty overlay changes nothing");

        w.overlay
            .lock()
            .unwrap()
            .toast("Quest done", "Claim it in the quest tab");
        w.hook.after(&call);
        let calls = take();
        assert_eq!(texts(&calls), ["Quest done", "Claim it in the quest tab"]);
        let [first, title, body] = pushed(&calls)[..] else {
            panic!("{calls:?}");
        };
        assert_eq!(first, original, "the client's element comes first");
        assert_eq!(title, text_element(intern("Quest done").unwrap()));
        assert_eq!(
            body,
            text_element(intern("Claim it in the quest tab").unwrap())
        );
        // The new root is written back where the content element was.
        let Some(Call::IntoAny { out: last, .. }) = calls.last() else {
            panic!("{calls:?}");
        };
        assert_eq!(*last, call.out + APP_CONTENT);
        assert!(
            calls.iter().any(
                |c| matches!(c, Call::Div { out, .. } if pushes_into(&calls, *out + CHILDREN))
            )
        );
        assert_eq!(
            *w.lines.lock().unwrap(),
            ["overlay: first drawn on the root view (1 card(s), as lines under the content)"],
            "nothing refused"
        );
    }

    fn pushes_into(calls: &[Call], list: usize) -> bool {
        calls
            .iter()
            .any(|c| matches!(c, Call::Push { children, .. } if *children == list))
    }

    #[test]
    fn empty_parts_are_left_out_and_waiting_toasts_are_counted() {
        let w = wrapping();
        for i in 0..VISIBLE_TOASTS + 2 {
            w.overlay.lock().unwrap().toast(&format!("t{i}"), "");
        }
        let mut out = [0x10, 0x20, 0x30, 0];
        take();
        w.hook.after(&call_on(&mut out));
        assert_eq!(texts(&take()), ["t0", "t1", "t2", "2 more notifications"]);
    }

    #[test]
    fn the_notice_is_written_in_the_hooks_language_without_a_button_label() {
        let overlay = Arc::new(Mutex::new(Overlay::default()));
        overlay.lock().unwrap().set_features_off(1);
        // SAFETY: the builders are stand-ins and `out` is a live buffer.
        let client = unsafe { WrapClient::new(BUILDERS, Direct, journal().1) };
        let hook = OverlayHook::new(overlay, Localizer::new("ru"), client);
        let mut out = [0x10, 0x20, 0x30, 0];
        take();
        hook.after(&call_on(&mut out));
        assert_eq!(
            texts(&take()),
            ["PhoeCord", "На этой сборке Discord отключена 1 функция."]
        );
    }

    #[test]
    fn an_output_that_is_not_an_element_is_logged_once() {
        let w = wrapping();
        w.overlay.lock().unwrap().set_features_off(1);
        let mut out = [0u64; 4];
        let call = call_on(&mut out);
        take();
        w.hook.after(&call);
        w.hook.after(&call);
        assert_eq!(out, [0; 4]);
        assert!(take().is_empty(), "no client function is called");
        assert_eq!(w.lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_plugins_notification_becomes_a_toast_and_still_goes_on() {
        let overlay = Arc::new(Mutex::new(Overlay::default()));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let into = sent.clone();
        let notify = notifier(overlay.clone(), move |title: &str, body: &str| {
            into.lock().unwrap().push(format!("{title}|{body}"));
        });
        notify("BetterSessions", "A new session");
        assert_eq!(*sent.lock().unwrap(), ["BetterSessions|A new session"]);
        let view = overlay
            .lock()
            .unwrap()
            .view(Instant::now(), &Localizer::new("en"));
        assert_eq!(view.cards.len(), 1);
        assert_eq!(view.cards[0].title, "BetterSessions");
        assert_eq!(view.cards[0].body, "A new session");
    }

    #[test]
    fn the_process_has_one_overlay() {
        assert!(Arc::ptr_eq(&shared(), &shared()));
    }

    #[test]
    fn an_empty_overlay_leaves_the_client_alone() {
        let (_, window, hook) = setup();
        hook.before(&call());
        hook.after(&call());
        assert!(window.drawn.lock().unwrap().is_empty());
        assert!(window.wakes.lock().unwrap().is_empty());
    }

    #[test]
    fn cards_are_drawn_after_the_render_and_the_next_one_is_asked_for() {
        let (overlay, window, hook) = setup();
        overlay.lock().unwrap().toast("Quest done", "");
        hook.before(&call());
        assert!(
            window.drawn.lock().unwrap().is_empty(),
            "nothing in `out` yet"
        );
        let earliest = Instant::now() + TOAST_LIFETIME;
        hook.after(&call());
        let latest = Instant::now() + TOAST_LIFETIME;
        let drawn = window.drawn.lock().unwrap();
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].0, 0x10);
        assert_eq!(drawn[0].1.cards[0].title, "Quest done");
        let wakes = window.wakes.lock().unwrap();
        assert_eq!(wakes.len(), 1);
        assert!(earliest <= wakes[0] && wakes[0] <= latest);
    }

    #[test]
    fn with_a_frame_watch_a_toast_asks_for_no_render_each_frame() {
        let overlay = Arc::new(Mutex::new(Overlay::default()));
        let window = Window {
            overlay: Some(overlay.clone()),
            watching: true,
            ..Window::default()
        };
        let hook = OverlayHook::new(overlay.clone(), Localizer::new("en"), window.clone());
        hook.after(&call());
        assert_eq!(
            *window.watched.lock().unwrap(),
            1,
            "watched from the first render"
        );
        overlay
            .lock()
            .unwrap()
            .toast("PhoeCord updated to 0.10.2", "");
        hook.after(&call());
        assert_eq!(window.drawn.lock().unwrap().len(), 1);
        assert!(
            window.wakes.lock().unwrap().is_empty(),
            "the watch renders again when the toast leaves"
        );
        assert_eq!(*window.watched.lock().unwrap(), 2);
    }

    #[test]
    fn the_root_view_is_notified_when_wanted_and_not_again_at_once() {
        assert!(!notify_due(false, 1000, 0));
        assert!(notify_due(true, 1000, 0), "never notified");
        assert!(
            !notify_due(true, 1000, 900),
            "the render asked for may still come"
        );
        assert!(notify_due(true, 1000, 1000 - RENOTIFY_MS));
        assert!(
            notify_due(true, 5, u32::MAX - RENOTIFY_MS),
            "across the clock's wrap"
        );
    }

    #[test]
    fn a_notice_alone_is_drawn_and_asks_for_no_later_render() {
        let (overlay, window, hook) = setup();
        overlay.lock().unwrap().set_features_off(1);
        hook.after(&call());
        assert_eq!(window.drawn.lock().unwrap().len(), 1);
        assert!(window.wakes.lock().unwrap().is_empty());
    }
}
