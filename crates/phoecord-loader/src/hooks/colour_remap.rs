//! Colours outside the palette on the running Phoenix (task 3.1.4): a detour on every copy of
//! the client's colour builder ([`crate::locators::colour`], `fn(out: &mut Hsla, rgba: u32)`)
//! that swaps the `rgba` argument for its `[remap]` entry ([`crate::theme::Remap`]) and then runs
//! the original. Literal colours and palette colours both go through the builder, so both are
//! remapped.
//!
//! The builder runs for every colour the client builds while it paints (about 2730 call sites),
//! so the detour is lock-free: the live table is a leaked [`Remap`] behind an [`AtomicPtr`], and
//! a null pointer (no theme, or a theme without `[remap]`) is the fast path: one atomic load,
//! then the original. [`set_remap`] (the live reload) publishes a new table and never frees the
//! old one, since a paint on another thread may still be reading it; reloads are rare and a
//! table is at most [`crate::theme::remap::MAX_ENTRIES`] entries.
//!
//! The lookup is a binary search on sorted slices: it cannot panic, so nothing can unwind into
//! the client from here.
//!
//! The three copies on 0.1.0.2208 read the colour in three layouts (`0xRRGGBBAA`, `0x00RRGGBB`
//! and `0xAABBGGRR`, read from their helpers in the 3.1.4 probe): [`remapped_as`] looks the
//! value up as `0xRRGGBBAA` and writes the result back in the copy's own layout
//! ([`crate::locators::colour::Layout`], told by the locator).
//!
//! Run live on 0.1.0.2208 (ken's sandbox, 3.1.4): the main copy remaps from the client's start
//! (`rcx` = the output, `edx` = the colour, as read from the prologue); the other two copies
//! were not called in that run.

use crate::locators::colour::Layout;
use crate::theme::Remap;
use std::sync::atomic::{AtomicPtr, Ordering};

static TABLE: AtomicPtr<Remap> = AtomicPtr::new(std::ptr::null_mut());

/// Publishes the table the detour applies; an empty one turns it back into a pass-through.
pub fn set_remap(remap: &Remap) {
    let next = if remap.is_empty() {
        std::ptr::null_mut()
    } else {
        Box::into_raw(Box::new(remap.clone()))
    };
    // The old table stays allocated: a paint on another thread may still be reading it.
    TABLE.swap(next, Ordering::AcqRel);
}

/// The colour the client draws for `rgba` (`0xRRGGBBAA`) under the current table.
#[inline]
pub fn remapped(rgba: u32) -> u32 {
    let table = TABLE.load(Ordering::Acquire);
    if table.is_null() {
        return rgba;
    }
    // SAFETY: a non-null pointer was published by `set_remap` from `Box::into_raw` and is never
    // freed.
    unsafe { &*table }.apply(rgba)
}

/// The value a copy of the builder that reads `layout` gets for `value`: the colour as
/// `0xRRGGBBAA`, remapped, back in the copy's layout. A copy that ignores alpha
/// ([`Layout::Rgb24`]) matches as opaque, keeps the value's ignored top byte and drops the
/// remap's alpha.
#[inline]
pub fn remapped_as(layout: Layout, value: u32) -> u32 {
    match layout {
        Layout::Rgba => remapped(value),
        Layout::Abgr => remapped(value.swap_bytes()).swap_bytes(),
        Layout::Rgb24 => {
            let rgba = (value << 8) | 0xFF;
            let to = remapped(rgba);
            if to == rgba {
                value
            } else {
                (value & 0xFF00_0000) | (to >> 8)
            }
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{ID, prepare};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::remapped_as;
    use crate::hook::{HookError, HookSet};
    use crate::locators::colour::{Layout, MAX_COPIES};
    use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

    pub const ID: &str = "colour remap";

    /// `fn(out: &mut Hsla, rgba: u32)`: the output in `rcx`, the colour in `edx`. The other two
    /// argument registers are passed through untouched, and whatever comes back in `rax` too.
    type Builder = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;

    static ORIGINALS: [AtomicUsize; MAX_COPIES] = [const { AtomicUsize::new(0) }; MAX_COPIES];
    /// Each copy's [`Layout`]: 0 rgba, 1 rgb, 2 abgr.
    static LAYOUTS: [AtomicU8; MAX_COPIES] = [const { AtomicU8::new(0) }; MAX_COPIES];

    fn layout(n: usize) -> Layout {
        match LAYOUTS[n].load(Ordering::Relaxed) {
            1 => Layout::Rgb24,
            2 => Layout::Abgr,
            _ => Layout::Rgba,
        }
    }

    /// One entry per copy, so each knows its own trampoline and layout.
    unsafe extern "C" fn entry<const N: usize>(
        out: usize,
        rgba: usize,
        c: usize,
        d: usize,
    ) -> usize {
        let rgba = remapped_as(layout(N), rgba as u32) as usize;
        // SAFETY: the trampoline of copy `N`, stored before the set was installed; the arguments
        // are the client's own but for the colour, which the builder reads as `edx` only.
        unsafe {
            let original: Builder = std::mem::transmute(ORIGINALS[N].load(Ordering::Acquire));
            original(out, rgba, c, d)
        }
    }

    const ENTRIES: [Builder; MAX_COPIES] = [
        entry::<0>, entry::<1>, entry::<2>, entry::<3>, entry::<4>, entry::<5>, entry::<6>,
        entry::<7>,
    ];

    /// Prepares a detour on every copy at `targets`, each with the layout it reads (not active
    /// until the set is installed). Works once per process.
    ///
    /// # Safety
    /// Every target is the entry of a copy of the colour builder, located by
    /// [`crate::locators::colour::find`] (at most [`MAX_COPIES`]), with enough relocatable bytes
    /// at its start, and its layout is the one the locator told from its helper.
    pub unsafe fn prepare(set: &mut HookSet, targets: &[(usize, Layout)]) -> Result<(), HookError> {
        if targets.len() > MAX_COPIES {
            return Err(HookError::Detour(format!(
                "{} copies of the colour builder, at most {MAX_COPIES}",
                targets.len()
            )));
        }
        if ORIGINALS[0].load(Ordering::Acquire) != 0 {
            return Err(HookError::Detour(
                "the colour remap is already prepared".into(),
            ));
        }
        for (n, &(target, layout)) in targets.iter().enumerate() {
            let code = match layout {
                Layout::Rgba => 0,
                Layout::Rgb24 => 1,
                Layout::Abgr => 2,
            };
            // Stored before the set is installed, as the trampoline is.
            LAYOUTS[n].store(code, Ordering::Relaxed);
            // SAFETY: forwarded from the caller's contract; the entry passes every argument on.
            let hook = unsafe { set.add(target as *const (), ENTRIES[n] as *const ()) }?;
            // Stored before the set is installed, so the detour never runs without it.
            ORIGINALS[n].store(hook.original() as usize, Ordering::Release);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test: [`TABLE`] is process-wide.
    #[test]
    fn empty_is_a_pass_through_and_a_reload_swaps_the_table() {
        assert_eq!(remapped(0x1a1a1eff), 0x1a1a1eff);
        let table: toml::Table = r##""#1a1a1e" = "#101014""##.parse().unwrap();
        let first = Remap::from_table(&table, &mut Vec::new());
        set_remap(&first);
        assert_eq!(remapped(0x1a1a1eff), 0x101014ff);
        assert_eq!(remapped(0x2b2c31ff), 0x2b2c31ff);
        let table: toml::Table = r##""#2b2c31" = "#000000""##.parse().unwrap();
        set_remap(&Remap::from_table(&table, &mut Vec::new()));
        assert_eq!(remapped(0x1a1a1eff), 0x1a1a1eff);
        assert_eq!(remapped(0x2b2c31ff), 0x000000ff);
        set_remap(&Remap::default());
        assert_eq!(remapped(0x2b2c31ff), 0x2b2c31ff);

        // Each copy's own layout (3.1.4 probe): the same remap, read and written back in it.
        let table: toml::Table = r##""#1a1a1e" = "#10203080"
            "#5865f266" = "#ff0077aa""##
            .parse()
            .unwrap();
        set_remap(&Remap::from_table(&table, &mut Vec::new()));
        assert_eq!(remapped_as(Layout::Rgba, 0x1a1a1eff), 0x10203080);
        assert_eq!(remapped_as(Layout::Abgr, 0xff1e1a1a), 0x80302010);
        assert_eq!(remapped_as(Layout::Abgr, 0x66f26558), 0xaa7700ff);
        // RGB: matched as opaque, the ignored top byte kept, the remap's alpha dropped.
        assert_eq!(remapped_as(Layout::Rgb24, 0x001a1a1e), 0x00102030);
        assert_eq!(remapped_as(Layout::Rgb24, 0x7f1a1a1e), 0x7f102030);
        // An exact key with another alpha does not match an opaque RGB value.
        assert_eq!(remapped_as(Layout::Rgb24, 0x005865f2), 0x005865f2);
        // Untouched values pass through in every layout.
        for layout in [Layout::Rgba, Layout::Rgb24, Layout::Abgr] {
            assert_eq!(remapped_as(layout, 0x00123456), 0x00123456);
        }
        set_remap(&Remap::default());
    }
}
