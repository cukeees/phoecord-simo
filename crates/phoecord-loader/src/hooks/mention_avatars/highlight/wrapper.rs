//! Let InlineBox handle a mention hover instead of showing the emoji inspector.
//! The client builds the live picture inside a Clickable. Move its image-bearing
//! child out, leaving the other controls in the unused wrapper in the frame arena.

use super::super::{avatar_item, install};
use super::HOOKS;
use crate::hook::{HookError, HookSet};
use crate::hooks::{ProcessMemory, element::ANY_ELEMENT_WORDS};
use phoecord_sigs::locate::mention_avatars::highlight::Wrapper;
use std::mem::size_of;

type Build = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, f32) -> usize;
type Element = [usize; ANY_ELEMENT_WORDS];
const BYTES: usize = size_of::<Element>();

pub(super) struct Interaction {
    original: Build,
    clickable: usize,
    child: usize,
    children: usize,
}

/// # Safety
/// The builder and both arena vtables are from the loaded ELF.
pub(super) unsafe fn prepare(
    set: &mut HookSet,
    base: usize,
    wrapper: Wrapper,
) -> Result<Interaction, HookError> {
    // SAFETY: the scanner checked all six integer arguments and the side in xmm0.
    unsafe {
        let hook = set.add(
            (base + wrapper.build) as *const (),
            build as Build as *const (),
        )?;
        Ok(Interaction {
            original: std::mem::transmute::<*const (), Build>(hook.original()),
            clickable: base + wrapper.clickable,
            child: base + wrapper.child,
            children: wrapper.children,
        })
    }
}

fn avatar(item: usize) -> bool {
    // Check the entire initialized prefix: empty name, user id and animated flag.
    let mut prefix = [0; 41];
    if !ProcessMemory.read(item, &mut prefix) {
        return false;
    }
    let id = u64::from_ne_bytes(prefix[32..40].try_into().unwrap());
    prefix == avatar_item(id)[..41] && install::model().is_some_and(|model| model.is_shown(id))
}

unsafe extern "C-unwind" fn build(
    out: usize,
    ctx: usize,
    item: usize,
    key: usize,
    window: usize,
    app: usize,
    side: f32,
) -> usize {
    let hook = &HOOKS.get().unwrap().wrapper;
    let ours = std::panic::catch_unwind(|| avatar(item)).unwrap_or(false);
    // SAFETY: pass ownership of all arguments on to the native builder exactly once.
    let result = unsafe { (hook.original)(out, ctx, item, key, window, app, side) };
    if ours
        && result == out
        && let Some((list, slot)) = image_slot(out, hook.clickable, hook.child, hook.children)
    {
        // SAFETY: the fresh Clickable owns four AnyElements in its heap buffer.
        // Move #3 into the return slot and #4 over #3. The shortened list still
        // owns the other three; the arena will destroy the unpainted wrapper.
        unsafe {
            take_image(
                out as *mut Element,
                list as *mut usize,
                slot as *mut Element,
            )
        };
    }
    result
}

fn words(element: &[u8; BYTES]) -> Element {
    std::array::from_fn(|i| usize::from_ne_bytes(element.as_chunks::<8>().0[i]))
}

fn image_slot(
    out: usize,
    clickable: usize,
    child: usize,
    children: usize,
) -> Option<(usize, usize)> {
    let mut result = [0; BYTES];
    if !ProcessMemory.read(out, &mut result) {
        return None;
    }
    let [arena, root, kind, tail] = words(&result);
    if arena == 0 || root < 0x10000 || root % 8 != 0 || kind != clickable || tail != 0 {
        return None;
    }
    let list = root.checked_add(children)?;
    // Only the known spilled form: (data, length, ..., capacity). Reject an
    // unexpected arena or child before touching the native list. Read each
    // contiguous block once rather than making a system call for each word.
    let mut vector = [0; 72];
    if !ProcessMemory.read(list, &mut vector) {
        return None;
    }
    let ptr = usize::from_ne_bytes(vector[..8].try_into().ok()?);
    if ptr < 0x10000
        || ptr % 8 != 0
        || vector[8..16] != 4usize.to_ne_bytes()
        || vector[64..] != 4usize.to_ne_bytes()
    {
        return None;
    }
    let mut children = [0; 4 * BYTES];
    if !ProcessMemory.read(ptr, &mut children) {
        return None;
    }
    for (i, element) in children.as_chunks::<BYTES>().0.iter().enumerate() {
        let [owner, data, kind, tail] = words(element);
        if owner != arena || data == 0 || (kind == child) != (i == 2) || tail != 0 {
            return None;
        }
    }
    Some((list, ptr.checked_add(2 * BYTES)?))
}

/// # Safety
/// `list` owns four elements; `slot` is its third, `out` the distinct return slot.
unsafe fn take_image(out: *mut Element, list: *mut usize, slot: *mut Element) {
    // SAFETY: all checks precede the moves; no callback or allocation in between.
    unsafe {
        slot.copy_to_nonoverlapping(out, 1);
        slot.add(1).copy_to_nonoverlapping(slot, 1);
        list.add(1).write(3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_move_the_single_live_child_of_the_expected_wrapper() {
        for children_offset in [0x4f8, 0x548] {
            let mut children: [Element; 4] =
                [[1, 2, 10, 0], [1, 3, 11, 0], [1, 4, 12, 0], [1, 5, 11, 0]];
            let mut root = [0usize; 0x548 / 8 + 9];
            let list = &mut root[children_offset / 8..];
            list[0] = children.as_mut_ptr() as usize;
            list[1] = 4;
            list[8] = 4;
            let mut out = [1usize, root.as_mut_ptr() as usize, 13, 0];
            let at = out.as_mut_ptr() as usize;
            assert!(image_slot(at, 13, 11, children_offset).is_none());
            assert!(image_slot(at, 12, 12, children_offset).is_none());
            children[2][0] = 7;
            assert!(image_slot(at, 13, 12, children_offset).is_none());
            children[2][0] = 1;
            let (list, slot) = image_slot(at, 13, 12, children_offset).unwrap();
            // SAFETY: the stand-ins own distinct storage for the four children and output.
            unsafe { take_image(at as *mut Element, list as *mut usize, slot as *mut Element) };
            assert_eq!(out, [1, 4, 12, 0]);
            assert_eq!(root[children_offset / 8 + 1], 3);
            assert_eq!(children[..3], [[1, 2, 10, 0], [1, 3, 11, 0], [1, 5, 11, 0]]);
        }
    }
}
