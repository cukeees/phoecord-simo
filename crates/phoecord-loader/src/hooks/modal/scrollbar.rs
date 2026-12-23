//! The bar at the right of a long list ([`super::listing`]), as Vencord's window has it: where the
//! list is scrolled to and how much of it shows. It only shows; the wheel moves the list.
//!
//! GPUI draws no bar of its own. Its `ScrollHandle` (`phoecord_sigs::locate::scroll`) says where
//! the block that tracks it is scrolled to and how large it was laid out, so the list gets one,
//! and the bar is a block placed from what the handle said after the last frame. The window is
//! drawn again on every frame, so the bar follows the list. A build where the handle is not found
//! has the list without its bar.
//!
//! GPUI moves a list by a whole wheel step at once. Here a step says where the list goes, and
//! each frame takes it a part of the way ([`Glide`]), as a browser scrolls.

use crate::hooks::element::{Block, Builders, Child};
use crate::hooks::style::{Hsla, Length, Style};
use phoecord_sigs::locate::scroll::ScrollHandle;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

/// Its width and its distance from the list's right edge, in pixels at 100 % zoom.
const WIDTH: f32 = 4.0;
const RIGHT: f32 = 2.0;
/// The least it is long, in pixels as drawn.
const LEAST: f32 = 24.0;
const COLOR: u32 = 0x62_61_67;

/// What a handle says of its block, in pixels as drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Scrolled {
    /// How far down it is.
    by: f32,
    /// The most it goes down.
    most: f32,
    /// The block's height.
    height: f32,
}

impl Scrolled {
    /// The bar's top and length; `None` where everything shows, or for no sane reading.
    fn bar(self) -> Option<(f32, f32)> {
        let Scrolled { by, most, height } = self;
        let sane = [by, most, height].iter().all(|v| v.is_finite());
        if !sane || most < 1.0 || height <= LEAST {
            return None;
        }
        let length = (height * height / (height + most)).max(LEAST);
        Some(((by / most).clamp(0.0, 1.0) * (height - length), length))
    }
}

/// How fast a list gets where the wheel sent it: the seconds in which about two thirds of the way
/// that is left are done.
const GLIDE: f32 = 0.05;
/// Nearer than this, in pixels as drawn, it is there.
const THERE: f32 = 0.5;
/// The longest a frame counts for, in seconds: after a pause the list still glides.
const LONGEST_FRAME: f32 = 0.05;

/// A list on its way to where the wheel sent it. Both are how far down, as [`Scrolled::by`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Glide {
    /// Where the last frame put it.
    shown: f32,
    /// Where it goes.
    target: f32,
}

impl Glide {
    const TOP: Glide = Glide {
        shown: 0.0,
        target: 0.0,
    };

    /// The next frame, `seconds` after the last. What moved the list since then (the wheel, or
    /// the client keeping it inside a list that got shorter) moves the target by as much.
    fn step(self, now: Scrolled, seconds: f32) -> Glide {
        let Scrolled { by, most, .. } = now;
        if !by.is_finite() || !most.is_finite() || most < 0.0 {
            return self;
        }
        let target = (self.target + (by - self.shown)).clamp(0.0, most);
        let from = self.shown.clamp(0.0, most);
        let part = 1.0 - (-seconds.clamp(0.0, LONGEST_FRAME) / GLIDE).exp();
        let shown = from + (target - from) * part;
        let shown = if (target - shown).abs() < THERE {
            target
        } else {
            shown
        };
        Glide { shown, target }
    }
}

/// The open list's way, and when its last frame was.
static GLIDING: Mutex<(Glide, Option<Instant>)> = Mutex::new((Glide::TOP, None));

/// A handle of the client's and where its parts are.
#[derive(Clone, Copy)]
pub(super) struct Tracked {
    /// The `Rc`'s allocation.
    handle: usize,
    at: ScrollHandle,
}

/// The handle of the list that is open: one for the process, made when it is first needed.
static HANDLE: AtomicUsize = AtomicUsize::new(0);
/// The modal it was last drawn in ([`crate::ui::modal::ModalView::seq`]; they count from 1).
static OPENED: AtomicU64 = AtomicU64::new(0);

/// Where this build keeps a handle's parts, its functions as addresses.
fn layout() -> Option<ScrollHandle> {
    static AT: OnceLock<Option<ScrollHandle>> = OnceLock::new();
    *AT.get_or_init(|| {
        let found = *crate::structural::layouts()?.scroll_handle.as_ref().ok()?;
        let base = base()?;
        Some(ScrollHandle {
            new: base + found.new,
            set_offset: base + found.set_offset,
            ..found
        })
    })
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn base() -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    // SAFETY: a null name returns the host exe's base, mapped for the life of the process.
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    (base != 0).then_some(base)
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
fn base() -> Option<usize> {
    None
}

/// The handle for the list of the modal `seq`, at its top when that one was not drawn before.
///
/// # Safety
/// On the client's UI thread, during a draw.
pub(super) unsafe fn tracked(seq: u64) -> Option<Tracked> {
    let at = layout()?;
    let mut handle = HANDLE.load(Ordering::Relaxed);
    if handle == 0 {
        // SAFETY: `ScrollHandle::new` as located: no arguments, the `Rc` in the return register.
        handle = unsafe {
            let new: unsafe extern "C-unwind" fn() -> usize = std::mem::transmute(at.new);
            new()
        };
        if handle == 0 {
            return None;
        }
        // Never dropped here, so the process keeps it.
        HANDLE.store(handle, Ordering::Relaxed);
    }
    let tracked = Tracked { handle, at };
    let mut gliding = GLIDING.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    if OPENED.swap(seq, Ordering::Relaxed) != seq {
        // SAFETY: the client's handle, on its UI thread, which has nothing of it borrowed now.
        unsafe { tracked.put(0.0) };
        *gliding = (Glide::TOP, Some(now));
    } else {
        let seconds = gliding.1.map_or(0.0, |last| (now - last).as_secs_f32());
        // SAFETY: as above.
        let next = gliding.0.step(unsafe { tracked.read() }, seconds);
        // SAFETY: as above.
        unsafe { tracked.put(next.shown) };
        *gliding = (next, Some(now));
    }
    Some(tracked)
}

impl Tracked {
    /// The offset's `y`, which GPUI keeps at 0 or below.
    ///
    /// # Safety
    /// `handle` is a live handle laid out as `at` says.
    unsafe fn offset(&self) -> *mut f32 {
        // SAFETY: the caller's contract; the point's `y` is after its `x`.
        unsafe {
            let shared = ((self.handle + self.at.offset) as *const usize).read();
            (shared + self.at.point + 4) as *mut f32
        }
    }

    /// Scrolls the list to `by` pixels down.
    ///
    /// # Safety
    /// As [`Tracked::offset`], with nothing of it borrowed.
    unsafe fn put(&self, by: f32) {
        // SAFETY: the caller's contract.
        unsafe { self.offset().write(-by) };
    }

    /// # Safety
    /// As [`Tracked::offset`], with nothing of it borrowed.
    unsafe fn read(&self) -> Scrolled {
        let float = |at: usize| {
            // SAFETY: the caller's contract; both fields are inside the handle's allocation.
            unsafe { ((self.handle + at) as *const f32).read() }
        };
        Scrolled {
            // SAFETY: forwarded from the caller's contract.
            by: -unsafe { self.offset().read() },
            most: float(self.at.max_offset + 4),
            // `Bounds`: the origin, then the size; its height is last.
            height: float(self.at.bounds + 12),
        }
    }

    /// Makes the `Div` whose interactivity is at `interactivity` track the handle.
    ///
    /// # Safety
    /// A `Div` that has just been made, and as [`Tracked::offset`].
    pub(super) unsafe fn attach(&self, interactivity: usize) {
        // SAFETY: the caller's contract. An unset `Option<Rc>` is a null word; the `Div` drops
        // the count it is given here.
        unsafe {
            let field = (interactivity + self.at.tracked) as *mut usize;
            if field.read() == 0 {
                let strong = self.handle as *mut usize;
                strong.write(strong.read() + 1);
                field.write(self.handle);
            }
        }
    }

    /// The bar, placed from the list's top right corner; `None` where the whole list shows.
    ///
    /// # Safety
    /// As [`super::scrim`].
    pub(super) unsafe fn bar(&self, builders: &Builders) -> Option<Child> {
        // SAFETY (both blocks): forwarded from the caller's contract.
        let (top, length) = unsafe { self.read() }.bar()?;
        let thumb = Style {
            width: Some(Length::Fraction(1.0)),
            height: Some(Length::Dpx(length)),
            background: Some(Hsla::rgb(COLOR, 1.0)),
            radius: Some(WIDTH / 2.0),
            inset: Some([Some(top), None, None, Some(0.0)]),
            as_drawn: true,
            ..Style::default()
        };
        let strip = Style {
            width: Some(Length::Px(WIDTH)),
            inset: Some([Some(0.0), Some(RIGHT), Some(0.0), None]),
            ..Style::default()
        };
        unsafe {
            let thumb = super::block(builders, thumb, None, &[])?;
            super::block(builders, strip, None, &[thumb])
        }
    }
}

/// As [`Builders::block`] for a block that tracks `handle`, when there is one.
///
/// # Safety
/// As [`super::scrim`].
pub(super) unsafe fn tracking(
    builders: &Builders,
    block: &Block<'_>,
    handle: Option<Tracked>,
) -> Option<Child> {
    let styling = builders.styling;
    // SAFETY: forwarded from the caller's contract; `attach` writes one field of the new `Div`.
    let built = unsafe {
        builders.block_with(block, |div| {
            if let (Some(handle), Some(styling)) = (handle, styling) {
                handle.attach((styling.interactivity)(div));
            }
        })
    };
    built.ok().map(|b| b.element)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(by: f32, most: f32, height: f32) -> Option<(f32, f32)> {
        Scrolled { by, most, height }.bar()
    }

    #[test]
    fn the_bar_is_as_long_as_what_shows_and_goes_from_top_to_bottom() {
        assert_eq!(at(0.0, 300.0, 100.0), Some((0.0, 25.0)));
        assert_eq!(at(150.0, 300.0, 100.0), Some((37.5, 25.0)));
        assert_eq!(at(300.0, 300.0, 100.0), Some((75.0, 25.0)));
        // Past an end while it settles, and a very long list.
        assert_eq!(at(900.0, 300.0, 100.0), Some((75.0, 25.0)));
        assert_eq!(at(0.0, 90_000.0, 100.0), Some((0.0, LEAST)));
    }

    #[test]
    fn a_list_that_shows_whole_or_was_not_laid_out_has_no_bar() {
        assert_eq!(at(0.0, 0.0, 700.0), None);
        assert_eq!(at(0.0, 0.0, 0.0), None);
        assert_eq!(at(0.0, 500.0, 0.0), None);
        assert_eq!(at(f32::NAN, 500.0, 700.0), None);
    }

    fn scrolled(by: f32, most: f32) -> Scrolled {
        Scrolled {
            by,
            most,
            height: 600.0,
        }
    }

    #[test]
    fn a_wheel_step_is_done_over_several_frames_and_ends_where_it_was_sent() {
        let frame = 1.0 / 60.0;
        // The client moved the list by 120 at once.
        let mut glide = Glide::TOP.step(scrolled(120.0, 1000.0), frame);
        assert_eq!(glide.target, 120.0);
        assert!(glide.shown > 0.0 && glide.shown < 60.0, "{glide:?}");
        // A second step on the way goes on from the first one's end.
        glide = glide.step(scrolled(glide.shown + 120.0, 1000.0), frame);
        assert!((glide.target - 240.0).abs() < 0.01, "{glide:?}");
        let mut frames = 0;
        while glide.shown != glide.target {
            let next = glide.step(scrolled(glide.shown, 1000.0), frame);
            assert!(next.shown > glide.shown, "{glide:?} then {next:?}");
            glide = next;
            frames += 1;
            assert!(frames < 40, "still on its way: {glide:?}");
        }
        // At rest it stays.
        assert_eq!(glide.step(scrolled(glide.shown, 1000.0), frame), glide);
    }

    #[test]
    fn a_glide_stays_inside_the_list() {
        let near = Glide {
            shown: 950.0,
            target: 950.0,
        };
        assert_eq!(near.step(scrolled(1200.0, 1000.0), 0.01).target, 1000.0);
        assert_eq!(Glide::TOP.step(scrolled(-80.0, 1000.0), 0.01), Glide::TOP);
        // A shorter list: the client put it at the new end.
        let short = near.step(scrolled(200.0, 200.0), 0.01);
        assert_eq!((short.shown, short.target), (200.0, 200.0));
        // Not laid out yet, and no sane reading.
        assert_eq!(Glide::TOP.step(scrolled(0.0, 0.0), 0.01), Glide::TOP);
        assert_eq!(near.step(scrolled(f32::NAN, 1000.0), 0.01), near);
    }

    #[test]
    fn a_handle_is_read_moved_and_counted_once_per_block() {
        // An `Rc` of a point (two counts, the borrow, then x and y) and a handle that shares it.
        let mut point = [1u64, 1, 0, 0];
        let xy = (&raw mut point[3]).cast::<f32>();
        // SAFETY: the two halves of the last word.
        unsafe { xy.add(1).write(-150.0) };
        let mut handle = [1u64, 1, 0, &raw mut point as u64, 0, 0, 0];
        let floats = (&raw mut handle).cast::<f32>();
        let mut div = [0usize; 4];
        let layout = ScrollHandle {
            new: 0,
            set_offset: 0,
            borrow: 16,
            offset: 24,
            point: 24,
            bounds: 32,
            max_offset: 48,
            tracked: 8,
            scroll_offset: 0,
        };
        let tracked = Tracked {
            handle: &raw mut handle as usize,
            at: layout,
        };
        // SAFETY: the memory above, laid out as `layout` says.
        unsafe {
            floats.add(8 + 3).write(100.0);
            floats.add(12 + 1).write(300.0);
            let wanted = Scrolled {
                by: 150.0,
                most: 300.0,
                height: 100.0,
            };
            assert_eq!(tracked.read(), wanted);
            tracked.put(40.0);
            assert_eq!(tracked.read().by, 40.0);
            let inter = &raw mut div as usize;
            tracked.attach(inter);
            tracked.attach(inter);
            assert_eq!((&raw const div[1]).read(), tracked.handle);
            assert_eq!((&raw const handle[0]).read(), 2, "one more count, once");
        }
    }
}
