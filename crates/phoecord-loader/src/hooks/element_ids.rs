//! The element ID recorder: while `phoecord theme elements record on` holds, a detour on GPUI's
//! container layout (`Window::with_image_cache` around `Div::request_layout`'s body, the
//! structural `element_ids` target) counts the path of every container with a named element ID,
//! for porting CSS themes' element rules (Midnight's islands) to Phoenix. The paths, the dump
//! and the control file are [`crate::element_ids`]'s.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! The same hook, the same
//! way of passing every argument place on, the same path. Only the recording is ported; this
//! hook never writes a style, adds a child or changes what the original is given, so layout and
//! painting go exactly as without it.
//!
//! The detour is put in only while recording and taken out after, from the watcher thread, with
//! the other threads held ([`crate::hook`]). While it is in, each container's layout reads the
//! `Div` it is given, the window's ID stack and the names on it, nothing else, and pushes a frame
//! of its own on a thread-local stack for the containers inside it. A panic in that reading turns
//! the recorder off for the run (the detour passes every call on, the watcher takes it out) and
//! says why in `loader.log` and the dump. `PHOECORD_SKIP=element_ids` leaves it out altogether.
//!
//! While recording, each recorded container's place among its parent `Div`'s children and the
//! essentials of its base style are read too ([`crate::hooks::element_rules::layout::place_in`],
//! [`crate::hooks::element_rules::layout::base_style`]), and the `LayoutId` its layout returns
//! is kept. On Windows a second detour, on GPUI's `TaffyLayoutEngine::layout_bounds` (the
//! structural `layout_bounds` target), is in while recording: each element's prepaint asks it for
//! the element's bounds, and those of a kept `LayoutId` are its entry's. It reads what the
//! original returned and changes nothing; a panic in it turns the bounds off for the run, the rest
//! of the recorder on.

use crate::element_ids::{self as rec, Dump, Frame, Seen};
use crate::hook::{Hook, HookSet};
use crate::log::Logger;
use phoecord_sigs::locate::elements::{ElementIds, IdStack};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The part name of `PHOECORD_SKIP`.
pub const SKIP: &str = "element_ids";

/// How often the watcher reads the control file.
const POLL: Duration = Duration::from_millis(700);
/// How long after the detour goes in counting starts: a layout pass under way when it went in has
/// no frames for the containers above, and ends long before this.
const SETTLE: Duration = Duration::from_millis(300);
/// How often the dump is written while recording, with no dump asked for.
const DUMP_EVERY: Duration = Duration::from_secs(5);

/// `Option<ElementId>`'s `None`.
const NO_ID: u8 = 0xFF;
/// The most entries an ID stack is read with.
const MOST_ENTRIES: usize = 256;
/// `gpui::SharedString`: a smaller tag is an inline length, `STATIC` a `&'static str` and `ARC`
/// an `Arc<str>` whose bytes follow its two counts.
const STATIC: u8 = 0x18;
const ARC: u8 = 0x19;
const SHARED_STRING: usize = 24;

/// What the detour reads, found at start.
struct Found {
    ids: ElementIds,
    /// Discord's image, where a static name lies.
    image: Range<usize>,
}

static FOUND: OnceLock<Found> = OnceLock::new();
/// The relocated original of the container layout, once the detour is made.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// Whether the detour reads and pushes frames: in, and not off.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Whether it counts paths: [`SETTLE`] after it went in.
static RECORDING: AtomicBool = AtomicBool::new(false);
/// Why the recorder is off for this run, once it is.
static OFF: Mutex<Option<String>> = Mutex::new(None);
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
/// The detour on the container layout once made, which the recorder and the element rules
/// engine ([`crate::hooks::element_rules`]) share: one detour on the function, in while either
/// needs it.
static HOOK: Mutex<Option<(HookSet, Arc<Hook>)>> = Mutex::new(None);
/// The container layout's address, once located.
static TARGET: AtomicUsize = AtomicUsize::new(0);
/// Whether the element rules in effect need the container layout hooked.
static RULES_WANT: AtomicBool = AtomicBool::new(false);

/// `TaffyLayoutEngine::layout_bounds`'s address, once located and inside Discord's image.
static BOUNDS_TARGET: AtomicUsize = AtomicUsize::new(0);
/// Why no bounds are read, when they are not.
static BOUNDS_OFF: Mutex<Option<String>> = Mutex::new(None);
/// Whether the bounds detour reads: recording, and the bounds not off.
static BOUNDS_ACTIVE: AtomicBool = AtomicBool::new(false);
#[cfg(windows)]
static BOUNDS: crate::hooks::element_rules::Hook =
    crate::hooks::element_rules::hook!("layout bounds", bounds_of);
/// How many `LayoutId`s are kept before the oldest are forgotten: a frame lays out a few
/// thousand containers, and each layout gives new IDs.
const MOST_IDS: usize = 1 << 16;

/// The account panel's anchors, read live for its buttons ([`crate::hooks::panel_buttons`]): the
/// container layout and (on Windows) the layout bounds are hooked while they are wanted, the
/// recorder or not. [`HOST`] is the very stack the buttons are pinned onto ([`mark_pin_box`]),
/// [`MUTE`] the account row's mute button laid out inside it.
///
/// `TaffyLayoutEngine::layout_bounds` gives a box relative to the root of the layout tree it is
/// in (GPUI's window adds the element offset after it), and a `LayoutId` lives one frame: the
/// next frame's tree hands the same ids to other nodes. So the two boxes are only read as a pair:
/// the mute button only while the pinned stack's own layout runs (its subtree, the same tree),
/// each id read once, in the prepaint of the frame whose layout returned it, and both tagged with
/// that layout's generation ([`pair`]). A frame whose panel was not laid out again (GPUI reused
/// the view's cached frame) reads nothing, rather than another node's box under an old id.
static ANCHORS_WANT: AtomicBool = AtomicBool::new(false);
pub const HOST: usize = 0;
pub const MUTE: usize = 1;
/// The mute button's name, as the window's ID stack has it, and the name one of its last few
/// ancestors has (the voice panel has buttons of its own).
const MUTE_NAME: &[u8] = b"mute-button";
const PAIR_NAME: &[u8] = b"account-input-pair";
/// How many names above its own the mute button's pair is looked for.
const PAIR_ABOVE: usize = 3;
/// The `LayoutId` each anchor's layout returned in the current frame, until its bounds are read
/// (`u64::MAX`: none).
static ANCHOR_IDS: [AtomicU64; 2] = [AtomicU64::new(u64::MAX), AtomicU64::new(u64::MAX)];
/// The generation of the pinned stack's layout each anchor's id is from.
static ANCHOR_GENS: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
/// Bumped each time the pinned stack is laid out.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Each anchor's bounds, as the prepaint of its last layout asked for them, with that layout's
/// generation.
static ANCHOR_BOUNDS: Mutex<[Option<(rec::Bounds, u64)>; 2]> = Mutex::new([None, None]);
/// The `Interactivity` box of the stack `Div` the buttons were last pinned onto, until its
/// layout runs (0: none). The box stays where it is when the `Div` is moved into an element.
static PIN_BOX: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// How many layouts of the pinned stack are running on this thread (its subtree).
    static IN_BOX: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
/// The left margin given to the mute button's pair (`account-input-pair`), so the name and
/// status beside it end before the buttons: its `f32` bits, 0 for none.
static ROOM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Whether [`ROOM`] was written, and whether it could not be, once each (for the log).
static ROOM_SAID: AtomicBool = AtomicBool::new(false);

/// Asks for the account panel's anchors from now on, and for `room` pixels (at 100 % zoom) of
/// left margin on the mute button's pair (0 for none). The watcher puts the hooks in at its next
/// poll (it runs when this build's container layout was located; otherwise nothing is read and
/// the buttons keep their fixed place).
pub fn want_anchors(room: f32) {
    set_room(room);
    ANCHORS_WANT.store(true, Ordering::Release);
}

/// The room alone: the buttons change it as they are switched off and on.
pub fn set_room(room: f32) {
    ROOM.store(room.max(0.0).to_bits(), Ordering::Release);
}

/// The pinned stack's and the mute button's laid-out bounds, from the same layout (so in the same
/// space: relative to their layout tree's root), once both were seen.
pub fn anchors() -> Option<[rec::Bounds; 2]> {
    pair(&ANCHOR_BOUNDS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The two anchors' bounds when both are from the same layout of the pinned stack.
fn pair(slots: &[Option<(rec::Bounds, u64)>; 2]) -> Option<[rec::Bounds; 2]> {
    let (host, at) = slots[HOST]?;
    let (mute, of) = slots[MUTE]?;
    (at == of).then_some([host, mute])
}

/// Marks the stack `Div` at `div` as the one the buttons are pinned onto in this render: its
/// layout gives the [`HOST`] box, and the mute button is looked for inside it.
///
/// # Safety
/// `div` is a live `Div` of the running render, on the UI thread, not yet an element.
pub unsafe fn mark_pin_box(div: usize) {
    let Some(found) = FOUND.get() else {
        return;
    };
    // SAFETY: the caller's live `Div`, which boxes its `Interactivity`.
    if let Some(interactivity) = unsafe { read_ptr(div.wrapping_add(found.ids.interactivity)) } {
        PIN_BOX.store(interactivity, Ordering::Release);
    }
}

/// Why no bounds are read, when they are not (the anchors then stay unknown).
pub fn anchors_off() -> Option<String> {
    if TARGET.load(Ordering::Acquire) == 0 {
        return Some("the container layout was not located (or element_ids is skipped)".into());
    }
    if BOUNDS_TARGET.load(Ordering::Acquire) == 0 {
        return Some(bounds_off().unwrap_or_else(|| "no layout bounds".into()));
    }
    bounds_off()
}

/// The anchor a container named `names` (the window's ID stack, the container's own name last)
/// is, if any; `in_box`: it is laid out inside the pinned stack.
fn anchor_of<'a>(
    mut names: impl DoubleEndedIterator<Item = Option<&'a [u8]>>,
    in_box: bool,
) -> Option<Anchor> {
    match names.next_back()?? {
        MUTE_NAME
            if in_box
                && names
                    .rev()
                    .take(PAIR_ABOVE)
                    .any(|name| name == Some(PAIR_NAME)) =>
        {
            Some(Anchor::At(MUTE))
        }
        PAIR_NAME => Some(Anchor::Room),
        _ => None,
    }
}

/// What [`anchor_of`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Anchor {
    /// The anchor of that index, whose `LayoutId` is kept.
    At(usize),
    /// The mute button's pair, which gets [`ROOM`].
    Room,
}

/// The anchor the container of `call` is, if it is one; gives the pair its room.
///
/// # Safety
/// `call` is Discord's, of the container layout, before the original runs.
unsafe fn probe(call: &Call) -> Option<usize> {
    let found = FOUND.get()?;
    let [window, _, env, ..] = call.x;
    // SAFETY: as `enter` reads them.
    let div = unsafe { read_ptr(env) }?;
    // SAFETY: as `enter` reads them.
    let interactivity = unsafe { read_ptr(div + found.ids.interactivity) }?;
    let pinned = PIN_BOX.load(Ordering::Acquire);
    if pinned != 0
        && interactivity == pinned
        && PIN_BOX
            .compare_exchange(pinned, 0, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    {
        return Some(HOST);
    }
    // SAFETY: as `enter` reads them.
    let named = unsafe { *((interactivity + found.ids.layout.element_id) as *const u8) != NO_ID };
    if !named {
        return None;
    }
    // SAFETY: the window Discord is laying out in.
    let stack = unsafe { Stack::of(window, &found.ids.layout.id_stack, found) }?;
    let in_box = IN_BOX.try_with(|n| n.get() > 0).unwrap_or(false);
    match anchor_of((0..stack.len()).map(|i| stack.name(i)), in_box)? {
        Anchor::At(at) => Some(at),
        Anchor::Room => {
            let room = f32::from_bits(ROOM.load(Ordering::Acquire));
            if room > 0.0 {
                use crate::theme::elements::props::{Edges, Len, Prop};
                let margin = [Prop::Edge(Edges::Margin, 3, Len::Px(room))];
                // SAFETY: the `Div` whose layout begins now, its style not read yet.
                let wrote = unsafe { crate::hooks::element_rules::layout::write_div(div, &margin) };
                if !ROOM_SAID.swap(true, Ordering::AcqRel) {
                    Logger::from_env().log(&if wrote {
                        format!("panel buttons: {room}px of room left of the mute button")
                    } else {
                        "panel buttons: no room made beside the mute button (element rules not located)".to_owned()
                    });
                }
            }
            None
        }
    }
}

/// Stops reading the anchors for the rest of the run after a panic.
fn anchors_failed(what: &str) {
    if ANCHORS_WANT.swap(false, Ordering::AcqRel) {
        Logger::from_env().log(&format!(
            "panel buttons: anchors off for this run (a panic while {what}); the buttons keep their fixed place"
        ));
    }
}

thread_local! {
    /// The containers being laid out on this thread, outermost first.
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
    /// The `LayoutId` each recorded container's layout returned, and its entry in [`SEEN`] with
    /// that one's generation.
    static IDS: RefCell<HashMap<u64, (u64, usize)>> = RefCell::new(HashMap::new());
}

/// Starts the watcher of the control file when this build's container layout was located.
/// `base` and `image_len` are Discord's image; `build` names it in the dump.
pub fn start(log: &Logger, base: usize, image_len: usize, build: Option<String>) {
    if crate::hooks::skip::skipped(SKIP) {
        log.log("element ids: off (skipped)");
        return;
    }
    let found = match crate::structural::current().map(|s| &s.targets.element_ids) {
        None => Err("no structural locators on this build".to_owned()),
        Some(Err(why)) => Err(why.clone()),
        Some(Ok(ids)) => Ok(*ids),
    };
    let data = phoecord_transport::config::Paths::resolve().data;
    let ids = match found {
        Ok(ids) => ids,
        Err(why) => {
            log.log(&format!("element ids: recorder off ({why})"));
            // `phoecord theme elements dump` says so instead of waiting.
            let _ = std::thread::Builder::new()
                .name("phoecord-element-ids".into())
                .spawn(move || unsupported(data, why, build));
            return;
        }
    };
    let target = base.wrapping_add(ids.layout.div_layout);
    TARGET.store(target, Ordering::Release);
    let image = base..base.saturating_add(image_len);
    let bounds = match crate::structural::current().map(|s| &s.targets.layout_bounds) {
        None => Err("no structural locators on this build".to_owned()),
        Some(Err(why)) => Err(why.clone()),
        Some(Ok(rva)) if image.contains(&base.wrapping_add(*rva)) => Ok(base.wrapping_add(*rva)),
        Some(Ok(rva)) => Err(format!(
            "layout bounds at rva {rva:#x} is outside Discord's image"
        )),
    };
    let bounds = bounds.and_then(|at| {
        if cfg!(windows) {
            Ok(at)
        } else {
            Err("bounds are read on Windows only".to_owned())
        }
    });
    match bounds {
        Ok(at) => BOUNDS_TARGET.store(at, Ordering::Release),
        Err(why) => {
            log.log(&format!("element ids: no bounds ({why})"));
            *BOUNDS_OFF.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
        }
    }
    let _ = FOUND.set(Found { ids, image });
    log.log(&format!(
        "element ids: recorder ready (div layout rva {:#x}, ID stack {:x?}, element id +{:#x})",
        ids.layout.div_layout, ids.layout.id_stack, ids.layout.element_id
    ));
    let spawned = std::thread::Builder::new()
        .name("phoecord-element-ids".into())
        .spawn(move || watch(target, data, build));
    if let Err(e) = spawned {
        log.log(&format!("element ids: no watcher thread ({e})"));
    }
}

/// Answers dumps on a build where nothing can be recorded.
fn unsupported(data: PathBuf, why: String, build: Option<String>) {
    let mut last = rec::read_control(&data).dump;
    loop {
        std::thread::sleep(POLL * 2);
        let control = rec::read_control(&data);
        if control.dump != last {
            last = control.dump;
            let dump = Dump {
                off: Some(why.clone()),
                serial: control.dump,
                build: build.clone(),
                ..Dump::default()
            };
            let _ = rec::write_json(&rec::dump_path(&data), &dump);
        }
    }
}

/// The watcher: puts the detour in and takes it out as the control file says, writes the dump.
fn watch(target: usize, data: PathBuf, build: Option<String>) {
    let log = Logger::from_env();
    let first = rec::read_control(&data);
    let (mut dumped, mut reset) = (first.dump, first.reset);
    let mut wrote = Instant::now();
    if first.record {
        log.log("element ids: the control file says record: recording from the start");
    }
    loop {
        let control = rec::read_control(&data);
        let off = off_reason();
        if control.reset != reset {
            reset = control.reset;
            if let Some(seen) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
                seen.clear();
            }
            log.log("element ids: forgot what was recorded");
        }
        let active = ACTIVE.load(Ordering::Acquire);
        let wanted = control.record && off.is_none();
        if wanted && !active {
            SEEN.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(Seen::default);
            match sync_hook(target, true) {
                Ok(()) => {
                    ACTIVE.store(true, Ordering::Release);
                    std::thread::sleep(SETTLE);
                    RECORDING.store(true, Ordering::Release);
                    log.log("element ids: recording (container layout hooked)");
                }
                Err(why) => turn_off(&log, format!("the container layout did not hook: {why}")),
            }
        } else if !wanted && active {
            RECORDING.store(false, Ordering::Release);
            ACTIVE.store(false, Ordering::Release);
            match sync_hook(target, RULES_WANT.load(Ordering::Acquire)) {
                Err(e) => log.log(&format!("element ids: the hook did not come out ({e})")),
                Ok(()) => log.log("element ids: stopped recording"),
            }
            write_dump(&data, control.dump, &build, &log);
            wrote = Instant::now();
        }
        if ANCHORS_WANT.load(Ordering::Acquire) && !hooked() {
            match sync_hook(target, true) {
                Ok(()) => log.log("element ids: container layout hooked for the panel buttons"),
                Err(why) => {
                    ANCHORS_WANT.store(false, Ordering::Release);
                    log.log(&format!(
                        "panel buttons: anchors off (the container layout did not hook: {why})"
                    ));
                }
            }
        }
        let recording = RECORDING.load(Ordering::Acquire);
        sync_bounds(&log, recording);
        if control.dump != dumped || (recording && wrote.elapsed() >= DUMP_EVERY) {
            dumped = control.dump;
            write_dump(&data, control.dump, &build, &log);
            wrote = Instant::now();
        }
        std::thread::sleep(POLL);
    }
}

/// Puts the bounds detour in while recording, unless the bounds are off, and takes it out
/// otherwise; called on every poll of the watcher. One that does not go in turns the bounds off
/// for the run.
fn sync_bounds(log: &Logger, recording: bool) {
    let target = BOUNDS_TARGET.load(Ordering::Acquire);
    if target == 0 {
        return;
    }
    let on = (recording || ANCHORS_WANT.load(Ordering::Acquire)) && bounds_off().is_none();
    if !on {
        BOUNDS_ACTIVE.store(false, Ordering::Release);
    }
    #[cfg(windows)]
    match BOUNDS.set(target, on) {
        Ok(changed) => {
            BOUNDS_ACTIVE.store(on, Ordering::Release);
            if changed {
                let way = if on { "in" } else { "out" };
                log.log(&format!("element ids: layout bounds hook {way}"));
            }
        }
        Err(why) if on => turn_bounds_off(log, format!("the layout bounds did not hook: {why}")),
        Err(why) => log.log(&format!(
            "element ids: the layout bounds hook did not come out ({why})"
        )),
    }
    #[cfg(not(windows))]
    let _ = log;
}

fn bounds_off() -> Option<String> {
    BOUNDS_OFF
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Turns the bounds off for the rest of the run; the watcher takes their detour out.
#[cfg(windows)]
fn turn_bounds_off(log: &Logger, why: String) {
    BOUNDS_ACTIVE.store(false, Ordering::Release);
    let mut off = BOUNDS_OFF.lock().unwrap_or_else(PoisonError::into_inner);
    if off.is_none() {
        log.log(&format!("element ids: bounds off for this run: {why}"));
        *off = Some(why);
    }
}

/// Puts the shared detour in when `wanted`, the recorder's or the element rules', and takes it out
/// when neither wants it.
fn sync_hook(target: usize, wanted: bool) -> Result<(), String> {
    let mut hook = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let wanted = wanted
        || RULES_WANT.load(Ordering::Acquire)
        || ACTIVE.load(Ordering::Acquire)
        || ANCHORS_WANT.load(Ordering::Acquire);
    let hooked = hook.as_ref().is_some_and(|(_, h)| h.is_enabled());
    match (wanted, hooked) {
        (true, false) => put_in(&mut hook, target),
        (false, true) => hook.as_ref().map_or(Ok(()), |(set, _)| {
            set.uninstall_all().map_err(|e| e.to_string())
        }),
        _ => Ok(()),
    }
}

/// Puts the container layout hook in for the element rules engine, or lets it come out when the
/// recorder does not need it: whether it is in. `Err` when this build's container layout was not
/// located or the hook did not go in.
pub(crate) fn want_for_rules(on: bool) -> Result<bool, String> {
    let target = TARGET.load(Ordering::Acquire);
    if target == 0 {
        return Err("the container layout was not located (or element_ids is skipped)".to_owned());
    }
    RULES_WANT.store(on, Ordering::Release);
    sync_hook(target, on)?;
    Ok(HOOK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(_, h)| h.is_enabled()))
}

/// Whether the shared detour is in.
fn hooked() -> bool {
    HOOK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(_, h)| h.is_enabled())
}

/// Makes the detour once and puts it in.
fn put_in(hook: &mut Option<(HookSet, Arc<Hook>)>, target: usize) -> Result<(), String> {
    if hook.is_none() {
        let mut set = HookSet::new();
        // SAFETY: `target` is the container layout the structural locator found in this image,
        // checked to take no more than the eight argument places the detour passes on; the
        // detour passes every place on unchanged (`Call`) and returns what the original does.
        let made = unsafe { set.add(target as *const (), detour as *const ()) }
            .map_err(|e| e.to_string())?;
        ORIGINAL.store(made.original() as usize, Ordering::Release);
        *hook = Some((set, made));
    }
    let (set, _) = hook.as_ref().ok_or("no hook")?;
    set.install_all().map_err(|e| e.to_string())
}

fn off_reason() -> Option<String> {
    OFF.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// Turns the recorder off for the rest of the run; the watcher takes the detour out.
fn turn_off(log: &Logger, why: String) {
    RECORDING.store(false, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    let mut off = OFF.lock().unwrap_or_else(PoisonError::into_inner);
    if off.is_none() {
        log.log(&format!("element ids: off for this run: {why}"));
        *off = Some(why);
    }
}

fn write_dump(data: &std::path::Path, serial: u64, build: &Option<String>, log: &Logger) {
    let (elements, full) = SEEN
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or((Vec::new(), false), |seen| {
            (seen.elements(), seen.is_full())
        });
    let off = off_reason();
    let dump = Dump {
        supported: off.is_none(),
        recording: RECORDING.load(Ordering::Acquire),
        off,
        serial,
        build: build.clone(),
        full,
        bounds_off: bounds_off(),
        elements,
    };
    if let Err(e) = rec::write_json(&rec::dump_path(data), &dump) {
        log.log(&format!("element ids: the dump was not written ({e})"));
    }
}

/// Every argument place of a call, as the detour got them.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub(crate) struct Call {
    pub(crate) x: [usize; 8],
    pub(crate) d: [f64; FLOATS],
}

pub(crate) const FLOATS: usize = if cfg!(windows) { 4 } else { 8 };

/// The original's calling convention: every place passed as the detour got it.
#[cfg(windows)]
pub(crate) type PassFn = unsafe extern "C" fn();
#[cfg(not(windows))]
pub(crate) type PassFn = unsafe extern "C-unwind" fn(
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    usize,
    f64,
    f64,
    f64,
    f64,
    f64,
    f64,
    f64,
    f64,
) -> usize;

impl Call {
    /// Calls the original with every place of this call.
    ///
    /// # Safety
    /// The detour is made, and this is Discord's own call of the container layout.
    unsafe fn pass(&self) -> usize {
        let original = ORIGINAL.load(Ordering::Acquire);
        // SAFETY: the relocated original, set before the detour went in, which takes what the
        // container layout takes, in at most eight places.
        unsafe { self.invoke(std::mem::transmute::<usize, PassFn>(original)) }
    }

    /// Float argument `index`, which comes after `ints` integer ones, as an `f32`: Win64 gives
    /// it the place after them.
    pub(crate) fn float(&self, index: usize, ints: usize) -> f32 {
        let at = if cfg!(windows) { index + ints } else { index };
        let bits = self
            .d
            .get(at)
            .map_or_else(|| self.x.get(at).map_or(0, |&x| x as u64), |d| d.to_bits());
        f32::from_bits((bits & u64::from(u32::MAX)) as u32)
    }

    /// Integer argument `index`, which comes after `floats` float ones: Win64 places it after
    /// them too.
    pub(crate) fn int(&self, index: usize, floats: usize) -> usize {
        let at = if cfg!(windows) { index + floats } else { index };
        self.x.get(at).copied().unwrap_or(0)
    }

    /// Calls `original` with every place of this call.
    ///
    /// # Safety
    /// `original` takes what this call holds, in at most eight places.
    pub(crate) unsafe fn invoke(&self, original: PassFn) -> usize {
        // SAFETY: forwarded from the caller.
        unsafe {
            #[cfg(windows)]
            return win64::forward(original, self);
            #[cfg(not(windows))]
            {
                let Self {
                    x: [x0, x1, x2, x3, x4, x5, x6, x7],
                    d: [d0, d1, d2, d3, d4, d5, d6, d7],
                } = *self;
                original(
                    x0, x1, x2, x3, x4, x5, x6, x7, d0, d1, d2, d3, d4, d5, d6, d7,
                )
            }
        }
    }
}

/// The detour: Win64 gives each argument the next place, integer or float, so a naked stub reads
/// every place into a [`Call`] ([`win64::enter`]) and hands it to [`run`].
#[cfg(windows)]
#[unsafe(naked)]
unsafe extern "C" fn detour() {
    std::arch::naked_asm!(
        "lea rax, [rip + {run}]",
        "jmp {enter}",
        run = sym run_win64,
        enter = sym win64::enter,
    );
}

#[cfg(windows)]
unsafe extern "C-unwind" fn run_win64(call: &Call) -> usize {
    // SAFETY: Discord's own call of the container layout.
    unsafe { run(*call) }
}

/// The detour: System V and arm64 put integers and floats in registers of their own, eight of
/// each here, the rest on the stack, which a function of eight of each reads in place.
#[cfg(not(windows))]
#[allow(clippy::too_many_arguments)]
unsafe extern "C-unwind" fn detour(
    x0: usize,
    x1: usize,
    x2: usize,
    x3: usize,
    x4: usize,
    x5: usize,
    x6: usize,
    x7: usize,
    d0: f64,
    d1: f64,
    d2: f64,
    d3: f64,
    d4: f64,
    d5: f64,
    d6: f64,
    d7: f64,
) -> usize {
    let call = Call {
        x: [x0, x1, x2, x3, x4, x5, x6, x7],
        d: [d0, d1, d2, d3, d4, d5, d6, d7],
    };
    // SAFETY: Discord's own call of the container layout.
    unsafe { run(call) }
}

/// Pops the frame [`enter`] pushed, when the original returns or unwinds.
struct Leave(Option<usize>);

impl Drop for Leave {
    fn drop(&mut self) {
        if let Some(depth) = self.0 {
            let _ = FRAMES.try_with(|frames| {
                if let Ok(mut frames) = frames.try_borrow_mut() {
                    frames.truncate(depth);
                }
            });
        }
    }
}

/// Reads the container, then lays it out as Discord asked.
///
/// # Safety
/// Discord's own call of the container layout.
unsafe fn run(call: Call) -> usize {
    #[cfg(test)]
    tests::CALLS.fetch_add(1, Ordering::Relaxed);
    let mut entered = None;
    if ACTIVE.load(Ordering::Acquire) {
        // SAFETY: the caller's call.
        let read = panic::catch_unwind(AssertUnwindSafe(|| unsafe { enter(&call) }));
        match read {
            Ok(e) => entered = e,
            Err(_) => turn_off(
                &Logger::from_env(),
                "a panic while reading a container's ID".to_owned(),
            ),
        }
    }
    let _leave = Leave(entered.map(|e| e.depth));
    // The panel buttons' anchors, before the rules: a theme's rule for the pair wins.
    let mut anchor = None;
    if ANCHORS_WANT.load(Ordering::Relaxed) {
        // SAFETY: the caller's call.
        match panic::catch_unwind(AssertUnwindSafe(|| unsafe { probe(&call) })) {
            Ok(found) => anchor = found,
            Err(_) => anchors_failed("reading a container's name"),
        }
    }
    // The pinned stack's layout: a new generation, and its subtree is where the mute button is.
    let generation = match anchor {
        Some(HOST) => GENERATION.fetch_add(1, Ordering::AcqRel) + 1,
        Some(_) => GENERATION.load(Ordering::Acquire),
        None => 0,
    };
    let _in_box = (anchor == Some(HOST)).then(InBox::enter);
    // The element rules write the container's style here, before the original reads it.
    // SAFETY: the caller's call.
    let _rules = unsafe { crate::hooks::element_rules::layout::enter_div(&call) };
    // SAFETY: the caller's call, its places passed on unchanged.
    let layout_id = unsafe { call.pass() };
    if let Some(entry) = entered.and_then(|e| e.entry) {
        keep(layout_id as u64, entry);
    }
    if let Some(at) = anchor {
        ANCHOR_GENS[at].store(generation, Ordering::Release);
        ANCHOR_IDS[at].store(layout_id as u64, Ordering::Release);
    }
    layout_id
}

/// Counts a layout of the pinned stack running on this thread, until dropped (or unwound).
struct InBox;

impl InBox {
    fn enter() -> InBox {
        let _ = IN_BOX.try_with(|n| n.set(n.get() + 1));
        InBox
    }
}

impl Drop for InBox {
    fn drop(&mut self) {
        let _ = IN_BOX.try_with(|n| n.set(n.get().saturating_sub(1)));
    }
}

/// What [`enter`] did: the frame it pushed and the entry it counted, with [`SEEN`]'s generation.
#[derive(Clone, Copy)]
struct Entered {
    depth: usize,
    entry: Option<(u64, usize)>,
}

/// Keeps the `LayoutId` a recorded container's layout returned, for its bounds.
fn keep(layout_id: u64, entry: (u64, usize)) {
    if !BOUNDS_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let _ = IDS.try_with(|ids| {
        if let Ok(mut ids) = ids.try_borrow_mut() {
            if ids.len() >= MOST_IDS {
                ids.clear();
            }
            ids.insert(layout_id, entry);
        }
    });
}

/// Pushes the container's frame, at its place among its parent's children while recording, and
/// then counts its path if it gets an entry ([`rec::recorded`]), reading its base style now and
/// then. `None` when nothing was pushed.
///
/// # Safety
/// `call` is Discord's, of the container layout: `(window, _, closure)`, the closure's first
/// word the `Div`.
unsafe fn enter(call: &Call) -> Option<Entered> {
    let found = FOUND.get()?;
    let [window, _, env, ..] = call.x;
    // SAFETY: the window Discord is laying out in, read as the locator decoded its ID stack.
    let stack = unsafe { Stack::of(window, &found.ids.layout.id_stack, found) }?;
    // SAFETY: the closure's first word is the `Div` being laid out, which boxes its
    // `Interactivity`; the `Option<ElementId>`'s tag is inside it.
    let (div, has_id) = unsafe {
        let div = read_ptr(env);
        let interactivity = div.and_then(|div| read_ptr(div + found.ids.interactivity));
        (
            div.unwrap_or(0),
            interactivity
                .is_some_and(|i| *((i + found.ids.layout.element_id) as *const u8) != NO_ID),
        )
    };
    let len = stack.len();
    let named = has_id
        && len
            .checked_sub(1)
            .and_then(|last| stack.name(last))
            .is_some();
    let recording = RECORDING.load(Ordering::Acquire);
    FRAMES
        .try_with(|frames| {
            let mut frames = frames.try_borrow_mut().ok()?;
            let place = frames
                .last()
                .filter(|_| recording)
                // SAFETY: the parent `Div`, whose children are being laid out, and this one
                // among them, on the UI thread.
                .and_then(|parent| unsafe {
                    crate::hooks::element_rules::layout::place_in(parent.div, div)
                });
            frames.push(Frame {
                id_len: len,
                named,
                place,
                div,
            });
            let mut entry = None;
            if recording
                && let Some(path) = rec::path(&frames, len, |i| stack.name(i))
                && rec::recorded(&path)
            {
                let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
                let seen = seen.get_or_insert_with(Seen::default);
                if let Some(at) = seen.count(path) {
                    if seen.wants_style(at)
                        // SAFETY: the live `Div` being laid out, its rules not written yet.
                        && let Some(style) =
                            unsafe { crate::hooks::element_rules::layout::base_style(div) }
                    {
                        seen.set_style(at, style);
                    }
                    entry = Some((seen.generation(), at));
                }
            }
            Some(Entered {
                depth: frames.len() - 1,
                entry,
            })
        })
        .ok()
        .flatten()
}

/// `(&mut Bounds, &mut engine, LayoutId, _, scale_factor) -> &mut Bounds`: what the original
/// returns is read, and kept as the bounds of the recorded container whose layout returned that
/// `LayoutId`.
///
/// # Safety
/// `call` is Discord's, of `TaffyLayoutEngine::layout_bounds`.
#[cfg(windows)]
unsafe fn bounds_of(call: Call) -> usize {
    // SAFETY: the caller's call, its places passed on unchanged.
    let out = unsafe { BOUNDS.pass(&call) };
    if ANCHORS_WANT.load(Ordering::Relaxed) {
        let id = call.x[2] as u64;
        // Each id is read once: the first ask in the frame of its layout (all of that frame's
        // asks give the same box); a later frame's node under the same id is another element.
        if let Some(at) = ANCHOR_IDS.iter().position(|kept| {
            kept.load(Ordering::Relaxed) == id
                && kept
                    .compare_exchange(id, u64::MAX, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
        }) {
            let generation = ANCHOR_GENS[at].load(Ordering::Acquire);
            // SAFETY: `out` is the `Bounds<Pixels>` the original wrote and returned.
            let read = panic::catch_unwind(AssertUnwindSafe(|| unsafe {
                note_anchor(at, out as *const [f32; 4], generation)
            }));
            if read.is_err() {
                anchors_failed("reading an anchor's bounds");
            }
        }
    }
    if BOUNDS_ACTIVE.load(Ordering::Acquire) && RECORDING.load(Ordering::Acquire) {
        // SAFETY: `out` is the `Bounds<Pixels>` the original wrote and returned.
        let read = panic::catch_unwind(AssertUnwindSafe(|| unsafe {
            note_bounds(call.x[2] as u64, out as *const [f32; 4])
        }));
        if read.is_err() {
            turn_bounds_off(
                &Logger::from_env(),
                "a panic while reading a container's bounds".to_owned(),
            );
        }
    }
    out
}

/// Keeps `bounds`, four floats, as those of anchor `at` from the layout of `generation`.
///
/// # Safety
/// `bounds` is null or readable for four floats.
#[cfg(windows)]
unsafe fn note_anchor(at: usize, bounds: *const [f32; 4], generation: u64) {
    if bounds.is_null() {
        return;
    }
    // SAFETY: the caller's readable four floats.
    let [x, y, width, height] = unsafe { bounds.read_unaligned() };
    if ![x, y, width, height].iter().all(|v| v.is_finite()) || width <= 0.0 || height <= 0.0 {
        return;
    }
    if let Some(slot) = ANCHOR_BOUNDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_mut(at)
    {
        *slot = Some((
            rec::Bounds {
                x,
                y,
                width,
                height,
            },
            generation,
        ));
    }
}

/// Keeps `bounds`, four floats, as those of the entry whose container's layout returned
/// `layout_id`, if one did.
///
/// # Safety
/// `bounds` is null or readable for four floats.
#[cfg(windows)]
unsafe fn note_bounds(layout_id: u64, bounds: *const [f32; 4]) {
    if bounds.is_null() {
        return;
    }
    let Some((generation, at)) = IDS
        .try_with(|ids| ids.try_borrow().ok()?.get(&layout_id).copied())
        .ok()
        .flatten()
    else {
        return;
    };
    // SAFETY: the caller's readable four floats.
    let [x, y, width, height] = unsafe { bounds.read_unaligned() };
    if ![x, y, width, height].iter().all(|v| v.is_finite()) {
        return;
    }
    if let Some(seen) = SEEN.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        seen.set_bounds(
            generation,
            at,
            rec::Bounds {
                x,
                y,
                width,
                height,
            },
        );
    }
}

/// The non-null, aligned pointer at `at`, itself non-null and aligned.
///
/// # Safety
/// `at` is zero or readable for a word.
unsafe fn read_ptr(at: usize) -> Option<usize> {
    if at == 0 || !at.is_multiple_of(align_of::<usize>()) {
        return None;
    }
    // SAFETY: the caller's readable word, aligned above.
    let value = unsafe { *(at as *const usize) };
    (value != 0 && value.is_multiple_of(align_of::<usize>())).then_some(value)
}

/// The window's ID stack, its entries' bytes.
#[derive(Clone, Copy)]
struct Stack<'a> {
    bytes: &'a [u8],
    entry: usize,
    found: &'a Found,
}

impl<'a> Stack<'a> {
    /// The ID stack of `window`, laid out as `at` says.
    ///
    /// # Safety
    /// `window` is zero or the live `Window` Discord is laying out in.
    unsafe fn of(window: usize, at: &IdStack, found: &'a Found) -> Option<Self> {
        if window == 0 || at.entry == 0 {
            return None;
        }
        let window = window as *const u8;
        // SAFETY: the caller's live window, `at` decoded from the code that pushes and pops this
        // stack: its capacity word, then the inline entries or the heap pointer and length.
        unsafe {
            let capacity = window.add(at.capacity).cast::<usize>().read_unaligned();
            let (data, len) = if capacity > at.inline {
                let heap = window.add(at.data).cast::<[usize; 2]>().read_unaligned();
                (heap[0] as *const u8, heap[1])
            } else {
                (window.add(at.data), capacity)
            };
            (!data.is_null() && len <= MOST_ENTRIES).then(|| Self {
                bytes: std::slice::from_raw_parts(data, len * at.entry),
                entry: at.entry,
                found,
            })
        }
    }

    const fn len(&self) -> usize {
        self.bytes.len() / self.entry
    }

    /// The name of entry `index`, if it has one: a `Name` or `NamedInteger` whose
    /// `SharedString` has a tag, length and place that make sense.
    fn name(&self, index: usize) -> Option<&'a [u8]> {
        let entry = self
            .bytes
            .get(index * self.entry..(index + 1) * self.entry)?;
        let (_, at) = self
            .found
            .ids
            .layout
            .names
            .into_iter()
            .find(|&(tag, at)| entry[0] == tag && at + SHARED_STRING <= entry.len())?;
        let string = &entry[at..at + SHARED_STRING];
        let word = |i: usize| {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&string[i..i + 8]);
            usize::from_ne_bytes(bytes)
        };
        let (ptr, len) = match string[0] {
            len @ 0..STATIC => (string[1..].as_ptr(), usize::from(len)),
            STATIC => {
                let (ptr, len) = (word(8), word(16));
                let end = ptr.checked_add(len)?;
                if !(self.found.image.contains(&ptr) && end <= self.found.image.end)
                    && !crate::hooks::element::interned_at(ptr, len)
                {
                    return None;
                }
                (ptr as *const u8, len)
            }
            ARC if word(8) != 0 && word(8).is_multiple_of(8) => {
                ((word(8) + 16) as *const u8, word(16))
            }
            _ => return None,
        };
        if !(1..=rec::LONGEST).contains(&len) {
            return None;
        }
        // SAFETY: the `SharedString`'s own bytes while its entry is on the stack, the window's
        // ID stack holding the ID that owns them: an inline one's in the entry (at most 23
        // bytes after its tag, inside the 24 checked above), a static one's inside Discord's
        // image or one of PhoeCord's own interned strings, checked above, an `Arc<str>`'s after
        // the two counts its non-null, aligned pointer leads to.
        Some(unsafe { std::slice::from_raw_parts(ptr, len) })
    }
}

/// A hook's way in and out on Win64, from the reference mod `elements/win64.rs`: [`enter`] reads the
/// eight places into a [`Call`] (the first four from `rcx`, `rdx`, `r8`, `r9` and `xmm0` to
/// `xmm3`, the rest from the stack above the home space) and [`forward`] puts them back, each
/// with unwind info, since Discord's Rust unwinds through them.
#[cfg(windows)]
pub(crate) mod win64 {
    use super::{Call, PassFn};

    unsafe extern "C-unwind" {
        /// Entered by the detour with its `fn(&Call) -> usize` in `rax`.
        #[link_name = "phoecord_element_ids_enter"]
        pub fn enter();
        #[link_name = "phoecord_element_ids_forward"]
        fn phoecord_element_ids_forward(target: PassFn, call: &Call) -> usize;
        /// Entered by a detour with its `extern "C" fn(places: *mut usize) -> usize` in `rax`,
        /// which must not unwind. It is given the caller's argument places in order, the four
        /// of the registers in their home space and the rest where the caller put them, may
        /// change those the hooked function has, and returns the relocated original, which is
        /// jumped to on the caller's own frame. So a function of any number of arguments gets
        /// all of them, and returns or unwinds straight to its caller.
        #[link_name = "phoecord_element_ids_enter_in_place"]
        pub fn enter_in_place();
    }

    /// Calls `target` with the places of `call`.
    ///
    /// # Safety
    /// `target` takes what `call` holds, in at most eight places.
    pub unsafe fn forward(target: PassFn, call: &Call) -> usize {
        // SAFETY: forwarded from the caller.
        unsafe { phoecord_element_ids_forward(target, call) }
    }

    // `Call` is `#[repr(C)]`: `x` at 0, `d` at 0x40. A caller's place `n` is at
    // `rsp + 8 + 8 * n` on entry, under the return address.
    std::arch::global_asm!(
        ".text",
        ".globl phoecord_element_ids_enter",
        ".def phoecord_element_ids_enter; .scl 2; .type 32; .endef",
        ".p2align 4",
        ".seh_proc phoecord_element_ids_enter",
        "phoecord_element_ids_enter:",
        // Home space, then the `Call`, keeping `rsp` 16-byte aligned for the call.
        "sub rsp, 0x88",
        ".seh_stackalloc 0x88",
        ".seh_endprologue",
        "mov [rsp + 0x20], rcx",
        "mov [rsp + 0x28], rdx",
        "mov [rsp + 0x30], r8",
        "mov [rsp + 0x38], r9",
        "mov rcx, [rsp + 0xB0]",
        "mov [rsp + 0x40], rcx",
        "mov rcx, [rsp + 0xB8]",
        "mov [rsp + 0x48], rcx",
        "mov rcx, [rsp + 0xC0]",
        "mov [rsp + 0x50], rcx",
        "mov rcx, [rsp + 0xC8]",
        "mov [rsp + 0x58], rcx",
        "movsd qword ptr [rsp + 0x60], xmm0",
        "movsd qword ptr [rsp + 0x68], xmm1",
        "movsd qword ptr [rsp + 0x70], xmm2",
        "movsd qword ptr [rsp + 0x78], xmm3",
        "lea rcx, [rsp + 0x20]",
        "call rax",
        "add rsp, 0x88",
        "ret",
        ".seh_endproc",
        "",
        ".globl phoecord_element_ids_forward",
        ".def phoecord_element_ids_forward; .scl 2; .type 32; .endef",
        ".p2align 4",
        ".seh_proc phoecord_element_ids_forward",
        "phoecord_element_ids_forward:",
        // Home space and places four to seven, aligned for the call.
        "sub rsp, 0x48",
        ".seh_stackalloc 0x48",
        ".seh_endprologue",
        "mov rax, rcx",
        "mov rcx, [rdx + 0x20]",
        "mov [rsp + 0x20], rcx",
        "mov rcx, [rdx + 0x28]",
        "mov [rsp + 0x28], rcx",
        "mov rcx, [rdx + 0x30]",
        "mov [rsp + 0x30], rcx",
        "mov rcx, [rdx + 0x38]",
        "mov [rsp + 0x38], rcx",
        "movsd xmm0, qword ptr [rdx + 0x40]",
        "movsd xmm1, qword ptr [rdx + 0x48]",
        "movsd xmm2, qword ptr [rdx + 0x50]",
        "movsd xmm3, qword ptr [rdx + 0x58]",
        "mov rcx, [rdx]",
        "mov r8, [rdx + 0x10]",
        "mov r9, [rdx + 0x18]",
        "mov rdx, [rdx + 0x08]",
        "call rax",
        "add rsp, 0x48",
        "ret",
        ".seh_endproc",
        "",
        ".globl phoecord_element_ids_enter_in_place",
        ".def phoecord_element_ids_enter_in_place; .scl 2; .type 32; .endef",
        ".p2align 4",
        ".seh_proc phoecord_element_ids_enter_in_place",
        "phoecord_element_ids_enter_in_place:",
        // Home space and the float registers whole, aligned for the call.
        "sub rsp, 0x68",
        ".seh_stackalloc 0x68",
        ".seh_endprologue",
        // The caller's home space, under its stack arguments: places zero to three.
        "mov [rsp + 0x70], rcx",
        "mov [rsp + 0x78], rdx",
        "mov [rsp + 0x80], r8",
        "mov [rsp + 0x88], r9",
        "movaps xmmword ptr [rsp + 0x20], xmm0",
        "movaps xmmword ptr [rsp + 0x30], xmm1",
        "movaps xmmword ptr [rsp + 0x40], xmm2",
        "movaps xmmword ptr [rsp + 0x50], xmm3",
        "lea rcx, [rsp + 0x70]",
        "call rax",
        "movaps xmm0, xmmword ptr [rsp + 0x20]",
        "movaps xmm1, xmmword ptr [rsp + 0x30]",
        "movaps xmm2, xmmword ptr [rsp + 0x40]",
        "movaps xmm3, xmmword ptr [rsp + 0x50]",
        "mov rcx, [rsp + 0x70]",
        "mov rdx, [rsp + 0x78]",
        "mov r8, [rsp + 0x80]",
        "mov r9, [rsp + 0x88]",
        "add rsp, 0x68",
        // `rex64 jmp rax`, the form the unwinder knows as an epilogue's tail call.
        ".byte 0x48, 0xff, 0xe0",
        ".seh_endproc",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The calls the detour ran.
    pub static CALLS: AtomicUsize = AtomicUsize::new(0);

    /// An ID stack laid out as `at` says, its entries `Name`s (tag 2, the `SharedString` at 8) or
    /// IDs with no name (tag 1).
    fn window(at: &IdStack, names: &[Option<&'static str>]) -> Vec<u8> {
        let mut window = vec![0u8; at.capacity + 8];
        window[at.capacity..at.capacity + 8].copy_from_slice(&names.len().to_ne_bytes());
        for (i, name) in names.iter().enumerate() {
            let entry = &mut window[at.data + i * at.entry..at.data + (i + 1) * at.entry];
            let Some(name) = name else {
                entry[0] = 1;
                continue;
            };
            entry[0] = 2;
            if name.len() < usize::from(STATIC) {
                entry[8] = name.len() as u8;
                entry[9..9 + name.len()].copy_from_slice(name.as_bytes());
            } else {
                entry[8] = STATIC;
                entry[16..24].copy_from_slice(&(name.as_ptr() as usize).to_ne_bytes());
                entry[24..32].copy_from_slice(&name.len().to_ne_bytes());
            }
        }
        window
    }

    fn found(image: Range<usize>) -> Found {
        use phoecord_sigs::locate::elements::ElementLayout;
        Found {
            ids: ElementIds {
                layout: ElementLayout {
                    div_layout: 0,
                    children_layout: 0,
                    element_id: 0,
                    id_stack: IdStack {
                        data: 0x10,
                        capacity: 0x10 + 4 * 0x28,
                        inline: 4,
                        entry: 0x28,
                    },
                    names: [(2, 8), (5, 16)],
                },
                interactivity: 0,
            },
            image,
        }
    }

    #[test]
    fn names_are_read_inline_and_static_and_an_id_without_one_has_none() {
        const LONG: &str = "a-name-longer-than-twenty-three-bytes";
        let image = LONG.as_ptr() as usize..LONG.as_ptr() as usize + LONG.len();
        let found = found(image);
        let at = found.ids.layout.id_stack;
        let bytes = window(&at, &[Some("app"), None, Some(LONG)]);
        // SAFETY: a window of the layout `at` says.
        let stack = unsafe { Stack::of(bytes.as_ptr() as usize, &at, &found) }.expect("stack");
        assert_eq!(stack.len(), 3);
        assert_eq!(stack.name(0), Some(b"app".as_slice()));
        assert_eq!(stack.name(1), None);
        assert_eq!(stack.name(2), Some(LONG.as_bytes()));
        assert_eq!(stack.name(3), None);
    }

    #[test]
    fn a_static_name_outside_discords_image_is_not_read() {
        const LONG: &str = "a-name-longer-than-twenty-three-bytes";
        let found = found(0..1);
        let at = found.ids.layout.id_stack;
        let bytes = window(&at, &[Some(LONG)]);
        // SAFETY: as above.
        let stack = unsafe { Stack::of(bytes.as_ptr() as usize, &at, &found) }.expect("stack");
        assert_eq!(stack.name(0), None);
    }

    #[test]
    fn a_name_of_phoecords_own_is_read() {
        let id = crate::hooks::element::intern("phoecord-spotify-card").unwrap();
        // A `'static` name's three words, as `SharedString::of` writes them, not an inline one's.
        let found = found(0..1);
        let at = found.ids.layout.id_stack;
        let mut bytes = window(&at, &[Some(id)]);
        let entry = &mut bytes[at.data..at.data + at.entry];
        entry[8] = STATIC;
        entry[16..24].copy_from_slice(&(id.as_ptr() as usize).to_ne_bytes());
        entry[24..32].copy_from_slice(&id.len().to_ne_bytes());
        // SAFETY: as above.
        let stack = unsafe { Stack::of(bytes.as_ptr() as usize, &at, &found) }.expect("stack");
        assert_eq!(stack.name(0), Some(id.as_bytes()));
    }

    #[test]
    fn a_null_window_or_pointer_is_not_read() {
        let found = found(0..1);
        // SAFETY: zero is never read.
        assert!(unsafe { Stack::of(0, &found.ids.layout.id_stack, &found) }.is_none());
        // SAFETY: zero and a misaligned address are never read.
        assert_eq!(unsafe { read_ptr(0) }, None);
        assert_eq!(unsafe { read_ptr(3) }, None);
        let word = [0usize, 8];
        // SAFETY: a readable word.
        assert_eq!(unsafe { read_ptr(word.as_ptr() as usize) }, None);
        // SAFETY: a readable word.
        assert_eq!(unsafe { read_ptr(word.as_ptr() as usize + 8) }, Some(8));
    }

    /// Eight argument places, one a float, the last ones on the stack on Win64 and System V.
    #[cfg(not(target_os = "macos"))]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    extern "C" fn target(
        a: usize,
        b: f64,
        c: usize,
        d: usize,
        e: usize,
        f: usize,
        g: usize,
        h: usize,
    ) -> usize {
        std::hint::black_box(a + (b * 10.0) as usize + c * 100 + d * 1000)
            + e * 10_000
            + f * 100_000
            + g * 1_000_000
            + h * 10_000_000
    }

    // macOS: `target` in a 16 KiB page of its own. Putting the detour in makes the target's page
    // non-executable for a moment, and a test thread running other code on that page meanwhile
    // dies of SIGBUS; with `target` among the test binary's code that hangs on where the linker
    // happens to put it.
    #[cfg(target_os = "macos")]
    std::arch::global_asm!(
        ".section __TEXT,__phoecord_tgt,regular,pure_instructions",
        ".p2align 14",
        ".globl _phoecord_element_ids_target",
        "_phoecord_element_ids_target:",
        "fmov d1, #10.0",
        "fmul d0, d0, d1",
        "fcvtzu x8, d0",
        "add x0, x0, x8",
        "mov x9, #100",
        "madd x0, x1, x9, x0",
        "mov x9, #1000",
        "madd x0, x2, x9, x0",
        "mov x9, #10000",
        "madd x0, x3, x9, x0",
        "movz x9, #0x86a0",
        "movk x9, #0x1, lsl #16",
        "madd x0, x4, x9, x0",
        "movz x9, #0x4240",
        "movk x9, #0xf, lsl #16",
        "madd x0, x5, x9, x0",
        "movz x9, #0x9680",
        "movk x9, #0x98, lsl #16",
        "madd x0, x6, x9, x0",
        "ret",
        ".p2align 14",
        ".text",
    );

    #[cfg(target_os = "macos")]
    unsafe extern "C" {
        /// `target`'s sums, on a page of its own.
        #[allow(clippy::too_many_arguments)]
        fn phoecord_element_ids_target(
            a: usize,
            b: f64,
            c: usize,
            d: usize,
            e: usize,
            f: usize,
            g: usize,
            h: usize,
        ) -> usize;
    }

    /// The detour hands every place on as it got it and returns what the original returns, with
    /// nothing found (no layout read) and after it is taken out.
    #[test]
    fn the_detour_passes_every_argument_place_on() {
        type Target =
            unsafe extern "C" fn(usize, f64, usize, usize, usize, usize, usize, usize) -> usize;
        #[cfg(not(target_os = "macos"))]
        let f = target as Target;
        #[cfg(target_os = "macos")]
        let f = phoecord_element_ids_target as Target;
        // The third and fourth places are 0: they are where the shared container layout detour
        // reads the layout closure (`env`, Win64's third integer place, System V's fourth) when
        // element rules are on, which another test running at the same time may turn on; 0 is
        // the "no closure" it skips.
        // SAFETY: the target takes eight places and reads nothing but them.
        let want = unsafe { f(1, 0.2, 0, 0, 5, 6, 7, 8) };
        assert_eq!(want, 87_650_003);
        let mut hook = None;
        put_in(&mut hook, f as *const () as usize).expect("hooked");
        assert!(hook.as_ref().is_some_and(|(_, h)| h.is_enabled()));
        let before = CALLS.load(Ordering::Relaxed);
        for _ in 0..3 {
            assert_eq!(
                // SAFETY: as above; the detour passes every place on.
                unsafe { std::hint::black_box(f)(1, 0.2, 0, 0, 5, 6, 7, 8) },
                want
            );
        }
        assert_eq!(CALLS.load(Ordering::Relaxed) - before, 3, "the detour ran");
        assert_eq!(
            FRAMES.with_borrow(Vec::len),
            0,
            "no frame without a layout found"
        );
        ACTIVE.store(false, Ordering::Release);
        let (set, _) = hook.as_ref().expect("made");
        set.uninstall_all().expect("taken out");
        assert_eq!(
            // SAFETY: as above.
            unsafe { std::hint::black_box(f)(1, 0.2, 0, 0, 5, 6, 7, 8) },
            want
        );
    }

    /// A stand-in of `layout_bounds`'s Win64 shape: the bounds out, the engine, the `LayoutId`, a
    /// place it does not read and the scale factor on the stack.
    #[cfg(windows)]
    #[inline(never)]
    extern "C" fn layout_bounds(
        out: *mut [f32; 4],
        engine: usize,
        id: u64,
        _: usize,
        scale: f32,
    ) -> *mut [f32; 4] {
        // SAFETY: the test's own out place.
        unsafe { out.write([id as f32, engine as f32, 100.0 / scale, 50.0]) };
        std::hint::black_box(out)
    }

    /// The bounds detour returns what the original wrote, unchanged, and keeps it as the bounds
    /// of the entry whose layout returned that `LayoutId`, and of no other.
    #[cfg(windows)]
    #[test]
    fn the_bounds_of_a_kept_layout_id_are_its_entrys() {
        let f = layout_bounds as extern "C" fn(*mut [f32; 4], usize, u64, usize, f32) -> _;
        let (generation, at) = {
            let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
            let seen = seen.get_or_insert_with(Seen::default);
            let at = seen
                .count([(b"bounds-test".as_slice(), None)])
                .expect("counted");
            (seen.generation(), at)
        };
        BOUNDS.set(f as *const () as usize, true).expect("hooked");
        BOUNDS_ACTIVE.store(true, Ordering::Release);
        RECORDING.store(true, Ordering::Release);
        keep(7, (generation, at));
        let mut out = [0.0f32; 4];
        let back = std::hint::black_box(f)(&mut out, 3, 7, 0, 2.0);
        assert_eq!(back, &raw mut out);
        assert_eq!(out, [7.0, 3.0, 50.0, 50.0]);
        // Another ID is not kept.
        std::hint::black_box(f)(&mut [0.0; 4], 3, 8, 0, 2.0);
        RECORDING.store(false, Ordering::Release);
        BOUNDS_ACTIVE.store(false, Ordering::Release);
        BOUNDS
            .set(f as *const () as usize, false)
            .expect("taken out");
        let elements = SEEN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(Seen::elements)
            .unwrap_or_default();
        let entry = elements
            .iter()
            .find(|e| e.id == "bounds-test")
            .expect("entry");
        assert_eq!(
            entry.bounds,
            Some(rec::Bounds {
                x: 7.0,
                y: 3.0,
                width: 50.0,
                height: 50.0
            })
        );
    }

    #[test]
    fn the_anchors_are_told_by_their_names() {
        let of = |names: &[Option<&'static str>]| {
            anchor_of(names.iter().map(|n| n.map(str::as_bytes)), true)
        };
        // The stack is the one the buttons are pinned onto, not a name.
        assert_eq!(of(&[Some("app"), Some("user-panels-host")]), None);
        assert_eq!(
            of(&[
                Some("user-panels-host"),
                Some("account-row"),
                Some("account-input-pair"),
                None,
                Some("mute-button")
            ]),
            Some(Anchor::At(MUTE))
        );
        // The voice panel's mute button is not the account row's.
        assert_eq!(of(&[Some("voice-panel"), Some("mute-button")]), None);
        assert_eq!(
            of(&[Some("account-row"), Some("account-input-pair")]),
            Some(Anchor::Room)
        );
        assert_eq!(of(&[Some("account-row"), None]), None);
        assert_eq!(of(&[]), None);
        // Outside the pinned stack's layout, no mute button counts.
        let mute = [
            Some("account-input-pair".as_bytes()),
            Some("mute-button".as_bytes()),
        ];
        assert_eq!(anchor_of(mute.iter().copied(), false), None);
        assert_eq!(
            anchor_of(mute.iter().copied(), true),
            Some(Anchor::At(MUTE))
        );
    }

    #[test]
    fn the_two_boxes_count_only_from_the_same_layout() {
        let b = |x: f32| rec::Bounds {
            x,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        };
        assert_eq!(
            pair(&[Some((b(1.0), 3)), Some((b(2.0), 3))]),
            Some([b(1.0), b(2.0)])
        );
        // A mute button from an older layout than the stack: not a pair.
        assert_eq!(pair(&[Some((b(1.0), 4)), Some((b(2.0), 3))]), None);
        assert_eq!(pair(&[Some((b(1.0), 4)), None]), None);
        assert_eq!(pair(&[None, Some((b(2.0), 3))]), None);
    }

    #[test]
    fn the_pinned_stack_counts_its_subtree() {
        let inside = || IN_BOX.with(std::cell::Cell::get);
        assert_eq!(inside(), 0);
        {
            let _outer = InBox::enter();
            assert_eq!(inside(), 1);
            let _inner = InBox::enter();
            assert_eq!(inside(), 2);
        }
        assert_eq!(inside(), 0);
    }

    #[test]
    fn leaving_pops_the_frame_it_pushed_and_those_under_it() {
        FRAMES.with_borrow_mut(|f| f.extend([Frame::default(); 3]));
        drop(Leave(Some(1)));
        assert_eq!(FRAMES.with_borrow(Vec::len), 1);
        drop(Leave(None));
        assert_eq!(FRAMES.with_borrow(Vec::len), 1);
        FRAMES.with_borrow_mut(Vec::clear);
    }
}
