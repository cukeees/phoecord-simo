//! Asking the client for one more frame (task 2.4.9's motion), from ken's own static RE of
//! Phoenix `0.1.0.2208` (private recon note `ken-static-2.4.9-frames-2026-12-02.md`).
//!
//! GPUI draws a window only when it is dirty, and marking a view dirty while the window is being
//! drawn does not make it dirty again: GPUI's own `request_animation_frame` therefore puts a
//! callback on the window's next-frame list that notifies the view once the draw is over. The
//! client has no free-standing copy of that function, but it has a sibling with the same body
//! ([`crate::found::FrameRequests`], signature `frame_schedule`): it puts a boxed 16-byte closure
//! holding a word it is given on the window's next-frame list and wakes the
//! platform. Its closure then looks that word up in a registry of the client's own animations.
//!
//! [`Frames::request`] calls it with the rendered view's entity id, then gives the box it just
//! pushed PhoeCord's own vtable ([`VTABLE`]): the client's own drop glue, same size, same
//! alignment, and a `call_once` that calls `App::notify` (signature `app_notify`) with that id.
//! GPUI calls a `Box<dyn FnOnce>` through its vtable and frees it with the vtable's size and
//! alignment, so the client's allocation is freed as it would have been. The drop word is copied
//! from the vtable the client gave the box, never left at 0: a box dropped without being called
//! (a window closed with the callback pending) goes through it, and the client's code may call it
//! without a null check.
//!
//! A render's last argument is its `&mut Context<T>`: the app at [`CX_APP`] and the entity's id,
//! two `u32` halves, at [`CX_ENTITY`] (read from the client's own inlined `cx.notify()`s).
//!
//! [`Frames::request_in`] (2.3.16, the call timer) asks for the view to be rendered again only
//! at a given time: its box has a vtable ([`DELAY_VTABLE`]) whose callback lets the frames pass,
//! putting itself on the list again until the time has come (the box's `u32` holds it), and only
//! then notifies. Each frame in between costs one small callback and no render.
//!
//! **Not run on Phoenix** (2.5.1).

use crate::hooks::abi::Memory;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

// In a `Window`: the next-frame callbacks, an `Rc<RefCell<Vec<Box<dyn FnOnce(&mut Window, &mut
// App)>>>>`, at an offset that moves between builds (`0x3070` on 0.1.0.2208, `0x3558` on
// 0.1.0.2498): `Frames` carries it, read from `frame_schedule`'s own `mov r14, [rsi + disp32]`
// (`crate::found::FrameRequests::callbacks`), never assumed. In its `RcBox`: the borrow flag,
// then the `Vec` (capacity, pointer, length).
const BORROW: usize = 0x10;
const LIST_PTR: usize = 0x20;
const LIST_LEN: usize = 0x28;
/// One `Box<dyn FnOnce>`: data, vtable.
const BOXED: usize = 16;
/// The closure `frame_schedule` boxes: the word it is given, then a `u32`.
const CLOSURE_SIZE: usize = 16;

/// In a render's `&mut Context<T>`: `&mut App`.
pub const CX_APP: usize = 0;
/// In a render's `&mut Context<T>`: the entity's id, its index then its version.
pub const CX_ENTITY: usize = 8;

/// `frame_schedule(window, word)`.
pub type Schedule = unsafe extern "C-unwind" fn(usize, u64);
/// `App::notify(app, index, version)`.
pub type Notify = unsafe extern "C-unwind" fn(usize, u32, u32);
type CallOnce = unsafe extern "C-unwind" fn(usize, usize, usize);

/// A Rust `dyn FnOnce` vtable: drop glue, size, alignment, `call_once`. The drop glue is the
/// client's own, written once it is read (an `AtomicUsize` is laid out as a `usize`).
#[repr(C)]
struct VTable {
    drop_in_place: AtomicUsize,
    size: usize,
    align: usize,
    call_once: CallOnce,
}

static VTABLE: VTable = VTable {
    drop_in_place: AtomicUsize::new(0),
    size: CLOSURE_SIZE,
    align: 8,
    call_once: on_next_frame,
};

static NOTIFY: std::sync::OnceLock<Notify> = std::sync::OnceLock::new();
/// The client's `frame_schedule`, for a callback that has to wait one more frame.
#[cfg_attr(not(native_hooks), allow(dead_code))]
static SCHEDULE: std::sync::OnceLock<Frames> = std::sync::OnceLock::new();

/// The same box with [`on_delayed`] as its `call_once` (2.3.16): waits for a time, a frame at a
/// time, and then notifies.
#[cfg(native_hooks)]
static DELAY_VTABLE: VTable = VTable {
    drop_in_place: AtomicUsize::new(0),
    size: CLOSURE_SIZE,
    align: 8,
    call_once: on_delayed,
};

/// Milliseconds since the first call, wrapping every 49 days: what [`Frames::request_in`] counts
/// its delay in. Compare two with [`has_come`].
pub fn now_ms() -> u32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u32
}

/// Whether `deadline` (a [`now_ms`] value) is `now` or has passed, across the wrap.
pub fn has_come(now: u32, deadline: u32) -> bool {
    now.wrapping_sub(deadline) as i32 >= 0
}

/// The same box with [`on_poll`] as its `call_once` (2.4.10): a frame-by-frame poll.
#[cfg(native_hooks)]
static POLL_VTABLE: VTable = VTable {
    drop_in_place: AtomicUsize::new(0),
    size: CLOSURE_SIZE,
    align: 8,
    call_once: on_poll,
};

/// The same box with [`on_tick`] as its `call_once` (P.80): a chain that goes on for as long as
/// the window runs frame callbacks.
#[cfg(native_hooks)]
static TICK_VTABLE: VTable = VTable {
    drop_in_place: AtomicUsize::new(0),
    size: CLOSURE_SIZE,
    align: 8,
    call_once: on_tick,
};

/// What [`start_ticker`]'s chain runs, and how often.
#[cfg_attr(not(native_hooks), allow(dead_code))]
struct Ticker {
    frames: Frames,
    every: Duration,
    /// Told the client's `&mut App` outside a draw.
    run: fn(usize),
}

static TICKER: std::sync::OnceLock<Ticker> = std::sync::OnceLock::new();

/// Puts the ticker's box on `window`'s list, due at `due` ([`now_ms`]).
///
/// # Safety
/// As [`Frames::push`].
#[cfg(native_hooks)]
unsafe fn push_tick(ticker: &Ticker, window: usize, due: u32) -> bool {
    // SAFETY: the caller's contract.
    let pushed = unsafe {
        ticker
            .frames
            .push(&crate::hooks::ProcessMemory, window, 0, &TICK_VTABLE)
    };
    if let Ok(data) = pushed {
        // SAFETY: the box the client has just made: 16 bytes, the word then our `u32`.
        unsafe { ((data + 8) as *mut u32).write(due) };
    }
    pushed.is_ok()
}

/// The ticker's callback: runs [`Ticker::run`] once the box's time has come, and goes on the
/// list again either way.
#[cfg(native_hooks)]
unsafe extern "C-unwind" fn on_tick(data: usize, window: usize, app: usize) {
    // SAFETY: as `on_next_frame`: the box `push_tick` gave the client, a `u32` of ours after its
    // first word.
    let mut due = unsafe { ((data + 8) as *const u32).read() };
    let Some(ticker) = TICKER.get() else { return };
    if has_come(now_ms(), due) {
        (ticker.run)(app);
        due = now_ms().wrapping_add(ticker.every.as_millis() as u32);
    }
    // SAFETY: the client's UI thread, after its draw, with its own window; the list is checked
    // for a borrow before the push.
    unsafe { push_tick(ticker, window, due) };
}

/// Sets what [`start_ticker`] runs. The first one set stays.
pub fn set_ticker(frames: Frames, every: Duration, run: fn(usize)) {
    let _ = TICKER.set(Ticker { frames, every, run });
}

/// Starts a chain on `window`'s frames that runs [`set_ticker`]'s function. The chain ends when
/// the window goes or a push is refused, so whoever needs it starts it again once it stops being
/// run. `false` when no ticker is set or nothing was pushed.
///
/// # Safety
/// On the client's UI thread with its own window.
pub unsafe fn start_ticker(window: usize) -> bool {
    let Some(ticker) = TICKER.get() else {
        return false;
    };
    // The process memory reader exists on Windows x64 only, where the client runs.
    #[cfg(native_hooks)]
    {
        // SAFETY: the caller's contract.
        unsafe { push_tick(ticker, window, now_ms()) }
    }
    #[cfg(not(native_hooks))]
    {
        let _ = (ticker, window);
        false
    }
}

/// The same box with [`on_watch`] as its `call_once` (2.3.21 on 2.0.x): the overlay's look at
/// each frame.
#[cfg(native_hooks)]
static WATCH_VTABLE: VTable = VTable {
    drop_in_place: AtomicUsize::new(0),
    size: CLOSURE_SIZE,
    align: 8,
    call_once: on_watch,
};

/// What [`start_watch`]'s chain runs after each frame.
#[cfg_attr(not(native_hooks), allow(dead_code))]
struct Watch {
    frames: Frames,
    /// Told the client's `&mut App` outside a draw.
    run: fn(usize),
}

static WATCH: std::sync::OnceLock<Watch> = std::sync::OnceLock::new();
/// The one chain that goes on: each box holds the number of its chain, and a box of an older
/// chain ends it at its next call, so a chain started again never runs twice per frame.
static WATCH_CHAIN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// When the chain last ran ([`now_ms`], never 0); 0 before it ever ran.
static WATCH_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// A chain not run for this long has ended (the window went, or a push was refused).
pub const WATCH_STALE_MS: u32 = 1000;

/// A task of the watch chain: told the client's `&mut App` and `&mut Window` after a frame.
type Task = Box<dyn Fn(usize, usize) + Send + Sync>;

static TASKS: std::sync::Mutex<Vec<Task>> = std::sync::Mutex::new(Vec::new());

/// Adds a task the watch chain runs after every frame, on the client's UI thread, outside a draw
/// (no entity is being updated): where PhoeCord calls client code that updates entities. It runs
/// only while a chain runs ([`watching`]).
pub fn add_task(task: impl Fn(usize, usize) + Send + Sync + 'static) {
    if let Ok(mut tasks) = TASKS.lock() {
        tasks.push(Box::new(task));
    }
}

/// Sets what [`start_watch`] runs. The first one set stays.
pub fn set_watch(frames: Frames, run: fn(usize)) {
    let _ = WATCH.set(Watch { frames, run });
}

/// Whether the watch chain ran within [`WATCH_STALE_MS`] of `now` ([`now_ms`]).
pub fn watching(now: u32) -> bool {
    let seen = WATCH_SEEN.load(Ordering::Acquire);
    seen != 0 && !has_come(now, seen.wrapping_add(WATCH_STALE_MS))
}

/// Starts a chain on `window`'s frames that runs [`set_watch`]'s function after every frame,
/// whether or not anything is drawn: how something a thread of PhoeCord's changes reaches the
/// screen without input (the overlay's toasts on 2.0.x, whose root view renders only when it is
/// notified). An older chain ends at its next call. `false` when no watch is set or nothing was
/// pushed.
///
/// # Safety
/// On the client's UI thread with its own window.
pub unsafe fn start_watch(window: usize) -> bool {
    let Some(watch) = WATCH.get() else {
        return false;
    };
    let chain = WATCH_CHAIN.fetch_add(1, Ordering::AcqRel) + 1;
    // The process memory reader exists on Windows x64 only, where the client runs.
    #[cfg(native_hooks)]
    {
        // SAFETY: the caller's contract.
        unsafe {
            watch
                .frames
                .push(&crate::hooks::ProcessMemory, window, chain, &WATCH_VTABLE)
        }
        .is_ok()
    }
    #[cfg(not(native_hooks))]
    {
        let _ = (watch, window, chain);
        false
    }
}

/// The watch's callback: ends an older chain, else runs [`Watch::run`] and goes on the list
/// again.
#[cfg(native_hooks)]
unsafe extern "C-unwind" fn on_watch(data: usize, window: usize, app: usize) {
    // SAFETY: as `on_next_frame`: the box `start_watch` or this callback gave the client, its
    // first word the chain's number.
    let chain = unsafe { (data as *const u64).read() };
    let Some(watch) = WATCH.get() else { return };
    if chain != WATCH_CHAIN.load(Ordering::Acquire) {
        return;
    }
    WATCH_SEEN.store(now_ms().max(1), Ordering::Release);
    // Called from a client callback: a panic must not leave it.
    let _ = std::panic::catch_unwind(|| (watch.run)(app));
    if let Ok(tasks) = TASKS.try_lock() {
        for task in tasks.iter() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task(app, window)));
        }
    }
    // SAFETY: the client's UI thread, after its draw, with its own window; the list is checked
    // for a borrow before the push.
    let _ = unsafe {
        watch
            .frames
            .push(&crate::hooks::ProcessMemory, window, chain, &WATCH_VTABLE)
    };
}

/// What [`poll`] asks each frame, and the frames it asks with.
#[cfg_attr(not(native_hooks), allow(dead_code))]
struct Poller {
    frames: Frames,
    /// Told the client's `&mut App` outside a draw; `true` when the poll is over.
    done: fn(usize) -> bool,
}

static POLLER: std::sync::OnceLock<Poller> = std::sync::OnceLock::new();

/// The callback: `App::notify` of the id the box holds.
unsafe extern "C-unwind" fn on_next_frame(data: usize, _window: usize, app: usize) {
    // SAFETY: the client calls this through `VTABLE` only, with the box `Frames::request` gave
    // it, whose first word is an entity id, and its own `&mut App`.
    let id = unsafe { (data as *const u64).read() };
    if let Some(notify) = NOTIFY.get() {
        // SAFETY: the client's own `App::notify`, with its own app and an id it gave PhoeCord.
        unsafe { notify(app, id as u32, (id >> 32) as u32) };
    }
}

/// The delayed callback (Windows x64 only, where the process memory reader is): the view is
/// notified once the box's time has come, and the box goes on the list again until then.
#[cfg(native_hooks)]
unsafe extern "C-unwind" fn on_delayed(data: usize, window: usize, app: usize) {
    // SAFETY: as `on_next_frame`: the box `Frames::request_in` gave the client, its first word
    // ours and a `u32` of ours after it.
    let (id, deadline) = unsafe {
        (
            (data as *const u64).read(),
            ((data + 8) as *const u32).read(),
        )
    };
    if !has_come(now_ms(), deadline)
        && let Some(frames) = SCHEDULE.get()
    {
        // SAFETY: the client's UI thread, after its draw, with its own window; the list is
        // checked for a borrow before the push.
        let waiting =
            unsafe { frames.push(&crate::hooks::ProcessMemory, window, id, &DELAY_VTABLE) };
        if let Ok(next) = waiting {
            // SAFETY: the box the client has just made, the same size as this one.
            unsafe { ((next + 8) as *mut u32).write(deadline) };
            return;
        }
    }
    // Due, or no way to wait one more frame: the view is rendered again now.
    if let Some(notify) = NOTIFY.get() {
        // SAFETY: the client's own `App::notify`, with its own app and an id it gave PhoeCord.
        unsafe { notify(app, id as u32, (id >> 32) as u32) };
    }
}

/// The poll's callback (Windows x64 only, where the process memory reader is): asks [`Poller::done`], and for one more frame while it says no and frames
/// are left (the box's word).
#[cfg(native_hooks)]
unsafe extern "C-unwind" fn on_poll(data: usize, window: usize, app: usize) {
    // SAFETY: as `on_next_frame`: the box `Frames::push` gave the client, its first word ours.
    let left = unsafe { (data as *const u64).read() };
    let Some(poller) = POLLER.get() else { return };
    // Called from a client callback: a panic must not leave it, and ends the poll.
    let done = std::panic::catch_unwind(|| (poller.done)(app)).unwrap_or(true);
    if done || left <= 1 {
        return;
    }
    // SAFETY: the client's UI thread, after its draw, with its own window; the list is checked
    // for a borrow before the push.
    let _ = unsafe {
        poller
            .frames
            .push(&crate::hooks::ProcessMemory, window, left - 1, &POLL_VTABLE)
    };
}

/// The same box with [`on_run`] as its `call_once` (P.73): a function of PhoeCord's run once,
/// after the frame, with the client's `&mut App`.
#[cfg(native_hooks)]
static RUN_VTABLE: VTable = VTable {
    drop_in_place: AtomicUsize::new(0),
    size: CLOSURE_SIZE,
    align: 8,
    call_once: on_run,
};

/// The run's callback: the box's word is the `fn(usize)` [`run_after_draw`] was given.
#[cfg(native_hooks)]
unsafe extern "C-unwind" fn on_run(data: usize, _window: usize, app: usize) {
    // SAFETY: the box `run_after_draw` gave the client, whose first word is a `fn(usize)` of
    // PhoeCord's.
    let run = unsafe { std::mem::transmute::<usize, fn(usize)>((data as *const usize).read()) };
    // Called from a client callback: a panic must not leave it.
    let _ = std::panic::catch_unwind(|| run(app));
}

/// Runs `run` once with the client's `&mut App`, after `window`'s current frame is drawn: how a
/// wish from a plugin's thread reaches a client function that wants the app (P.73, streamer
/// mode). `false` when the frame requests were not located or nothing was pushed.
///
/// # Safety
/// On the client's UI thread with its own window (a render of it is running, or none is).
pub unsafe fn run_after_draw(window: usize, run: fn(usize)) -> bool {
    #[cfg(native_hooks)]
    {
        let Some(frames) = SCHEDULE.get() else {
            return false;
        };
        // SAFETY: the caller's contract.
        unsafe {
            frames.push(
                &crate::hooks::ProcessMemory,
                window,
                run as usize as u64,
                &RUN_VTABLE,
            )
        }
        .is_ok()
    }
    #[cfg(not(native_hooks))]
    {
        let _ = (window, run);
        false
    }
}

/// Sets what [`poll`] asks each frame. The first one set stays.
pub fn set_poller(frames: Frames, done: fn(usize) -> bool) {
    let _ = POLLER.set(Poller { frames, done });
}

/// Asks `done` of [`set_poller`] after each of the next `frames` frames of `window` until it
/// says it is done: how a UI-thread click waits for what a plugin's thread does with it (2.4.10,
/// a modal opened from that thread). `false` when no poller is set or nothing was pushed.
///
/// # Safety
/// On the client's UI thread, outside a draw, with its own window.
pub unsafe fn poll(window: usize, frames: u64) -> bool {
    let Some(poller) = POLLER.get() else {
        return false;
    };
    // The process memory reader exists on Windows x64 only, where the client runs.
    #[cfg(native_hooks)]
    {
        // SAFETY: the caller's contract.
        unsafe {
            poller.frames.push(
                &crate::hooks::ProcessMemory,
                window,
                frames.max(1),
                &POLL_VTABLE,
            )
        }
        .is_ok()
    }
    #[cfg(not(native_hooks))]
    {
        let _ = (poller, window, frames);
        false
    }
}

/// Marks the views of `entity` dirty now, outside a draw (a click): the window draws again and
/// renders them. `false` when `app_notify` was not located.
///
/// # Safety
/// `app` is the client's `&mut App`, on its UI thread, and no draw is running.
pub unsafe fn notify(app: usize, entity: u64) -> bool {
    match NOTIFY.get() {
        Some(notify) => {
            // SAFETY: the caller's contract; an id the client gave PhoeCord.
            unsafe { notify(app, entity as u32, (entity >> 32) as u32) };
            true
        }
        None => false,
    }
}

/// The entity id of the view whose render was given `cx`, as [`Frames::request`] reads it.
pub fn entity_of(mem: &dyn Memory, cx: usize) -> Option<u64> {
    let entity = mem.word(cx.checked_add(CX_ENTITY)?)? as u64;
    (entity >> 32 != 0).then_some(entity)
}

/// What a frame is asked for with.
#[derive(Clone, Copy)]
pub struct Frames {
    schedule: Schedule,
    /// Offset in a `Window` of its next-frame callbacks.
    callbacks: usize,
}

/// Why no frame was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Unreadable,
    /// The context holds no entity id.
    NoEntity,
    /// The next-frame list is borrowed (the client would panic).
    Busy,
    /// What was pushed is not the box `frame_schedule` makes: left as it is.
    NotPushed,
}

impl Frames {
    /// The functions at these addresses; `callbacks` is the `Window` offset `schedule` reads its
    /// next-frame list at.
    ///
    /// # Safety
    /// Each address must be the entry of that client function in this process, and `callbacks`
    /// the offset read from `schedule`'s own code.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn at(schedule: usize, notify: usize, callbacks: usize) -> Frames {
        // SAFETY: forwarded from the caller's contract; a function pointer is one address.
        unsafe {
            let notify = std::mem::transmute::<usize, Notify>(notify);
            let _ = NOTIFY.set(notify);
            let schedule = std::mem::transmute::<usize, Schedule>(schedule);
            let frames = Frames {
                schedule,
                callbacks,
            };
            let _ = SCHEDULE.set(frames);
            frames
        }
    }

    /// Asks the client to draw `window` again after this frame, and to render again the view
    /// whose render was given `cx`. On an error nothing was pushed, or what was pushed is left as
    /// the client made it (a harmless lookup in its own registry).
    ///
    /// # Safety
    /// The functions must be the client's own; `window` and `cx` the window and context of a
    /// render that is running now, on the client's UI thread.
    pub unsafe fn request(
        &self,
        mem: &dyn Memory,
        window: usize,
        cx: usize,
    ) -> Result<(), FrameError> {
        let entity = mem.word(cx + CX_ENTITY).ok_or(FrameError::Unreadable)? as u64;
        // A slotmap key's version is never zero.
        if entity >> 32 == 0 {
            return Err(FrameError::NoEntity);
        }
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.push(mem, window, entity, &VTABLE) }.map(drop)
    }

    /// Asks the client to draw `window` again after this frame and render the view of `entity`
    /// again, outside a render (a click): `entity` is one recorded from a render's context
    /// ([`entity_of`]), so no context is needed.
    ///
    /// # Safety
    /// The functions must be the client's own; `window` a live window, on the client's UI thread.
    pub unsafe fn request_entity(
        &self,
        mem: &dyn Memory,
        window: usize,
        entity: u64,
    ) -> Result<(), FrameError> {
        if entity >> 32 == 0 {
            return Err(FrameError::NoEntity);
        }
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.push(mem, window, entity, &VTABLE) }.map(drop)
    }

    /// As [`Frames::request_entity`], but the view is rendered again only about `delay` from
    /// now: for a click that starts work whose result arrives a moment later, the row is woken
    /// when the result is likely in, and the waiting frames cost a callback per frame.
    ///
    /// # Safety
    /// As [`Frames::request_entity`].
    pub unsafe fn request_entity_in(
        &self,
        mem: &dyn Memory,
        window: usize,
        entity: u64,
        delay: Duration,
    ) -> Result<(), FrameError> {
        if entity >> 32 == 0 {
            return Err(FrameError::NoEntity);
        }
        #[cfg(native_hooks)]
        {
            // SAFETY: forwarded from the caller's contract.
            let data = unsafe { self.push(mem, window, entity, &DELAY_VTABLE) }?;
            let due =
                now_ms().wrapping_add(delay.as_millis().min(u128::from(u32::MAX >> 1)) as u32);
            // SAFETY: the box the client has just made, as in [`Frames::request_in`].
            unsafe { ((data + 8) as *mut u32).write(due) };
            Ok(())
        }
        #[cfg(not(native_hooks))]
        {
            let _ = delay;
            // SAFETY: forwarded from the caller's contract.
            unsafe { self.request_entity(mem, window, entity) }
        }
    }

    /// As [`Frames::request`], but the view is rendered again only about `delay` from now. In
    /// between the window is not made to render it: a request for the next second costs a
    /// callback per frame, not a render per frame. Where the process memory reader is not (not
    /// Windows x64) it asks for the next frame, as `request` does.
    ///
    /// # Safety
    /// As [`Frames::request`].
    pub unsafe fn request_in(
        &self,
        mem: &dyn Memory,
        window: usize,
        cx: usize,
        delay: Duration,
    ) -> Result<(), FrameError> {
        #[cfg(native_hooks)]
        {
            let entity = mem.word(cx + CX_ENTITY).ok_or(FrameError::Unreadable)? as u64;
            if entity >> 32 == 0 {
                return Err(FrameError::NoEntity);
            }
            // SAFETY: forwarded from the caller's contract.
            let data = unsafe { self.push(mem, window, entity, &DELAY_VTABLE) }?;
            let due =
                now_ms().wrapping_add(delay.as_millis().min(u128::from(u32::MAX >> 1)) as u32);
            // SAFETY: the box the client has just made: 16 bytes, the word then a `u32` that
            // nothing but PhoeCord's vtable reads.
            unsafe { ((data + 8) as *mut u32).write(due) };
            Ok(())
        }
        #[cfg(not(native_hooks))]
        {
            let _ = delay;
            // SAFETY: forwarded from the caller's contract.
            unsafe { self.request(mem, window, cx) }
        }
    }

    /// Puts a box holding `word` on `window`'s next-frame list, called through `with`; returns
    /// the box's address.
    ///
    /// # Safety
    /// As [`Frames::request`]; `window` may also be used outside a draw, on the UI thread.
    unsafe fn push(
        &self,
        mem: &dyn Memory,
        window: usize,
        word: u64,
        with: &'static VTable,
    ) -> Result<usize, FrameError> {
        let entity = word;
        let list = mem
            .word(window + self.callbacks)
            .ok_or(FrameError::Unreadable)?;
        if mem.word(list + BORROW).ok_or(FrameError::Unreadable)? != 0 {
            return Err(FrameError::Busy);
        }
        // SAFETY: the caller's contract; the list is not borrowed, so the client's push succeeds.
        unsafe { (self.schedule)(window, entity) };
        let len = mem.word(list + LIST_LEN).ok_or(FrameError::Unreadable)?;
        let items = mem.word(list + LIST_PTR).ok_or(FrameError::Unreadable)?;
        let last = len
            .checked_sub(1)
            .and_then(|i| i.checked_mul(BOXED))
            .and_then(|o| items.checked_add(o))
            .ok_or(FrameError::NotPushed)?;
        let data = mem.word(last).ok_or(FrameError::Unreadable)?;
        let vtable = mem.word(last + 8).ok_or(FrameError::Unreadable)?;
        let drop = mem.word(vtable).ok_or(FrameError::Unreadable)?;
        if mem.word(data) != Some(entity as usize)
            || mem.word(vtable + 8) != Some(CLOSURE_SIZE)
            || mem.word(vtable + 16) != Some(8)
            || mem.word(list + BORROW) != Some(0)
        {
            return Err(FrameError::NotPushed);
        }
        // The client's drop glue for this closure: every box `frame_schedule` makes has the same
        // vtable, so one word serves them all.
        with.drop_in_place.store(drop, Ordering::Relaxed);
        // SAFETY: `last + 8` is the vtable word of the box the client has just pushed, in its
        // own list, which nothing borrows; the new vtable has the same drop glue, size and
        // alignment.
        unsafe { ((last + 8) as *mut usize).write(std::ptr::from_ref(with) as usize) };
        Ok(data)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::hooks::abi::Memory;
    use std::sync::Mutex;

    /// The list's offset in the test's window (0.1.0.2498's).
    const NEXT_FRAME_CALLBACKS: usize = 0x3558;

    /// This process's own memory, unchecked: the tests only hand it valid addresses.
    pub(crate) struct Direct;
    impl Memory for Direct {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            // SAFETY: test addresses only.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }

    #[repr(C)]
    pub(crate) struct RcList {
        strong: usize,
        weak: usize,
        borrow: isize,
        cap: usize,
        ptr: *mut [usize; 2],
        pub(crate) len: usize,
    }

    #[repr(C, align(8))]
    pub(crate) struct Window(pub(crate) [u8; NEXT_FRAME_CALLBACKS + 8]);

    /// The client's drop glue for its closure: nothing to drop.
    unsafe extern "C-unwind" fn their_drop(_data: usize) {}

    /// The client's vtable; its drop word is set in [`setup`] (a function address is not a const).
    static THEIRS: Mutex<[usize; 6]> = Mutex::new([0, CLOSURE_SIZE, 8, 0, 0, 0]);

    /// What `frame_schedule` does: box the word and a `u32`, push it with its own vtable.
    unsafe extern "C-unwind" fn schedule(window: usize, word: u64) {
        // SAFETY: the test's window holds a pointer to its list at the offset.
        unsafe {
            let list = &mut *(*((window + NEXT_FRAME_CALLBACKS) as *const *mut RcList));
            assert_eq!(list.borrow, 0);
            let data = Box::leak(Box::new([word, 7])).as_mut_ptr() as usize;
            list.ptr
                .add(list.len)
                .write([data, THEIRS.lock().unwrap().as_ptr() as usize]);
            list.len += 1;
        }
    }

    static NOTIFIED: Mutex<Vec<(usize, u32, u32)>> = Mutex::new(Vec::new());
    unsafe extern "C-unwind" fn notify(app: usize, index: u32, version: u32) {
        NOTIFIED.lock().unwrap().push((app, index, version));
    }

    /// A window with an empty next-frame list with room for 64 callbacks.
    pub(crate) fn setup() -> (Box<Window>, Box<RcList>, Vec<[usize; 2]>) {
        THEIRS.lock().unwrap()[0] = their_drop as unsafe extern "C-unwind" fn(usize) as usize;
        let mut items = vec![[0usize; 2]; 64];
        let list = Box::new(RcList {
            strong: 1,
            weak: 1,
            borrow: 0,
            cap: 64,
            ptr: items.as_mut_ptr(),
            len: 0,
        });
        let mut window = Box::new(Window([0; NEXT_FRAME_CALLBACKS + 8]));
        let at = (&raw const *list) as usize;
        window.0[NEXT_FRAME_CALLBACKS..].copy_from_slice(&at.to_le_bytes());
        (window, list, items)
    }

    /// A stand-in window kept for the process: its address, and how many boxes its next-frame
    /// list holds (room for 4).
    #[cfg(native_hooks)]
    pub(crate) fn kept_window() -> (usize, impl Fn() -> usize) {
        let (window, list, items) = setup();
        std::mem::forget(items);
        let list = Box::into_raw(list);
        let window = Box::into_raw(window) as usize;
        // SAFETY: the list is never freed; the length is an aligned word of it.
        (window, move || unsafe {
            (&raw const (*list).len).read_volatile()
        })
    }

    /// The app [`polled`] panics on.
    #[cfg(native_hooks)]
    const PANICS: usize = 0xDEAD;
    #[cfg(native_hooks)]
    fn polled(app: usize) -> bool {
        assert_ne!(app, PANICS, "the poller's panic");
        false
    }
    /// Sets the one poller of the test process.
    #[cfg(native_hooks)]
    pub(crate) fn stand_in_poller() {
        set_poller(frames(), polled);
    }

    #[cfg(native_hooks)]
    #[test]
    fn a_panic_in_the_poll_stays_on_this_side_and_ends_it() {
        stand_in_poller();
        let (window, list, items) = setup();
        let w = window.0.as_ptr() as usize;
        // SAFETY: stand-ins and buffers of this test.
        assert!(unsafe { poll(w, 5) });
        let [data, _] = items[0];
        // SAFETY: the vtable PhoeCord wrote, with the box the stand-in made.
        unsafe { (POLL_VTABLE.call_once)(data, w, 0xA99) };
        assert_eq!(list.len, 2, "not done: one more frame");
        let [data, _] = items[1];
        // SAFETY: as above. A panic that left the callback would fail the test.
        unsafe { (POLL_VTABLE.call_once)(data, w, PANICS) };
        assert_eq!(list.len, 2);
    }

    pub(crate) fn frames() -> Frames {
        // SAFETY: stand-ins with the client functions' signatures.
        unsafe {
            Frames::at(
                schedule as Schedule as usize,
                notify as Notify as usize,
                NEXT_FRAME_CALLBACKS,
            )
        }
    }

    #[test]
    fn a_request_pushes_a_callback_that_notifies_the_rendered_entity() {
        let (window, list, items) = setup();
        let cx: [u32; 4] = [0, 0, 42, 3];
        // SAFETY: stand-ins and buffers of this test.
        let result =
            unsafe { frames().request(&Direct, window.0.as_ptr() as usize, cx.as_ptr() as usize) };
        assert_eq!(result, Ok(()));
        assert_eq!(list.len, 1);
        let [data, vtable] = items[0];
        assert_eq!(vtable, (&raw const VTABLE) as usize);
        // What GPUI does with it next frame.
        // SAFETY: the vtable PhoeCord wrote, with the box the stand-in made.
        unsafe { (VTABLE.call_once)(data, 0, 0xA99) };
        assert!(NOTIFIED.lock().unwrap().contains(&(0xA99, 42, 3)));
        assert_eq!((VTABLE.size, VTABLE.align), (CLOSURE_SIZE, 8));
    }

    #[test]
    fn the_replaced_vtable_keeps_the_clients_drop_glue() {
        let (window, _list, items) = setup();
        let cx: [u32; 4] = [0, 0, 9, 2];
        // SAFETY: stand-ins and buffers of this test.
        let result =
            unsafe { frames().request(&Direct, window.0.as_ptr() as usize, cx.as_ptr() as usize) };
        assert_eq!(result, Ok(()));
        assert_eq!(items[0][1], (&raw const VTABLE) as usize);
        let drop = VTABLE.drop_in_place.load(Ordering::Relaxed);
        assert_ne!(drop, 0);
        assert_eq!(drop, THEIRS.lock().unwrap()[0]);
    }

    #[test]
    fn a_time_has_come_across_the_wrap() {
        assert!(has_come(5, 5));
        assert!(has_come(6, 5));
        assert!(!has_come(4, 5));
        assert!(has_come(3, u32::MAX - 2));
        assert!(!has_come(u32::MAX - 2, 3));
    }

    #[cfg(native_hooks)]
    #[test]
    fn a_delayed_request_waits_frame_by_frame_and_notifies_once_the_time_has_come() {
        let (window, list, items) = setup();
        let w = window.0.as_ptr() as usize;
        let cx: [u32; 4] = [0, 0, 77, 4];
        // SAFETY: stand-ins and buffers of this test.
        unsafe {
            frames()
                .request_in(&Direct, w, cx.as_ptr() as usize, Duration::from_secs(3600))
                .unwrap();
        }
        assert_eq!(list.len, 1);
        let [data, vtable] = items[0];
        assert_eq!(vtable, (&raw const DELAY_VTABLE) as usize);
        let due = unsafe { ((data + 8) as *const u32).read() };
        assert!(!has_come(now_ms(), due));
        // A frame passes: nothing is rendered, the box is on the list again with the same time.
        // (Other tests notify in parallel: look for this test's own entry, not at the count.)
        // SAFETY: the vtable PhoeCord wrote, with the box the stand-in made.
        unsafe { (DELAY_VTABLE.call_once)(data, w, 0xA77) };
        assert!(!NOTIFIED.lock().unwrap().contains(&(0xA77, 77, 4)));
        assert_eq!(list.len, 2);
        let [again, vtable] = items[1];
        assert_eq!(vtable, (&raw const DELAY_VTABLE) as usize);
        assert_eq!(unsafe { ((again + 8) as *const u32).read() }, due);
        // The time comes: the view is notified, and nothing is put on the list.
        // SAFETY: as above.
        unsafe {
            ((again + 8) as *mut u32).write(now_ms().wrapping_sub(5));
            (DELAY_VTABLE.call_once)(again, w, 0xA77);
        }
        assert!(NOTIFIED.lock().unwrap().contains(&(0xA77, 77, 4)));
        assert_eq!(list.len, 2);
    }

    #[cfg(native_hooks)]
    static WATCHED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    #[cfg(native_hooks)]
    fn watched(app: usize) {
        WATCHED.lock().unwrap().push(app);
    }

    #[cfg(native_hooks)]
    #[test]
    fn the_watch_runs_after_every_frame_and_a_new_chain_ends_the_old_one() {
        let (window, list, items) = setup();
        let w = window.0.as_ptr() as usize;
        set_watch(frames(), watched);
        // SAFETY: stand-ins and buffers of this test.
        assert!(unsafe { start_watch(w) });
        assert_eq!(list.len, 1);
        let [first, vtable] = items[0];
        assert_eq!(vtable, (&raw const WATCH_VTABLE) as usize);
        // A frame: the function runs with the app, and the box is on the list again.
        // SAFETY: the vtable PhoeCord wrote, with the box the stand-in made.
        unsafe { (WATCH_VTABLE.call_once)(first, w, 0xB01) };
        assert!(WATCHED.lock().unwrap().contains(&0xB01));
        assert!(watching(now_ms()));
        assert!(!watching(now_ms().wrapping_add(WATCH_STALE_MS + 1)));
        assert_eq!(list.len, 2);
        let [second, vtable] = items[1];
        assert_eq!(vtable, (&raw const WATCH_VTABLE) as usize);
        // Started again: the old chain's box ends it without running or pushing.
        // SAFETY: as above.
        assert!(unsafe { start_watch(w) });
        assert_eq!(list.len, 3);
        unsafe { (WATCH_VTABLE.call_once)(second, w, 0xB02) };
        assert!(!WATCHED.lock().unwrap().contains(&0xB02));
        assert_eq!(list.len, 3);
        let [third, _] = items[2];
        unsafe { (WATCH_VTABLE.call_once)(third, w, 0xB03) };
        assert!(WATCHED.lock().unwrap().contains(&0xB03));
        assert_eq!(list.len, 4);
    }

    #[test]
    fn a_borrowed_list_or_a_missing_entity_asks_for_nothing() {
        let (window, mut list, _items) = setup();
        let w = window.0.as_ptr() as usize;
        let no_entity: [u32; 4] = [0, 0, 5, 0];
        // SAFETY: as above.
        unsafe {
            assert_eq!(
                frames().request(&Direct, w, no_entity.as_ptr() as usize),
                Err(FrameError::NoEntity)
            );
            list.borrow = -1;
            let cx: [u32; 4] = [0, 0, 5, 1];
            assert_eq!(
                frames().request(&Direct, w, cx.as_ptr() as usize),
                Err(FrameError::Busy)
            );
        }
        assert_eq!(list.len, 0);
    }
}
