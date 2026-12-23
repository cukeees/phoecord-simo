//! RadialStatus (task P.85) on the client's avatar component, beside ViewIcons' click
//! (`hooks::avatar`): the closures GPUI calls to render `mana_gpui::components::avatar::Avatar`,
//! whose render draws the status dot (`components/avatar_status.rs`). The avatar's render has
//! three callers on Stable 2.0.101321 (Windows), all such closures: the one that takes it from a
//! `RefCell` ([`View::Avatar`], `avatar_render`) and two that take it from a plain `Option`
//! ([`View::Avatar3`], [`View::Avatar4`]). The plain ones are the element's layout path, which the
//! avatars of the member list, the DM list and messages go through; the `RefCell` one never ran
//! there with avatars on screen (1.0.4's log, #723). The hook is on all of them, on every OS.
//!
//! * **Before the render** the avatar is read from its cell ([`avatar::avatar_of`]: its side from
//!   the size byte), and its status byte gets `0xff` ([`avatar::Layout::status_at`], decoded from
//!   the render's code): the `None` the render draws no status dot for, on every avatar (the
//!   plugin's look has no dots). **What the byte held is the client's own status for that
//!   avatar** ([`tone_of_byte`]: online, idle, dnd, offline, streaming, as the client's table of
//!   names and values says); when it held one, that is the ring's. As in Gibbu's theme, only an
//!   avatar that shows a status gets a ring: one whose byte was already `0xff` (the voice list,
//!   message authors, or a dot drawn beside it) gets none. Before, such avatars were looked up by
//!   user id and presence, which was flaky live (rings that came and went in the voice list).
//! * **Gibbu's geometry**: before the render of an avatar that gets a ring its size byte is set
//!   to [`inset_size`]'s (the client's side nearest the box less the ring and the gap on each
//!   side: 32 px box, 24 px picture; 40, 32; 80, 72), so the picture is drawn smaller; after it,
//!   a root padded by what the picture lost (`Builders::centre_in`) holds it, so the footprint
//!   stays whatever the element adds around the picture (a profile's cut-out border), and a round
//!   ring of the status colour, as large as the picture was, is centred on it. Nothing grows past the avatar's footprint.
//!   Where the client has no near side (16, 20, 96, 120, 152 px) the picture keeps its size and
//!   the ring lies on its edge (`Builders::centre_over`).
//! * **The dots beside avatars**: a profile's header, the DM rows and the member list's nodes draw
//!   their own status dot next to an `Avatar` that has none ([`dot`]); their metrics are made
//!   empty, for every user.
//!
//! Where the status byte was not decoded no ring is drawn and the avatars' own dots stay.
//!
//! The log says once each what the hooks saw (`radial status: …`): the first render of each
//! closure with its name, an avatar it could not read, the first dot hidden (with what the status
//! byte held: `0xff` means the avatar shows no status itself), the first dot beside an avatar
//! hidden per size, and the first ring with its geometry. Every [`SUMMARY_EVERY`] ([`SUMMARIES`]
//! times) a line counts the renders per closure, the rings, the avatars with no status of their
//! own, and the dots hidden and emptied.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::avatar::{self, Cell, Seen};
use crate::hooks::element::{Block, Builders};
use crate::hooks::guard::LogFn;
use crate::hooks::style::{Border, Hsla, Length, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use phoecord_plugins::radial_status::{Tone, picture, width};
use std::cell::Cell as StdCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// What the status byte holds for "no status": the render draws no dot.
pub const NO_STATUS: u8 = 0xff;

/// Writes one byte of the client's memory (the status byte); a stand-in in tests.
pub type Poke = fn(usize, u8);

/// Writes `value` at `at` in this process.
pub fn poke(at: usize, value: u8) {
    // SAFETY: `at` is the status byte of an avatar the client is about to render on this thread:
    // inside its cell, which the hook read as not borrowed, and which the client reads only once
    // the render runs, after this write.
    unsafe { (at as *mut u8).write(value) }
}

/// What the avatar's own status byte says, as the client's table names its values (Stable
/// 2.0.101321: `none` 0xff, `online` 0, `idle` 1, `dnd` 2, `offline` 3, `streaming` 4, a table
/// of names and values beside `mana_gpui`'s avatar status). `None` for 0xff and anything else.
pub fn tone_of_byte(byte: u8) -> Option<Tone> {
    match byte {
        0 => Some(Tone::Online),
        1 => Some(Tone::Idle),
        2 => Some(Tone::DoNotDisturb),
        3 => Some(Tone::Offline),
        4 => Some(Tone::Streaming),
        _ => None,
    }
}

/// What the picture of an avatar of `side` pixels loses on each side when drawn at
/// [`inset_size`]'s side: the padding that gives the footprint back.
pub fn inset_pad(side: u16) -> Option<f32> {
    let picture = avatar::SIDES.get(usize::from(inset_size(side)?))?;
    Some((f32::from(side) - f32::from(*picture)) / 2.0)
}

/// The ring for an avatar box of `side` pixels and `tone`, after Gibbu's theme: a circle of
/// [`width`] on the box's own edge (nothing grows past the avatar's footprint), centred over the
/// avatar's element; the picture inside is drawn smaller ([`inset_size`]). It never shrinks (in
/// a box narrower than itself it would turn oval, as on #735's profile popout).
pub fn ring(side: u16, tone: Tone) -> Style {
    let side = f32::from(side);
    Style {
        width: Some(Length::Px(side)),
        height: Some(Length::Px(side)),
        min_width: Some(Length::Px(side)),
        min_height: Some(Length::Px(side)),
        shrink: Some(0.0),
        border: Some(Border {
            width: width(side as u16),
            color: Hsla::rgb(tone.rgb(), 1.0),
        }),
        radius: Some(side / 2.0),
        ..Style::default()
    }
}

/// The size index the picture of an avatar box of `side` pixels is drawn at inside its ring:
/// the client's side nearest below Gibbu's inset ([`picture`]: the box less the ring and the gap
/// on each side), within 4 px under it or 2 px over (a gap of 1 to 5 px). `None` where the
/// client has no such side (16, 20, 96, 120 and 152 px): there the picture keeps its size and
/// the ring lies on its edge.
pub fn inset_size(side: u16) -> Option<u8> {
    let target = picture(side);
    avatar::SIDES
        .iter()
        .enumerate()
        .filter(|&(_, &s)| {
            let s = f32::from(s);
            s < f32::from(side) && s >= target - 4.0 && s <= target + 2.0
        })
        .max_by_key(|&(_, &s)| s)
        .and_then(|(i, _)| u8::try_from(i).ok())
}

/// How often the hook sums up what it did in `loader.log`, and how many times at most.
pub const SUMMARY_EVERY: Duration = Duration::from_secs(10);
pub const SUMMARIES: usize = 6;

/// The time; a stand-in in tests.
pub type Clock = fn() -> Instant;

thread_local! {
    /// The side and tone `before` read, and whether the picture was made smaller, for the `after`
    /// of the same render.
    static PENDING: StdCell<Option<(u16, Tone, bool)>> = const { StdCell::new(None) };
}

/// What the hooks of all the avatar closures share: the counts for the summary.
#[derive(Default)]
pub struct Memo {
    counts: Counts,
    since: Option<Instant>,
    summaries: usize,
}

#[derive(Default)]
struct Counts {
    renders: Vec<(View, usize)>,
    rings: usize,
    inset: usize,
    hidden: usize,
    no_dot: usize,
}

impl Counts {
    fn render(&mut self, view: View) {
        match self.renders.iter_mut().find(|(v, _)| *v == view) {
            Some((_, n)) => *n += 1,
            None => self.renders.push((view, 1)),
        }
    }

    fn line(&self, every: Duration) -> String {
        let renders = self.renders.iter().map(|(_, n)| n).sum::<usize>();
        let views = self
            .renders
            .iter()
            .map(|(v, n)| format!("{} {n}", v.signature()))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "radial status: last {} s: {renders} avatar renders ({views}), {} rings ({} with the \
             picture drawn smaller), {} avatars with no status of their own (no ring); dots: {} \
             hidden, {} beside avatars emptied",
            every.as_secs(),
            self.rings,
            self.inset,
            self.no_dot,
            self.hidden,
            dot::emptied()
        )
    }
}

/// The ring surface.
pub struct RingHook<M> {
    memory: M,
    builders: Builders,
    status_at: Option<usize>,
    poke: Poke,
    cell: Cell,
    log: LogFn,
    clock: Clock,
    memo: Arc<Mutex<Memo>>,
    /// Whether each of [`Said`]'s lines was logged.
    said: Arc<[AtomicBool; SAID]>,
    /// Whether this closure's first render was logged.
    rendered: AtomicBool,
    off: Arc<AtomicBool>,
}

/// The lines the hooks log once each.
#[derive(Clone, Copy)]
enum Said {
    NoAvatar,
    Ring,
    Hidden,
    NoDot,
}

const SAID: usize = 4;

impl<M> RingHook<M>
where
    M: Memory + Send + Sync + 'static,
{
    /// `status_at`: the avatar's status byte; `None` draws no ring and leaves the client's dot.
    ///
    /// # Safety
    /// `builders` must be the client's own functions (with the style functions), the hook may
    /// run only around the avatar's render closure, on the thread that draws it, with the
    /// [`RenderCall`] of that call, and `poke` must write the client's memory at the address it
    /// is given.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        status_at: Option<usize>,
        poke: Poke,
        log: LogFn,
    ) -> Self {
        RingHook {
            memory,
            builders,
            status_at,
            poke,
            cell: Cell::Ref,
            log,
            clock: Instant::now,
            memo: Arc::default(),
            said: Arc::new([const { AtomicBool::new(false) }; SAID]),
            rendered: AtomicBool::new(false),
            off: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Logs `line` the first time `which` is seen by any of the sharing hooks.
    fn once(&self, which: Said, line: impl FnOnce() -> String) {
        if !self.said[which as usize].swap(true, Ordering::AcqRel) {
            (self.log)(&line());
        }
    }

    fn memo(&self) -> std::sync::MutexGuard<'_, Memo> {
        self.memo.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Logs the counts every [`SUMMARY_EVERY`], [`SUMMARIES`] times.
    fn summary(&self, now: Instant) {
        let mut memo = self.memo();
        let since = *memo.since.get_or_insert(now);
        if memo.summaries >= SUMMARIES || now.saturating_duration_since(since) < SUMMARY_EVERY {
            return;
        }
        let line = memo.counts.line(SUMMARY_EVERY);
        memo.counts = Counts::default();
        memo.since = Some(now);
        memo.summaries += 1;
        drop(memo);
        (self.log)(&line);
    }

    /// Rings the avatar at `at` after its render: first its picture is made smaller (its size
    /// byte set to [`inset_size`]'s, where the client has such a side and the byte's place is
    /// known), so the ring and the gap
    /// fit inside the box as in Gibbu's theme.
    fn pend(&self, at: usize, side: u16, tone: Tone) {
        let size = inset_size(side).zip(avatar::size_to_write());
        let inset = size.is_some_and(|(index, size_at)| {
            (self.poke)(at + size_at, index);
            true
        });
        if inset {
            self.memo().counts.inset += 1;
        }
        PENDING.with(|p| p.set(Some((side, tone, inset))));
    }

    /// Hides the dot: `0xff` in the status byte; logs once what the byte held, and returns it.
    fn hide_dot(&self, at: usize) -> Option<u8> {
        let byte = self.status_at?;
        let mut was = [0u8; 1];
        let read = self.memory.read(at + byte, &mut was);
        (self.poke)(at + byte, NO_STATUS);
        if read && was[0] == NO_STATUS {
            self.memo().counts.no_dot += 1;
            self.once(Said::NoDot, || {
                format!(
                    "radial status: an avatar's status byte (+{byte:#x}) was already 0xff: \
                     client draws no dot on it, a dot beside it comes from elsewhere"
                )
            });
        } else {
            self.memo().counts.hidden += 1;
            self.once(Said::Hidden, || {
                format!(
                    "radial status: first dot hidden (status byte +{byte:#x} was {}, now 0xff)",
                    if read {
                        format!("{:#04x}", was[0])
                    } else {
                        "unreadable".to_owned()
                    }
                )
            });
        }
        read.then_some(was[0])
    }
}

impl<M> ViewHook for RingHook<M>
where
    M: Memory + Send + Sync + 'static,
{
    fn before(&self, call: &RenderCall) {
        PENDING.with(|p| p.set(None));
        if self.off.load(Ordering::Acquire) {
            return;
        }
        let now = (self.clock)();
        self.summary(now);
        self.memo().counts.render(call.view);
        let read = avatar::avatar_of(&self.memory, call.state, self.cell);
        if !self.rendered.swap(true, Ordering::AcqRel) {
            (self.log)(&format!(
                "radial status: first avatar render ({}, {:?} cell: {})",
                call.view.signature(),
                self.cell,
                match &read {
                    Ok((_, side)) => format!("{side} px"),
                    Err(seen) => format!("{seen:?}"),
                }
            ));
        }
        let (at, side) = match read {
            Ok(read) => read,
            Err(seen) => {
                // An empty or borrowed cell is common; only a size past the table is news.
                if let Seen::OddSize(_) = seen {
                    self.once(Said::NoAvatar, || {
                        format!("radial status: an avatar was not read ({seen:?})")
                    });
                }
                return;
            }
        };
        // The plugin's look has no status dots: the avatar's own goes for every user, as the
        // dots beside avatars do ([`dot`]). What it held is the client's own status for this
        // avatar: the ring's. An avatar that shows no status gets no ring (Gibbu's theme).
        if let Some(tone) = self.hide_dot(at).and_then(tone_of_byte) {
            self.pend(at, side, tone);
        }
    }

    fn after(&self, call: &RenderCall) {
        let Some((side, tone, inset)) = PENDING.with(|p| p.take()) else {
            return;
        };
        let style = ring(side, tone);
        let block = Block {
            style,
            click: None,
            children: &[],
            hover: Default::default(),
            id: None,
        };
        let element = [
            self.memory.word(call.out + 8).unwrap_or(0),
            self.memory.word(call.out + 16).unwrap_or(0),
        ];
        // SAFETY: what `new` requires: the client's builders, right after the avatar's render
        // wrote its element to `out`, on the UI thread.
        let done = unsafe {
            self.builders.block(&block).and_then(|built| {
                // The picture was drawn smaller: the root's padding gives back what it lost, so
                // the footprint stays and everything stays centred on the element (a profile's
                // avatar is larger than its picture by its cut-out border; #746 fixed the root at
                // the picture's side, which put the ring up and left of the border there).
                let keep = inset.then(|| inset_pad(side)).flatten();
                self.builders
                    .centre_in(&self.memory, call.out, &[built.element], keep)
            })
        };
        match done {
            Ok(true) => {
                self.memo().counts.rings += 1;
                self.once(Said::Ring, || {
                    format!(
                        "radial status: first ring drawn ({side} px, {}; a {side}x{side} px \
                         circle, border {} px #{:06x}, {}, centred over the avatar's element \
                         {:#x} (vtable {:#x}), {})",
                        tone.id(),
                        width(side),
                        tone.rgb(),
                        match inset {
                            true => format!(
                                "the picture drawn at {} px in a {side} px box",
                                inset_size(side)
                                    .and_then(|i| avatar::SIDES.get(usize::from(i)))
                                    .copied()
                                    .unwrap_or(side)
                            ),
                            false => "the picture at its own size".to_owned(),
                        },
                        element[0],
                        element[1],
                        call.view.signature()
                    )
                });
            }
            Ok(false) => self.once(Said::Ring, || {
                "radial status: the ring was built but the avatar's element took no cover"
                    .to_owned()
            }),
            Err(e) => {
                if !self.off.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!("radial status: off ({e:?})"));
                }
            }
        }
    }
}

/// The avatar closures the ring is on, with how each keeps the avatar: [`View::Avatar`] and its
/// twin ([`View::Avatar2`], Linux 2.0.101321) in a `RefCell`, and the two that keep it in a plain
/// cell ([`View::Avatar3`], [`View::Avatar4`]), on every OS: on Windows Stable 2.0.101321 the
/// member list's, the DM list's and the messages' avatars are drawn through those two. A closure
/// a build does not have is turned off by the view wrap, which logs it (`view wrap:
/// avatar_render_N off (…)`).
pub const VIEWS: [(View, Cell); 4] = [
    (View::Avatar, Cell::Ref),
    (View::Avatar2, Cell::Ref),
    (View::Avatar3, Cell::Plain),
    (View::Avatar4, Cell::Plain),
];

/// Registers the surface on [`VIEWS`].
///
/// # Safety
/// As [`RingHook::new`].
pub unsafe fn add<M>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    status_at: Option<usize>,
    log: LogFn,
) where
    M: Memory + Clone + Send + Sync + 'static,
{
    // One memo, one set of once-lines and one off switch for every closure: an avatar may be
    // drawn by any of them.
    let memo: Arc<Mutex<Memo>> = Arc::default();
    let said = Arc::new([const { AtomicBool::new(false) }; SAID]);
    let off = Arc::new(AtomicBool::new(false));
    for (view, cell) in VIEWS {
        // SAFETY: forwarded from the caller's contract; `poke` writes this process.
        let mut hook =
            unsafe { RingHook::new(memory.clone(), builders, status_at, poke, log.clone()) };
        hook.cell = cell;
        hook.memo = memo.clone();
        hook.said = said.clone();
        hook.off = off.clone();
        hooks.add(view, hook);
    }
}

/// The profile's custom status bubble without its tail (P.85): the bubble
/// (`discord_desktop_profile::nav::profile::status_bubble::Hosted`, a leyline tree lowered to
/// GPUI elements) draws small "thought" circles that stand out of its box toward the avatar, on
/// the ring. After each render of the bubble (its closures [`View::StatusBubble`] and
/// [`View::StatusBubble2`], sigs' `status_bubble_closures`) its element is put in a box as large
/// as itself that draws nothing outside ([`Builders::clip`]): the bubble stays, the circles go.
/// The bubble only shows on a profile, whose avatar has its ring.
pub struct BubbleHook<M> {
    memory: M,
    builders: Builders,
    log: LogFn,
    said: AtomicBool,
    off: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> BubbleHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (with the style functions), and the hook
    /// may run only after the bubble's render closures, on the thread that draws it.
    pub unsafe fn new(memory: M, builders: Builders, log: LogFn) -> Self {
        BubbleHook {
            memory,
            builders,
            log,
            said: AtomicBool::new(false),
            off: AtomicBool::new(false),
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for BubbleHook<M> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: what `new` requires: the client's builders, right after the bubble's render
        // wrote its element to `out`, on the UI thread.
        match unsafe { self.builders.clip(&self.memory, call.out) } {
            Ok(true) => {
                if !self.said.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!(
                        "radial status: the status bubble's tail hidden (its element in a box of \
                         its own size that clips, {})",
                        call.view.signature()
                    ));
                }
            }
            Ok(false) => {
                if !self.off.swap(true, Ordering::AcqRel) {
                    (self.log)(
                        "radial status: the status bubble's tail stays (its box took no clip)",
                    );
                }
            }
            Err(e) => {
                if !self.off.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!(
                        "radial status: the status bubble's tail stays ({e:?})"
                    ));
                }
            }
        }
    }
}

/// Registers [`BubbleHook`] on both of the bubble's render closures.
///
/// # Safety
/// As [`BubbleHook::new`].
pub unsafe fn add_bubble<M>(hooks: &mut ViewHooks, memory: M, builders: Builders, log: LogFn)
where
    M: Memory + Clone + Send + Sync + 'static,
{
    // SAFETY: forwarded from the caller's contract.
    let hook = Arc::new(unsafe { BubbleHook::new(memory, builders, log) });
    for view in [View::StatusBubble, View::StatusBubble2] {
        hooks.add(view, SharedBubble(hook.clone()));
    }
}

/// One [`BubbleHook`] on both closures, so it logs and turns off once in all.
struct SharedBubble<M>(Arc<BubbleHook<M>>);

impl<M: Memory + Send + Sync + 'static> ViewHook for SharedBubble<M> {
    fn after(&self, call: &RenderCall) {
        self.0.after(call);
    }
}

/// The status dots drawn beside an avatar rather than by it (a profile's header, the DM rows, the
/// member list's nodes on Stable 2.0.101321): each takes its place and size from one function,
/// `metrics(out: &mut [f32; 5], size: u8, bool, bool) -> out` (sigs' `status_dot_metrics`): its
/// place, width, height and corner radius. The detour lets it run and then gives the dot no width,
/// height or radius, so it is drawn as nothing; the avatar's own dot is hidden through its status
/// byte instead. The ring stands for the status where the user's is known; elsewhere the dot is
/// gone without one (the plugin's look: no status dots).
pub mod dot {
    /// The metrics' floats: x, y, width, height, radius.
    pub const FLOATS: usize = 5;

    /// The metrics with the dot made empty: its place kept, no size.
    pub fn hidden(mut metrics: [f32; FLOATS]) -> [f32; FLOATS] {
        metrics[2] = 0.0;
        metrics[3] = 0.0;
        metrics[4] = 0.0;
        metrics
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    pub use install::prepare;

    /// How many dots beside avatars the detour emptied since the last call (0 where it is not
    /// in place).
    pub fn emptied() -> usize {
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            install::EMPTIED.swap(0, std::sync::atomic::Ordering::Relaxed)
        }
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            0
        }
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    mod install {
        use super::{FLOATS, hidden};
        use crate::hook::{HookError, HookSet};
        use crate::hooks::guard::LogFn;
        use std::sync::OnceLock;
        use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

        /// `metrics(out, size, bool, bool) -> out`, Win64.
        type MetricsFn = unsafe extern "C" fn(*mut f32, u8, u8, u8) -> *mut f32;

        static ORIGINAL: OnceLock<MetricsFn> = OnceLock::new();
        pub(super) static EMPTIED: AtomicUsize = AtomicUsize::new(0);
        static LOG: OnceLock<LogFn> = OnceLock::new();
        static SIZES: AtomicU32 = AtomicU32::new(0);

        /// Adds the detour over the metrics at `target` to `set` (installed with the set).
        ///
        /// # Safety
        /// `target` must be the status dot's metrics the structural locator found in this
        /// image: a Win64 function of `MetricsFn`'s signature that writes five `f32`s to `out`.
        pub unsafe fn prepare(
            set: &mut HookSet,
            target: usize,
            log: LogFn,
        ) -> Result<(), HookError> {
            // SAFETY: forwarded from the caller's contract; the detour has the signature and ABI
            // of the function it replaces.
            let hook = unsafe { set.add(target as *const (), metrics as MetricsFn as *const ()) }?;
            // SAFETY: the trampoline runs the original with its own signature.
            let original = unsafe { std::mem::transmute::<*const (), MetricsFn>(hook.original()) };
            let _ = ORIGINAL.set(original);
            let _ = LOG.set(log);
            Ok(())
        }

        unsafe extern "C" fn metrics(out: *mut f32, size: u8, a: u8, b: u8) -> *mut f32 {
            let Some(original) = ORIGINAL.get() else {
                return out;
            };
            // SAFETY: the client's own call, passed on unchanged; the original writes the five
            // floats at `out`.
            let ret = unsafe { original(out, size, a, b) };
            if out.is_null() {
                return ret;
            }
            // SAFETY: `out` is the client's `[f32; 5]` the original has just written; it is only
            // read and written back whole, on the calling thread.
            unsafe {
                let floats = out.cast::<[f32; FLOATS]>();
                let was = floats.read_unaligned();
                floats.write_unaligned(hidden(was));
                EMPTIED.fetch_add(1, Ordering::Relaxed);
                // Once per size index (16 of them): which avatars' dots go through here.
                let bit = 1u32 << (size & 31);
                if SIZES.fetch_or(bit, Ordering::AcqRel) & bit == 0
                    && let Some(log) = LOG.get()
                {
                    log(&format!(
                        "radial status: a status dot beside an avatar hidden (size index \
                         {size}, first of its size; it was {:.1}x{:.1} px at {:.1}, {:.1})",
                        was[2], was[3], was[0], was[1]
                    ));
                }
            }
            ret
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::avatar::{AVATAR_AT, AVATAR_LEN, SIZE_AT};
    use crate::hooks::element::stand_in;
    use phoecord_plugins::radial_status::Tone;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    const LINK: &str = "https://cdn.discordapp.com/avatars/715548813896581222/a_0f9e.webp?size=40";
    const STATE: usize = 0x1000;
    const CELL: usize = 0x2000;
    const TEXT: usize = 0x9000;
    const STATUS_AT: usize = 0x175;

    #[derive(Default, Clone)]
    struct Bytes(HashMap<usize, u8>);

    impl Bytes {
        fn put(&mut self, at: usize, bytes: &[u8]) {
            for (i, b) in bytes.iter().enumerate() {
                self.0.insert(at + i, *b);
            }
        }
        fn put_word(&mut self, at: usize, w: u64) {
            self.put(at, &w.to_le_bytes());
        }
    }

    impl Memory for Bytes {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.iter_mut().enumerate().all(|(i, b)| {
                self.0.get(&(addr + i)).is_some_and(|v| {
                    *b = *v;
                    true
                })
            })
        }
    }

    /// A 40 px avatar (size index 4) whose link is at its fourth word.
    fn avatar(link: &str) -> Bytes {
        let mut m = Bytes::default();
        m.put_word(STATE, CELL as u64);
        m.put_word(CELL, 0);
        let avatar = CELL + AVATAR_AT;
        m.put(avatar, &[0u8; AVATAR_LEN]);
        m.put(avatar + SIZE_AT, &[4]);
        // No status of its own: the avatar's dot is drawn beside it, or not at all.
        m.put(avatar + STATUS_AT, &[NO_STATUS]);
        m.put_word(avatar + 3 * 8, TEXT as u64);
        m.put_word(avatar + 4 * 8, link.len() as u64);
        m.put(TEXT, link.as_bytes());
        m
    }

    /// The same avatar in a plain `Option` cell (`avatar_render_3`/`_4`): no borrow flag, the
    /// avatar from the cell's start.
    fn plain_avatar(link: &str) -> Bytes {
        let mut m = Bytes::default();
        m.put_word(STATE, CELL as u64);
        m.put(CELL, &[0u8; AVATAR_LEN]);
        m.put(CELL + SIZE_AT, &[4]);
        m.put(CELL + STATUS_AT, &[NO_STATUS]);
        m.put_word(CELL + 3 * 8, TEXT as u64);
        m.put_word(CELL + 4 * 8, link.len() as u64);
        m.put(TEXT, link.as_bytes());
        m
    }

    thread_local! {
        /// The bytes `record` was asked to write, per test thread (tests run in parallel).
        static POKED: std::cell::RefCell<Vec<(usize, u8)>> =
            const { std::cell::RefCell::new(Vec::new()) };
    }

    fn record(at: usize, value: u8) {
        POKED.with(|p| p.borrow_mut().push((at, value)));
    }

    fn poked() -> Vec<(usize, u8)> {
        POKED.with(|p| std::mem::take(&mut *p.borrow_mut()))
    }

    fn call(out: usize) -> RenderCall {
        call_on(View::Avatar, out)
    }

    fn call_on(view: View, out: usize) -> RenderCall {
        RenderCall {
            view,
            out,
            state: STATE,
            window: 0,
            cx: 0,
        }
    }

    fn hook(m: Bytes) -> RingHook<Bytes> {
        let log: LogFn = Arc::new(|_| {});
        // SAFETY: the stand-in builders over buffers of this test; `record` writes nothing.
        unsafe { RingHook::new(m, stand_in::BUILDERS, Some(STATUS_AT), record, log) }
    }

    /// One render of `h` into a real element slot (the stand-in builders write it); the pokes.
    fn render(h: &mut RingHook<Bytes>) -> Vec<(usize, u8)> {
        let mut out = [0x11usize, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        for (i, w) in out.iter().enumerate() {
            h.memory.put_word(at + 8 * i, *w as u64);
        }
        poked();
        h.before(&call(at));
        h.after(&call(at));
        stand_in::take();
        assert!(!h.off.load(Ordering::Acquire), "the hook stays on");
        poked()
    }

    fn lines_of(lines: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        std::mem::take(&mut *lines.lock().unwrap())
    }

    fn logging() -> (LogFn, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let log: LogFn = {
            let lines = lines.clone();
            Arc::new(move |l: &str| lines.lock().unwrap().push(l.to_owned()))
        };
        (log, lines)
    }

    #[test]
    fn an_avatar_with_no_status_of_its_own_gets_no_ring_whoever_it_is() {
        // A user's own picture link, as message authors and the voice list have, but no status.
        let mut h = hook(avatar(LINK));
        assert_eq!(render(&mut h), [(CELL + AVATAR_AT + STATUS_AT, NO_STATUS)]);
        assert_eq!(h.memo().counts.rings, 0);
        assert_eq!(h.memo().counts.no_dot, 1);
        // An empty cell: nothing at all.
        let mut h = hook(Bytes::default());
        assert!(render(&mut h).is_empty());
    }

    #[test]
    fn what_the_hook_saw_is_logged_once_each() {
        let (log, lines) = logging();
        let mut m = avatar(LINK);
        m.put(CELL + AVATAR_AT + STATUS_AT, &[2]);
        // SAFETY: as in `hook`.
        let mut h = unsafe { RingHook::new(m, stand_in::BUILDERS, Some(STATUS_AT), record, log) };
        for _ in 0..3 {
            render(&mut h);
        }
        let lines = lines_of(&lines);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].contains("first avatar render (avatar_render, Ref cell: 40 px)"));
        assert!(lines[1].contains("first dot hidden (status byte +0x175 was 0x02, now 0xff)"));
        assert!(
            lines[2].contains("first ring drawn (40 px, dnd;"),
            "{lines:?}"
        );
    }

    thread_local! {
        static NOW: StdCell<Option<Instant>> = const { StdCell::new(None) };
    }

    fn now() -> Instant {
        NOW.with(|n| *n.get().get_or_insert_with(Instant::now))
    }

    fn later(by: Duration) {
        NOW.with(|n| n.set(Some(now() + by)));
    }

    #[test]
    fn the_summary_counts_since_the_last_one() {
        let (log, lines) = logging();
        let mut m = avatar(LINK);
        m.put(CELL + AVATAR_AT + STATUS_AT, &[0]);
        // SAFETY: as in `hook`.
        let mut h = unsafe { RingHook::new(m, stand_in::BUILDERS, Some(STATUS_AT), record, log) };
        h.clock = now;
        render(&mut h);
        render(&mut h);
        later(SUMMARY_EVERY);
        render(&mut h);
        let lines = lines_of(&lines);
        let summary = lines.iter().find(|l| l.contains("avatar renders")).unwrap();
        assert!(
            summary.contains("2 avatar renders (avatar_render 2), 2 rings (2 with the picture"),
            "{summary}"
        );
        assert!(summary.contains("dots: 2 hidden"), "{summary}");
    }

    #[test]
    fn an_avatar_in_a_plain_cell_loses_the_dot_and_gets_a_ring() {
        let original = [0x44usize, 0x55, 0x66, 0];
        let mut out = original;
        let at = (&raw mut out) as usize;
        let mut m = plain_avatar(LINK);
        m.put(CELL + STATUS_AT, &[0]);
        for (i, w) in original.iter().enumerate() {
            m.put_word(at + 8 * i, *w as u64);
        }
        poked();
        let mut h = hook(m);
        h.cell = Cell::Plain;
        stand_in::take();
        h.before(&call_on(View::Avatar3, at));
        h.after(&call_on(View::Avatar3, at));
        stand_in::take();
        // The dot goes, and the 40 px picture is drawn at 32 px (size index 3) inside the ring.
        assert_eq!(
            poked(),
            [(CELL + STATUS_AT, NO_STATUS), (CELL + SIZE_AT, 3)]
        );
        assert_ne!(out, original, "the avatar is covered");
    }

    #[test]
    fn an_empty_plain_cell_is_left_alone() {
        let mut m = plain_avatar(LINK);
        m.put_word(CELL, u64::MAX - 1);
        poked();
        let mut h = hook(m);
        h.cell = Cell::Plain;
        stand_in::take();
        h.before(&call_on(View::Avatar4, 0x7000));
        h.after(&call_on(View::Avatar4, 0x7000));
        assert!(poked().is_empty());
        assert!(stand_in::take().is_empty());
    }

    #[test]
    fn the_bubble_is_put_in_a_box_that_clips_and_said_once() {
        let original = [0x11usize, 0x22, 0x33, 0];
        let mut out = original;
        let at = (&raw mut out) as usize;
        let mut m = Bytes::default();
        for (i, w) in original.iter().enumerate() {
            m.put_word(at + 8 * i, *w as u64);
        }
        let (log, lines) = logging();
        // SAFETY: the stand-in builders over buffers of this test.
        let h = unsafe { BubbleHook::new(m, stand_in::BUILDERS, log) };
        stand_in::take();
        h.after(&call_on(View::StatusBubble, at));
        let calls = stand_in::take();
        assert_ne!(out, original, "the bubble is wrapped");
        assert!(calls.iter().any(|c| matches!(
            c,
            stand_in::Call::Push {
                child: [0x11, 0x22, 0x33, 0],
                ..
            }
        )));
        let lines = lines_of(&lines);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("tail hidden"), "{lines:?}");
        // Not an element: off, said once.
        let (log, lines) = logging();
        // SAFETY: as above.
        let h = unsafe { BubbleHook::new(Bytes::default(), stand_in::BUILDERS, log) };
        h.after(&call_on(View::StatusBubble2, 0x7000));
        h.after(&call_on(View::StatusBubble2, 0x7000));
        assert_eq!(lines_of(&lines).len(), 1);
    }

    #[test]
    fn the_ring_is_on_every_avatar_closure_on_every_os() {
        let mut hooks = ViewHooks::new();
        let log: LogFn = Arc::new(|_| {});
        // SAFETY: registered only, never run.
        unsafe {
            add(
                &mut hooks,
                Bytes::default(),
                stand_in::BUILDERS,
                Some(STATUS_AT),
                log,
            );
        }
        assert_eq!(
            hooks.views(),
            [View::Avatar, View::Avatar2, View::Avatar3, View::Avatar4]
        );
        assert!(
            VIEWS.iter().all(|&(view, cell)| (cell == Cell::Plain)
                == matches!(view, View::Avatar3 | View::Avatar4))
        );
    }

    #[test]
    fn the_dot_hiding_says_what_the_status_byte_held() {
        let (log, lines) = logging();
        let at = CELL + AVATAR_AT;
        for (byte, says) in [(2u8, "was 0x02, now 0xff"), (NO_STATUS, "was already 0xff")] {
            let mut m = avatar(LINK);
            m.put(at + STATUS_AT, &[byte]);
            // SAFETY: as in `hook`.
            let mut h = unsafe {
                RingHook::new(m, stand_in::BUILDERS, Some(STATUS_AT), record, log.clone())
            };
            render(&mut h);
            let lines = lines_of(&lines);
            assert!(lines.iter().any(|l| l.contains(says)), "{lines:?}");
        }
    }

    #[test]
    fn the_avatars_own_status_rings_it_without_a_user() {
        const NO_LINK: &str = "https://cdn.discordapp.com/embed/avatars/1.png?size=40&xxxxxxxxxxxx";
        for (byte, tone) in [
            (0u8, Tone::Online),
            (1, Tone::Idle),
            (2, Tone::DoNotDisturb),
            (3, Tone::Offline),
            (4, Tone::Streaming),
        ] {
            let mut m = plain_avatar(NO_LINK);
            m.put(CELL + STATUS_AT, &[byte]);
            // No user and no model: the byte alone decides.
            let mut h = hook(m);
            h.cell = Cell::Plain;
            assert_eq!(
                render(&mut h),
                [(CELL + STATUS_AT, NO_STATUS), (CELL + SIZE_AT, 3)]
            );
            assert_eq!(h.memo().counts.inset, 1, "{tone:?}");
            assert_eq!(h.memo().counts.rings, 1, "{tone:?}");
            assert_eq!(tone_of_byte(byte), Some(tone));
        }
        assert_eq!(tone_of_byte(NO_STATUS), None);
        assert_eq!(tone_of_byte(5), None);
        assert_eq!(
            ring(32, Tone::Offline).border.unwrap().color,
            Hsla::rgb(0x80848e, 1.0)
        );
    }

    #[test]
    fn the_picture_is_drawn_at_the_clients_side_nearest_gibbus_inset() {
        // (box, picture): the box less a 2 px ring and a 2 px gap (3 px from 80 px up) on each
        // side, at the client's nearest side.
        let at = |side: u16| inset_size(side).map(|i| avatar::SIDES[usize::from(i)]);
        assert_eq!(at(16), None);
        assert_eq!(at(20), None);
        assert_eq!(at(24), Some(16));
        assert_eq!(at(32), Some(24));
        assert_eq!(at(40), Some(32));
        assert_eq!(at(48), Some(40));
        assert_eq!(at(56), Some(48));
        assert_eq!(at(72), Some(60));
        assert_eq!(at(80), Some(72));
        // No side of the client's near enough: the picture keeps its size.
        assert_eq!(at(96), None);
        assert_eq!(at(120), None);
        assert_eq!(at(152), None);
    }

    #[test]
    fn the_root_is_padded_by_what_the_picture_lost() {
        // A list's 32 px avatar: 24 px picture + 4 px each side = 32 px, as before; a profile's
        // 80 px avatar with its cut-out border keeps border + 80 px, the ring centred on it.
        assert_eq!(inset_pad(32), Some(4.0));
        assert_eq!(inset_pad(40), Some(4.0));
        assert_eq!(inset_pad(72), Some(6.0));
        assert_eq!(inset_pad(80), Some(4.0));
        assert_eq!(inset_pad(16), None);
    }

    #[test]
    fn a_dot_beside_an_avatar_keeps_its_place_and_loses_its_size() {
        assert_eq!(
            dot::hidden([28.0, 28.0, 12.0, 12.0, 6.0]),
            [28.0, 28.0, 0.0, 0.0, 0.0]
        );
    }

    #[test]
    fn the_ring_is_as_large_as_the_avatar_and_round() {
        // On the 40 px box's own edge: 40 px across, round, never shrunk.
        let style = ring(40, Tone::DoNotDisturb);
        assert_eq!(style.width, Some(Length::Px(40.0)));
        assert_eq!(style.height, Some(Length::Px(40.0)));
        assert_eq!(style.min_width, Some(Length::Px(40.0)));
        assert_eq!(style.shrink, Some(0.0));
        assert_eq!(style.radius, Some(20.0));
        let border = style.border.unwrap();
        assert_eq!(border.width, 2.0);
        assert_eq!(border.color, Hsla::rgb(0xf23f43, 1.0));
    }
}
