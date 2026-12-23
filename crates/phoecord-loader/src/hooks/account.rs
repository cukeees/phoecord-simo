//! The account panel surface (task 2.3.17): after `PanelView`'s render, the client's own switch
//! rows ([`crate::hooks::switch`]) for the plugins of `[plugins.quick_toggles]`
//! ([`crate::ui::account`]). They are the settings page's switches, so a click does what it does
//! there.
//!
//! Run on Phoenix 0.1.0.2208 (ken, 2026-12-04): the render's `Div` is not the panel itself but a
//! root as large as the window (width and height `100%`, read live from its style), in which the
//! panel is placed against the bottom left corner. In a new unstyled `div` that root lost its
//! height and the panel went to the window's top left, over the title bar. So the switches are
//! now a card pinned over the root ([`Builders::overlay`], which keeps the root's size), just
//! above the panel: [`card_at`], from the panel's place and height as drawn on 0.1.0.2208. A
//! taller panel (a voice call's controls above the user) is not followed: the card may cover
//! the top of it.

use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, Placement, holds_element};
use crate::hooks::guard::LogFn;
use crate::hooks::style::{Border, Direction, Edges, Hsla, Length, Style};
use crate::hooks::switch::Switches;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::ui::account::toggles;
use crate::ui::settings_view::{self, Actions, Item};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The entity whose render drew the card last (`PanelView`'s), 0 before the first.
static PANEL: AtomicU64 = AtomicU64::new(0);

/// Asks the client to draw the account panel again, so its card shows what a switch click
/// elsewhere (the toolbox, the settings page) just changed: on 0.1.0.2208 the panel is not
/// drawn again by itself (ken, 2026-12-04). Nothing happens before the card was drawn once.
pub fn redraw(app: usize) {
    let entity = PANEL.load(Ordering::Acquire);
    if entity != 0 {
        // SAFETY: called from a switch's click, on the UI thread with the client's own app,
        // outside a draw; the id is one the client gave a render.
        unsafe { crate::hooks::frames::notify(app, entity) };
    }
}
use std::sync::{Arc, MutexGuard};

/// The card's element ID (element rules: `#phoecord-account-card`).
const ID: &str = "phoecord-account-card";

/// The start of the element ids: the settings page's rows have ids of their own.
const ID_PREFIX: &str = "phoecord-quick";

/// The account panel on 0.1.0.2208: 8 pixels from the window's left and bottom edges, 58 high,
/// 359 wide (measured on a screenshot of the running client).
pub(crate) const PANEL_INSET: f32 = 8.0;
pub(crate) const PANEL_HEIGHT: f32 = 58.0;
pub(crate) const PANEL_WIDTH: f32 = 359.0;
/// The card sits on the panel's left edge, a gap above it.
pub fn card_at() -> Placement {
    card_placement()
}

/// Where [`card_at`] puts it.
fn card_placement() -> Placement {
    Placement {
        top: PANEL_INSET + PANEL_HEIGHT + PANEL_INSET,
        right: PANEL_INSET,
        from_bottom: true,
        from_left: true,
    }
}
/// The panel's own colours, so the card looks like a part of it.
const CARD_BACKGROUND: u32 = 0x161618;
const CARD_BORDER: u32 = 0x2b2b2e;

/// Where the switches come from and what their clicks are numbered with
/// (`hooks::settings_host::Host` in the client).
pub trait Source: Send + Sync + 'static {
    /// The settings page's items as they are now.
    fn items(&self) -> Arc<Vec<Item>>;
    /// The numbers the switches report; the click handler reads the same ones.
    fn actions(&self) -> MutexGuard<'_, Actions>;
}

/// The surface.
pub struct QuickToggles<M, S> {
    memory: M,
    builders: Builders,
    switches: Switches,
    source: S,
    ids: Vec<String>,
    log: LogFn,
    off: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static, S: Source> QuickToggles<M, S> {
    /// Switches for the plugins `ids` names, as read at start.
    ///
    /// # Safety
    /// `builders` and `switches` must be the client's own functions, and the surface registered
    /// only on `PanelView`'s render in that client.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        switches: Switches,
        source: S,
        ids: Vec<String>,
        log: LogFn,
    ) -> QuickToggles<M, S> {
        QuickToggles {
            memory,
            builders,
            switches,
            source,
            ids,
            log,
            off: AtomicBool::new(false),
        }
    }

    /// Turns the surface off for the rest of the run, saying why the first time.
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("account panel surface: off ({why})"));
        }
    }
}

impl<M: Memory + Send + Sync + 'static, S: Source> ViewHook for QuickToggles<M, S> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        let rows = toggles(&self.source.items(), &self.ids);
        if rows.is_empty() {
            return;
        }
        // Checked before anything is built: an element made for nothing would never be dropped.
        if !holds_element(&self.memory, call.out) {
            self.turn_off("the render's output is not an element");
            return;
        }
        if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
            PANEL.store(entity, Ordering::Release);
        }
        // SAFETY: `new`'s contract: the functions are the client's own, and this runs from the
        // wrap of `PanelView`'s render, right after it, on the UI thread. The rows are appended
        // once, right here.
        let drawn = unsafe {
            let children = settings_view::children_with(
                &rows,
                &self.switches,
                &mut self.source.actions(),
                ID_PREFIX,
            );
            let card = Block {
                style: card_style(),
                children: &children,
                ..Block::default()
            };
            match self.builders.block(&card) {
                // The children are used in the card: never again.
                Ok(built) if built.styled => self.builders.overlay_named(
                    &self.memory,
                    call.out,
                    &[built.element],
                    card_at(),
                    ID,
                ),
                // An unstyled card would not stand out from the channel list under it; the
                // element made is the frame's and goes with it.
                Ok(_) => Ok(false),
                Err(e) => Err(e),
            }
        };
        match drawn {
            Ok(true) => {}
            Ok(false) => self.turn_off("the switches cannot be pinned in this client"),
            Err(e) => self.turn_off(&format!("nothing added: {e:?}")),
        }
    }
}

/// A column as wide as the panel, in its colours.
fn card_style() -> Style {
    Style {
        flex: Some(Direction::Column),
        gap: Some(4.0),
        padding: Some(Edges::xy(12.0, 8.0)),
        width: Some(Length::Px(PANEL_WIDTH)),
        background: Some(Hsla::rgb(CARD_BACKGROUND, 1.0)),
        border: Some(Border {
            width: 1.0,
            color: Hsla::rgb(CARD_BORDER, 1.0),
        }),
        radius: Some(8.0),
        blocks_hits: true,
        ..Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::found::View;
    use crate::hooks::element::stand_in;
    use crate::hooks::switch::stand_in as switches;
    use crate::ui::settings_view::Action;
    use std::sync::Mutex;

    /// The render's output, wherever the test put it.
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
        items: Vec<Item>,
        actions: Mutex<Actions>,
    }

    impl Source for Arc<Fixed> {
        fn items(&self) -> Arc<Vec<Item>> {
            Arc::new(self.items.clone())
        }

        fn actions(&self) -> MutexGuard<'_, Actions> {
            self.actions.lock().unwrap()
        }
    }

    fn enable(plugin: &str, on: bool) -> Item {
        Item::Switch {
            label: format!("name of {plugin}"),
            on,
            action: Action::Enable {
                plugin: plugin.into(),
            },
        }
    }

    type Surface = QuickToggles<Out, Arc<Fixed>>;

    fn surface(out: usize, ids: &[&str]) -> (Surface, Arc<Fixed>, Arc<Mutex<Vec<String>>>) {
        let source = Arc::new(Fixed {
            items: vec![
                Item::Text("title".into()),
                enable("a", true),
                enable("b", false),
            ],
            ..Fixed::default()
        });
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| sink.lock().unwrap().push(line.into()));
        // SAFETY: the functions are the stand-ins; nothing is registered in a client.
        let surface = unsafe {
            QuickToggles::new(
                Out(out),
                stand_in::BUILDERS,
                switches::SWITCHES,
                source.clone(),
                ids.iter().map(|id| id.to_string()).collect(),
                log,
            )
        };
        (surface, source, lines)
    }

    fn call(out: usize) -> RenderCall {
        RenderCall {
            view: View::AccountPanel,
            out,
            state: 0x10,
            window: 0x20,
            cx: 0x40,
        }
    }

    #[test]
    fn the_listed_switches_are_a_card_pinned_above_the_panel() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, source, lines) = surface(at, &["b", "a"]);
        switches::take();
        stand_in::take();
        stand_in::take_looks();
        surface.after(&call(at));
        let rows = switches::take();
        let seen: Vec<(&str, &str, bool)> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.label.as_str(), r.on))
            .collect();
        assert_eq!(
            seen,
            [
                ("phoecord-quick-plugin-b", "name of b", false),
                ("phoecord-quick-plugin-a", "name of a", true),
            ]
        );
        // Into the card the two switches, into the holder the card, into the root the panel's
        // element and the holder.
        let pushed = stand_in::take()
            .iter()
            .filter(|c| matches!(c, stand_in::Call::Push { .. }))
            .count();
        assert_eq!(pushed, 5);
        let looks = stand_in::take_looks();
        let holder = looks.iter().find(|l| l.layout.position == 1).unwrap();
        assert_eq!(holder.layout.bottom, (1, 74.0 / 16.0));
        assert_eq!(holder.layout.left, (1, 0.5));
        let root = looks.last().unwrap();
        assert_eq!(
            (root.layout.width, root.layout.height),
            ((2, 1.0), (2, 1.0)),
            "the root keeps the room the panel's root had"
        );
        // A click on the first row reports the action of its plugin.
        let first = source.actions().get(0).cloned();
        assert_eq!(first, Some(Action::Enable { plugin: "b".into() }));
        assert!(lines.lock().unwrap().is_empty());
    }

    #[test]
    fn without_styling_nothing_is_drawn_and_the_surface_goes_off() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (mut surface, _, lines) = surface(at, &["a"]);
        surface.builders = Builders {
            styling: None,
            ..stand_in::BUILDERS
        };
        surface.after(&call(at));
        assert_eq!(out, [0x11, 0x22, 0x33, 0], "the panel is left as it is");
        assert_eq!(lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn with_no_listed_plugin_nothing_is_built() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, _, lines) = surface(at, &["missing"]);
        switches::take();
        stand_in::take();
        surface.after(&call(at));
        assert!(switches::take().is_empty());
        assert!(stand_in::take().is_empty());
        assert!(lines.lock().unwrap().is_empty());
    }

    #[test]
    fn an_output_that_is_no_element_turns_the_surface_off_before_building() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (surface, _, lines) = surface(at, &["a"]);
        switches::take();
        stand_in::take();
        surface.after(&call(0xdead_0000));
        // Even a good output afterwards is left alone.
        surface.after(&call(at));
        assert!(switches::take().is_empty());
        assert!(stand_in::take().is_empty());
        assert_eq!(lines.lock().unwrap().len(), 1);
    }
}
