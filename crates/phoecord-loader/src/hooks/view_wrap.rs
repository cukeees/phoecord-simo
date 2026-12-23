//! The generic view-render wrap (task 2.3.10): run PhoeCord code around a Phoenix view's
//! `Render::render`, keyed by [`View`].
//!
//! A surface implements [`ViewHook`] and adds it to a [`ViewHooks`] registry:
//!
//! ```
//! use phoecord_loader::found::View;
//! use phoecord_loader::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
//!
//! struct MySurface;
//! impl ViewHook for MySurface {
//!     fn after(&self, call: &RenderCall) {
//!         // The client's render has run: `call.out` holds what it returned.
//!         let _ = call.out;
//!     }
//! }
//!
//! let mut hooks = ViewHooks::new();
//! hooks.add(View::MemberRow, MySurface);
//! assert_eq!(hooks.views(), [View::MemberRow]);
//! ```
//!
//! The loader's one registry is built in its worker (`view_surfaces` in `entry.rs`): a surface
//! adds its callbacks there and never installs a detour itself. `prepare` (Windows x64) puts one
//! inline detour on each hooked view's render, located by
//! [`Scan::view_render`](crate::found::Scan::view_render); a view whose
//! signature misses, or whose prologue the detour refuses, stays off on its own. A view with no
//! callback is not touched.
//!
//! Every view's render takes the same four arguments in Rust's own order, read statically on
//! 0.1.0.2208 (`RowView` and `ProfileView`): the output, the view (`&mut self`), the window and the
//! app context; [`RenderCall`] has them. An older pass of the recon notes had the window and the
//! view the other way round.
//!
//! **Appending a child** is the callback's job, in [`ViewHook::after`]: what a render writes into
//! `out` can differ per view type, and the wrap neither reads nor changes it. The notes do not
//! record it per view, so there is no shared append helper.

use crate::found::View;
use std::sync::Arc;

/// One call of a hooked render, as the client made it. The addresses are valid only until the
/// callback returns, on the client's UI thread; read them through
/// [`Memory`](crate::hooks::abi::Memory), which fails instead of faulting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderCall {
    /// The view being rendered.
    pub view: View,
    /// Where render returns its element. Not yet written in [`ViewHook::before`].
    pub out: usize,
    /// The view itself: render's `&mut self`, its second argument.
    pub state: usize,
    /// `&mut Window`, the third.
    pub window: usize,
    /// `&mut App`.
    pub cx: usize,
}

/// Code a surface runs around one view's render. Both run on the client's UI thread on every
/// redraw: be quick, and never block.
///
/// A panic in either is caught and logged, and turns off every callback of that view for the rest
/// of the run; the client's render runs and returns as without PhoeCord. A panic cannot undo what
/// the callback already wrote, and a bad memory write is not a panic: it crashes the client.
pub trait ViewHook: Send + Sync + 'static {
    /// Before the client's render.
    fn before(&self, _call: &RenderCall) {}
    /// After the client's render wrote [`RenderCall::out`].
    fn after(&self, _call: &RenderCall) {}
}

/// The callbacks of every surface, by view. Several surfaces may hook one view; their callbacks
/// run in the order they were added.
#[derive(Default)]
pub struct ViewHooks {
    list: Vec<(View, Arc<dyn ViewHook>)>,
}

impl ViewHooks {
    pub fn new() -> ViewHooks {
        ViewHooks::default()
    }

    /// Runs `hook` around every render of `view`.
    pub fn add(&mut self, view: View, hook: impl ViewHook) {
        self.list.push((view, Arc::new(hook)));
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Drops the callbacks of the views `skip` names.
    pub fn skip(&mut self, skip: impl Fn(View) -> bool) {
        self.list.retain(|(view, _)| !skip(*view));
    }

    /// The views with a callback, each once, in the order first added.
    pub fn views(&self) -> Vec<View> {
        let mut views = Vec::new();
        for (view, _) in &self.list {
            if !views.contains(view) {
                views.push(*view);
            }
        }
        views
    }
}

#[cfg(native_hooks)]
pub use install::{Render, WORDS, prepare, set_args};

#[cfg(native_hooks)]
mod install {
    use super::{RenderCall, ViewHook, ViewHooks};
    use crate::found::View;
    use crate::hook::HookSet;
    use crate::hooks::guard::{Breaker, LogFn};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, OnceLock};

    /// How many integer arguments every detour takes and passes on: [`Render`]'s words.
    ///
    /// Under the Windows x64 convention the words past the fourth are the caller's stack words
    /// past the four home slots (on x86-64 Linux, past the sixth argument register, the words
    /// above the return address). They are there whether or not the caller meant them: they are
    /// the caller's own frame (its outgoing arguments, then its locals), always mapped, and the
    /// detour only reads them and copies them into its own call of the original, never writes
    /// them. A target that takes fewer never reads the extra words.
    ///
    /// Sixteen covers every target found so far with room: four arguments for a view's render,
    /// six for the chat input's button row, eleven for the reference mod `MessageRow::render` (2.0.x),
    /// thirteen for Stable 2.0.101321's roles section builder (its window and context the last
    /// two, `phoecord_sigs::locate::profile_roles::roles_section`). The locators refuse a target
    /// that reads more ([`phoecord_sigs::locate::profile_roles::VIEW_WRAP_ARGS`]).
    pub const WORDS: usize = 16;
    const _: () = assert!(WORDS == phoecord_sigs::locate::profile_roles::VIEW_WRAP_ARGS);

    /// A wrapped function as the detour sees it: [`WORDS`] integer arguments, returning what the
    /// client's function leaves in `rax` (a render's `out`).
    pub type Render = unsafe extern "C-unwind" fn(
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
        usize,
        usize,
        usize,
        usize,
    ) -> usize;

    /// Which arguments of a view's render are the window and the app, by slot: `window | cx << 8`,
    /// 0 for the usual third and fourth.
    static ARGS: [AtomicUsize; SLOTS_LEN] = [const { AtomicUsize::new(0) }; SLOTS_LEN];

    /// Says that `view`'s render takes the window and the app as its arguments `window` and `cx`
    /// (counted from 0, the output first), as the reference mod `MessageRow::render` does. Call before
    /// [`prepare`].
    pub fn set_args(view: View, window: usize, cx: usize) {
        if let Some(index) = View::ALL.iter().position(|v| *v == view)
            && window < WORDS
            && cx < WORDS
        {
            ARGS[index].store(window | cx << 8, Ordering::Release);
        }
    }

    struct Wrap {
        view: View,
        hooks: Vec<Arc<dyn ViewHook>>,
        breaker: Breaker,
        log: LogFn,
    }

    impl Wrap {
        fn run(&self, call: &RenderCall, step: fn(&dyn ViewHook, &RenderCall)) {
            self.breaker.guard(
                &self.log,
                || (),
                || {
                    for hook in &self.hooks {
                        step(hook.as_ref(), call);
                    }
                },
            );
        }
    }

    /// What one view's detour works with.
    struct Slot {
        /// Entry of the relocated original render.
        original: AtomicUsize,
        wrap: OnceLock<Wrap>,
    }

    /// Room for every [`View`]; a view's slot is its place in [`View::ALL`].
    const SLOTS_LEN: usize = 42;
    const _: () = assert!(View::ALL.len() <= SLOTS_LEN);

    static SLOTS: [Slot; SLOTS_LEN] = [const {
        Slot {
            original: AtomicUsize::new(0),
            wrap: OnceLock::new(),
        }
    }; SLOTS_LEN];

    macro_rules! entries {
        ($($slot:literal)*) => { [$(entry::<$slot> as Render),*] };
    }

    /// One detour per slot: a render's arguments do not say which view it is.
    static ENTRIES: [Render; SLOTS_LEN] = entries!(
        0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31
        32 33 34 35 36 37 38 39 40 41
    );

    /// The detour of the view in slot `SLOT`: the callbacks around the original render. The
    /// callbacks never unwind (they run under the view's breaker); the original unwinds through
    /// this frame as it would without it.
    ///
    /// # Safety
    /// Called only as the replacement of the render [`prepare`] put in that slot.
    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn entry<const SLOT: usize>(
        out: usize,
        state: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
        a8: usize,
        a9: usize,
        a10: usize,
        a11: usize,
        a12: usize,
        a13: usize,
        a14: usize,
        a15: usize,
    ) -> usize {
        let all = [
            out, state, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15,
        ];
        let (window, cx) = match ARGS[SLOT].load(Ordering::Acquire) {
            0 => (a2, a3),
            packed => (all[packed & 0xff], all[(packed >> 8) & 0xff]),
        };
        let slot = &SLOTS[SLOT];
        // SAFETY: `prepare` stored the trampoline of this slot's target before the detour could
        // be installed; it has the target's signature.
        let original: Render =
            unsafe { std::mem::transmute(slot.original.load(Ordering::Acquire)) };
        let wrap = slot.wrap.get();
        let call = wrap.map(|wrap| RenderCall {
            view: wrap.view,
            out,
            state,
            window,
            cx,
        });
        if let (Some(wrap), Some(call)) = (wrap, &call) {
            wrap.run(call, |hook, call| hook.before(call));
        }
        // SAFETY: the client's own call, with the arguments it made it with.
        let ret = unsafe {
            original(
                out, state, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15,
            )
        };
        if let (Some(wrap), Some(call)) = (wrap, &call) {
            wrap.run(call, |hook, call| hook.after(call));
        }
        ret
    }

    /// Prepares one detour for each view of `hooks`, at the address `locate` gives for it (not
    /// active until the set is installed). Each view stands alone: a locator miss or a target the
    /// detour refuses turns off only that view. Returns what happened to each, in the order of
    /// [`ViewHooks::views`]. A view is prepared once per process.
    ///
    /// # Safety
    /// Every address `locate` returns must be the entry of that view's `Render::render` (or a
    /// function with the signature [`Render`]) in this process.
    pub unsafe fn prepare(
        set: &mut HookSet,
        hooks: ViewHooks,
        mut locate: impl FnMut(View) -> Result<usize, String>,
        log: &LogFn,
    ) -> Vec<(View, Result<(), String>)> {
        hooks
            .views()
            .into_iter()
            .map(|view| {
                let of_view = hooks
                    .list
                    .iter()
                    .filter(|(v, _)| *v == view)
                    .map(|(_, hook)| hook.clone())
                    .collect();
                let result = locate(view).and_then(|target| {
                    // SAFETY: forwarded from the caller's contract.
                    unsafe { prepare_one(set, view, target, of_view, log.clone()) }
                });
                (view, result)
            })
            .collect()
    }

    /// # Safety
    /// As [`prepare`], for the one `target`.
    unsafe fn prepare_one(
        set: &mut HookSet,
        view: View,
        target: usize,
        hooks: Vec<Arc<dyn ViewHook>>,
        log: LogFn,
    ) -> Result<(), String> {
        let index = View::ALL
            .iter()
            .position(|v| *v == view)
            .ok_or("the view is not in View::ALL")?;
        let slot = &SLOTS[index];
        if slot.wrap.get().is_some() {
            return Err("the render is already wrapped".into());
        }
        // macOS (P.89): a render returns through `x8`; a stub hands the call to the entry with the
        // slot first, and the original is called back through a thunk that moves it to `x8`.
        // Seven register arguments reach the entry, the slot among them.
        // A render whose window or app is past them (`set_args`) goes through the wide stubs.
        #[cfg(target_os = "macos")]
        let wide = {
            let packed = ARGS[index].load(Ordering::Acquire);
            (packed & 0xff).max(packed >> 8) >= 8
        };
        #[cfg(target_os = "macos")]
        let entry = {
            let make = if wide {
                crate::macos::call::sret_entry_wide
            } else {
                crate::macos::call::sret_entry
            };
            make(ENTRIES[index] as *const () as usize).map_err(|e| format!("{e:?}"))?
        };
        #[cfg(not(target_os = "macos"))]
        let entry = ENTRIES[index] as *const () as usize;
        // SAFETY: forwarded from the caller's contract; the entry has the target's signature and
        // calls the original with the same arguments.
        let hook = unsafe { set.add(target as *const (), entry as *const ()) }
            .map_err(|e| e.to_string())?;
        #[cfg(target_os = "macos")]
        let original = {
            let make = if wide {
                crate::macos::call::sret_thunk_wide
            } else {
                crate::macos::call::sret_thunk
            };
            make(hook.original() as usize).map_err(|e| format!("{e:?}"))?
        };
        #[cfg(not(target_os = "macos"))]
        let original = hook.original() as usize;
        // Both stored before the set is installed, so the entry never runs without them.
        slot.original.store(original, Ordering::Release);
        slot.wrap
            .set(Wrap {
                view,
                hooks,
                breaker: Breaker::new(view.signature()),
                log,
            })
            .map_err(|_| "the render is already wrapped".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nothing;
    impl ViewHook for Nothing {}

    #[test]
    fn the_registry_names_each_hooked_view_once() {
        let mut hooks = ViewHooks::new();
        assert!(hooks.is_empty());
        hooks.add(View::MemberRow, Nothing);
        hooks.add(View::Composer, Nothing);
        hooks.add(View::MemberRow, Nothing);
        assert!(!hooks.is_empty());
        assert_eq!(hooks.views(), [View::MemberRow, View::Composer]);
    }
}

#[cfg(all(test, native_hooks))]
mod detour_tests {
    use super::*;
    use crate::hook::HookSet;
    use crate::hooks::guard::LogFn;
    use std::hint::black_box;
    use std::sync::Mutex;

    // Each test uses views of its own: a view is prepared once per process.

    type Journal = Arc<Mutex<Vec<String>>>;

    fn note(journal: &Journal, line: String) {
        journal.lock().unwrap().push(line);
    }

    fn take(journal: &Journal) -> Vec<String> {
        std::mem::take(&mut journal.lock().unwrap())
    }

    fn logger(journal: &Journal) -> LogFn {
        let journal = journal.clone();
        Arc::new(move |line: &str| note(&journal, line.into()))
    }

    /// A callback that writes down what it saw; it panics before the render when `panics`.
    struct Recorder {
        name: &'static str,
        journal: Journal,
        panics: bool,
    }

    impl Recorder {
        fn new(name: &'static str, journal: &Journal) -> Recorder {
            Recorder {
                name,
                journal: journal.clone(),
                panics: false,
            }
        }
    }

    impl ViewHook for Recorder {
        fn before(&self, call: &RenderCall) {
            note(
                &self.journal,
                format!("{} before {:?}", self.name, call.view),
            );
            assert!(!self.panics, "boom");
        }

        fn after(&self, call: &RenderCall) {
            // SAFETY: the tests pass a valid buffer as `out`.
            let out = unsafe { *(call.out as *const usize) };
            note(
                &self.journal,
                format!(
                    "{} after out={out} state={} window={} cx={}",
                    self.name, call.state, call.window, call.cx
                ),
            );
        }
    }

    // Stand-ins with a render's ABI: they write their output and return its address.
    #[cfg(not(target_os = "macos"))]
    macro_rules! stand_in {
        ($name:ident, $base:literal) => {
            #[inline(never)]
            #[allow(clippy::too_many_arguments)]
            unsafe extern "C-unwind" fn $name(
                out: usize,
                state: usize,
                window: usize,
                cx: usize,
                fifth: usize,
                sixth: usize,
                _: usize,
                _: usize,
                _: usize,
                _: usize,
                _: usize,
                _: usize,
                _: usize,
                _: usize,
                _: usize,
                _: usize,
            ) -> usize {
                // SAFETY: the test passes a valid buffer.
                unsafe {
                    (out as *mut usize)
                        .write(black_box($base + state + window + cx + fifth + 100 * sixth))
                };
                out
            }
        };
    }
    /// arm64 (macOS): a render returns its value through `x8`. The stand-in is a real one, kept
    /// as a [`Render`] for the tests' sake; [`render`] calls it through a thunk.
    #[cfg(target_os = "macos")]
    #[repr(C)]
    struct Out([usize; 3]);

    #[cfg(target_os = "macos")]
    macro_rules! stand_in {
        ($name:ident, $base:literal) => {
            #[allow(non_upper_case_globals)]
            const $name: Render = {
                #[inline(never)]
                extern "C-unwind" fn real(
                    state: usize,
                    window: usize,
                    cx: usize,
                    fifth: usize,
                    sixth: usize,
                ) -> Out {
                    Out([
                        black_box($base + state + window + cx + fifth + 100 * sixth),
                        0,
                        0,
                    ])
                }
                // SAFETY: only an address is kept; `render` calls it with its own ABI.
                unsafe {
                    std::mem::transmute::<
                        extern "C-unwind" fn(usize, usize, usize, usize, usize) -> Out,
                        Render,
                    >(real)
                }
            };
        };
    }

    /// How the tests call a render: the x86-64 shape the detour's entry takes.
    #[cfg(target_os = "macos")]
    fn shaped(render: Render) -> Render {
        // SAFETY: a thunk taking the x86-64 shape of `render`.
        unsafe { std::mem::transmute(crate::macos::call::x86_shaped(render as usize)) }
    }

    #[cfg(not(target_os = "macos"))]
    fn shaped(render: Render) -> Render {
        render
    }

    stand_in!(composer, 1000);
    stand_in!(panel, 2000);
    stand_in!(viewer, 3000);
    #[cfg(target_arch = "x86_64")]
    stand_in!(tile, 4000);

    /// The reference mod `MessageRow::render` shape: eleven words, the window and the app the last two
    /// (x86-64: arm64 passes the last ones on the stack, which the arm64 entry does not reach).
    #[cfg(target_arch = "x86_64")]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn wide(
        out: usize,
        state: usize,
        a2: usize,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        window: usize,
        cx: usize,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
    ) -> usize {
        // SAFETY: the test passes a valid buffer.
        unsafe { (out as *mut usize).write(black_box(5000 + state + a2 + window * 10 + cx * 100)) };
        out
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    fn a_render_with_eleven_arguments_gets_them_all_and_names_its_window_and_app() {
        let journal = Journal::default();
        let mut hooks = ViewHooks::new();
        hooks.add(View::ServerTooltip, Recorder::new("w", &journal));
        set_args(View::ServerTooltip, 9, 10);
        let mut set = HookSet::new();
        // SAFETY: the target is a function of this test with the wide render's ABI.
        let results = unsafe {
            prepare(
                &mut set,
                hooks,
                |_| Ok(wide as Render as usize),
                &logger(&journal),
            )
        };
        assert_eq!(results, [(View::ServerTooltip, Ok(()))]);
        set.install_all().unwrap();
        let mut out = 0usize;
        let at = &raw mut out as usize;
        // SAFETY: `out` is a valid buffer.
        unsafe { black_box(wide as Render)(at, 1, 2, 0, 0, 0, 0, 0, 0, 7, 8, 0, 0, 0, 0, 0) };
        assert_eq!(out, 5000 + 1 + 2 + 70 + 800);
        assert_eq!(
            take(&journal),
            [
                "w before ServerTooltip",
                "w after out=5873 state=1 window=7 cx=8",
            ]
        );
        set.uninstall_all().unwrap();
    }

    #[cfg(target_arch = "x86_64")]
    /// A callback that writes down the arguments the detour named.
    struct Named(Journal);

    #[cfg(target_arch = "x86_64")]
    impl ViewHook for Named {
        fn after(&self, call: &RenderCall) {
            note(
                &self.0,
                format!(
                    "{:?} state={:#x} window={:#x} cx={:#x}",
                    call.view, call.state, call.window, call.cx
                ),
            );
        }
    }

    #[cfg(target_arch = "x86_64")]
    /// A distinct value for every argument slot: no slot can stand in for another unseen.
    const fn sentinel(slot: usize) -> usize {
        0x5e17_0000_0000_0000 | (slot << 8) | slot
    }

    #[cfg(target_arch = "x86_64")]
    /// Whether this frame's 16-byte aligned local sits on a 16-byte boundary: the compiler lays
    /// it out assuming the stack was aligned at the call (Win64 and SysV both require it), so a
    /// misaligned call leaves it off by eight.
    #[inline(always)]
    fn stack_aligned() -> bool {
        #[repr(align(16))]
        struct Aligned([u8; 16]);
        let probe = Aligned([0; 16]);
        (black_box(&probe).0.as_ptr() as usize).is_multiple_of(16)
    }

    #[cfg(target_arch = "x86_64")]
    /// Stable 2.0.101321's roles section builder's shape: thirteen words, the window and the
    /// context the last two. It writes every argument it got to `out[0..13]` and whether its stack
    /// was aligned to `out[13]`.
    type Render13 = unsafe extern "C-unwind" fn(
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
        usize,
    ) -> usize;

    #[cfg(target_arch = "x86_64")]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn thirteen(
        a0: usize,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
        a8: usize,
        a9: usize,
        a10: usize,
        a11: usize,
        a12: usize,
    ) -> usize {
        let got = [a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12];
        let aligned = stack_aligned() as usize;
        // SAFETY: the test passes a buffer of at least fourteen words as `out`.
        unsafe {
            let out = a0 as *mut usize;
            for (i, word) in got.into_iter().enumerate() {
                out.add(i).write(black_box(word));
            }
            out.add(13).write(aligned);
        }
        a0
    }

    #[cfg(target_arch = "x86_64")]
    /// Every word the detour passes on, as [`thirteen`] with sixteen.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe extern "C-unwind" fn sixteen(
        a0: usize,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
        a7: usize,
        a8: usize,
        a9: usize,
        a10: usize,
        a11: usize,
        a12: usize,
        a13: usize,
        a14: usize,
        a15: usize,
    ) -> usize {
        let got = [
            a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15,
        ];
        let aligned = stack_aligned() as usize;
        // SAFETY: the test passes a buffer of at least seventeen words as `out`.
        unsafe {
            let out = a0 as *mut usize;
            for (i, word) in got.into_iter().enumerate() {
                out.add(i).write(black_box(word));
            }
            out.add(16).write(aligned);
        }
        a0
    }

    #[cfg(target_arch = "x86_64")]
    /// Calls [`thirteen`] as its client caller does, passing exactly thirteen words: the detour
    /// reads three more of the caller's frame and must hand the thirteen on unchanged.
    fn call_thirteen(depth: usize) -> [usize; 17] {
        if depth > 0 {
            // A frame of another size between the test and the call.
            let pad = black_box([depth; 3]);
            return black_box(call_thirteen(pad[0] - 1));
        }
        let mut out = [0usize; 17];
        let at = out.as_mut_ptr() as usize;
        // SAFETY: `out` has room for what `thirteen` writes.
        let back = unsafe {
            black_box(thirteen as Render13)(
                at,
                sentinel(1),
                sentinel(2),
                sentinel(3),
                sentinel(4),
                sentinel(5),
                sentinel(6),
                sentinel(7),
                sentinel(8),
                sentinel(9),
                sentinel(10),
                sentinel(11),
                sentinel(12),
            )
        };
        assert_eq!(back, at);
        out[0] = 0;
        out
    }

    // The x86-64 call shape: on macOS arm64 the detour takes the sret shape (P.89).
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn a_builder_of_thirteen_arguments_gets_every_one_on_an_aligned_stack() {
        let journal = Journal::default();
        let mut hooks = ViewHooks::new();
        hooks.add(View::ProfileRoles, Named(journal.clone()));
        set_args(View::ProfileRoles, 11, 12);
        let mut set = HookSet::new();
        // SAFETY: the target is a function of this test that takes thirteen words.
        let results = unsafe {
            prepare(
                &mut set,
                hooks,
                |_| Ok(thirteen as Render13 as usize),
                &logger(&journal),
            )
        };
        assert_eq!(results, [(View::ProfileRoles, Ok(()))]);
        let mut want = [0usize; 17];
        for (slot, word) in want.iter_mut().enumerate().take(13).skip(1) {
            *word = sentinel(slot);
        }
        want[13] = 1;
        // Unhooked, then hooked, at two stack depths.
        assert_eq!(call_thirteen(0), want);
        set.install_all().unwrap();
        for depth in [0, 1, 2] {
            assert_eq!(call_thirteen(depth), want, "depth {depth}");
        }
        let line = format!(
            "ProfileRoles state={:#x} window={:#x} cx={:#x}",
            sentinel(1),
            sentinel(11),
            sentinel(12)
        );
        assert_eq!(take(&journal), [line.clone(), line.clone(), line]);
        set.uninstall_all().unwrap();
        assert_eq!(call_thirteen(0), want);
        assert!(take(&journal).is_empty());
    }

    // The x86-64 call shape: on macOS arm64 the detour takes the sret shape (P.89).
    #[cfg(target_arch = "x86_64")]
    #[test]
    fn every_one_of_sixteen_arguments_reaches_the_original_on_an_aligned_stack() {
        assert_eq!(WORDS, 16);
        let journal = Journal::default();
        let mut hooks = ViewHooks::new();
        hooks.add(View::Typing, Named(journal.clone()));
        set_args(View::Typing, 14, 15);
        let mut set = HookSet::new();
        // SAFETY: the target is a function of this test that takes sixteen words.
        let results = unsafe {
            prepare(
                &mut set,
                hooks,
                |_| Ok(sixteen as Render as usize),
                &logger(&journal),
            )
        };
        assert_eq!(results, [(View::Typing, Ok(()))]);
        set.install_all().unwrap();
        let mut out = [0usize; 17];
        let at = out.as_mut_ptr() as usize;
        let s = sentinel;
        // SAFETY: `out` has room for what `sixteen` writes.
        let back = unsafe {
            black_box(sixteen as Render)(
                at,
                s(1),
                s(2),
                s(3),
                s(4),
                s(5),
                s(6),
                s(7),
                s(8),
                s(9),
                s(10),
                s(11),
                s(12),
                s(13),
                s(14),
                s(15),
            )
        };
        assert_eq!(back, at);
        assert_eq!(out[0], at);
        for (slot, word) in out.iter().enumerate().take(16).skip(1) {
            assert_eq!(*word, s(slot), "argument {slot}");
        }
        assert_eq!(out[16], 1, "the original's stack is 16-byte aligned");
        assert_eq!(
            take(&journal),
            [format!(
                "Typing state={:#x} window={:#x} cx={:#x}",
                s(1),
                s(14),
                s(15)
            )]
        );
        set.uninstall_all().unwrap();
    }

    /// Calls `render` and returns what it wrote; it must return its output's address.
    fn render(render: Render) -> usize {
        // Room for an arm64 stand-in's whole value; the first word is what it wrote.
        let mut out = [0usize; 4];
        let at = &raw mut out as usize;
        // The second argument is the view, the third the window.
        // SAFETY: `out` is a valid buffer for every stand-in.
        let back =
            unsafe { black_box(shaped(render))(at, 1, 2, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0) };
        assert_eq!(back, at);
        out[0]
    }

    /// As [`render`], with a fifth and a sixth argument.
    fn render_with(render: Render, fifth: usize, sixth: usize) -> usize {
        // Room for an arm64 stand-in's whole value; the first word is what it wrote.
        let mut out = [0usize; 4];
        let at = &raw mut out as usize;
        // SAFETY: `out` is a valid buffer for every stand-in.
        unsafe {
            black_box(shaped(render))(at, 1, 2, 3, fifth, sixth, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0)
        };
        out[0]
    }

    #[test]
    fn callbacks_run_around_the_render_in_the_order_added() {
        let journal = Journal::default();
        let mut hooks = ViewHooks::new();
        hooks.add(View::Composer, Recorder::new("a", &journal));
        hooks.add(View::Composer, Recorder::new("b", &journal));
        let mut set = HookSet::new();
        // SAFETY: the target is a function of this test with a render's ABI.
        let results = unsafe {
            prepare(
                &mut set,
                hooks,
                |_| Ok(composer as Render as usize),
                &logger(&journal),
            )
        };
        assert_eq!(results, [(View::Composer, Ok(()))]);
        set.install_all().unwrap();
        assert_eq!(render(composer), 1006);
        assert_eq!(
            take(&journal),
            [
                "a before Composer",
                "b before Composer",
                "a after out=1006 state=1 window=2 cx=3",
                "b after out=1006 state=1 window=2 cx=3",
            ]
        );
        // The fifth and sixth arguments (on the stack) reach the original through the detour.
        assert_eq!(render_with(composer, 40, 5), 1546);
        take(&journal);
        set.uninstall_all().unwrap();
        assert_eq!(render(composer), 1006);
        assert!(take(&journal).is_empty());
    }

    #[test]
    fn a_panic_turns_off_only_its_view_and_the_render_still_runs() {
        let journal = Journal::default();
        let mut hooks = ViewHooks::new();
        hooks.add(
            View::AccountPanel,
            Recorder {
                panics: true,
                ..Recorder::new("bad", &journal)
            },
        );
        hooks.add(View::MediaViewer, Recorder::new("good", &journal));
        let mut set = HookSet::new();
        // SAFETY: both targets are functions of this test with a render's ABI.
        unsafe {
            prepare(
                &mut set,
                hooks,
                |view| {
                    Ok(match view {
                        View::AccountPanel => panel as Render as usize,
                        _ => viewer as Render as usize,
                    })
                },
                &logger(&journal),
            );
        }
        set.install_all().unwrap();
        assert_eq!(render(panel), 2006);
        let lines = take(&journal);
        assert_eq!(lines.len(), 2, "no `after`: {lines:?}");
        assert_eq!(lines[0], "bad before AccountPanel");
        assert!(
            lines[1].contains("account_panel_render") && lines[1].contains("boom"),
            "{lines:?}"
        );
        assert_eq!(render(panel), 2006);
        assert!(take(&journal).is_empty(), "the view stays off");
        assert_eq!(render(viewer), 3006);
        assert_eq!(take(&journal).len(), 2);
        set.uninstall_all().unwrap();
    }

    /// x86-64: retour refuses a target that is not code; the arm64 detour takes any whole words.
    #[test]
    #[cfg(target_arch = "x86_64")]
    fn a_miss_or_a_refused_target_turns_off_only_its_view() {
        // Not code: retour refuses it.
        static NOT_CODE: [u8; 64] = [0; 64];
        let journal = Journal::default();
        let mut hooks = ViewHooks::new();
        for view in [View::Video, View::Rail, View::RailTile] {
            hooks.add(view, Recorder::new("r", &journal));
        }
        let mut set = HookSet::new();
        let locate = |view| match view {
            View::Video => Err("video_view_render: no signature for this build".to_string()),
            View::Rail => Ok(NOT_CODE.as_ptr() as usize),
            _ => Ok(tile as Render as usize),
        };
        // SAFETY: the one executable target is a function of this test with a render's ABI.
        let results = unsafe { prepare(&mut set, hooks, locate, &logger(&journal)) };
        assert_eq!(
            results[0],
            (
                View::Video,
                Err("video_view_render: no signature for this build".to_string())
            )
        );
        assert!(matches!(results[1], (View::Rail, Err(_))), "{results:?}");
        assert_eq!(results[2], (View::RailTile, Ok(())));
        assert_eq!(set.len(), 1);
        set.install_all().unwrap();
        assert_eq!(render(tile), 4006);
        assert_eq!(take(&journal).len(), 2);

        // A view is prepared once: a second registry cannot replace its callbacks.
        let mut again = ViewHooks::new();
        again.add(View::RailTile, Recorder::new("late", &journal));
        // SAFETY: as above.
        let results = unsafe { prepare(&mut set, again, locate, &logger(&journal)) };
        assert!(
            matches!(results[0], (View::RailTile, Err(_))),
            "{results:?}"
        );
        set.uninstall_all().unwrap();
    }
}
