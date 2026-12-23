//! Inline detours (`retour`), installed and removed with every other thread of the process
//! suspended.
//!
//! The same engine on Windows and on Linux (task 3.4.3). Under it, the detour that relocates the
//! target's first instructions into a trampoline within ±2 GB of it is `retour::RawDetour` on
//! Windows and [`crate::linux::detour::RawDetour`] on Linux (`retour` does not build for x86-64
//! Linux); holding the other threads still is `SuspendThread` and `GetThreadContext` here, a
//! signal handler that parks each thread on Linux ([`crate::linux::suspend`]).
//!
//! Creating a detour (trampoline allocation, instruction decoding) happens first, with the
//! process running. Only the final patch (`enable` / `disable`) runs inside the suspended window,
//! and nothing there logs. A suspended thread may hold a lock, the heap's above all, and whoever
//! waits for it in the window waits for ever. Linux and macOS therefore allocate nothing there.
//! Windows cannot: `retour` collects the patched pages' old protection into a `Vec`. That memory
//! comes from a room of the loader's own ([`crate::window_heap`]). The process heap is locked too,
//! before the first thread is suspended and until after the last one is resumed, for what the
//! system itself may allocate there; that alone does not keep every lock of the heap free.
//! A thread not yet suspended may start another, so on Windows and macOS the threads are listed
//! again until a list holds no new one.
//! If a suspended thread's instruction pointer sits inside a function about to be patched, the
//! threads are resumed and the attempt is retried a few times instead of patching under it.

#[cfg(target_os = "linux")]
use crate::linux::detour::RawDetour;
#[cfg(target_os = "macos")]
use crate::macos::detour::RawDetour;
#[cfg(windows)]
use retour::RawDetour;
use std::{
    fmt,
    mem::ManuallyDrop,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        Memory::{GetProcessHeap, HeapLock, HeapUnlock},
        Threading::{
            GetCurrentProcess, GetCurrentThreadId, GetThreadId, ResumeThread, SuspendThread,
            THREAD_GET_CONTEXT, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
        },
    },
};

#[derive(Debug)]
pub enum HookError {
    Detour(String),
    /// A patch that failed while the other threads were held: a fixed text, since nothing in
    /// that window may allocate (Linux).
    Patch(&'static str),
    /// Another thread kept executing inside a patch site; nothing was patched.
    Busy,
    /// A thread of the process could not be suspended.
    Suspend,
    /// Linux: a thread did not stop, and which; Windows: new threads kept starting (made once the
    /// others run again).
    Stuck(String),
}

impl fmt::Display for HookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HookError::Detour(e) => write!(f, "detour error: {e}"),
            HookError::Patch(e) => write!(f, "patch error: {e}"),
            HookError::Busy => f.write_str("a thread was executing inside the patch site"),
            HookError::Suspend => f.write_str("could not suspend all threads"),
            HookError::Stuck(why) => write!(f, "could not suspend all threads: {why}"),
        }
    }
}

impl std::error::Error for HookError {}

#[cfg(target_os = "linux")]
impl From<crate::linux::detour::DetourError> for HookError {
    fn from(e: crate::linux::detour::DetourError) -> Self {
        use crate::linux::detour::DetourError;
        match e {
            DetourError::Setup(s) => HookError::Detour(s),
            DetourError::Patch(s) => HookError::Patch(s),
        }
    }
}

#[cfg(target_os = "macos")]
impl From<crate::macos::detour::DetourError> for HookError {
    fn from(e: crate::macos::detour::DetourError) -> Self {
        use crate::macos::detour::DetourError;
        match e {
            DetourError::Setup(s) => HookError::Detour(s),
            DetourError::Patch(s) => HookError::Patch(s),
        }
    }
}

#[cfg(windows)]
impl From<retour::Error> for HookError {
    fn from(e: retour::Error) -> Self {
        HookError::Detour(e.to_string())
    }
}

/// Bytes at a patch site that must not be executing while it is rewritten. A 64-bit jump
/// sequence is at most 14 bytes; 16 leaves some slack.
const PATCH_SPAN: usize = 16;

/// Held around every call into `retour` and around every suspended window. `retour` takes a lock
/// of its own both to create and to patch a detour, so a thread suspended while creating or
/// dropping one would block the patching thread for ever; and two threads suspending "all other
/// threads" at once would suspend each other.
pub(crate) fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    // The lock guards no data, so a panic while it was held leaves nothing broken.
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One prepared detour.
pub struct Hook {
    raw: ManuallyDrop<RawDetour>,
    target: usize,
    /// Set before the first attempt to install the set it is in.
    was_live: AtomicBool,
}

impl Drop for Hook {
    /// Frees a detour that was never live. One that was is kept for the life of the process: a
    /// thread may still be in it or on its way through its trampoline, and nothing tells when the
    /// last one has left.
    fn drop(&mut self) {
        if *self.was_live.get_mut() {
            return;
        }
        let _serial = serial();
        // SAFETY: `raw` is dropped here only, and not used afterwards.
        unsafe { ManuallyDrop::drop(&mut self.raw) };
    }
}

impl Hook {
    /// Entry of the relocated original function; call it from the detour to run the real code.
    pub fn original(&self) -> *const () {
        std::ptr::from_ref(self.raw.trampoline())
    }

    pub fn is_enabled(&self) -> bool {
        self.raw.is_enabled()
    }

    /// # Safety
    /// Every other thread must be suspended and none may execute inside the patch site.
    unsafe fn set_enabled(&self, on: bool) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller's contract.
        unsafe {
            if on {
                self.raw.enable()
            } else {
                self.raw.disable()
            }
            .map_err(HookError::from)
        }
    }
}

/// The lock of the process heap (the one Rust allocates from), held by this thread until drop.
/// The lock is recursive: this thread goes on allocating, the others wait.
#[cfg(windows)]
struct HeapHeld(HANDLE);

#[cfg(windows)]
impl HeapHeld {
    fn take() -> Option<HeapHeld> {
        // SAFETY: the process heap's handle lives as long as the process; a successful lock is
        // released once, by `drop`, on this thread (the handle keeps the type off other threads).
        unsafe {
            let heap = GetProcessHeap();
            (HeapLock(heap) != 0).then(|| HeapHeld(heap))
        }
    }
}

#[cfg(windows)]
impl Drop for HeapHeld {
    fn drop(&mut self) {
        // SAFETY: this thread locked the heap in `take`.
        unsafe { HeapUnlock(self.0) };
    }
}

/// All suspended threads of this process except the caller, resumed on drop.
#[cfg(windows)]
struct Suspended {
    /// Each thread's id and handle. Never grows while threads are suspended.
    held: Vec<(u32, HANDLE)>,
    /// Dropped after `Suspended::drop` has resumed the threads.
    _heap: HeapHeld,
}

/// `NtGetNextThread(process, after, access, attributes, flags, &mut thread)`: opens the thread
/// that follows `after` (null: the first) in the process. One system call, so unlike a Toolhelp
/// snapshot it needs no memory and no lock of this process.
#[cfg(windows)]
type NextThread = unsafe extern "system" fn(HANDLE, HANDLE, u32, u32, u32, *mut HANDLE) -> i32;

#[cfg(windows)]
fn next_thread() -> Option<NextThread> {
    let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
    // SAFETY: ntdll is mapped in every process; both names are NUL-terminated, and the export has
    // this signature on every Windows since Vista.
    unsafe {
        let module = GetModuleHandleW(ntdll.as_ptr());
        if module.is_null() {
            return None;
        }
        let entry = GetProcAddress(module, c"NtGetNextThread".as_ptr().cast())?;
        Some(std::mem::transmute::<
            unsafe extern "system" fn() -> isize,
            NextThread,
        >(entry))
    }
}

/// Most times one hold lists the threads; a process that keeps starting threads past it fails it.
#[cfg(windows)]
const ROUNDS: usize = 16;

#[cfg(windows)]
impl Suspended {
    /// Shows `keep` a handle to each thread of the process, the caller's included; the handles it
    /// answers `true` for are its own, the others are closed. `false` when the list broke off.
    /// Allocates nothing and takes no lock.
    fn each_thread(next: NextThread, mut keep: impl FnMut(HANDLE) -> bool) -> bool {
        const NO_MORE_ENTRIES: i32 = 0x8000_001A_u32 as i32;
        const ACCESS: u32 =
            THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_LIMITED_INFORMATION;
        let (mut at, mut kept): (HANDLE, bool) = (std::ptr::null_mut(), true);
        loop {
            let mut thread: HANDLE = std::ptr::null_mut();
            // SAFETY: `at` is null or a thread handle still open; `thread` takes the next one.
            let status = unsafe { next(GetCurrentProcess(), at, ACCESS, 0, 0, &raw mut thread) };
            if !kept {
                // SAFETY: a handle of ours nobody kept, closed once.
                unsafe { CloseHandle(at) };
            }
            if status != 0 {
                return status == NO_MORE_ENTRIES;
            }
            at = thread;
            kept = keep(thread);
        }
    }

    /// Suspends every other thread, with the process heap locked first ([`HeapHeld`]), those
    /// started meanwhile included: with every thread held, none can start another.
    fn all_other_threads() -> Result<Suspended, HookError> {
        let next = next_thread().ok_or(HookError::Suspend)?;
        let mut running = 0;
        let counted = Self::each_thread(next, |_| {
            running += 1;
            false
        });
        if !counted {
            return Err(HookError::Suspend);
        }
        // SAFETY: plain Win32 call.
        let me = unsafe { GetCurrentThreadId() };
        let mut guard = Suspended {
            // Room for the threads that start until all are held.
            held: Vec::with_capacity(2 * running + 256),
            _heap: HeapHeld::take().ok_or(HookError::Suspend)?,
        };
        let held = &mut guard.held;
        let (mut listed, mut settled) = (true, false);
        for _ in 0..ROUNDS {
            let (mut new, mut fits) = (false, true);
            let before = held.len();
            listed &= Self::each_thread(next, |thread| {
                // SAFETY: an open handle with the right to ask.
                let id = unsafe { GetThreadId(thread) };
                if id == me || held.iter().any(|&(known, _)| known == id) {
                    return false;
                }
                // Without its id the thread may be the caller's own.
                if id == 0 || held.len() == held.capacity() {
                    fits = false;
                    return false;
                }
                // SAFETY: a thread handle we own. A thread that is ending fails with u32::MAX.
                if unsafe { SuspendThread(thread) } == u32::MAX {
                    return false;
                }
                held.push((id, thread));
                new = true;
                true
            });
            // `SuspendThread` only asks: reading a thread's context waits until it has stopped,
            // so a thread it was starting is in the next list. After all were asked, so on a busy
            // machine they stop side by side, not one after the other.
            #[cfg(target_arch = "x86_64")]
            for &(_, thread) in &held[before..] {
                let _ = Self::stopped_at(thread);
            }
            settled = listed && fits && !new;
            if !listed || !fits || !new {
                break;
            }
        }
        if settled {
            return Ok(guard);
        }
        // Released first: making the text allocates.
        drop(guard);
        Err(if listed {
            HookError::Stuck("new threads kept starting".into())
        } else {
            HookError::Suspend
        })
    }

    /// A suspended thread's instruction pointer, read once it has actually stopped.
    #[cfg(target_arch = "x86_64")]
    fn stopped_at(thread: HANDLE) -> Option<usize> {
        use windows_sys::Win32::System::Diagnostics::Debug::{
            CONTEXT, CONTEXT_CONTROL_AMD64, GetThreadContext,
        };
        // GetThreadContext requires a 16-byte aligned CONTEXT (fails with 998 otherwise).
        #[repr(align(16))]
        struct Aligned(CONTEXT);
        // SAFETY: CONTEXT is plain data; `ContextFlags` is set before the call, and `thread` is a
        // suspended thread's handle opened with THREAD_GET_CONTEXT.
        unsafe {
            let mut ctx: Aligned = std::mem::zeroed();
            ctx.0.ContextFlags = CONTEXT_CONTROL_AMD64;
            (GetThreadContext(thread, &mut ctx.0) != 0).then_some(ctx.0.Rip as usize)
        }
    }

    /// True if any suspended thread is executing within `PATCH_SPAN` bytes after one of `sites`.
    #[cfg(target_arch = "x86_64")]
    fn any_inside(&self, sites: &[usize]) -> bool {
        self.held.iter().any(|&(_, thread)| {
            let Some(rip) = Self::stopped_at(thread) else {
                return true; // cannot tell: assume the worst
            };
            sites.iter().any(|&s| rip >= s && rip < s + PATCH_SPAN)
        })
    }

    #[cfg(not(target_arch = "x86_64"))]
    fn any_inside(&self, _sites: &[usize]) -> bool {
        false
    }
}

#[cfg(windows)]
impl Drop for Suspended {
    fn drop(&mut self) {
        for &(_, h) in &self.held {
            // SAFETY: `h` is a suspended thread handle we own.
            unsafe {
                ResumeThread(h);
                CloseHandle(h);
            }
        }
    }
}

/// Runs `patch` with the other threads suspended and none of them inside `sites`.
pub(crate) fn while_suspended<R>(
    sites: &[usize],
    patch: impl FnOnce() -> R,
) -> Result<R, HookError> {
    // Taken before the first thread is suspended, released after the last one is resumed.
    let _serial = serial();
    // Linux: a round a thread did not answer is tried again after a growing pause (a thread in an
    // uninterruptible wait answers once it is out). Windows: so is one new threads kept out of.
    let mut stuck = 0u32;
    for _ in 0..20 {
        let guard = match Suspended::all_other_threads() {
            Ok(g) => g,
            Err(HookError::Stuck(_)) if stuck < 6 => {
                stuck += 1;
                std::thread::sleep(std::time::Duration::from_millis(20u64 << stuck));
                continue;
            }
            Err(e) => return Err(e),
        };
        if guard.any_inside(sites) {
            drop(guard);
            // Gives the busy thread time to leave.
            std::thread::sleep(std::time::Duration::from_millis(1));
            continue;
        }
        #[cfg(windows)]
        let room = crate::window_heap::Window::open();
        let r = patch();
        #[cfg(windows)]
        drop(room);
        drop(guard);
        return Ok(r);
    }
    Err(HookError::Busy)
}

/// Linux: the other threads parked in a signal handler ([`crate::linux::suspend`]), released on
/// drop.
#[cfg(target_os = "linux")]
struct Suspended(crate::linux::suspend::Suspended);

#[cfg(target_os = "linux")]
impl Suspended {
    fn all_other_threads() -> Result<Suspended, HookError> {
        crate::linux::suspend::Suspended::all_other_threads().map(Suspended)
    }

    fn any_inside(&self, sites: &[usize]) -> bool {
        self.0.any_inside(sites, PATCH_SPAN)
    }
}

/// macOS: the other threads held by Mach's `thread_suspend` ([`crate::macos::suspend`]), resumed
/// on drop.
#[cfg(target_os = "macos")]
struct Suspended(crate::macos::suspend::Suspended);

#[cfg(target_os = "macos")]
impl Suspended {
    fn all_other_threads() -> Result<Suspended, HookError> {
        crate::macos::suspend::Suspended::all_other_threads()
            .map(Suspended)
            .ok_or(HookError::Suspend)
    }

    fn any_inside(&self, sites: &[usize]) -> bool {
        self.0.any_inside(sites, PATCH_SPAN)
    }
}

/// A set of detours installed and removed together.
#[derive(Default)]
pub struct HookSet {
    hooks: Vec<Arc<Hook>>,
}

impl HookSet {
    pub fn new() -> HookSet {
        HookSet::default()
    }

    /// Prepares a detour from `target` to `detour` (not active until [`install_all`]). The
    /// returned handle gives access to the original through [`Hook::original`].
    ///
    /// # Safety
    /// `target` must be the entry of a function with enough relocatable bytes at its start, and
    /// `detour` must be a function with the same signature and ABI.
    ///
    /// [`install_all`]: HookSet::install_all
    pub unsafe fn add(
        &mut self,
        target: *const (),
        detour: *const (),
    ) -> Result<Arc<Hook>, HookError> {
        let raw = {
            let _serial = serial();
            // SAFETY: forwarded from the caller's contract.
            unsafe { RawDetour::new(target, detour) }?
        };
        let hook = Arc::new(Hook {
            raw: ManuallyDrop::new(raw),
            target: target as usize,
            was_live: AtomicBool::new(false),
        });
        self.hooks.push(hook.clone());
        Ok(hook)
    }

    pub fn len(&self) -> usize {
        self.hooks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hooks.is_empty()
    }

    fn set_all(&self, on: bool) -> Result<(), HookError> {
        let sites: Vec<usize> = self
            .hooks
            .iter()
            .filter(|h| h.is_enabled() != on)
            .map(|h| h.target)
            .collect();
        if sites.is_empty() {
            return Ok(());
        }
        if on {
            // All of them, whether or not each goes in: a thread in the detour of one that did
            // may go through another's trampoline.
            for h in &self.hooks {
                h.was_live.store(true, Ordering::Relaxed);
            }
        }
        while_suspended(&sites, || {
            for h in self.hooks.iter().filter(|h| h.is_enabled() != on) {
                // SAFETY: other threads are suspended and none is inside a patch site.
                unsafe { h.set_enabled(on)? };
            }
            Ok::<(), HookError>(())
        })?
    }

    /// Activates every hook.
    pub fn install_all(&self) -> Result<(), HookError> {
        self.set_all(true)
    }

    /// Adds hooks with `prepare` and activates the set. On an error of either nothing of it stays
    /// ([`HookSet::roll_back`]): a hook left behind by a `prepare` that failed half way would go
    /// in with the next caller's, without what its detour needs.
    pub fn install_new<T>(
        &mut self,
        prepare: impl FnOnce(&mut HookSet) -> Result<T, HookError>,
    ) -> Result<T, HookError> {
        let before = self.len();
        match prepare(self) {
            Ok(done) => self.install_since(before).map(|()| done),
            Err(e) => {
                // None of them was live, so nothing has to be disabled and this cannot fail.
                let _ = self.roll_back(before);
                Err(e)
            }
        }
    }

    /// Activates every hook; on an error takes out those added after the set held `before`.
    pub fn install_since(&mut self, before: usize) -> Result<(), HookError> {
        let installed = self.install_all();
        if installed.is_err() {
            // One that cannot be disabled stays, whole: its `prepare` finished.
            let _ = self.roll_back(before);
        }
        installed
    }

    /// Restores the original code of every hook.
    pub fn uninstall_all(&self) -> Result<(), HookError> {
        self.set_all(false)
    }

    /// Takes out the hooks added after the set held `len`, so a caller whose install failed half
    /// way leaves the set as it found it: the ones already enabled are disabled first, then all
    /// of them are dropped (the memory of one that was live stays, see [`Hook`]'s `drop`). On an
    /// error they stay in the set (a detour that may still be
    /// active is never dropped).
    pub fn roll_back(&mut self, len: usize) -> Result<(), HookError> {
        if len >= self.hooks.len() {
            return Ok(());
        }
        let added = &self.hooks[len..];
        let sites: Vec<usize> = added
            .iter()
            .filter(|h| h.is_enabled())
            .map(|h| h.target)
            .collect();
        if !sites.is_empty() {
            while_suspended(&sites, || {
                for h in added.iter().filter(|h| h.is_enabled()) {
                    // SAFETY: other threads are suspended and none is inside a patch site.
                    unsafe { h.set_enabled(false)? };
                }
                Ok::<(), HookError>(())
            })??;
        }
        self.hooks.truncate(len);
        Ok(())
    }
}

/// The hooks of this process, so that unloading the DLL can remove them.
pub fn global() -> &'static Mutex<HookSet> {
    static SET: OnceLock<Mutex<HookSet>> = OnceLock::new();
    SET.get_or_init(|| Mutex::new(HookSet::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[inline(never)]
    extern "C" fn target(x: i32) -> i32 {
        std::hint::black_box(x) * 2 + 1
    }

    extern "C" fn replacement(x: i32) -> i32 {
        std::hint::black_box(x) * 2 + 1000
    }

    /// A no-op style hook (calls through to the original) installs and uninstalls 100 times.
    #[test]
    fn install_uninstall_100_times() {
        let mut set = HookSet::new();
        // SAFETY: `target` and `replacement` share the signature `extern "C" fn(i32) -> i32`.
        let d = unsafe {
            set.add(
                target as extern "C" fn(i32) -> i32 as *const (),
                replacement as extern "C" fn(i32) -> i32 as *const (),
            )
        }
        .unwrap();
        for _ in 0..100 {
            set.install_all().unwrap();
            assert_eq!(target(3), 1006); // detour active
            // SAFETY: the trampoline is the relocated original with the same signature.
            let orig: extern "C" fn(i32) -> i32 = unsafe { std::mem::transmute(d.original()) };
            assert_eq!(orig(3), 7);
            set.uninstall_all().unwrap();
            assert_eq!(target(3), 7); // restored
        }
    }

    #[inline(never)]
    extern "C" fn kept(x: i32) -> i32 {
        std::hint::black_box(x) + 10
    }

    #[inline(never)]
    extern "C" fn rolled(x: i32) -> i32 {
        std::hint::black_box(x) + 20
    }

    extern "C" fn plus_1000(x: i32) -> i32 {
        std::hint::black_box(x) + 1000
    }

    /// A failed install takes out only what it added, enabled or not; the rest stays as it was.
    #[test]
    fn roll_back_takes_out_only_the_hooks_added_after() {
        let f = |f: extern "C" fn(i32) -> i32| f as *const ();
        let mut set = HookSet::new();
        // SAFETY: all three functions share the signature `extern "C" fn(i32) -> i32`.
        unsafe { set.add(f(kept), f(plus_1000)) }.unwrap();
        set.install_all().unwrap();
        let before = set.len();
        // SAFETY: as above.
        unsafe { set.add(f(rolled), f(plus_1000)) }.unwrap();
        set.install_all().unwrap();
        assert_eq!(rolled(1), 1001);
        set.roll_back(before).unwrap();
        assert_eq!(set.len(), before);
        assert_eq!(rolled(1), 21, "the rolled back detour is gone");
        assert_eq!(kept(1), 1001, "the earlier one stays installed");
        // Added and never installed: taken out the same way.
        // SAFETY: as above.
        unsafe { set.add(f(rolled), f(plus_1000)) }.unwrap();
        set.roll_back(before).unwrap();
        assert_eq!(set.len(), before);
        set.roll_back(before + 5).unwrap();
        set.uninstall_all().unwrap();
        assert_eq!(kept(1), 11);
    }

    #[inline(never)]
    extern "C" fn busy(x: i32) -> i32 {
        std::hint::black_box(x).wrapping_mul(3)
    }

    extern "C" fn busy_detour(x: i32) -> i32 {
        std::hint::black_box(x).wrapping_mul(3).wrapping_add(1)
    }

    /// Threads keep calling the target while it is hooked and unhooked: each call sees the whole
    /// original or the whole detour, never a half-written jump.
    #[test]
    fn hooking_under_busy_threads() {
        let f = |f: extern "C" fn(i32) -> i32| f as *const ();
        let stop = Arc::new(AtomicBool::new(false));
        let callers: Vec<_> = (0..3)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut calls = 0u64;
                    // At least one call, also when a loaded PC starts this thread late.
                    loop {
                        let r = busy(7);
                        assert!(r == 21 || r == 22, "a call returned {r}");
                        calls += 1;
                        if stop.load(Ordering::Relaxed) {
                            break calls;
                        }
                    }
                })
            })
            .collect();
        let mut set = HookSet::new();
        // SAFETY: both functions share the signature `extern "C" fn(i32) -> i32`.
        unsafe { set.add(f(busy), f(busy_detour)) }.unwrap();
        for _ in 0..50 {
            set.install_all().unwrap();
            assert_eq!(busy(7), 22);
            set.uninstall_all().unwrap();
            assert_eq!(busy(7), 21);
        }
        stop.store(true, Ordering::Relaxed);
        for c in callers {
            assert!(c.join().unwrap() > 0);
        }
    }

    /// `retour` allocates inside the window (module docs), so the heap must be usable there while
    /// other threads allocate. Blocks of this size take the heap's lock; without
    /// [`HeapHeld`] this test never ends.
    #[cfg(windows)]
    #[test]
    fn the_suspended_window_may_use_the_heap() {
        use std::hint::black_box;
        const BLOCK: usize = 64 * 1024;
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        drop(black_box(Vec::<u8>::with_capacity(BLOCK)));
                    }
                });
            }
            for _ in 0..100 {
                while_suspended(&[], || drop(black_box(Vec::<u8>::with_capacity(BLOCK)))).unwrap();
            }
            stop.store(true, Ordering::Relaxed);
        });
    }

    /// A thread keeps starting others while the window opens: the ones it started after the first
    /// list are held too, so none of them runs inside the window.
    #[cfg(windows)]
    #[test]
    fn threads_started_while_the_window_opens_are_held_too() {
        use std::sync::atomic::AtomicU64;
        let (ticks, stop) = (AtomicU64::new(0), AtomicBool::new(false));
        let ran = std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    // Short-lived threads, a few at a time, so new ones keep starting for the
                    // whole test.
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::scope(|s| {
                            for _ in 0..4 {
                                s.spawn(|| {
                                    let born = std::time::Instant::now();
                                    while born.elapsed().as_millis() < 5 {
                                        ticks.fetch_add(1, Ordering::Relaxed);
                                    }
                                });
                            }
                        });
                    }
                });
            }
            while ticks.load(Ordering::Relaxed) == 0 {
                std::thread::yield_now();
            }
            // Counted inside, asserted outside: a panic in the window would print with every
            // other thread held.
            let mut ran = 0;
            for _ in 0..20 {
                let moved = while_suspended(&[], || {
                    let before = ticks.load(Ordering::Relaxed);
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    ticks.load(Ordering::Relaxed) != before
                });
                ran += usize::from(moved.unwrap_or(true));
            }
            stop.store(true, Ordering::Relaxed);
            ran
        });
        assert_eq!(ran, 0, "windows in which a thread ran, of 20");
    }

    #[inline(never)]
    extern "C" fn once_live(x: i32) -> i32 {
        std::hint::black_box(x) + 30
    }

    /// A thread may still be in the trampoline of a hook that was live, so rolling it back must
    /// not give the trampoline's memory to the next hook; one never live is freed.
    #[test]
    fn a_rolled_back_hook_that_was_live_keeps_its_trampoline() {
        let f = |f: extern "C" fn(i32) -> i32| f as *const ();
        let mut set = HookSet::new();
        // SAFETY: both functions share the signature `extern "C" fn(i32) -> i32`.
        let was = unsafe { set.add(f(once_live), f(plus_1000)) }
            .unwrap()
            .original();
        set.install_all().unwrap();
        assert_eq!(once_live(1), 1001);
        set.roll_back(0).unwrap();
        assert!(set.is_empty());
        assert_eq!(once_live(1), 31);
        // SAFETY: as above.
        let next = unsafe { set.add(f(once_live), f(plus_1000)) }
            .unwrap()
            .original();
        assert_ne!(next, was, "the trampoline's memory was given away");
        // SAFETY: the trampoline is the relocated original with the same signature.
        let late: extern "C" fn(i32) -> i32 = unsafe { std::mem::transmute(was) };
        assert_eq!(late(1), 31, "a call still on its way finishes");
        set.roll_back(0).unwrap();
    }

    #[inline(never)]
    extern "C" fn half(x: i32) -> i32 {
        std::hint::black_box(x) + 40
    }

    /// What a `prepare` that fails half way added must not go in with the next install.
    #[test]
    fn a_prepare_that_fails_half_way_leaves_nothing_for_the_next_install() {
        let f = |f: extern "C" fn(i32) -> i32| f as *const ();
        let mut set = HookSet::new();
        let failed = set.install_new(|set| {
            // SAFETY: both functions share the signature `extern "C" fn(i32) -> i32`.
            unsafe { set.add(f(half), f(plus_1000)) }?;
            Err::<(), _>(HookError::Detour("the second is not found".into()))
        });
        assert!(failed.is_err());
        assert!(set.is_empty());
        set.install_all().unwrap();
        assert_eq!(half(1), 41);
        // SAFETY: as above.
        set.install_new(|set| unsafe { set.add(f(half), f(plus_1000)) }.map(drop))
            .unwrap();
        assert_eq!(half(1), 1001);
        set.uninstall_all().unwrap();
        assert_eq!(half(1), 41);
    }

    #[test]
    fn empty_set_is_a_no_op() {
        let set = HookSet::new();
        assert!(set.is_empty());
        set.install_all().unwrap();
        set.uninstall_all().unwrap();
    }
}
