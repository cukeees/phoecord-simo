//! CtrlEnterSend (P.87): while a message box has the focus, Enter starts a new line and
//! Ctrl+Enter sends.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! GPUI hands each translated
//! key-down to one dispatcher. Discord's keymap binds Shift+Enter to a new line and Enter to
//! send, so the hook swaps the modifier bytes of the event before the dispatcher sees it: a bare
//! Enter goes on as Shift+Enter, Ctrl+Enter as Enter. Shift+Enter keeps its own meaning (a new
//! line), the reference mod has no other option.
//!
//! The swap only applies where it is wanted. Other inputs (the search box, a dialog's field) are
//! rich-text editors too, and the suggestion list (mentions, emoji, commands) takes Enter to
//! accept, so it is kept to the editors a chat bar drew, while that bar draws no list:
//!
//! 1. the caret's focus observer runs on every focus change of an editor: its editor entity and
//!    `FocusId` are remembered ([`Boxes::editor`]);
//! 2. the message box's render (the field's, `composer-field`) tells, after it ran, which editor
//!    entity its pane owns, and whether `Div::id` named an `autocomplete-listbox` inside it
//!    ([`Boxes::drawn`]);
//! 3. at a key-down, the window's focused `FocusId` is looked up: a swap needs an editor that is
//!    a message box drawing no list ([`Boxes::swaps`]).
//!
//! Each of the four hooks (dispatcher, observer, render, `Div::id`) is installed together or not
//! at all. `[plugins.ctrl_enter_send]`, read once when the loader starts; off with its reason
//! in `loader.log` when a locator misses. Not run on Phoenix yet (live check in 2.5.1).

use phoecord_sigs::locate::gpui::{KeyDown, composer_input::ObserverArgs};
use std::sync::{Mutex, PoisonError};

/// The plugin's table in `config.toml`.
pub const ID: &str = "ctrl_enter_send";

/// GPUI's `FocusId`, a slot key's two halves.
pub type FocusId = [u32; 2];

/// Editors and message boxes remembered. A reused slot bumps its version, so a key a closed
/// editor left behind never matches a live one.
const KEPT: usize = 32;

/// What the hooks have seen of the editors.
#[derive(Debug, Default)]
pub struct Boxes {
    /// Each rich-text editor the observer ran for: its focus id and entity id.
    editors: Vec<(FocusId, u64)>,
    /// The entity ids of the editors a chat bar drew, with whether it drew a suggestion list.
    boxes: Vec<(u64, bool)>,
}

fn remember<T>(list: &mut Vec<T>, item: T, same: impl Fn(&T) -> bool) {
    if let Some(at) = list.iter().position(same) {
        list.remove(at);
    } else if list.len() == KEPT {
        list.remove(0);
    }
    list.push(item);
}

impl Boxes {
    pub const fn new() -> Boxes {
        Boxes {
            editors: Vec::new(),
            boxes: Vec::new(),
        }
    }

    /// The observer ran for the editor `entity`, whose focus handle is `id`.
    pub fn editor(&mut self, id: FocusId, entity: u64) {
        remember(&mut self.editors, (id, entity), |(known, _)| *known == id);
    }

    /// A chat bar drew the editor `entity`, with or without a suggestion list.
    pub fn drawn(&mut self, entity: u64, suggesting: bool) {
        remember(&mut self.boxes, (entity, suggesting), |(known, _)| {
            *known == entity
        });
    }

    /// Whether Enter swaps with Ctrl+Enter while `focused` has the focus: a message box that
    /// showed no suggestion list when it last drew. `[0, _]` is no focus.
    pub fn swaps(&self, focused: FocusId) -> bool {
        if focused[0] == 0 {
            return false;
        }
        self.editors
            .iter()
            .find_map(|&(known, entity)| (known == focused).then_some(entity))
            .is_some_and(|entity| self.boxes.contains(&(entity, false)))
    }

    /// The editor entity `focused` is, a message box or not (for the log).
    pub fn editor_of(&self, focused: FocusId) -> Option<u64> {
        self.editors
            .iter()
            .find_map(|&(known, entity)| (known == focused).then_some(entity))
    }

    /// The editor entity of the message box `focused` is, with or without a suggestion list
    /// (ComposerSelect, P.88). `[0, _]` is no focus.
    pub fn message_box(&self, focused: FocusId) -> Option<u64> {
        if focused[0] == 0 {
            return None;
        }
        self.editors
            .iter()
            .find_map(|&(known, entity)| (known == focused).then_some(entity))
            .filter(|entity| self.boxes.iter().any(|(drawn, _)| drawn == entity))
    }
}

/// The editors seen, shared by the hooks.
#[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
static BOXES: Mutex<Boxes> = Mutex::new(Boxes::new());

#[cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]
fn boxes() -> std::sync::MutexGuard<'static, Boxes> {
    BOXES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a key-down event's modifiers say about Enter: the byte to write and its new value, or
/// `None` where the key is not Enter or has a modifier other than a lone Ctrl.
///
/// # Safety
/// `event` points at a live key-down laid out as `key_down` says, with its key string readable.
pub unsafe fn enter_swap(event: *const u8, key_down: &KeyDown) -> Option<(usize, u8)> {
    if event.is_null() {
        return None;
    }
    // SAFETY: the caller's contract: the tag, the key string and the modifier bytes sit at these
    // offsets of the key-down.
    let (tag, ptr, len, control, alt, shift, platform) = unsafe {
        (
            event.cast::<u32>().read_unaligned(),
            event
                .add(key_down.key + 8)
                .cast::<*const u8>()
                .read_unaligned(),
            event
                .add(key_down.key + 16)
                .cast::<usize>()
                .read_unaligned(),
            event.add(key_down.control).read(),
            event.add(key_down.alt).read(),
            event.add(key_down.shift).read(),
            event.add(key_down.platform).read(),
        )
    };
    // SAFETY: the key string owns `len` live bytes until the event is dropped.
    let enter = tag == key_down.tag
        && len == 5
        && !ptr.is_null()
        && unsafe { std::slice::from_raw_parts(ptr, len) } == b"enter";
    if !enter || alt != 0 || shift != 0 || platform != 0 {
        return None;
    }
    match control {
        // A bare Enter goes on as Shift+Enter: a new line.
        0 => Some((key_down.shift, 1)),
        // Ctrl+Enter goes on as Enter: send.
        1 => Some((key_down.control, 0)),
        _ => None,
    }
}

/// A key-down's key name (up to 16 bytes) and modifier bytes, for ComposerSelect (P.88).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyRead {
    pub name: Vec<u8>,
    pub control: u8,
    pub alt: u8,
    pub shift: u8,
    pub platform: u8,
}

impl KeyRead {
    /// ComposerSelect's keys: Ctrl+Shift+Up/Down select, Ctrl+Up/Down move.
    pub fn selection_key(
        &self,
    ) -> Option<(
        crate::hooks::line_select::Dir,
        crate::hooks::line_select::Mode,
    )> {
        use crate::hooks::line_select::{Dir, Mode};
        if (self.control, self.alt, self.platform) != (1, 0, 0) {
            return None;
        }
        let mode = match self.shift {
            1 => Mode::Select,
            0 => Mode::Move,
            _ => return None,
        };
        let dir = match self.name.as_slice() {
            b"up" => Dir::Up,
            b"down" => Dir::Down,
            _ => return None,
        };
        Some((dir, mode))
    }

    /// For the log: `ctrl+shift+up`.
    pub fn describe(&self) -> String {
        let mut s = String::new();
        for (held, part) in [
            (self.control, "ctrl+"),
            (self.alt, "alt+"),
            (self.shift, "shift+"),
            (self.platform, "win+"),
        ] {
            if held != 0 {
                s.push_str(part);
            }
        }
        s.push_str(&String::from_utf8_lossy(&self.name));
        s
    }
}

/// Reads a key-down's key and modifiers; `None` for another input event.
///
/// # Safety
/// As [`enter_swap`].
pub unsafe fn read_key(event: *const u8, key_down: &KeyDown) -> Option<KeyRead> {
    if event.is_null() {
        return None;
    }
    // SAFETY: the caller's contract: the tag, the key string and the modifier bytes sit at these
    // offsets of the key-down.
    let (tag, ptr, len, control, alt, shift, platform) = unsafe {
        (
            event.cast::<u32>().read_unaligned(),
            event
                .add(key_down.key + 8)
                .cast::<*const u8>()
                .read_unaligned(),
            event
                .add(key_down.key + 16)
                .cast::<usize>()
                .read_unaligned(),
            event.add(key_down.control).read(),
            event.add(key_down.alt).read(),
            event.add(key_down.shift).read(),
            event.add(key_down.platform).read(),
        )
    };
    if tag != key_down.tag || ptr.is_null() {
        return None;
    }
    // SAFETY: the key string owns `len` live bytes until the event is dropped; at most 16 read.
    let name = unsafe { std::slice::from_raw_parts(ptr, len.min(16)) }.to_vec();
    Some(KeyRead {
        name,
        control,
        alt,
        shift,
        platform,
    })
}

/// ComposerSelect's key (P.88): its direction and whether it selects; `None` for any other key.
///
/// # Safety
/// As [`enter_swap`].
pub unsafe fn select_key(
    event: *const u8,
    key_down: &KeyDown,
) -> Option<(
    crate::hooks::line_select::Dir,
    crate::hooks::line_select::Mode,
)> {
    // SAFETY: the caller's contract.
    unsafe { read_key(event, key_down) }?.selection_key()
}

/// Reads the editor an observer call is for: its focus id and entity id. `state` is the live
/// `RichTextState`, `holder` the captures or the Context the observer got.
///
/// # Safety
/// `state` and `holder` are the observer's own arguments, live, laid out as `layout` says.
pub unsafe fn observed_editor(
    args: ObserverArgs,
    entity: usize,
    handle: usize,
    state: *const u8,
    holder: *const u8,
) -> Option<(FocusId, u64)> {
    if state.is_null() || holder.is_null() {
        return None;
    }
    // SAFETY: `state` opens its `FocusHandle` with its id at `handle`; the captures hold a live
    // `&WeakEntity` at `entity`, or the Context holds the `WeakEntity` there, which opens with
    // its entity id.
    unsafe {
        let weak = holder.add(entity);
        let weak = match args {
            ObserverArgs::Captures => weak.cast::<*const u8>().read_unaligned(),
            ObserverArgs::Context => weak,
        };
        if weak.is_null() {
            return None;
        }
        Some((
            state.add(handle).cast::<FocusId>().read_unaligned(),
            weak.cast::<u64>().read_unaligned(),
        ))
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{FocusId, boxes, enter_swap, observed_editor, read_key};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::line_select;
    use phoecord_sigs::locate::ctrl_enter::CtrlEnter;
    use phoecord_sigs::locate::gpui::KeyDown;
    use phoecord_sigs::locate::gpui::composer_input::ObserverArgs;
    use std::cell::Cell;
    use std::ffi::c_void;
    use std::sync::OnceLock;

    /// The dispatcher: window, owned key-down, app; whether it took the key, and whether it
    /// handled it.
    type Dispatch = line_select::Dispatch;
    type Observer = unsafe extern "C" fn(*const u8, *const u8, *mut c_void, *mut c_void);
    /// The message box's render: its result slot, pane, channel, one more, Window, Context.
    type Render = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> usize;
    type DivId = unsafe extern "C" fn(*mut u8, *mut u8, *const u8, usize) -> *mut u8;

    /// Everything a detour reads, set before any of them is installed.
    struct State {
        found: CtrlEnter,
        /// CtrlEnterSend is on (the hooks are also in place for ComposerSelect alone).
        enter: bool,
        /// ComposerSelect's and NoMaskedUrlPaste's key sender, when either is on.
        select: Option<line_select::Live>,
        dispatch: Dispatch,
        observer: Observer,
        render: Render,
        div_id: DivId,
    }

    static STATE: OnceLock<State> = OnceLock::new();

    thread_local! {
        /// Whether this thread is inside the message box's render.
        static IN_FIELD: Cell<bool> = const { Cell::new(false) };
        static FIELD_DRAWN: Cell<bool> = const { Cell::new(false) };
        static LIST_DRAWN: Cell<bool> = const { Cell::new(false) };
    }

    unsafe fn dispatch_detour(
        window: *mut c_void,
        event: *mut u8,
        app: *mut c_void,
    ) -> (bool, bool) {
        let state = STATE.get().expect("set before the hook was installed");
        let key_down: &KeyDown = &state.found.key_down;
        if let Some(live) = state.select.as_ref()
            && live.selects()
            && let Some(done) = select(live, state, window, event, app)
        {
            return done;
        }
        if let Some(live) = state.select.as_ref()
            && live.unmasks()
        {
            // The paste key goes on to the client below whatever this did.
            unmask(live, state, window, event, app);
        }
        // SAFETY: the dispatcher's live key-down, laid out as the locator verified.
        let swap = std::panic::catch_unwind(|| unsafe { enter_swap(event, key_down) })
            .ok()
            .flatten();
        if state.enter
            && let Some((at, value)) = swap
            && focused(window, state.found.focused).is_some_and(|id| boxes().swaps(id))
        {
            // SAFETY: a modifier byte of the key-down this call owns.
            unsafe { event.add(at).write(value) };
        }
        // SAFETY: forwards the host's live window, owned event and app.
        unsafe { (state.dispatch)(window, event, app) }
    }

    /// ComposerSelect's part of a key-down: `Some` with the dispatcher's answer when it took
    /// the key. Each place it lets the key go says why in `loader.log` (a few lines of each).
    fn select(
        live: &line_select::Live,
        state: &State,
        window: *mut c_void,
        event: *mut u8,
        app: *mut c_void,
    ) -> Option<(bool, bool)> {
        let key_down = &state.found.key_down;
        // SAFETY: the dispatcher's live key-down, laid out as the locator verified.
        let key = std::panic::catch_unwind(|| unsafe { read_key(event, key_down) })
            .ok()
            .flatten()?;
        if key.control != 1 {
            return None;
        }
        let Some((dir, mode)) = key.selection_key() else {
            if matches!(key.name.as_slice(), b"up" | b"down") {
                live.note("other key", || {
                    format!(
                        "{} is not one of its keys; left to the client",
                        key.describe()
                    )
                });
            }
            return None;
        };
        live.note("seen", || format!("{} seen", key.describe()));
        if mode == line_select::Mode::Move && !live.moves() {
            live.note("quick reply", || {
                "Ctrl+Up/Down are QuickReply's (on when Discord started); left to it".to_owned()
            });
            return None;
        }
        let Some(id) = focused(window, state.found.focused).filter(|id| id[0] != 0) else {
            live.note("focus", || {
                format!(
                    "{}: nothing has the focus; left to the client",
                    key.describe()
                )
            });
            return None;
        };
        let (editor, entity) = {
            let b = boxes();
            (b.editor_of(id), b.message_box(id))
        };
        let Some(entity) = entity else {
            live.note("not a box", || match editor {
                Some(e) => format!(
                    "{}: the focused editor {e:#x} is not a message box the chat bar drew; left to the client",
                    key.describe()
                ),
                None => format!(
                    "{}: the focus {id:?} is no editor the focus observer saw; left to the client",
                    key.describe()
                ),
            });
            return None;
        };
        // SAFETY: on the UI thread inside the client's key dispatch, with its own window, owned
        // key-down and app; `state.dispatch` is the original.
        unsafe {
            live.press(
                state.dispatch,
                key_down,
                window,
                event,
                app,
                dir,
                mode,
                entity,
            )
        }
    }

    /// NoMaskedUrlPaste's part of a key-down (P.37): at a paste key in a focused message box,
    /// deletes a selection a link would be pasted over. The key-down itself is never taken.
    fn unmask(
        live: &line_select::Live,
        state: &State,
        window: *mut c_void,
        event: *mut u8,
        app: *mut c_void,
    ) {
        use crate::hooks::no_masked_url_paste::{ID, is_paste_key};
        let key_down = &state.found.key_down;
        // SAFETY: the dispatcher's live key-down, laid out as the locator verified.
        let Some(key) = std::panic::catch_unwind(|| unsafe { read_key(event, key_down) })
            .ok()
            .flatten()
            .filter(is_paste_key)
        else {
            return;
        };
        let Some(id) = focused(window, state.found.focused).filter(|id| id[0] != 0) else {
            return;
        };
        let Some(entity) = boxes().message_box(id) else {
            live.note_for(ID, "not a box", || {
                format!(
                    "{}: the focus is not a message box the chat bar drew; left to the client",
                    key.describe()
                )
            });
            return;
        };
        // SAFETY: on the UI thread inside the client's key dispatch, with its own window, owned
        // key-down and app; `state.dispatch` is the original.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            live.unmask(state.dispatch, key_down, window, event, app, entity, &key)
        }));
    }

    /// The window's focused `FocusId` (`[0, _]` for none).
    fn focused(window: *const c_void, focused: usize) -> Option<FocusId> {
        if window.is_null() {
            return None;
        }
        // SAFETY: the dispatcher's live `Window`, whose `Option<FocusId>` sits at `focused`
        // with a zero first half for `None`.
        Some(unsafe {
            window
                .cast::<u8>()
                .add(focused)
                .cast::<FocusId>()
                .read_unaligned()
        })
    }

    unsafe extern "C" fn observer_detour(
        a0: *const u8,
        a1: *const u8,
        a2: *mut c_void,
        a3: *mut c_void,
    ) {
        let state = STATE.get().expect("set before the hook was installed");
        let found = &state.found;
        let (editor, holder) = match found.observer_args {
            ObserverArgs::Captures => (a1, a0),
            ObserverArgs::Context => (a0, a2.cast_const().cast::<u8>()),
        };
        // SAFETY: the observer's own live arguments, laid out as the locator verified.
        let seen = std::panic::catch_unwind(|| unsafe {
            observed_editor(
                found.observer_args,
                found.entity,
                found.handle,
                editor,
                holder,
            )
        })
        .ok()
        .flatten();
        if let Some((id, entity)) = seen {
            boxes().editor(id, entity);
        }
        // SAFETY: forwards the observer's own arguments, and a fourth register a
        // three-argument observer ignores.
        unsafe { (state.observer)(a0, a1, a2, a3) }
    }

    unsafe extern "C-unwind" fn render_detour(
        out: usize,
        pane: usize,
        channel: usize,
        extra: usize,
        window: usize,
        cx: usize,
    ) -> usize {
        let state = STATE.get().expect("set before the hook was installed");
        let was_in = IN_FIELD.replace(true);
        let was_field = FIELD_DRAWN.replace(false);
        let was_list = LIST_DRAWN.replace(false);
        // SAFETY: the client's own call, with the arguments it made it with.
        let ret = unsafe { (state.render)(out, pane, channel, extra, window, cx) };
        IN_FIELD.set(was_in);
        if FIELD_DRAWN.replace(was_field) && pane != 0 {
            // SAFETY: the pane owns its editor `Entity`, which opens with its id; it is live
            // until its render returned to this detour's caller.
            let entity = unsafe { ((pane + state.found.editor) as *const u64).read_unaligned() };
            boxes().drawn(entity, LIST_DRAWN.get());
        }
        LIST_DRAWN.set(was_list);
        ret
    }

    unsafe extern "C" fn div_id_detour(
        out: *mut u8,
        div: *mut u8,
        id: *const u8,
        len: usize,
    ) -> *mut u8 {
        let state = STATE.get().expect("set before the hook was installed");
        // SAFETY: forwards `Div::id`'s own arguments.
        let ret = unsafe { (state.div_id)(out, div, id, len) };
        if IN_FIELD.get() && !id.is_null() {
            // SAFETY: the id, `len` bytes.
            let id = unsafe { std::slice::from_raw_parts(id, len) };
            if id == b"composer-field" {
                FIELD_DRAWN.set(true);
            } else if id == b"autocomplete-listbox" {
                LIST_DRAWN.set(true);
            }
        }
        ret
    }

    /// Prepares the four detours (not active until the set is installed). `base` is the image
    /// base the locator's RVAs are relative to. On an error the set is left as it was found.
    /// `enter` switches CtrlEnterSend's swap on; `select` is ComposerSelect's setup when it is
    /// on.
    ///
    /// # Safety
    /// `found` is what the structural locators found in this image, `base` its load address;
    /// `select`'s addresses are the client's, as [`line_select::Live::new`] says.
    pub unsafe fn prepare(
        set: &mut HookSet,
        base: usize,
        found: &CtrlEnter,
        enter: bool,
        select: Option<line_select::Setup>,
    ) -> Result<(), HookError> {
        let before = set.len();
        let result = (|| {
            let at = |rva: usize| (base + rva) as *const ();
            // SAFETY: each target is the entry of its located function, and each detour has
            // that function's signature and passes on every argument.
            let dispatch =
                unsafe { set.add(at(found.dispatch), dispatch_detour as Dispatch as *const ()) }?;
            // SAFETY: as above.
            let observer =
                unsafe { set.add(at(found.observer), observer_detour as Observer as *const ()) }?;
            // SAFETY: as above.
            let render =
                unsafe { set.add(at(found.render), render_detour as Render as *const ()) }?;
            // SAFETY: as above.
            let div_id = unsafe { set.add(at(found.div_id), div_id_detour as DivId as *const ()) }?;
            // SAFETY: each original is its function's trampoline, with its signature.
            let state = unsafe {
                State {
                    found: *found,
                    enter,
                    // SAFETY: the caller's contract for `select`'s addresses.
                    select: select.map(|setup| line_select::Live::new(setup)),
                    dispatch: std::mem::transmute::<*const (), Dispatch>(dispatch.original()),
                    observer: std::mem::transmute::<*const (), Observer>(observer.original()),
                    render: std::mem::transmute::<*const (), Render>(render.original()),
                    div_id: std::mem::transmute::<*const (), DivId>(div_id.original()),
                }
            };
            let _ = STATE.set(state);
            Ok(())
        })();
        if result.is_err() {
            let _ = set.roll_back(before);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> KeyDown {
        KeyDown {
            tag: 7,
            key: 8,
            key_char: 32,
            control: 56,
            alt: 57,
            shift: 58,
            platform: 59,
            held: 64,
        }
    }

    /// A stand-in key-down: the tag, the key string at `key` and the modifier bytes.
    fn event(key: &'static str, control: u8, alt: u8, shift: u8) -> [u8; 0x100] {
        let l = layout();
        let mut e = [0u8; 0x100];
        e[..4].copy_from_slice(&l.tag.to_ne_bytes());
        e[l.key + 8..l.key + 16].copy_from_slice(&(key.as_ptr() as usize).to_ne_bytes());
        e[l.key + 16..l.key + 24].copy_from_slice(&key.len().to_ne_bytes());
        e[l.control] = control;
        e[l.alt] = alt;
        e[l.shift] = shift;
        e
    }

    fn swap(e: &[u8; 0x100]) -> Option<(usize, u8)> {
        // SAFETY: the stand-in is laid out as `layout` says and its key string is static.
        unsafe { enter_swap(e.as_ptr(), &layout()) }
    }

    #[test]
    fn a_bare_enter_becomes_shift_enter_and_ctrl_enter_becomes_enter() {
        let l = layout();
        assert_eq!(swap(&event("enter", 0, 0, 0)), Some((l.shift, 1)));
        assert_eq!(swap(&event("enter", 1, 0, 0)), Some((l.control, 0)));
    }

    #[test]
    fn other_keys_and_other_modifiers_are_left_alone() {
        assert_eq!(
            swap(&event("enter", 0, 0, 1)),
            None,
            "Shift+Enter stays a new line"
        );
        assert_eq!(swap(&event("enter", 1, 0, 1)), None);
        assert_eq!(swap(&event("enter", 0, 1, 0)), None);
        assert_eq!(swap(&event("enter", 1, 1, 0)), None);
        assert_eq!(swap(&event("a", 0, 0, 0)), None);
        assert_eq!(swap(&event("escape", 0, 0, 0)), None);
        let mut other = event("enter", 0, 0, 0);
        other[..4].copy_from_slice(&9u32.to_ne_bytes());
        assert_eq!(swap(&other), None, "another input event");
        // SAFETY: a null event is allowed.
        assert_eq!(unsafe { enter_swap(std::ptr::null(), &layout()) }, None);
    }

    #[test]
    fn only_a_message_box_without_suggestions_swaps() {
        let mut b = Boxes::new();
        let (message, search) = ([5, 1], [6, 1]);
        b.editor(message, 100);
        b.editor(search, 200);
        b.drawn(100, false);
        assert!(b.swaps(message));
        assert!(!b.swaps(search), "an editor no chat bar drew");
        assert!(!b.swaps([0, 0]), "nothing focused");
        assert!(!b.swaps([7, 1]), "an editor never seen");
        b.drawn(100, true);
        assert!(!b.swaps(message), "Enter accepts the suggestion");
        b.drawn(100, false);
        assert!(b.swaps(message), "the list closed");
    }

    fn select(e: &[u8; 0x100]) -> Option<crate::hooks::line_select::Dir> {
        // SAFETY: the stand-in is laid out as `layout` says and its key string is static.
        unsafe { select_key(e.as_ptr(), &layout()) }
            .filter(|(_, mode)| *mode == crate::hooks::line_select::Mode::Select)
            .map(|(dir, _)| dir)
    }

    #[test]
    fn ctrl_up_and_down_move_and_are_told_in_the_log() {
        use crate::hooks::line_select::{Dir, Mode};
        let e = event("up", 1, 0, 0);
        // SAFETY: as in `select`.
        let key = unsafe { read_key(e.as_ptr(), &layout()) }.unwrap();
        assert_eq!(key.selection_key(), Some((Dir::Up, Mode::Move)));
        assert_eq!(key.describe(), "ctrl+up");
        let e = event("down", 1, 0, 1);
        // SAFETY: as above.
        let key = unsafe { read_key(e.as_ptr(), &layout()) }.unwrap();
        assert_eq!(key.selection_key(), Some((Dir::Down, Mode::Select)));
        assert_eq!(key.describe(), "ctrl+shift+down");
        let mut other = event("up", 1, 0, 0);
        other[..4].copy_from_slice(&9u32.to_ne_bytes());
        // SAFETY: as above.
        assert_eq!(unsafe { read_key(other.as_ptr(), &layout()) }, None);
    }

    #[test]
    fn ctrl_shift_up_and_down_are_the_selection_keys() {
        use crate::hooks::line_select::Dir;
        assert_eq!(select(&event("up", 1, 0, 1)), Some(Dir::Up));
        assert_eq!(select(&event("down", 1, 0, 1)), Some(Dir::Down));
        assert_eq!(select(&event("up", 1, 0, 0)), None, "Ctrl+Up moves");
        assert_eq!(
            select(&event("up", 0, 0, 1)),
            None,
            "Shift+Up is the editor's"
        );
        assert_eq!(select(&event("down", 1, 1, 1)), None);
        assert_eq!(select(&event("left", 1, 0, 1)), None);
        let mut win = event("up", 1, 0, 1);
        win[layout().platform] = 1;
        assert_eq!(select(&win), None);
        // SAFETY: a null event is allowed.
        assert_eq!(unsafe { select_key(std::ptr::null(), &layout()) }, None);
    }

    #[test]
    fn any_focused_message_box_takes_the_selection_keys() {
        let mut b = Boxes::new();
        let (message, search) = ([5, 1], [6, 1]);
        b.editor(message, 100);
        b.editor(search, 200);
        b.drawn(100, true);
        assert_eq!(
            b.message_box(message),
            Some(100),
            "with a suggestion list too"
        );
        b.drawn(100, false);
        assert_eq!(b.message_box(message), Some(100));
        assert_eq!(b.message_box(search), None, "an editor no chat bar drew");
        assert_eq!(b.message_box([0, 0]), None);
    }

    #[test]
    fn a_reused_focus_slot_does_not_match_a_closed_editor() {
        let mut b = Boxes::new();
        b.editor([5, 1], 100);
        b.drawn(100, false);
        assert!(b.swaps([5, 1]));
        assert!(!b.swaps([5, 2]), "the slot's next version");
    }

    #[test]
    fn the_lists_stay_small() {
        let mut b = Boxes::new();
        for n in 0..(KEPT as u64 * 3) {
            b.editor([n as u32 + 1, 1], n);
            b.drawn(n, false);
        }
        assert_eq!(b.editors.len(), KEPT);
        assert_eq!(b.boxes.len(), KEPT);
    }

    #[test]
    fn the_observer_s_editor_is_read_from_its_captures_or_its_context() {
        // `RichTextState` with its focus id at 0x10; a `WeakEntity` opening with entity id 77.
        let mut state = [0u8; 0x40];
        state[0x10..0x14].copy_from_slice(&3u32.to_ne_bytes());
        state[0x14..0x18].copy_from_slice(&4u32.to_ne_bytes());
        let mut weak = [0u8; 0x10];
        weak[..8].copy_from_slice(&77u64.to_ne_bytes());
        // Captures: a `&WeakEntity` at 0x18.
        let mut captures = [0u8; 0x40];
        captures[0x18..0x20].copy_from_slice(&(weak.as_ptr() as usize).to_ne_bytes());
        // SAFETY: the stand-ins are laid out as the arguments say and outlive the calls.
        let seen = unsafe {
            observed_editor(
                ObserverArgs::Captures,
                0x18,
                0x10,
                state.as_ptr(),
                captures.as_ptr(),
            )
        };
        assert_eq!(seen, Some(([3, 4], 77)));
        // Context: the `WeakEntity` itself at 0x20.
        let mut context = [0u8; 0x40];
        context[0x20..0x28].copy_from_slice(&88u64.to_ne_bytes());
        // SAFETY: as above.
        let seen = unsafe {
            observed_editor(
                ObserverArgs::Context,
                0x20,
                0x10,
                state.as_ptr(),
                context.as_ptr(),
            )
        };
        assert_eq!(seen, Some(([3, 4], 88)));
        // SAFETY: null arguments are refused.
        assert_eq!(
            unsafe {
                observed_editor(
                    ObserverArgs::Context,
                    0,
                    0,
                    std::ptr::null(),
                    context.as_ptr(),
                )
            },
            None
        );
        // A null weak reference in the captures is refused.
        let empty = [0u8; 0x40];
        // SAFETY: as above.
        assert_eq!(
            unsafe {
                observed_editor(
                    ObserverArgs::Captures,
                    0x18,
                    0x10,
                    state.as_ptr(),
                    empty.as_ptr(),
                )
            },
            None
        );
    }
}
