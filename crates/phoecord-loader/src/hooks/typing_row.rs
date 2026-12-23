//! TypingIndicator on the channel list (P.80), on the view-render wrap of 2.3.10: after
//! `ChannelRowView`'s render, the typers' avatars and three moving dots are pinned at the right of
//! a channel's row while someone types there, as Vencord's TypingIndicator shows. What to show
//! comes from the plugin (`phoecord_plugins::typing_indicator::shared_rows`), which also leaves out
//! the open channel, muted channels and blocked users.
//!
//! The row's channel id is read from two places in the view that must agree ([`row_channel`]).
//! On 0.1.0.2208 both were read live (2.3.19); on 0.1.0.2498 both come from the render's own code,
//! not a live read.
//!
//! The client does not render a row again when someone starts typing in it, so every drawn row is
//! remembered with what it showed, and a ticker on the window's frames ([`tick`]) notifies the
//! rows that would now show something else: typing that started or stopped, and the dots' next
//! step. A notified row is forgotten until it renders again. Not run on Phoenix (2.5.1).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Composed, Placement, holds_element};
use crate::hooks::frames::{self, has_come, now_ms};
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::view_layout::{LAYOUT_2498, current};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::context_menu::plausible_user_id;
use crate::ui::kit::{Node, Tone};
use phoecord_plugins::typing_indicator::Indicator;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How often the drawn rows are checked.
pub const TICK: Duration = Duration::from_millis(100);
/// How long each dot stays lit, in milliseconds.
const STEP_MS: u32 = 300;
/// A ticker that has not run for this long is started again.
const STALE_MS: u32 = 1000;
/// Rows remembered at most.
const MOST_ROWS: usize = 512;
const AVATAR: f32 = 16.0;
const DOT: f32 = 5.0;

/// At the row's right, left of the unread count and the buttons the client shows on hover.
const AT: Placement = Placement {
    top: 8.0,
    right: 52.0,
    from_bottom: false,
    from_left: false,
};

/// Where one build keeps a row's channel id and its element.
#[derive(Clone, Copy, Debug)]
struct Row {
    /// The channel id in the view.
    channel: usize,
    /// The view's pointer to the channel's record, which holds the id too.
    record: usize,
    /// The element in the render's output.
    element: usize,
}

/// The id in the record behind [`Row::record`].
const RECORD_ID: usize = 0xa0;

const ROW_2208: Row = Row {
    channel: 0x168,
    record: 0xd8,
    element: 0x40,
};

const ROW_2498: Row = Row {
    channel: 0x510,
    record: 0xf8,
    element: 0,
};

fn row() -> Row {
    if current() == LAYOUT_2498 {
        ROW_2498
    } else {
        ROW_2208
    }
}

/// The channel of the row at `view`; `None` unless both places hold the same plausible id.
pub fn row_channel(memory: &impl Memory, view: usize) -> Option<u64> {
    channel_at(memory, view, row())
}

fn channel_at(memory: &impl Memory, view: usize, row: Row) -> Option<u64> {
    let id = memory.word(view.checked_add(row.channel)?)? as u64;
    let record = memory.word(view.checked_add(row.record)?)?;
    let again = memory.word(record.checked_add(RECORD_ID)?)? as u64;
    (id == again && plausible_user_id(id)).then_some(id)
}

/// What a row shows: the indicator and which dot is lit.
type Shown = Option<(Indicator, u32)>;

/// What a channel's row should show.
pub type Typing = Box<dyn Fn(u64) -> Option<Indicator> + Send + Sync>;

fn shown(indicator: Option<Indicator>, now: u32) -> Shown {
    indicator.map(|i| {
        let lit = if !i.dots {
            0
        } else if crate::hooks::typing::still() {
            // NoTypingAnimation (P.40): no dot lit, so the row never changes while it shows.
            crate::hooks::typing::NONE_LIT
        } else {
            now / STEP_MS % 3
        };
        (i, lit)
    })
}

/// The drawn rows by their view's entity id, and the source they were drawn from.
#[derive(Default)]
struct Drawn {
    rows: HashMap<u64, (u64, Shown)>,
    typing: Option<Arc<Typing>>,
}

impl Drawn {
    /// Takes out the rows that would now show something else.
    fn stale(&mut self, now: u32) -> Vec<u64> {
        let Some(typing) = self.typing.clone() else {
            return Vec::new();
        };
        let mut stale = Vec::new();
        self.rows.retain(|&entity, (channel, was)| {
            let keep = shown(typing(*channel), now) == *was;
            if !keep {
                stale.push(entity);
            }
            keep
        });
        stale
    }
}

static DRAWN: Mutex<Option<Drawn>> = Mutex::new(None);
/// When the ticker last ran or was started ([`now_ms`]); 0 before the first.
static TICKED: AtomicU32 = AtomicU32::new(0);

fn drawn<R>(f: impl FnOnce(&mut Drawn) -> R) -> R {
    let mut guard = DRAWN.lock().unwrap_or_else(PoisonError::into_inner);
    f(guard.get_or_insert_with(Drawn::default))
}

/// Starts the ticker on `window` unless it runs (the chat's typing line needs it too).
///
/// # Safety
/// `window` is the window of the render that is running now, on the UI thread.
pub unsafe fn ensure_ticker(window: usize) {
    let now = now_ms();
    let last = TICKED.load(Ordering::Acquire);
    if last == 0 || has_come(now, last.wrapping_add(STALE_MS)) {
        // SAFETY: forwarded from the caller's contract.
        if unsafe { frames::start_ticker(window) } {
            TICKED.store(now.max(1), Ordering::Release);
        }
    }
}

/// The ticker's function ([`frames::set_ticker`]): renders again the rows that changed.
pub fn tick(app: usize) {
    // Called from a client callback: a panic must not leave it.
    let _ = std::panic::catch_unwind(|| {
        let now = now_ms();
        TICKED.store(now.max(1), Ordering::Release);
        // The chat's typing line moves its dots on the same ticker.
        crate::hooks::typing::tick(app, now);
        for entity in drawn(|d| d.stale(now)) {
            // SAFETY: called by the frame callback, outside a draw, with the client's
            // `&mut App`, and an entity id a render gave.
            unsafe { frames::notify(app, entity) };
        }
    });
}

/// The indicator as kit nodes: avatars (when `images`), then the dots with `lit` bright. Dots
/// also stand in when only avatars are asked for and none can be drawn.
fn node(indicator: &Indicator, lit: u32, images: bool) -> Node {
    let mut children = Vec::new();
    if images {
        for url in &indicator.avatars {
            children.push(Node::image(url.clone(), AVATAR, AVATAR));
        }
    }
    if indicator.dots || children.is_empty() {
        let dots = (0..3)
            .map(|i| {
                let tone = if i == lit { Tone::Text } else { Tone::Muted };
                Node::dot(tone, DOT)
            })
            .collect();
        children.push(Node::row(2.0, dots));
    }
    Node::row(3.0, children)
}

/// The channel-row surface.
pub struct TypingRowHook<M> {
    memory: M,
    builders: Builders,
    images: bool,
    typing: Arc<Typing>,
}

impl<M: Memory + Send + Sync + 'static> TypingRowHook<M> {
    /// `images`: the builders carry the image functions.
    ///
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `ChannelRowView`'s render, on the thread that drew
    /// it, with the [`RenderCall`] of that render.
    pub unsafe fn new(memory: M, builders: Builders, images: bool, typing: Typing) -> Self {
        TypingRowHook {
            memory,
            builders,
            images,
            typing: Arc::new(typing),
        }
    }

    /// Notes what this row shows, so the ticker can tell when it changes.
    fn remember(&self, call: &RenderCall, channel: u64, what: Shown) {
        let Some(entity) = frames::entity_of(&self.memory, call.cx) else {
            return;
        };
        drawn(|d| {
            if d.rows.len() >= MOST_ROWS && !d.rows.contains_key(&entity) {
                d.rows.clear();
            }
            d.typing = Some(self.typing.clone());
            d.rows.insert(entity, (channel, what));
        });
        let now = now_ms();
        let last = TICKED.load(Ordering::Acquire);
        if last == 0 || has_come(now, last.wrapping_add(STALE_MS)) {
            // SAFETY: the window of the render that is running now, on the UI thread.
            if unsafe { frames::start_ticker(call.window) } {
                TICKED.store(now.max(1), Ordering::Release);
            }
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for TypingRowHook<M> {
    fn after(&self, call: &RenderCall) {
        let Some(channel) = row_channel(&self.memory, call.state) else {
            return;
        };
        let what = shown((self.typing)(channel), now_ms());
        self.remember(call, channel, what.clone());
        let Some((indicator, lit)) = what else {
            return;
        };
        let Some(out) = call.out.checked_add(row().element) else {
            return;
        };
        // Checked before anything is built: an element made for nothing would never be dropped.
        if !holds_element(&self.memory, out) {
            return;
        }
        let kit = KitDraw {
            builders: &self.builders,
            // Nothing here is clickable.
            key_base: 0,
        };
        // SAFETY: what `new` requires of the builders and of when this runs.
        let Some(pinned) = (unsafe { kit.draw(&node(&indicator, lit, self.images)) }) else {
            return;
        };
        let children = [pinned];
        let composed = Composed {
            pinned: Some((&children, AT)),
            ..Composed::default()
        };
        // SAFETY: as above. A refusal leaves the row as the client drew it.
        let _ = unsafe { self.builders.compose(&self.memory, out, &composed) };
    }
}

/// Registers the surface on [`View::ChannelRow`].
///
/// # Safety
/// As [`TypingRowHook::new`].
pub unsafe fn add<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    images: bool,
    typing: Typing,
) {
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { TypingRowHook::new(memory, builders, images, typing) };
    hooks.add(View::ChannelRow, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;

    const STATE: usize = 0x4000;
    const RECORD: usize = 0x9000;
    const CHANNEL: u64 = 1_315_719_335_662_190_733;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
    const WORDS: usize = ROW_2208.element / 8;

    #[derive(Default)]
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

    fn view(row: Row, id: u64, again: u64) -> Words {
        let mut w = Words::default();
        w.0.insert(STATE + row.channel, id);
        w.0.insert(STATE + row.record, RECORD as u64);
        w.0.insert(RECORD + RECORD_ID, again);
        w
    }

    fn dots(channel: u64) -> Option<Indicator> {
        (channel == CHANNEL).then(|| Indicator {
            avatars: Vec::new(),
            dots: true,
        })
    }

    fn run(id: u64) -> ([u64; 4], usize) {
        let mut out = [0u64; WORDS + 4];
        out[WORDS..].copy_from_slice(&ORIGINAL);
        let at = (&raw mut out) as usize;
        let mut words = view(ROW_2208, id, id);
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe { TypingRowHook::new(words, stand_in::BUILDERS, false, Box::new(dots)) };
        hook.after(&RenderCall {
            view: View::ChannelRow,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        });
        (out[WORDS..].try_into().unwrap(), stand_in::take().len())
    }

    #[test]
    fn it_registers_on_the_channel_row_only() {
        let mut hooks = ViewHooks::new();
        // SAFETY: stand-in builders, nothing runs the hook.
        unsafe {
            add(
                &mut hooks,
                Words::default(),
                stand_in::BUILDERS,
                false,
                Box::new(dots),
            )
        };
        assert_eq!(hooks.views(), [View::ChannelRow]);
    }

    #[test]
    fn the_channel_is_read_only_when_both_places_agree() {
        for row in [ROW_2208, ROW_2498] {
            let read = |id, again| channel_at(&view(row, id, again), STATE, row);
            assert_eq!(read(CHANNEL, CHANNEL), Some(CHANNEL));
            assert_eq!(read(CHANNEL, CHANNEL + 1), None);
            assert_eq!(read(42, 42), None);
            assert_eq!(channel_at(&Words::default(), STATE, row), None);
        }
    }

    #[test]
    fn a_channel_with_a_typer_gets_the_dots_and_others_are_left() {
        let (out, calls) = run(CHANNEL);
        assert_ne!(out, ORIGINAL, "the row was composed");
        assert!(calls > 0);
        let (out, calls) = run(CHANNEL + 1);
        assert_eq!(out, ORIGINAL);
        assert_eq!(calls, 0);
    }

    #[test]
    fn rows_are_stale_when_typing_starts_stops_or_the_dot_moves() {
        let typing: Typing = Box::new(dots);
        let mut d = Drawn {
            typing: Some(Arc::new(typing)),
            ..Drawn::default()
        };
        // 1: quiet and drawn so; 2: typing but drawn quiet; 3: drawn typing, now quiet;
        // 4: drawn with the first dot lit.
        d.rows.insert(1, (CHANNEL + 1, None));
        d.rows.insert(2, (CHANNEL, None));
        d.rows.insert(3, (CHANNEL + 1, shown(dots(CHANNEL), 0)));
        d.rows.insert(4, (CHANNEL, shown(dots(CHANNEL), 0)));
        let mut stale = d.stale(0);
        stale.sort_unstable();
        assert_eq!(stale, [2, 3]);
        assert_eq!(d.stale(STEP_MS), [4]);
        assert_eq!(d.rows.len(), 1);
    }
}
