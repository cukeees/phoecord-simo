//! Include the picture in the client's own mention background and hitbox. The
//! markup link range alone does not do this: InlineBox lays out embedded images
//! separately, then collects the visible rectangles for each span of text.

mod wrapper;
use crate::hook::{HookError, HookSet};
use crate::hooks::ProcessMemory;
use crate::log::Logger;
use phoecord_sigs::locate::mention_avatars::highlight::{
    Highlight, IMAGE_BOUNDS, INLINE, LEFT, LENGTH, PREPAINT_SLOT, PREPAINTED,
};
use std::cell::{OnceCell, RefCell};
use std::sync::OnceLock;

type Prepaint = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;
type Collect = unsafe extern "C-unwind" fn(*mut u8, usize) -> usize;
struct Hooks {
    prepaint: Prepaint,
    collect: Collect,
    wrapper: wrapper::Interaction,
    image_prepaint: usize,
    size: usize,
}
static HOOKS: OnceLock<Hooks> = OnceLock::new();

/// # Safety
/// The functions, prepaint slot and Img size must describe the running ELF.
pub(super) unsafe fn prepare(
    set: &mut HookSet,
    log: &Logger,
    base: usize,
    found: Option<Highlight>,
    size: usize,
) {
    let Some(h) = found else {
        log.log("mention_avatars: no matching InlineBox; keeping text-only highlight");
        return;
    };
    let before = set.len();
    let add = |set: &mut HookSet| -> Result<(), HookError> {
        // SAFETY: the scanner matched the signatures. No detour is enabled
        // until the caller installs the set after all trampolines are stored.
        unsafe {
            let scope = set.add(
                (base + h.prepaint) as *const (),
                prepaint as Prepaint as *const (),
            )?;
            let spans = set.add(
                (base + h.collect) as *const (),
                collect as Collect as *const (),
            )?;
            HOOKS
                .set(Hooks {
                    prepaint: std::mem::transmute::<*const (), Prepaint>(scope.original()),
                    collect: std::mem::transmute::<*const (), Collect>(spans.original()),
                    wrapper: wrapper::prepare(set, base, h.wrapper)?,
                    image_prepaint: base + h.image_prepaint,
                    size,
                })
                .map_err(|_| HookError::Detour("InlineBox already prepared".into()))
        }
    };
    match add(set) {
        Ok(()) => log.log("mention_avatars: prepared shared mention highlight"),
        Err(e) => {
            let _ = set.roll_back(before);
            log.log(&format!(
                "mention_avatars: keeping text-only highlight ({e})"
            ));
        }
    }
}

struct Picture {
    state: usize,
    side: f32,
    diameter: f32,
    left: f32,
    bounds: OnceCell<Option<[f32; 4]>>,
}

thread_local! {
    // Nothing is retained across prepaints, even when the GPUI arena reuses an address.
    static CURRENT: RefCell<Option<Vec<Picture>>> = const { RefCell::new(None) };
}
struct Scope(Option<Vec<Picture>>);
impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

unsafe extern "C-unwind" fn prepaint(element: usize, window: usize, app: usize) -> usize {
    let _scope = Scope(CURRENT.replace(Some(Vec::new())));
    // SAFETY: original arguments, forwarded once. No borrow is held over the client call.
    unsafe { (HOOKS.get().unwrap().prepaint)(element, window, app) }
}

/// Called only for a recognized mention after its Img was successfully styled.
pub(super) fn record(out: usize, data: usize, side: f32, diameter: f32, left: f32) {
    let Some(hooks) = HOOKS.get() else { return };
    CURRENT.with_borrow_mut(|scope| {
        let Some(images) = scope else { return };
        // Both the eager and deferred Img wrappers must use the verified prepaint method.
        let slot = out
            .checked_add(16)
            .and_then(|at| ProcessMemory.word(at))
            .and_then(|v| v.checked_add(PREPAINT_SLOT))
            .and_then(|at| ProcessMemory.word(at));
        if slot == Some(hooks.image_prepaint)
            && let Some(state) = data.checked_add(hooks.size)
        {
            images.push(Picture {
                state,
                side,
                diameter,
                left,
                bounds: OnceCell::new(),
            });
        }
    });
}

fn number(bytes: &[u8], at: usize) -> f32 {
    f32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap())
}

impl Picture {
    fn adjacent(&self, x: f32, y: f32, height: f32) -> bool {
        // Children finish layout before span collection. Read each arena
        // record at most once, even for a line containing many mentions.
        let Some([ax, ay, w, h]) = *self.bounds.get_or_init(|| {
            let mut state = [0; IMAGE_BOUNDS + 16];
            (ProcessMemory.read(self.state, &mut state) && state[0] == PREPAINTED)
                .then(|| std::array::from_fn(|i| number(&state, IMAGE_BOUNDS + 4 * i)))
        }) else {
            return false;
        };
        // Each edge is rounded independently by the client. Never bridge a
        // line break, an intervening space or an image of another size.
        (w - self.diameter).abs() <= 1.
            && (h - self.diameter).abs() <= 1.
            && (ax - self.left + self.side - x).abs() <= 1.
            && (ay + h / 2. - y - height / 2.).abs() <= 1.
    }
}

fn extend(images: &mut Vec<Picture>, out: usize) -> Option<f32> {
    if images.is_empty() || !(1..=INLINE).contains(&ProcessMemory.word(out.checked_add(LENGTH)?)?) {
        return None;
    }
    // First fragment only. Leave later lines of a wrapped name and spilled
    // vectors alone. The text rectangle itself (at +32) stays exactly put.
    let mut span = [0; 48];
    if !ProcessMemory.read(out, &mut span) {
        return None;
    }
    let (y, height, x, right) = (
        number(&span, 8),
        number(&span, 12),
        number(&span, LEFT),
        number(&span, 24),
    );
    let line = number(&span, 44);
    let width = number(&span, 40);
    if ![x, y, right, width].iter().all(|v| v.is_finite())
        || !(8.0..=64.0).contains(&line)
        || !(0.0..=2.).contains(&(line - height))
        || !(1.0..=3.).contains(&(number(&span, 32) - x))
        || right <= x
        || width <= 0.
    {
        return None;
    }
    let mut matches = images
        .iter()
        .enumerate()
        .filter(|(_, p)| (line - p.side).abs() <= 1. && p.adjacent(x, y, height));
    let (index, picture) = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let start = x - picture.side;
    images.swap_remove(index);
    Some(start)
}

unsafe extern "C-unwind" fn collect(out: *mut u8, iter: usize) -> usize {
    // SAFETY: the trampoline is from the checked InlineBox collection call.
    let result = unsafe { (HOOKS.get().unwrap().collect)(out, iter) };
    let _ = std::panic::catch_unwind(|| {
        CURRENT.with_borrow_mut(|scope| {
            if let Some(images) = scope
                && let Some(start) = extend(images, out as usize)
            {
                // SAFETY: the caller owns a fresh nonempty inline SmallVec of
                // fragments. Only replace its first f32 left edge before the
                // client uses it to build both the hitbox and the background.
                unsafe { out.add(LEFT).cast::<f32>().write_unaligned(start) };
            }
        });
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(x: f32, y: f32) -> Picture {
        Picture {
            state: 0,
            side: 22.,
            diameter: 16.,
            left: 2.,
            bounds: OnceCell::from(Some([x, y, 16., 16.])),
        }
    }

    #[test]
    fn only_a_unique_adjacent_avatar_in_this_inline_box_is_used_once() {
        let mut data = [0u8; LENGTH + 8];
        let out = data.as_ptr() as usize;
        for (field, n) in [
            (8, 20f32),
            (12, 21.),
            (LEFT, 50.),
            (24, 121.),
            (32, 52.),
            (40, 67.),
            (44, 22.),
        ] {
            data[field..field + 4].copy_from_slice(&n.to_ne_bytes());
        }
        let mut images = vec![picture(30., 23.), picture(30., 45.), picture(26., 23.)];
        for count in [0, INLINE + 1] {
            data[LENGTH..].copy_from_slice(&count.to_ne_bytes());
            assert_eq!(extend(&mut images, out), None);
        }
        data[LENGTH..].copy_from_slice(&1usize.to_ne_bytes());
        images.push(picture(30., 23.));
        assert_eq!(extend(&mut images, out), None, "ambiguous");
        images.pop();
        assert_eq!(extend(&mut images, out), Some(28.));
        assert_eq!(extend(&mut images, out), None, "wrong line or a gap");
        data[LEFT..LEFT + 4].copy_from_slice(&f32::NAN.to_ne_bytes());
        images.push(picture(30., 23.));
        assert_eq!(extend(&mut images, out), None);
    }

    #[test]
    fn nested_boxes_restore_their_parent_and_drop_all_images_at_exit() {
        {
            let _outer = Scope(CURRENT.replace(Some(vec![picture(30., 23.)])));
            {
                let _inner = Scope(CURRENT.replace(Some(Vec::new())));
                CURRENT.with_borrow(|v| assert!(v.as_ref().unwrap().is_empty()));
            }
            CURRENT.with_borrow(|v| assert_eq!(v.as_ref().unwrap().len(), 1));
        }
        CURRENT.with_borrow(|v| assert!(v.is_none()));
    }
}
