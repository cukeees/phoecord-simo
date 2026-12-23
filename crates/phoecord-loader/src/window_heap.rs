//! Memory for the code that runs while every other thread is suspended ([`crate::hook`], Windows).
//!
//! A suspended thread may hold a lock of the Windows heap, and an allocation that needs it waits
//! for ever: Discord then hangs as it starts, with every thread suspended. `HeapLock` does not
//! keep all of them free: seen live on Windows 11 (Discord 2.0.101989, 2026-12-23), the patching
//! thread waiting inside `RtlAllocateHeap` with the heap locked by itself.
//!
//! So while a window is open, what the patching thread allocates through Rust comes from a
//! [`ROOM`] of the program's own. The next window uses it again from its start, unless a block
//! lives on after its window (an error's text); that one's memory is never given twice. When there
//! is no room left the system's heap is asked, as before.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::UnsafeCell,
    sync::atomic::{AtomicU32, AtomicUsize, Ordering},
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

/// Enough for the lists `retour` makes for a set of a few hundred hooks.
const ROOM: usize = 256 * 1024;

#[repr(align(64))]
struct Room(UnsafeCell<[u8; ROOM]>);

// SAFETY: each byte is handed out once per window, to the one thread whose window it is.
unsafe impl Sync for Room {}

static ROOM_OF: Room = Room(UnsafeCell::new([0; ROOM]));
/// The thread whose window is open; `0` for none.
static OWNER: AtomicU32 = AtomicU32::new(0);
static USED: AtomicUsize = AtomicUsize::new(0);
/// Blocks of the room not given back yet.
static LIVE: AtomicUsize = AtomicUsize::new(0);

/// The program's allocator: the system's, but for the thread with an open [`Window`].
pub struct WindowHeap;

#[global_allocator]
static HEAP: WindowHeap = WindowHeap;

/// This thread's allocations come from the room until drop. One at a time in the process:
/// [`crate::hook`] holds its own lock around each.
pub(crate) struct Window(());

impl Window {
    pub(crate) fn open() -> Window {
        if LIVE.load(Ordering::Acquire) == 0 {
            USED.store(0, Ordering::Relaxed);
        }
        // SAFETY: plain Win32 call.
        OWNER.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
        Window(())
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        OWNER.store(0, Ordering::Release);
    }
}

fn mine() -> bool {
    let owner = OWNER.load(Ordering::Relaxed);
    // SAFETY: plain Win32 call, which reads the thread's own block.
    owner != 0 && owner == unsafe { GetCurrentThreadId() }
}

fn in_room(at: *const u8) -> bool {
    (at as usize).wrapping_sub(ROOM_OF.0.get() as usize) < ROOM
}

/// A block of the room, or null when it is full.
fn take(layout: Layout) -> *mut u8 {
    let base = ROOM_OF.0.get() as usize;
    let start = (base + USED.load(Ordering::Relaxed)).next_multiple_of(layout.align()) - base;
    let Some(end) = start.checked_add(layout.size()).filter(|&end| end <= ROOM) else {
        return std::ptr::null_mut();
    };
    USED.store(end, Ordering::Relaxed);
    LIVE.fetch_add(1, Ordering::AcqRel);
    // SAFETY: `start` is inside the room.
    unsafe { ROOM_OF.0.get().cast::<u8>().add(start) }
}

// SAFETY: every block is the system's or a part of the room no other live block has, of the size
// and alignment asked for; which of the two is told by its address when it comes back.
unsafe impl GlobalAlloc for WindowHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if mine() {
            let at = take(layout);
            if !at.is_null() {
                return at;
            }
        }
        // SAFETY: forwarded from the caller's contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if mine() {
            let at = take(layout);
            if !at.is_null() {
                // SAFETY: a block of this size, used before by an earlier window.
                unsafe { at.write_bytes(0, layout.size()) };
                return at;
            }
        }
        // SAFETY: forwarded from the caller's contract.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        if in_room(at) {
            // The newest block's room is free at once, also while an older one lives on.
            let start = at as usize - ROOM_OF.0.get() as usize;
            if mine() && start + layout.size() == USED.load(Ordering::Relaxed) {
                USED.store(start, Ordering::Relaxed);
            }
            LIVE.fetch_sub(1, Ordering::AcqRel);
            return;
        }
        // SAFETY: forwarded from the caller's contract; the block is the system's.
        unsafe { System.dealloc(at, layout) }
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if !in_room(at) && !mine() {
            // SAFETY: forwarded from the caller's contract; the block is the system's.
            return unsafe { System.realloc(at, layout, size) };
        }
        // SAFETY: the caller guarantees `size` fits the alignment; the new block is another one,
        // and both have at least the bytes copied.
        unsafe {
            let new = self.alloc(Layout::from_size_align_unchecked(size, layout.align()));
            if !new.is_null() {
                std::ptr::copy_nonoverlapping(at, new, layout.size().min(size));
                self.dealloc(at, layout);
            }
            new
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::while_suspended;
    use std::hint::black_box;

    fn is_ours<T>(v: &[T]) -> bool {
        in_room(v.as_ptr().cast())
    }

    /// Counted inside, asserted outside: a panic in the window would print with every other
    /// thread held.
    #[test]
    fn the_window_allocates_from_the_room_and_nothing_else_does() {
        assert!(!is_ours(&black_box(vec![1u8; 100])));
        let (first, grown, sum, zeroed) = while_suspended(&[], || {
            let mut v = black_box(Vec::<u64>::with_capacity(1));
            let first = is_ours(&v);
            v.extend(0..500);
            let zeroed = black_box(vec![0u8; 3000]);
            let clean = is_ours(&zeroed) && zeroed.iter().all(|&b| b == 0);
            (first, is_ours(&v), v.iter().sum::<u64>(), clean)
        })
        .unwrap();
        assert!(first && grown && zeroed);
        assert_eq!(sum, 499 * 500 / 2);
        assert!(!is_ours(&black_box(vec![1u8; 100])));
    }

    /// What outlives its window is not written over by the next, and more than the room holds
    /// comes from the system.
    #[test]
    fn a_block_kept_after_its_window_stays_whole() {
        let kept = while_suspended(&[], || black_box(vec![7u8; 1000])).unwrap();
        assert!(is_ours(&kept));
        for _ in 0..3 {
            while_suspended(&[], || drop(black_box(vec![9u8; 2000]))).unwrap();
        }
        assert!(kept.iter().all(|&b| b == 7));
        let mut kept = kept;
        kept.extend([7; 5000]);
        assert!(!is_ours(&kept), "grown outside a window: the system's");
        assert!(kept.len() == 6000 && kept.iter().all(|&b| b == 7));
    }
}
