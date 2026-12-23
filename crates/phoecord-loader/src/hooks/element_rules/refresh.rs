//! Redraws the whole window when the element rules change, the views GPUI caches too.
//!
//! GPUI reuses what a cached `AnyView` drew last frame unless the view was notified or the window
//! is refreshing: a plain redraw or `cx.notify()` of the root view leaves the cached views as they
//! were drawn. Seen live on Stable 2.0.101321: a rule on `#sidebar-nav` (the channel list, a
//! cached view) showed nothing until a category was collapsed, and removed rules stayed the same
//! way. So after the rules in effect change and their hooks are in or out ([`want`]), the next
//! frame does what `gpui::Window::refresh` does: it sets the window's `refreshing` flag and marks
//! its invalidator dirty, and the draw that follows renders every view again.
//!
//! `Window::refresh` is inlined in Phoenix; its pieces are found structurally
//! (`phoecord_sigs::locate::frames::window_refresh`): `set_dirty`, the invalidator's offset and
//! the flag's. It runs on the watch chain ([`crate::hooks::frames::add_task`]), on Discord's UI
//! thread before the frame is drawn (a next-frame callback runs before GPUI looks at whether the
//! window is dirty), never during a draw. Where it was not found, cached views take the rules when
//! they redraw on their own, as before.

// Without the watch chain (macOS) only `start`'s note is used.
#![cfg_attr(not(native_hooks), allow(dead_code))]

use crate::hooks::abi::Memory;
use crate::log::Logger;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// `WindowInvalidator::set_dirty(invalidator, dirty)`, the invalidator being the `Rc` the window
/// holds, or the address of the window's field holding it ([`Refresh::by_ref`], Canary
/// 2.0.102037).
pub type SetDirty = unsafe extern "C-unwind" fn(usize, bool);

/// In the invalidator's `Rc`: its `RefCell`'s borrow flag, after the two counts. `set_dirty`
/// takes it mutably, and panics when it is already borrowed.
const BORROW: usize = 0x10;

/// The client's own pieces of `Window::refresh`.
#[derive(Clone, Copy)]
pub struct Refresh {
    set_dirty: SetDirty,
    /// Offset in `Window` of the invalidator's `Rc`.
    invalidator: usize,
    /// Offset in `Window` of `refreshing: bool`.
    refreshing: usize,
    /// `set_dirty` takes `&window.invalidator`, not the `Rc` itself.
    by_ref: bool,
}

/// What [`Refresh::window`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refreshed {
    /// The window draws again in full at this frame.
    Done,
    /// The invalidator is borrowed: nothing was written, try at the next frame.
    Busy,
    /// The window's fields could not be read: nothing was written.
    Unreadable,
}

impl Refresh {
    /// # Safety
    /// `set_dirty` is the client's `WindowInvalidator::set_dirty`, and both offsets and `by_ref`
    /// are the ones read from its code with it.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn at(
        set_dirty: usize,
        invalidator: usize,
        refreshing: usize,
        by_ref: bool,
    ) -> Refresh {
        Refresh {
            // SAFETY: the caller's contract; a function pointer is one address.
            set_dirty: unsafe { std::mem::transmute::<usize, SetDirty>(set_dirty) },
            invalidator,
            refreshing,
            by_ref,
        }
    }

    /// `window.refresh()`: sets `refreshing` and marks the invalidator dirty, unless its cell is
    /// borrowed or a field cannot be read.
    ///
    /// # Safety
    /// `window` is the client's live `Window`, on its UI thread, outside a draw (a next-frame
    /// callback), and `mem` reads this process.
    pub unsafe fn window(&self, mem: &dyn Memory, window: usize) -> Refreshed {
        let Some(field) = window.checked_add(self.invalidator) else {
            return Refreshed::Unreadable;
        };
        let Some(invalidator) = mem.word(field).filter(|&rc| rc != 0) else {
            return Refreshed::Unreadable;
        };
        match invalidator.checked_add(BORROW).and_then(|at| mem.word(at)) {
            None => return Refreshed::Unreadable,
            Some(0) => {}
            Some(_) => return Refreshed::Busy,
        }
        let Some(flag) = window.checked_add(self.refreshing) else {
            return Refreshed::Unreadable;
        };
        let mut byte = [0u8];
        if !mem.read(flag, &mut byte) {
            return Refreshed::Unreadable;
        }
        // SAFETY: the caller's contract: `flag` is the window's `refreshing` bool, just read, on
        // the UI thread that owns it, and no draw is running; `set_dirty` is the client's own,
        // given the window's invalidator, whose cell nothing borrows.
        unsafe {
            (flag as *mut u8).write(1);
            (self.set_dirty)(if self.by_ref { field } else { invalidator }, true);
        }
        Refreshed::Done
    }
}

/// The refreshes asked for and done.
#[derive(Default)]
pub struct Requests {
    /// Counts the rule changes whose hooks are in place: each asks for one refresh.
    wanted: AtomicU64,
    /// The last `wanted` a refresh was done (or given up) for.
    done: AtomicU64,
}

impl Requests {
    pub const fn new() -> Requests {
        Requests {
            wanted: AtomicU64::new(0),
            done: AtomicU64::new(0),
        }
    }

    /// Asks for one more refresh.
    pub fn want(&self) {
        self.wanted.fetch_add(1, Ordering::AcqRel);
    }

    /// The refresh asked for, if it is not done.
    fn pending(&self) -> Option<u64> {
        let wanted = self.wanted.load(Ordering::Acquire);
        (wanted != self.done.load(Ordering::Acquire)).then_some(wanted)
    }
}

/// The process's refreshes: [`want`] asks, the watch chain does them.
static REQUESTS: Requests = Requests::new();

/// Asks for the window to be refreshed at its next frame: the rules in effect changed and their
/// hooks are in or out.
pub fn want() {
    REQUESTS.want();
}

/// [`want_frame`] asked since the last frame.
static FRAME: AtomicBool = AtomicBool::new(false);

/// As [`want`], for data that landed rather than a rule change: says nothing in the log, and any
/// number of asks before the next frame make one refresh.
pub fn want_frame() {
    FRAME.store(true, Ordering::Release);
}

/// The client's `Window::refresh` pieces, once [`start`] found them.
static REFRESH: std::sync::OnceLock<Refresh> = std::sync::OnceLock::new();

/// Refreshes `window` now (sets `refreshing` and makes the invalidator dirty), so the next draw
/// renders every view again, cached ones too. `false` when the refresh pieces were not found or
/// the invalidator is busy (try again at the next frame).
///
/// # Safety
/// `window` is the client's live `Window`, on its UI thread, outside a draw.
pub unsafe fn refresh_window(window: usize) -> bool {
    let Some(refresh) = REFRESH.get() else {
        return false;
    };
    // SAFETY: the caller's contract.
    unsafe { refresh.window(&crate::hooks::ProcessMemory, window) == Refreshed::Done }
}

/// Once a frame: refreshes `window` when `requests` holds one not done. A borrowed invalidator
/// waits for the next frame; an unreadable window gives that request up, with one line in the log.
///
/// # Safety
/// As [`Refresh::window`].
pub unsafe fn on_frame(
    refresh: &Refresh,
    requests: &Requests,
    mem: &dyn Memory,
    window: usize,
    log: &dyn Fn(&str),
) {
    let Some(wanted) = requests.pending() else {
        return;
    };
    // SAFETY: the caller's contract.
    match unsafe { refresh.window(mem, window) } {
        Refreshed::Busy => {}
        Refreshed::Done => {
            requests.done.store(wanted, Ordering::Release);
            log("element rules: the window draws again in full, cached views too");
        }
        Refreshed::Unreadable => {
            requests.done.store(wanted, Ordering::Release);
            log(
                "element rules: the window could not be refreshed; cached views update when \
                 they redraw on their own",
            );
        }
    }
}

/// Finds the client's `Window::refresh` in the structural targets (`base` is Discord's image) and
/// puts [`on_frame`] on the watch chain; logs once when it cannot.
pub fn start(log: &Logger, base: usize) {
    let found = match crate::structural::current().map(|s| &s.targets.window_refresh) {
        None => Err("no structural locators on this build".to_owned()),
        Some(Err(why)) => Err(why.clone()),
        Some(Ok(found)) => Ok(*found),
    };
    let found = match found {
        Ok(found) => found,
        Err(why) => {
            log.log(&format!(
                "element rules: cached views update when they redraw on their own ({why})"
            ));
            return;
        }
    };
    #[cfg(all(native_hooks, target_pointer_width = "64"))]
    {
        // SAFETY: the structural locator read `set_dirty` and both offsets from the client's own
        // inlined `Window::refresh`, checked against `Window::draw`; the address is mapped into
        // this process at `base`.
        let refresh = unsafe {
            Refresh::at(
                base.wrapping_add(found.set_dirty),
                found.invalidator,
                found.refreshing,
                found.by_ref,
            )
        };
        let _ = REFRESH.set(refresh);
        log.log(&format!(
            "element rules: a rule change redraws cached views (invalidator +{:#x}, refreshing \
             +{:#x})",
            found.invalidator, found.refreshing
        ));
        crate::hooks::frames::add_task(move |_app, window| {
            let log = |line: &str| Logger::from_env().log(line);
            // SAFETY: as below. A busy window is tried again at the next frame.
            if FRAME.swap(false, Ordering::AcqRel)
                && unsafe { refresh.window(&crate::hooks::ProcessMemory, window) }
                    == Refreshed::Busy
            {
                want_frame();
            }
            // SAFETY: the watch chain runs after a frame, before the next draw, on the client's
            // UI thread with its own window.
            unsafe {
                on_frame(
                    &refresh,
                    &REQUESTS,
                    &crate::hooks::ProcessMemory,
                    window,
                    &log,
                );
            };
        });
    }
    #[cfg(not(all(native_hooks, target_pointer_width = "64")))]
    {
        let _ = (base, found);
        log.log("element rules: cached views update when they redraw on their own");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// This process's own memory, unchecked: the tests only hand it valid addresses, and refuse
    /// a null page.
    struct Direct;
    impl Memory for Direct {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            if addr < 0x1000 {
                return false;
            }
            // SAFETY: test addresses only.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }

    const INVALIDATOR: usize = 0x37a8;
    const REFRESHING: usize = 0x4146;

    /// The invalidator's `Rc<RefCell<_>>`: the counts, the borrow flag, then `dirty`.
    #[repr(C)]
    struct RcCell {
        strong: usize,
        weak: usize,
        borrow: isize,
        dirty: bool,
    }

    #[repr(C, align(8))]
    struct Window([u8; REFRESHING + 8]);

    static DIRTIED: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());

    /// What the client's `set_dirty` does: borrows the cell mutably and sets `dirty`.
    unsafe extern "C-unwind" fn set_dirty(rc: usize, dirty: bool) {
        // SAFETY: the test's `RcCell`.
        let cell = unsafe { &mut *(rc as *mut RcCell) };
        assert_eq!(cell.borrow, 0, "set_dirty with the cell borrowed");
        cell.dirty = dirty;
        DIRTIED.lock().unwrap().push((rc, dirty));
    }

    fn setup() -> (Box<Window>, Box<RcCell>) {
        let cell = Box::new(RcCell {
            strong: 1,
            weak: 1,
            borrow: 0,
            dirty: false,
        });
        let mut window = Box::new(Window([0; REFRESHING + 8]));
        let at = (&raw const *cell) as usize;
        window.0[INVALIDATOR..INVALIDATOR + 8].copy_from_slice(&at.to_le_bytes());
        (window, cell)
    }

    fn refresh() -> Refresh {
        // SAFETY: a stand-in with `set_dirty`'s signature.
        unsafe {
            Refresh::at(
                set_dirty as SetDirty as usize,
                INVALIDATOR,
                REFRESHING,
                false,
            )
        }
    }

    static DIRTIED_BY_REF: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());

    /// `set_dirty(&self, dirty)` of Canary 2.0.102037: the address of the window's field.
    unsafe extern "C-unwind" fn set_dirty_by_ref(field: usize, dirty: bool) {
        // SAFETY: the test window's field holding the `RcCell`'s address.
        let rc = unsafe { *(field as *const usize) };
        // SAFETY: the test's `RcCell`.
        let cell = unsafe { &mut *(rc as *mut RcCell) };
        assert_eq!(cell.borrow, 0, "set_dirty with the cell borrowed");
        cell.dirty = dirty;
        DIRTIED_BY_REF.lock().unwrap().push((field, dirty));
    }

    #[test]
    fn a_set_dirty_by_reference_gets_the_field() {
        let (window, cell) = setup();
        let w = window.0.as_ptr() as usize;
        // SAFETY: a stand-in with `set_dirty`'s signature.
        let refresh = unsafe {
            Refresh::at(
                set_dirty_by_ref as SetDirty as usize,
                INVALIDATOR,
                REFRESHING,
                true,
            )
        };
        // SAFETY: the test's window and stand-in.
        assert_eq!(unsafe { refresh.window(&Direct, w) }, Refreshed::Done);
        assert!(cell.dirty);
        assert_eq!(
            DIRTIED_BY_REF.lock().unwrap()[..],
            [(w + INVALIDATOR, true)]
        );
    }

    #[test]
    fn a_refresh_sets_the_flag_and_marks_the_invalidator_dirty() {
        let (window, cell) = setup();
        let w = window.0.as_ptr() as usize;
        // SAFETY: the test's window and stand-in.
        assert_eq!(unsafe { refresh().window(&Direct, w) }, Refreshed::Done);
        assert_eq!(window.0[REFRESHING], 1);
        assert!(cell.dirty);
        assert!(
            DIRTIED
                .lock()
                .unwrap()
                .contains(&((&raw const *cell) as usize, true))
        );
    }

    #[test]
    fn a_borrowed_invalidator_or_a_missing_one_changes_nothing() {
        let (window, mut cell) = setup();
        let w = window.0.as_ptr() as usize;
        cell.borrow = 1;
        // SAFETY: the test's window and stand-in.
        assert_eq!(unsafe { refresh().window(&Direct, w) }, Refreshed::Busy);
        assert_eq!(window.0[REFRESHING], 0);
        assert!(!cell.dirty);
        let empty = Box::new(Window([0; REFRESHING + 8]));
        // SAFETY: as above.
        assert_eq!(
            unsafe { refresh().window(&Direct, empty.0.as_ptr() as usize) },
            Refreshed::Unreadable
        );
        assert_eq!(empty.0[REFRESHING], 0);
    }

    /// One refresh per rule change, a busy frame retried at the next one.
    #[test]
    fn each_rule_change_refreshes_once_and_a_busy_frame_waits() {
        let (window, mut cell) = setup();
        let w = window.0.as_ptr() as usize;
        let lines = Mutex::new(Vec::new());
        let log = |line: &str| lines.lock().unwrap().push(line.to_owned());
        let r = refresh();
        let requests = Requests::new();
        // SAFETY: the test's window and stand-in, for each call.
        unsafe { on_frame(&r, &requests, &Direct, w, &log) };
        assert_eq!(window.0[REFRESHING], 0, "no change, no refresh");
        requests.want();
        cell.borrow = -1;
        unsafe { on_frame(&r, &requests, &Direct, w, &log) };
        assert_eq!(window.0[REFRESHING], 0, "borrowed: waits");
        assert!(requests.pending().is_some());
        cell.borrow = 0;
        unsafe { on_frame(&r, &requests, &Direct, w, &log) };
        assert_eq!(window.0[REFRESHING], 1);
        assert!(requests.pending().is_none());
        // The draw clears the flag; the next frames leave it alone until the rules change again.
        let flag = (w + REFRESHING) as *mut u8;
        // SAFETY: the test's window.
        unsafe { flag.write(0) };
        unsafe { on_frame(&r, &requests, &Direct, w, &log) };
        assert_eq!(window.0[REFRESHING], 0);
        requests.want();
        unsafe { on_frame(&r, &requests, &Direct, w, &log) };
        assert_eq!(window.0[REFRESHING], 1);
        assert_eq!(lines.lock().unwrap().len(), 2);
    }
}
