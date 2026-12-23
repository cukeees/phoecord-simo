//! SuperReactionTweaks (P.45): the reaction picker opens with Super Reaction on.
//!
//! The hook point is the function each render of the picker's Super Reaction toggle builds its
//! model with (`phoecord_sigs::locate::reactions::burst_toggle`). On the first render of a new
//! picker, and only for a user the model says has Nitro, the picker's toggle byte is turned on,
//! in the picker and in the model. Later renders of the same picker are left alone, so a toggle
//! the user switches off stays off.
//!
//! How a new picker and Nitro are told depends on the build:
//! - 2.0.101652 and earlier: the model copies the picker's own id and the Nitro byte (right after
//!   its copy of the toggle) into its result. A picker is new when its id was not met before.
//! - 2.0.101989: neither is copied. The model sets its upsell tag to a constant of its own for
//!   Nitro (the picker's own tag, 0 or 1, otherwise). A second hook on the picker's constructor
//!   marks the next toggle render as a new picker's first. With Nitro seen on an earlier render the
//!   toggle goes on before the model runs, so the first render already shows it on; the first
//!   picker of a session goes on after the model says Nitro. When the model says no Nitro, a
//!   toggle turned on by the hook in the same render goes back off.
//!
//! `[plugins.super_reaction_tweaks]`, read once when the loader starts.

use std::collections::HashSet;

/// The plugin's table in `config.toml`.
pub const ID: &str = "super_reaction_tweaks";

/// How the model says the user has Nitro.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nitro {
    /// The model's byte right after `shown` is 1.
    Next,
    /// The model's `u32` at `offset` is `value`.
    Tag {
        /// Where the model keeps its upsell tag.
        offset: usize,
        /// The tag for Nitro.
        value: u32,
    },
}

/// Where the picker and the toggle's model keep what the hook reads and writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offsets {
    /// The picker's toggle byte.
    pub on: usize,
    /// The picker's id, a `u64`, on builds that copy it into the model.
    pub id: Option<usize>,
    /// The model's copy of the toggle byte.
    pub shown: usize,
    /// The model's second copy of the toggle byte, on builds that keep one.
    pub shown_too: Option<usize>,
    /// How the model says the user has Nitro.
    pub nitro: Nitro,
}

/// Whether the model `model` says the user has Nitro.
///
/// # Safety
/// `model` is a toggle model the client just built, and `at` are its offsets.
pub unsafe fn has_nitro(model: *const u8, at: Offsets) -> bool {
    match at.nitro {
        // SAFETY: the caller's contract.
        Nitro::Next => unsafe { model.add(at.shown + 1).read() == 1 },
        // SAFETY: the caller's contract; the tag needs no alignment here.
        Nitro::Tag { offset, value } => unsafe {
            model.add(offset).cast::<u32>().read_unaligned() == value
        },
    }
}

/// Writes `value` into the picker's toggle byte and the model's copies of it.
///
/// # Safety
/// `model` is a toggle model the client just built from `picker`, and `at` are its offsets.
unsafe fn set(model: *mut u8, picker: *mut u8, at: Offsets, value: u8) {
    // SAFETY: the caller's contract; all are live `bool`s.
    unsafe {
        picker.add(at.on).write(value);
        model.add(at.shown).write(value);
        if let Some(too) = at.shown_too {
            model.add(too).write(value);
        }
    }
}

/// Turns the toggle on for a picker met for the first time, told by its id (2.0.101652 and
/// earlier).
///
/// # Safety
/// `model` is a toggle model the client just built from `picker`, and `at` are its offsets.
pub unsafe fn turn_on(model: *mut u8, picker: *mut u8, at: Offsets, seen: &mut HashSet<u64>) {
    let Some(id_at) = at.id else {
        return;
    };
    if model.is_null() || picker.is_null() {
        return;
    }
    // SAFETY: the caller's contract.
    let nitro = unsafe { has_nitro(model, at) };
    // SAFETY: the caller's contract; the id needs no alignment here.
    let id = unsafe { picker.add(id_at).cast::<u64>().read_unaligned() };
    if !nitro || !seen.insert(id) {
        return;
    }
    // SAFETY: the caller's contract.
    unsafe { set(model, picker, at, 1) };
}

/// What the hook last learnt of the user's Nitro, from the toggle's model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Known {
    /// No toggle rendered yet this session.
    #[default]
    Unknown,
    /// The last model said Nitro.
    Nitro,
    /// The last model said no Nitro.
    Not,
}

/// Before the model runs on a new picker's first render (2.0.101989): turns the picker's toggle
/// on when the last model said Nitro. Returns whether it did.
///
/// # Safety
/// `picker` is the picker the model is about to build from, and `at` are its offsets.
pub unsafe fn before_first(picker: *mut u8, at: Offsets, known: Known) -> bool {
    if picker.is_null() || known != Known::Nitro {
        return false;
    }
    // SAFETY: the caller's contract; a live `bool`.
    unsafe { picker.add(at.on).write(1) };
    true
}

/// After the model ran on a new picker's first render (2.0.101989): with Nitro, the toggle is on
/// (turned on now if [`before_first`] did not); without, a toggle [`before_first`] turned on goes
/// back off. Returns what the model said of Nitro.
///
/// # Safety
/// `model` is a toggle model the client just built from `picker`, and `at` are its offsets.
pub unsafe fn after_first(model: *mut u8, picker: *mut u8, at: Offsets, turned: bool) -> Known {
    if model.is_null() || picker.is_null() {
        return Known::Unknown;
    }
    // SAFETY: the caller's contract.
    if unsafe { has_nitro(model, at) } {
        if !turned {
            // SAFETY: the caller's contract.
            unsafe { set(model, picker, at, 1) };
        }
        Known::Nitro
    } else {
        if turned {
            // SAFETY: the caller's contract.
            unsafe { set(model, picker, at, 0) };
        }
        Known::Not
    }
}

/// What the model said of Nitro, on a render that is not a new picker's first.
///
/// # Safety
/// `model` is a toggle model the client just built, and `at` are its offsets.
pub unsafe fn seen(model: *const u8, at: Offsets) -> Known {
    if model.is_null() {
        return Known::Unknown;
    }
    // SAFETY: the caller's contract.
    if unsafe { has_nitro(model, at) } {
        Known::Nitro
    } else {
        Known::Not
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{Known, Offsets};
    use crate::hook::{HookError, HookSet};
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
    use std::sync::{LazyLock, Mutex, OnceLock};

    /// `fn(model, picker, a, b) -> model`. 2.0.101989 takes a fourth argument; older builds
    /// leave it unread, so passing it on is harmless.
    type ModelFn = unsafe extern "C" fn(*mut u8, *mut u8, usize, usize) -> *mut u8;
    /// `fn(picker, a, b, c, d) -> picker`, the picker's constructor (2.0.101989): five arguments,
    /// the last on the stack.
    type NewFn = unsafe extern "C" fn(*mut u8, usize, usize, usize, usize) -> *mut u8;

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static ORIGINAL_NEW: AtomicUsize = AtomicUsize::new(0);
    static OFFSETS: OnceLock<Offsets> = OnceLock::new();
    /// The pickers already met, by id (2.0.101652 and earlier).
    static SEEN: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(Mutex::default);
    /// A picker was built and its toggle has not rendered yet (2.0.101989).
    static FRESH: AtomicBool = AtomicBool::new(false);
    /// [`Known`] as a byte: 0 unknown, 1 Nitro, 2 not.
    static KNOWN: AtomicU8 = AtomicU8::new(0);

    fn known() -> Known {
        match KNOWN.load(Ordering::Acquire) {
            1 => Known::Nitro,
            2 => Known::Not,
            _ => Known::Unknown,
        }
    }

    fn learn(known: Known) {
        let byte = match known {
            Known::Unknown => return,
            Known::Nitro => 1,
            Known::Not => 2,
        };
        KNOWN.store(byte, Ordering::Release);
    }

    extern "C" fn model(out: *mut u8, picker: *mut u8, a: usize, b: usize) -> *mut u8 {
        let at = OFFSETS.get().copied();
        let by_new = at.is_some_and(|at| at.id.is_none());
        let first = by_new && FRESH.swap(false, Ordering::AcqRel);
        let turned = match (first, at) {
            (true, Some(at)) => std::panic::catch_unwind(|| {
                // SAFETY: Phoenix is about to build the toggle's model from this picker.
                unsafe { super::before_first(picker, at, known()) }
            })
            .unwrap_or(false),
            _ => false,
        };
        // SAFETY: stored by `prepare` before the hook was installed; the original is run with
        // Phoenix's own arguments.
        let built = unsafe {
            let original: ModelFn = std::mem::transmute(ORIGINAL.load(Ordering::Acquire));
            original(out, picker, a, b)
        };
        let _ = std::panic::catch_unwind(|| {
            let Some(at) = at else {
                return;
            };
            if !by_new {
                if let Ok(mut seen) = SEEN.lock() {
                    // SAFETY: the original just built `out` from `picker`.
                    unsafe { super::turn_on(out, picker, at, &mut seen) };
                }
            } else if first {
                // SAFETY: the original just built `out` from `picker`.
                learn(unsafe { super::after_first(out, picker, at, turned) });
            } else {
                // SAFETY: the original just built `out`.
                learn(unsafe { super::seen(out, at) });
            }
        });
        built
    }

    extern "C" fn new(out: *mut u8, a: usize, b: usize, c: usize, d: usize) -> *mut u8 {
        // SAFETY: stored by `prepare` before the hook was installed; the original is run with
        // Phoenix's own arguments.
        let built = unsafe {
            let original: NewFn = std::mem::transmute(ORIGINAL_NEW.load(Ordering::Acquire));
            original(out, a, b, c, d)
        };
        FRESH.store(true, Ordering::Release);
        built
    }

    /// Prepares the detour over the toggle model at `target`, and on builds that tell a new
    /// picker by its constructor, the one over the constructor at `new_at`.
    ///
    /// # Safety
    /// `target` must be the entry of the toggle model, `new_at` that of the picker's constructor
    /// and `at` the model's offsets, all from the structural locator, with enough relocatable
    /// bytes at their starts.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        new_at: Option<usize>,
        at: Offsets,
    ) -> Result<(), HookError> {
        let _ = OFFSETS.set(at);
        if let Some(new_at) = new_at {
            // SAFETY: forwarded from the caller's contract; `new` takes and passes on every
            // argument.
            let hook = unsafe { set.add(new_at as *const (), new as NewFn as *const ()) }?;
            ORIGINAL_NEW.store(hook.original() as usize, Ordering::Release);
        }
        // SAFETY: forwarded from the caller's contract; `model` takes and passes on every
        // argument.
        let hook = unsafe { set.add(target as *const (), model as ModelFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Offsets = Offsets {
        on: 8,
        id: Some(0),
        shown: 1,
        shown_too: None,
        nitro: Nitro::Next,
    };

    fn run(picker: &mut [u8; 16], nitro: u8, seen: &mut HashSet<u64>) -> [u8; 4] {
        let mut model = [0, picker[AT.on], nitro, 0];
        // SAFETY: both buffers hold the offsets of `AT`.
        unsafe { turn_on(model.as_mut_ptr(), picker.as_mut_ptr(), AT, seen) };
        model
    }

    #[test]
    fn a_new_picker_opens_with_super_reaction_on() {
        let (mut picker, mut seen) = ([0; 16], HashSet::new());
        assert_eq!(run(&mut picker, 1, &mut seen), [0, 1, 1, 0]);
        assert_eq!(picker[AT.on], 1);
    }

    #[test]
    fn a_toggle_switched_off_stays_off() {
        let (mut picker, mut seen) = ([0; 16], HashSet::new());
        run(&mut picker, 1, &mut seen);
        picker[AT.on] = 0;
        assert_eq!(run(&mut picker, 1, &mut seen), [0, 0, 1, 0]);
        assert_eq!(picker[AT.on], 0);
    }

    #[test]
    fn without_nitro_nothing_changes() {
        let (mut picker, mut seen) = ([0; 16], HashSet::new());
        assert_eq!(run(&mut picker, 0, &mut seen), [0, 0, 0, 0]);
        assert_eq!(picker[AT.on], 0);
        assert!(seen.is_empty());
    }

    /// 2.0.101989's layout: the tag at 0 (2 for Nitro), copies at 4 and 6.
    const TAGGED: Offsets = Offsets {
        on: 8,
        id: None,
        shown: 4,
        shown_too: Some(6),
        nitro: Nitro::Tag {
            offset: 0,
            value: 2,
        },
    };

    /// The model as 2.0.101989 builds it: tag 2 with Nitro, the picker's own tag 0 without.
    fn build(picker: &[u8; 16], nitro: bool) -> [u8; 8] {
        let on = picker[TAGGED.on];
        [u8::from(nitro) * 2, 0, 0, 0, on, 0, on, 0]
    }

    fn first(picker: &mut [u8; 16], nitro: bool, known: Known) -> ([u8; 8], Known) {
        // SAFETY: the buffers hold the offsets of `TAGGED`.
        let turned = unsafe { before_first(picker.as_mut_ptr(), TAGGED, known) };
        let mut model = build(picker, nitro);
        // SAFETY: as above.
        let now = unsafe { after_first(model.as_mut_ptr(), picker.as_mut_ptr(), TAGGED, turned) };
        (model, now)
    }

    #[test]
    fn the_first_picker_of_a_session_goes_on_after_the_model_says_nitro() {
        let mut picker = [0; 16];
        let (model, known) = first(&mut picker, true, Known::Unknown);
        assert_eq!((model[4], model[6], picker[8]), (1, 1, 1));
        assert_eq!(known, Known::Nitro);
    }

    #[test]
    fn a_later_picker_is_on_before_the_model_runs() {
        let mut picker = [0; 16];
        let (model, known) = first(&mut picker, true, Known::Nitro);
        assert_eq!((model[4], model[6], picker[8]), (1, 1, 1));
        assert_eq!(known, Known::Nitro);
    }

    #[test]
    fn without_nitro_the_toggle_stays_or_goes_back_off() {
        for known in [Known::Unknown, Known::Not, Known::Nitro] {
            let mut picker = [0; 16];
            let (model, now) = first(&mut picker, false, known);
            assert_eq!((model[4], model[6], picker[8]), (0, 0, 0), "{known:?}");
            assert_eq!(now, Known::Not);
        }
    }

    #[test]
    fn a_later_render_only_learns() {
        let model = build(&[0; 16], true);
        // SAFETY: the buffer holds the offsets of `TAGGED`.
        assert_eq!(unsafe { seen(model.as_ptr(), TAGGED) }, Known::Nitro);
        let model = build(&[0; 16], false);
        // SAFETY: as above.
        assert_eq!(unsafe { seen(model.as_ptr(), TAGGED) }, Known::Not);
    }
}
