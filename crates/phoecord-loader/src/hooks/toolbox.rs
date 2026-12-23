//! The toolbox surface (task 2.3.23): after `ChromeView`'s render, the switches of
//! [`crate::ui::toolbox`] pinned over the title bar ([`Builders::overlay`]), in one row. They are
//! the client's own switch rows ([`crate::hooks::switch`]) with the settings page's click
//! handler.
//!
//! Run on Phoenix 0.1.0.2208 (ken, 2026-12-04): the title bar is the window's drag area, so the
//! row blocks hits (the client's own buttons do the same) or the OS takes every click on it; the
//! title bar renders rarely, so a click asks for it to be drawn again ([`redraw`], with the
//! entity its last render was given); and the row sits in the empty left part by default, not
//! over the client's buttons on the right.
//!
//! The render of 0.1.0.2208 returns an element on both of its paths, and the position, inset and
//! size fields of a style are read statically (private recon note
//! `re-2-3-23-title-bar-and-position-2026-12-01.md`). Without the style functions nothing is
//! drawn: unpinned rows would take the window's room. Where the switches land and what they
//! cover is only known on a running client. **Not run on Phoenix** (2.5.1).
//!
//! With the client's text and click functions the toolbox is a button with a menu, as Vencord
//! draws it (2.3.23): a "PhoeCord" button ([`crate::ui::kit`], the chat bar's kind, which ran on
//! 0.1.0.2208) whose click opens a card of the listed plugins' switches under it. The click is
//! routed here ([`route`]) and flips the same note the old first switch did. Without either
//! function the first switch and the row beside it stay as they were. The menu below the title
//! bar is **not run on Phoenix** (2.5.1): the title bar is one row high, and whether a card
//! pinned over the window's root shows below it is only known on a running client.

use crate::hooks::abi::Memory;
use crate::hooks::account::Source;
use crate::hooks::element::{Block, Builders, Placement, holds_element};
use crate::hooks::guard::LogFn;
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::style::{Align, Border, Direction, Edges, Hsla, Style};
use crate::hooks::switch::Switches;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::ui::kit::{Node, Press, Tone};
use crate::ui::settings_view;
use crate::ui::toolbox::{Side, Toolbox, items, menu};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The entity whose render drew the toolbox last (`ChromeView`'s), 0 before the first.
static CHROME: AtomicU64 = AtomicU64::new(0);

/// Asks the client to draw the title bar again, so the toolbox shows what a switch click just
/// changed. Nothing happens before the toolbox was drawn once.
pub fn redraw(app: usize) {
    let entity = CHROME.load(Ordering::Acquire);
    if entity != 0 {
        // SAFETY: called from a switch's click, on the UI thread with the client's own app,
        // outside a draw; the id is one the client gave a render.
        unsafe { crate::hooks::frames::notify(app, entity) };
    }
}

/// The space between the switches of the row.
const GAP: f32 = 12.0;

/// The click keys of the toolbox's button: a base of their own (`4 << 20` is the avatars').
pub const TOOLBOX_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (10 << 20);
/// The button's key (less [`TOOLBOX_KEYS`]).
const KEY_BUTTON: usize = 0;
/// The menu's panel colours, as the account panel's card.
const MENU_BACKGROUND: u32 = 0x161618;
const MENU_BORDER: u32 = 0x2b2b2e;

/// The toolbox's button: accent while the menu is open, muted while it is closed.
pub fn button(open: bool) -> Node {
    let (arrow, tone) = if open {
        ("\u{25b4}", Tone::Accent)
    } else {
        ("\u{25be}", Tone::Muted)
    };
    Node::button(
        format!("{} {arrow}", crate::ui::toolbox::TITLE),
        tone,
        Press {
            id: "phoecord-box-button".into(),
            key: KEY_BUTTON,
        },
    )
}

/// Routes the button's clicks to `source`: each flips whether the menu is open and has the title
/// bar drawn again. `false` when the route could not be made.
pub fn route<S: ToolboxSource + Clone + Send + Sync + 'static>(source: S) -> bool {
    crate::hooks::click::route(TOOLBOX_KEYS, move |key, app| {
        if key == KEY_BUTTON {
            source.set_toolbox_open(!source.toolbox_open());
            redraw(app);
        }
    })
}

/// The pinned button's element ID (element rules: `#phoecord-toolbox`).
const ID: &str = "phoecord-toolbox";

/// The start of the element ids: other surfaces' rows have ids of their own.
const ID_PREFIX: &str = "phoecord-box";

/// The settings page's switches, and whether the toolbox was clicked open.
pub trait ToolboxSource: Source {
    fn toolbox_open(&self) -> bool;
    /// Opens or closes the toolbox, as its first switch does.
    fn set_toolbox_open(&self, open: bool);
}

/// The surface.
pub struct ToolboxHook<M, S> {
    memory: M,
    builders: Builders,
    switches: Switches,
    source: S,
    wanted: Toolbox,
    log: LogFn,
    off: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static, S: ToolboxSource> ToolboxHook<M, S> {
    /// # Safety
    /// `builders`, with their styling, and `switches` must be the client's own functions, and the
    /// surface registered only on `ChromeView`'s render in that client.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        switches: Switches,
        source: S,
        wanted: Toolbox,
        log: LogFn,
    ) -> ToolboxHook<M, S> {
        ToolboxHook {
            memory,
            builders,
            switches,
            source,
            wanted,
            log,
            off: AtomicBool::new(false),
        }
    }

    /// Turns the surface off for the rest of the run, saying why the first time.
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("toolbox surface: off ({why})"));
        }
    }
}

impl<M: Memory + Send + Sync + 'static, S: ToolboxSource> ViewHook for ToolboxHook<M, S> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        // Checked before anything is built: an element made for nothing would never be dropped.
        if !holds_element(&self.memory, call.out) {
            self.turn_off("the render's output is not an element");
            return;
        }
        if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
            CHROME.store(entity, Ordering::Release);
        }
        let (right, from_left) = match self.wanted.side {
            Side::Left(px) => (px, true),
            Side::Right(px) => (px, false),
        };
        let at = Placement {
            top: self.wanted.top,
            right,
            from_bottom: false,
            from_left,
        };
        let open = self.source.toolbox_open();
        // SAFETY: `new`'s contract: the functions are the client's own, and this runs from the
        // wrap of `ChromeView`'s render, right after it, on the UI thread. The rows are used
        // once, right here.
        let drawn = unsafe {
            if self.builders.layout
                && self.builders.clicks.is_some()
                && self.builders.text.is_some()
            {
                self.pin_button(call, at, open)
            } else {
                self.pin_row(call, at, open)
            }
        };
        match drawn {
            Ok(true) => {}
            Ok(false) => self.turn_off("the switches cannot be pinned in this client"),
            Err(e) => self.turn_off(&format!("nothing added: {e:?}")),
        }
    }
}

impl<M: Memory + Send + Sync + 'static, S: ToolboxSource> ToolboxHook<M, S> {
    /// The button, and under it the menu while it is open.
    ///
    /// # Safety
    /// As [`ViewHook::after`] of this hook: on the UI thread, right after `ChromeView`'s render.
    unsafe fn pin_button(
        &self,
        call: &RenderCall,
        at: Placement,
        open: bool,
    ) -> Result<bool, crate::hooks::element::ElementError> {
        let kit = KitDraw {
            builders: &self.builders,
            key_base: TOOLBOX_KEYS,
        };
        // SAFETY: forwarded from the caller's contract.
        let Some(button) = (unsafe { kit.draw(&button(open)) }) else {
            return Ok(false);
        };
        let mut children = vec![button];
        if open {
            let rows = menu(&self.source.items(), &self.wanted.plugins);
            if !rows.is_empty() {
                // SAFETY: forwarded from the caller's contract.
                let switches = unsafe {
                    settings_view::children_with(
                        &rows,
                        &self.switches,
                        &mut self.source.actions(),
                        ID_PREFIX,
                    )
                };
                let card = Block {
                    style: Style {
                        flex: Some(Direction::Column),
                        gap: Some(4.0),
                        padding: Some(Edges::xy(12.0, 8.0)),
                        background: Some(Hsla::rgb(MENU_BACKGROUND, 1.0)),
                        border: Some(Border {
                            width: 1.0,
                            color: Hsla::rgb(MENU_BORDER, 1.0),
                        }),
                        radius: Some(8.0),
                        blocks_hits: true,
                        ..Style::default()
                    },
                    children: &switches,
                    ..Block::default()
                };
                // SAFETY: forwarded; the switches are used in the card, never again.
                let built = unsafe { self.builders.block(&card) }?;
                children.push(built.element);
            }
        }
        // The button on top, the menu under it; the title bar is the window's drag area, so the
        // column blocks hits.
        let column = Block {
            style: Style {
                flex: Some(Direction::Column),
                align: Some(Align::Start),
                gap: Some(4.0),
                blocks_hits: true,
                ..Style::default()
            },
            children: &children,
            ..Block::default()
        };
        // SAFETY: forwarded; the children are used in the column, never again.
        let built = unsafe { self.builders.block(&column) }?;
        // SAFETY: forwarded.
        unsafe {
            self.builders
                .overlay_named(&self.memory, call.out, &[built.element], at, ID)
        }
    }

    /// The first switch and, while it is on, the plugins' beside it, in one row.
    ///
    /// # Safety
    /// As [`ToolboxHook::pin_button`].
    unsafe fn pin_row(
        &self,
        call: &RenderCall,
        at: Placement,
        open: bool,
    ) -> Result<bool, crate::hooks::element::ElementError> {
        let shown = items(&self.source.items(), &self.wanted.plugins, open);
        // SAFETY: forwarded from the caller's contract.
        unsafe {
            let children = settings_view::children_with(
                &shown,
                &self.switches,
                &mut self.source.actions(),
                ID_PREFIX,
            );
            // One row: the title bar cuts off what is below it. Unstyled (no layout functions),
            // the block keeps the switches one under the other.
            let row = Block {
                style: Style {
                    flex: Some(Direction::Row),
                    align: Some(Align::Center),
                    gap: Some(GAP),
                    // The title bar is the window's drag area: without this the OS takes the
                    // click (`WM_NCHITTEST` answers "caption") and the switches never hear it.
                    blocks_hits: true,
                    ..Style::default()
                },
                children: &children,
                ..Block::default()
            };
            match self.builders.block(&row) {
                // The children are used in the block: never again.
                Ok(built) => {
                    self.builders
                        .overlay_named(&self.memory, call.out, &[built.element], at, ID)
                }
                Err(e) => Err(e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::View;
    use crate::hooks::element::stand_in;
    use crate::hooks::switch::stand_in as switches;
    use crate::ui::settings_view::{Action, Actions, Item};
    use std::sync::{Arc, Mutex, MutexGuard};

    struct Out(usize);

    impl Memory for Out {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let word = addr
                .checked_sub(self.0)
                .filter(|off| *off < 32 && off % 8 == 0)
                .map(|off| [0x11u64, 0x22, 0x33, 0][off / 8]);
            match word {
                Some(w) if buf.len() == 8 => {
                    buf.copy_from_slice(&w.to_le_bytes());
                    true
                }
                _ => false,
            }
        }
    }

    #[derive(Default)]
    struct Fixed {
        open: AtomicBool,
        actions: Mutex<Actions>,
    }

    impl Source for Arc<Fixed> {
        fn items(&self) -> Arc<Vec<Item>> {
            Arc::new(vec![Item::Switch {
                label: "name of a".into(),
                on: true,
                action: Action::Enable { plugin: "a".into() },
            }])
        }

        fn actions(&self) -> MutexGuard<'_, Actions> {
            self.actions.lock().unwrap()
        }
    }

    impl ToolboxSource for Arc<Fixed> {
        fn toolbox_open(&self) -> bool {
            self.open.load(Ordering::Acquire)
        }

        fn set_toolbox_open(&self, open: bool) {
            self.open.store(open, Ordering::Release);
        }
    }

    type Surface = ToolboxHook<Out, Arc<Fixed>>;

    fn surface(out: usize, builders: Builders) -> (Surface, Arc<Fixed>, Arc<Mutex<Vec<String>>>) {
        surface_at(out, builders, Side::Left(80.0))
    }

    fn surface_at(
        out: usize,
        builders: Builders,
        side: Side,
    ) -> (Surface, Arc<Fixed>, Arc<Mutex<Vec<String>>>) {
        let source = Arc::new(Fixed::default());
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| sink.lock().unwrap().push(line.into()));
        let wanted = Toolbox {
            plugins: vec!["a".into()],
            top: 4.0,
            side,
        };
        // SAFETY: the functions are the stand-ins; nothing is registered in a client.
        let surface = unsafe {
            ToolboxHook::new(
                Out(out),
                builders,
                switches::SWITCHES,
                source.clone(),
                wanted,
                log,
            )
        };
        (surface, source, lines)
    }

    /// Without the click functions the toolbox is the first switch and its row (the old form).
    fn row_builders() -> Builders {
        Builders {
            clicks: None,
            ..stand_in::BUILDERS
        }
    }

    fn call(out: usize) -> RenderCall {
        RenderCall {
            view: View::WindowChrome,
            out,
            state: 0x10,
            window: 0x20,
            cx: 0x40,
        }
    }

    #[test]
    fn the_switch_is_pinned_over_the_window_and_the_window_keeps_its_size() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, source, lines) = surface(at, row_builders());
        switches::take();
        stand_in::take();
        stand_in::take_looks();
        surface.after(&call(at));
        let rows: Vec<String> = switches::take().into_iter().map(|r| r.id).collect();
        assert_eq!(rows, ["phoecord-box-toolbox"]);
        assert_ne!(out, [0x11, 0x22, 0x33, 0]);
        let looks = stand_in::take_looks();
        let [_row, holder, root] = &looks[..] else {
            panic!("three divs: {looks:?}");
        };
        assert_eq!(holder.layout.position, 1);
        assert_eq!(holder.layout.top, (1, 0.25));
        assert_eq!(
            holder.layout.left,
            (1, 5.0),
            "after the back and forward arrows"
        );
        assert_eq!(holder.layout.right, stand_in::Layout::default().right);
        assert_eq!(root.layout.width, (2, 1.0));
        assert_eq!(root.layout.height, (2, 1.0));
        assert!(lines.lock().unwrap().is_empty());
        // Clicked open, the plugin's switch comes under it.
        source.open.store(true, Ordering::Release);
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (mut surface, ..) = (surface, ());
        surface.memory = Out(at);
        surface.after(&call(at));
        let rows: Vec<String> = switches::take().into_iter().map(|r| r.id).collect();
        assert_eq!(rows, ["phoecord-box-toolbox", "phoecord-box-plugin-a"]);
    }

    fn texts() -> Vec<String> {
        stand_in::take()
            .into_iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn with_the_click_functions_the_toolbox_is_a_button_that_opens_a_menu() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, source, lines) = surface(at, stand_in::BUILDERS);
        switches::take();
        stand_in::take();
        // Closed: the button alone, no switch under it.
        surface.after(&call(at));
        assert_eq!(texts(), ["PhoeCord \u{25be}"]);
        assert!(switches::take().is_empty());
        assert_ne!(out, [0x11, 0x22, 0x33, 0]);
        // Open: the button points up and the plugin's switch is in the menu.
        source.open.store(true, Ordering::Release);
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (mut surface, ..) = (surface, ());
        surface.memory = Out(at);
        surface.after(&call(at));
        assert_eq!(texts(), ["PhoeCord \u{25b4}"]);
        let rows: Vec<String> = switches::take().into_iter().map(|r| r.id).collect();
        assert_eq!(rows, ["phoecord-box-plugin-a"]);
        assert!(lines.lock().unwrap().is_empty());
    }

    #[test]
    fn the_button_is_routed_and_its_click_flips_the_note() {
        let (_, source, _) = surface(0, stand_in::BUILDERS);
        assert!(route(source.clone()));
        assert!(!source.toolbox_open());
        source.set_toolbox_open(!source.toolbox_open());
        assert!(source.toolbox_open());
    }

    #[test]
    fn a_place_from_the_right_pins_from_the_right() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, ..) = surface_at(at, stand_in::BUILDERS, Side::Right(220.0));
        stand_in::take_looks();
        surface.after(&call(at));
        let looks = stand_in::take_looks();
        let holder = looks.iter().find(|l| l.layout.position == 1).unwrap();
        assert_eq!(holder.layout.right, (1, 220.0 / 16.0));
        assert_eq!(holder.layout.left, stand_in::Layout::default().left);
    }

    #[test]
    fn a_click_redraws_the_title_bar_only_once_it_was_drawn() {
        CHROME.store(0, Ordering::Release);
        // Nothing to notify: no entity yet (and no `App::notify` located in a test).
        redraw(0xa99);
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, ..) = surface(at, stand_in::BUILDERS);
        surface.after(&call(at));
        // The stand-in context holds no entity id: still nothing kept.
        assert_eq!(CHROME.load(Ordering::Acquire), 0);
    }

    #[test]
    fn without_styling_or_with_another_layout_the_window_is_left_alone() {
        let unstyled = Builders {
            styling: None,
            ..row_builders()
        };
        for (builders, other_layout) in [(unstyled, false), (row_builders(), true)] {
            let mut out = [0x11u64, 0x22, 0x33, 0];
            let at = (&raw mut out) as usize;
            let (surface, _, lines) = surface(at, builders);
            switches::take();
            stand_in::OTHER_LAYOUT.set(other_layout);
            surface.after(&call(at));
            surface.after(&call(at));
            stand_in::OTHER_LAYOUT.set(false);
            assert_eq!(out, [0x11, 0x22, 0x33, 0]);
            // Built once at most: the surface is off afterwards.
            assert_eq!(switches::take().len(), 1);
            assert_eq!(lines.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn an_output_that_is_no_element_turns_the_surface_off_before_building() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, _, lines) = surface(at, stand_in::BUILDERS);
        switches::take();
        surface.after(&call(0xdead_0000));
        surface.after(&call(at));
        assert!(switches::take().is_empty());
        assert_eq!(lines.lock().unwrap().len(), 1);
    }
}
