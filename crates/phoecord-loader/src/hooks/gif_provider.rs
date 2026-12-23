//! GifProviderSwitcher's selector in the GIF picker (task P.12, Vencord `gifProviderSwitcher`):
//! after the picker's render ([`View::GifPicker`], `phoecord_sigs::locate::gif_picker`), a row of
//! three buttons, Tenor / GIPHY / Klipy, is pinned on its bottom right corner. The current one is
//! accent, the others muted. A click writes the plugin's `provider` setting and asks for the
//! picker to be drawn again; the results already shown stay until the client next asks for GIFs
//! (the next search, or the picker opened again), since the loader cannot make it ask.
//!
//! Vencord puts a dropdown beside the search input. Here the buttons sit over the results: the
//! picker's element is all this reads. **Not run on Phoenix** (2.5.1): where the row lands and
//! what it covers is only known on a running client.

use crate::hooks::abi::Memory;
use crate::hooks::element::{Block, Builders, ElementError, Placement, holds_element};
use crate::hooks::guard::LogFn;
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::style::{Border, Direction, Edges, Hsla, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::ui::kit::{Node, Press, Tone};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The click keys of the buttons: a base of their own.
pub const GIF_PROVIDER_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (14 << 20);

/// The values of the plugin's `provider` setting with their buttons' labels, by click key.
pub const PROVIDERS: [(&str, &str); 3] =
    [("tenor", "Tenor"), ("giphy", "GIPHY"), ("klipy", "Klipy")];

/// The provider picker's element ID (element rules: `#phoecord-gif-provider`).
const ID: &str = "phoecord-gif-provider";

/// The panel's colours, as the toolbox's menu.
const BACKGROUND: u32 = 0x161618;
const BORDER: u32 = 0x2b2b2e;

/// The row's distance from the picker's bottom and right edges.
const INSET: f32 = 8.0;

/// The `provider` value the plugin acts on for `setting`, as the plugin reads it: unset is Tenor,
/// and any value but the two providers leaves the picker to Klipy.
pub fn shown(setting: Option<&str>) -> &'static str {
    match setting {
        None | Some("tenor") => "tenor",
        Some("giphy") => "giphy",
        Some(_) => "klipy",
    }
}

/// The plugin's setting, as the loader reads and writes it.
pub trait ProviderSource {
    /// The provider in use; `None` while the plugin is off.
    fn provider(&self) -> Option<&'static str>;
    fn pick(&self, value: &str);
}

/// The buttons, `current` marked.
fn buttons(current: &str) -> [Node; 3] {
    std::array::from_fn(|key| {
        let (value, label) = PROVIDERS[key];
        let tone = if value == current {
            Tone::Accent
        } else {
            Tone::Muted
        };
        let id = format!("phoecord-gif-{value}");
        Node::button(label, tone, Press { id, key })
    })
}

/// Routes the buttons' clicks to `source`; `redraw` is given the client's app. `false` when the
/// route could not be made.
pub fn route<S: ProviderSource + Send + Sync + 'static>(
    source: S,
    redraw: impl Fn(usize) + Send + Sync + 'static,
) -> bool {
    crate::hooks::click::route(GIF_PROVIDER_KEYS, move |key, app| {
        if let Some((value, _)) = PROVIDERS.get(key) {
            source.pick(value);
            redraw(app);
        }
    })
}

/// The entity of the picker last drawn, 0 before the first.
#[derive(Clone, Debug, Default)]
pub struct Picker(Arc<AtomicU64>);

impl Picker {
    /// Asks the client to draw the picker again.
    pub fn redraw(&self, app: usize) {
        let entity = self.0.load(Ordering::Acquire);
        if entity != 0 {
            // SAFETY: called from a button's click, on the UI thread with the client's own app,
            // outside a draw; the id is one the client gave a render.
            unsafe { crate::hooks::frames::notify(app, entity) };
        }
    }
}

/// The surface.
pub struct GifProviderHook<M, S> {
    memory: M,
    builders: Builders,
    source: S,
    picker: Picker,
    log: LogFn,
    off: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static, S: ProviderSource> GifProviderHook<M, S> {
    /// # Safety
    /// `builders`, with their styling, layout, text and click functions, must be the client's own,
    /// and the surface registered only on the GIF picker's render in that client.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        source: S,
        picker: Picker,
        log: LogFn,
    ) -> GifProviderHook<M, S> {
        GifProviderHook {
            memory,
            builders,
            source,
            picker,
            log,
            off: AtomicBool::new(false),
        }
    }

    /// Turns the surface off for the rest of the run, saying why the first time.
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("gif provider selector: off ({why})"));
        }
    }

    /// # Safety
    /// As [`ViewHook::after`] of this hook: on the UI thread, right after the picker's render.
    unsafe fn pin(&self, out: usize, current: &str) -> Result<bool, ElementError> {
        let kit = KitDraw {
            builders: &self.builders,
            key_base: GIF_PROVIDER_KEYS,
        };
        let mut children = Vec::with_capacity(PROVIDERS.len());
        for node in buttons(current) {
            // SAFETY: forwarded from the caller's contract.
            let Some(button) = (unsafe { kit.draw(&node) }) else {
                // No room for a new text: nothing in this draw, not off for good.
                return Ok(crate::hooks::element::strings_full());
            };
            children.push(button);
        }
        let row = Block {
            style: Style {
                flex: Some(Direction::Row),
                gap: Some(4.0),
                padding: Some(Edges::xy(6.0, 4.0)),
                background: Some(Hsla::rgb(BACKGROUND, 1.0)),
                border: Some(Border {
                    width: 1.0,
                    color: Hsla::rgb(BORDER, 1.0),
                }),
                radius: Some(8.0),
                // A click on the row must not choose the GIF under it.
                blocks_hits: true,
                ..Style::default()
            },
            children: &children,
            ..Block::default()
        };
        // SAFETY: forwarded; the buttons are used in the row, never again.
        let built = unsafe { self.builders.block(&row) }?;
        let at = Placement {
            top: INSET,
            right: INSET,
            from_bottom: true,
            from_left: false,
        };
        // SAFETY: forwarded.
        unsafe {
            self.builders
                .overlay_named(&self.memory, out, &[built.element], at, ID)
        }
    }
}

impl<M, S> ViewHook for GifProviderHook<M, S>
where
    M: Memory + Send + Sync + 'static,
    S: ProviderSource + Send + Sync + 'static,
{
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        let Some(current) = self.source.provider() else {
            return;
        };
        // Checked before anything is built: an element made for nothing would never be dropped.
        if !holds_element(&self.memory, call.out) {
            self.turn_off("the render's output is not an element");
            return;
        }
        if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
            self.picker.0.store(entity, Ordering::Release);
        }
        // SAFETY: `new`'s contract: the functions are the client's own, and this runs from the
        // wrap of the picker's render, right after it, on the UI thread.
        match unsafe { self.pin(call.out, current) } {
            Ok(true) => {}
            Ok(false) => self.turn_off("the buttons cannot be pinned in this client"),
            Err(e) => self.turn_off(&format!("nothing added: {e:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::View;
    use crate::hooks::element::stand_in;
    use std::sync::Mutex;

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

    #[derive(Clone, Default)]
    struct Fixed(Arc<Mutex<Option<&'static str>>>);

    impl ProviderSource for Fixed {
        fn provider(&self) -> Option<&'static str> {
            *self.0.lock().unwrap()
        }

        fn pick(&self, value: &str) {
            *self.0.lock().unwrap() = Some(shown(Some(value)));
        }
    }

    fn draw(current: Option<&'static str>) -> (Vec<String>, [u64; 4]) {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let source = Fixed::default();
        *source.0.lock().unwrap() = current;
        let log: LogFn = Arc::new(|line: &str| panic!("{line}"));
        // SAFETY: the functions are the stand-ins; nothing is registered in a client.
        let hook = unsafe {
            GifProviderHook::new(Out(at), stand_in::BUILDERS, source, Picker::default(), log)
        };
        stand_in::take();
        hook.after(&RenderCall {
            view: View::GifPicker,
            out: at,
            state: 0x10,
            window: 0x20,
            cx: 0x40,
        });
        let texts = stand_in::take()
            .into_iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        (texts, out)
    }

    #[test]
    fn the_three_providers_are_pinned_on_the_picker() {
        let (texts, out) = draw(Some("giphy"));
        assert_eq!(texts, ["Tenor", "GIPHY", "Klipy"]);
        assert_ne!(out, [0x11, 0x22, 0x33, 0]);
    }

    #[test]
    fn nothing_is_drawn_while_the_plugin_is_off() {
        let (texts, out) = draw(None);
        assert!(texts.is_empty());
        assert_eq!(out, [0x11, 0x22, 0x33, 0]);
    }

    #[test]
    fn the_setting_is_read_as_the_plugin_reads_it() {
        assert_eq!(shown(None), "tenor");
        assert_eq!(shown(Some("tenor")), "tenor");
        assert_eq!(shown(Some("giphy")), "giphy");
        assert_eq!(shown(Some("klipy")), "klipy");
        assert_eq!(shown(Some("other")), "klipy");
    }
}
