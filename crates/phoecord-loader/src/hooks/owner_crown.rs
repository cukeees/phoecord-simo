//! ForceOwnerCrown on the client's own crown: an inline hook on the function that builds a member
//! list row (`member_row_build`, called by `MemberRowView`'s render). The row item it is given has
//! an "is owner" flag, and the client draws its golden crown after the badges when it is set.
//! Phoenix 0.1.0.2498 leaves it 0 on every row, so the hook sets it for the server's owner before
//! it calls through. The item is the call's own copy.
//!
//! Read from the arguments, seen live on 2498 (2026-12-09): the second is the row item (tag 1 for
//! a member at +0, the flag at +3, the user id at +0x10), the fourth starts with a copy of the
//! view's first fields (1 at +0, the server id at +8).
//!
//! Who owns the server comes from the plugin's model in this process, which the observer engine
//! fills behind a proxy (task 2.4.28).

const ITEM_MEMBER: u8 = 1;
const ITEM_OWNER: usize = 3;
const ITEM_USER: usize = 0x10;
/// The view copy's server id, in words.
const VIEW_GUILD: usize = 1;

/// Sets the row item's owner flag when its user owns the row's server.
///
/// # Safety
/// `item` must be 0x18 writable bytes of a member list row item and `view` two readable words.
pub unsafe fn mark(item: *mut u8, view: *const u64, owner: impl FnOnce(u64) -> Option<u64>) {
    if item.is_null() || view.is_null() {
        return;
    }
    // SAFETY: what the caller promises.
    unsafe {
        if item.read() != ITEM_MEMBER || view.read_unaligned() != 1 {
            return;
        }
        let guild = view.add(VIEW_GUILD).read_unaligned();
        let user = item.add(ITEM_USER).cast::<u64>().read_unaligned();
        if guild != 0 && owner(guild) == Some(user) {
            item.add(ITEM_OWNER).write(1);
        }
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::*;
    use crate::hook::{HookError, HookSet};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Windows x64: the row builder takes four registers and five stack words. Twelve words are
    /// passed on; the spare ones are the caller's own stack, which it never looks at.
    type RowFn = unsafe extern "C-unwind" fn(
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> usize;

    type OwnerOf = Box<dyn Fn(u64) -> Option<u64> + Send + Sync>;

    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static OWNER: OnceLock<OwnerOf> = OnceLock::new();

    /// Prepares the hook over the row builder at `target`; the caller installs the set.
    ///
    /// # Safety
    /// `target` must be the entry of the member row builder, located by its signature.
    pub unsafe fn prepare(
        set: &mut HookSet,
        target: usize,
        owner: OwnerOf,
    ) -> Result<(), HookError> {
        if OWNER.set(owner).is_err() {
            return Ok(());
        }
        // SAFETY: what the caller promises; the detour has the target's ABI.
        let hook = unsafe { set.add(target as *const (), detour as RowFn as *const ()) }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        Ok(())
    }

    unsafe extern "C-unwind" fn detour(
        a: usize,
        item: usize,
        c: usize,
        view: usize,
        e: usize,
        f: usize,
        g: usize,
        h: usize,
        i: usize,
        j: usize,
        k: usize,
        l: usize,
    ) -> usize {
        // A panic must not reach the client.
        let _ = std::panic::catch_unwind(|| {
            if let Some(owner) = OWNER.get() {
                // SAFETY: the builder's own second and fourth arguments.
                unsafe { mark(item as *mut u8, view as *const u64, owner) };
            }
        });
        // SAFETY: stored before the hook was enabled, so it is the trampoline.
        let original: RowFn = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
        // SAFETY: the client's own arguments, unchanged.
        unsafe { original(a, item, c, view, e, f, g, h, i, j, k, l) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUILD: u64 = 100_000_000_000_000_001;
    const OWNER: u64 = 1_315_719_335_662_190_733;

    fn run(tag: u8, user: u64, owner: Option<u64>) -> u8 {
        let mut item = [0u8; 0x18];
        item[0] = tag;
        item[ITEM_USER..].copy_from_slice(&user.to_le_bytes());
        let view = [1, GUILD];
        // SAFETY: buffers of the sizes `mark` asks for.
        unsafe {
            mark(item.as_mut_ptr(), view.as_ptr(), |g| {
                assert_eq!(g, GUILD);
                owner
            })
        };
        item[ITEM_OWNER]
    }

    #[test]
    fn only_the_owners_member_row_is_flagged() {
        assert_eq!(run(ITEM_MEMBER, OWNER, Some(OWNER)), 1);
        assert_eq!(run(ITEM_MEMBER, OWNER + 1, Some(OWNER)), 0);
        assert_eq!(run(ITEM_MEMBER, OWNER, None), 0);
        assert_eq!(run(0, OWNER, Some(OWNER)), 0, "a header row");
    }
}
