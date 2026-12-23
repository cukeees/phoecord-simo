// SPDX-License-Identifier: GPL-3.0-or-later
// Behaviour from Vencord's AccountPanelServerProfile,
// Copyright (c) 2024 Vendicated and contributors.

//! AccountPanelServerProfile (P.69): a right press on the account panel's avatar and name opens
//! your own profile popout for the server that is open (the account profile on Home), and with
//! "prioritize server profile" a left press does too.
//!
//! **The press.** An empty `div` of PhoeCord's is pinned over the avatar and name, with one
//! mouse-down listener of its own. It does not block the pointer, so hover and clicks reach the
//! panel under it; only the press it takes is stopped from going further.
//!
//! **The account** is the one the panel shows. With several signed in (the account switcher,
//! each with its own connection) it is the known account id found in the panel view's state,
//! read at the press; where none or several are there, what [`Ask::own_user`] says.
//!
//! **The popout** is the client's own opener (`phoecord_sigs::locate::profile_popout`): the
//! window, the app and a block with the server, the user, the point and a weak handle of the
//! `Workspace`. The handle is found by the `Workspace`'s `TypeId` in the state of the views
//! rendering around it: GPUI's `Entity` and `WeakEntity` are the entity's id, the pointer to the
//! app's reference counts and the `TypeId`, so a weak handle is a copy of those with the weak
//! count raised.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Accessor, Block, Builders, Placement, holds_element};
use crate::hooks::guard::LogFn;
use crate::hooks::style::{Length, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// The overlay's element ID (element rules: `#phoecord-account-profile`).
const ID: &str = "phoecord-account-profile";

/// The avatar and name at the left of the account panel: its buttons start past this width.
const WIDTH: f32 = 180.0;
const HEIGHT: f32 = 50.0;
/// From the window's left and bottom edges: the panel's inset and a margin inside it.
const INSET: f32 = 12.0;

/// GPUI's `DispatchPhase::Bubble`.
pub(crate) const BUBBLE: u8 = 0;
/// In a `MouseDownEvent`: the position, two `f32`s.
const EVENT_POSITION: usize = 0x08;
/// In a `MouseDownEvent`: the button.
pub(crate) const EVENT_BUTTON: usize = 0x10;
pub(crate) const LEFT: u8 = 2;
const RIGHT: u8 = 3;

/// One listener: the box's data pointer, then its vtable.
pub(crate) const LISTENER: usize = 16;
/// An empty `Vec`: no capacity, a dangling pointer of the element's alignment, no length.
pub(crate) const EMPTY: [usize; 3] = [0, 8, 0];

/// How much of a view's state is searched for the handle, and of each box it points to.
pub(crate) const STATE_BYTES: usize = 0x2000;
pub(crate) const BOXED_BYTES: usize = 0x100;
/// The handle is looked for again every this many renders of a view.
const LOOK_EVERY: usize = 64;

/// `fn(&mut Window, &mut App, *const Args)`.
pub type Open = unsafe extern "C-unwind" fn(usize, usize, *const [u64; 8]);
/// `Hitbox::is_hovered(&Hitbox, &Window) -> bool`.
pub type Hovered = unsafe extern "C-unwind" fn(usize, usize) -> bool;

/// What the surface needs of the client.
#[derive(Clone, Copy)]
pub struct Client {
    pub open: Open,
    pub hovered: Hovered,
    /// A `Div`'s interactivity.
    pub interactivity: Accessor,
    /// The client's `__rust_alloc`.
    pub alloc: unsafe extern "C-unwind" fn(usize, usize) -> usize,
    /// `Interactivity` offset of the mouse-down listeners.
    pub listeners: usize,
    /// `App` offset of `propagate_event`.
    pub propagate_event: usize,
    /// The `Workspace`'s `TypeId`.
    pub workspace_type: [u8; 16],
}

/// [`Ask::own_user`].
pub type Choose = dyn Fn(Option<u64>, Option<u64>) -> Option<(u64, &'static str)> + Send + Sync;

/// What the surface asks PhoeCord.
pub struct Ask {
    pub enabled: Box<dyn Fn() -> bool + Send + Sync>,
    pub left_too: Box<dyn Fn() -> bool + Send + Sync>,
    /// Every account signed in this run.
    pub known_users: Box<dyn Fn() -> Vec<u64> + Send + Sync>,
    /// The account to take where the panel does not tell, for the open server and the server
    /// last open, and what decided it (for the log).
    pub own_user: Box<Choose>,
    pub open_server: Box<dyn Fn() -> Option<u64> + Send + Sync>,
}

/// A handle of the `Workspace`: its entity id and the app's reference counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handle {
    pub entity: u64,
    pub counts: usize,
}

struct Shared {
    client: Client,
    ask: Ask,
    handle: Mutex<Option<Handle>>,
    memory: Box<dyn Memory + Send + Sync>,
    /// The account panel's state at its latest render (0: not rendered).
    panel: AtomicUsize,
    /// The server last seen open at a render (0: none yet).
    last_server: AtomicU64,
    log: LogFn,
}

/// The listener carries no data, so what it needs is here: one surface per process.
static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Whether `address` could be a heap pointer.
pub(crate) fn pointer(address: usize) -> bool {
    address >= 0x10000 && address.is_multiple_of(8) && address < 1 << 47
}

/// The handle stored at `at`, if the words there are one of an entity of `kind`.
fn handle_at(mem: &dyn Memory, at: usize, kind: &[u8; 16]) -> Option<Handle> {
    let entity = mem.word(at)? as u64;
    let counts = mem.word(at.checked_add(8)?)?;
    let mut found = [0; 16];
    let same = mem.read(at.checked_add(16)?, &mut found) && found == *kind;
    // A live entity's id has a version; the counts are an `Arc`'s two, both at least one.
    let live = same
        && entity >> 32 != 0
        && pointer(counts)
        && mem.word(counts).is_some_and(|strong| strong > 0)
        && mem.word(counts + 8).is_some_and(|weak| weak > 0);
    live.then_some(Handle { entity, counts })
}

/// The words of the `len` bytes at `base`, up to the first that cannot be read.
pub(crate) fn words(mem: &dyn Memory, base: usize, len: usize) -> Vec<usize> {
    let mut found = Vec::new();
    let mut chunk = [0u8; 64];
    for at in (0..len).step_by(chunk.len()) {
        if !mem.read(base.wrapping_add(at), &mut chunk) {
            break;
        }
        found.extend(
            chunk
                .as_chunks::<8>()
                .0
                .iter()
                .map(|&word| u64::from_le_bytes(word) as usize),
        );
    }
    found
}

/// Looks for a handle of an entity of `kind` in the view state at `state`, then in what the
/// state points to.
pub fn find_handle(mem: &dyn Memory, state: usize, kind: &[u8; 16]) -> Option<Handle> {
    let low = u64::from_le_bytes(kind[..8].try_into().ok()?) as usize;
    let search = |base: usize, words: &[usize]| {
        words
            .iter()
            .enumerate()
            .skip(2)
            .filter(|&(_, &word)| word == low)
            .find_map(|(i, _)| handle_at(mem, base + (i - 2) * 8, kind))
    };
    let own = words(mem, state, STATE_BYTES);
    search(state, &own).or_else(|| {
        own.iter()
            .filter(|&&word| pointer(word))
            .find_map(|&at| search(at, &words(mem, at, BOXED_BYTES)))
    })
}

/// The one account of `known` whose id is in the view state at `state` or in what the state
/// points to; `None` when none or several are.
fn panel_user(mem: &dyn Memory, state: usize, known: &[u64]) -> Option<u64> {
    let own = words(mem, state, STATE_BYTES);
    let boxed = own
        .iter()
        .filter(|&&word| pointer(word))
        .flat_map(|&at| words(mem, at, BOXED_BYTES));
    let mut found = None;
    for word in own.iter().copied().chain(boxed) {
        let id = word as u64;
        if known.contains(&id) && found.replace(id).is_some_and(|other| other != id) {
            return None;
        }
    }
    found
}

/// The account whose popout to open, and what decided it: the panel at `panel` first.
fn shown_user(
    mem: &dyn Memory,
    panel: usize,
    ask: &Ask,
    server: Option<u64>,
    last: Option<u64>,
) -> Option<(u64, &'static str)> {
    let known = (ask.known_users)();
    if known.len() > 1
        && panel != 0
        && let Some(user) = panel_user(mem, panel, &known)
    {
        return Some((user, "the panel"));
    }
    (ask.own_user)(server, last)
}

/// Whether a press is one to open the popout for.
fn takes(button: u8, phase: u8, left_too: bool) -> bool {
    phase == BUBBLE && (button == RIGHT || (left_too && button == LEFT))
}

/// The opener's argument block: the server, the user, the point, then the weak handle.
fn arguments(
    server: Option<u64>,
    user: u64,
    (x, y): (f32, f32),
    handle: Handle,
    kind: &[u8; 16],
) -> [u64; 8] {
    let half = |at: usize| {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&kind[at..at + 8]);
        u64::from_le_bytes(bytes)
    };
    [
        u64::from(server.is_some()),
        server.unwrap_or(0),
        user,
        u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32,
        handle.entity,
        handle.counts as u64,
        half(0),
        half(8),
    ]
}

/// # Safety
/// The client calls this through [`VTABLE`] only, with its own arguments to a mouse-down
/// listener, on its UI thread.
unsafe extern "C-unwind" fn on_press(
    _data: usize,
    event: usize,
    phase: u8,
    hitbox: usize,
    window: usize,
    app: usize,
) {
    // Nothing may unwind into the client's event dispatch.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(shared) = SHARED.get() {
            // SAFETY: forwarded from the client's call.
            unsafe { press(shared, event, phase, hitbox, window, app) };
        }
    }));
}

/// # Safety
/// As [`on_press`].
unsafe fn press(
    shared: &Shared,
    event: usize,
    phase: u8,
    hitbox: usize,
    window: usize,
    app: usize,
) {
    if !pointer(event) || !(shared.ask.enabled)() {
        return;
    }
    // SAFETY: `event` is the client's `&MouseDownEvent`.
    let (button, position) = unsafe {
        let base = event as *const u8;
        (
            base.add(EVENT_BUTTON).read(),
            base.add(EVENT_POSITION)
                .cast::<(f32, f32)>()
                .read_unaligned(),
        )
    };
    let left_too = button == LEFT && (shared.ask.left_too)();
    if !takes(button, phase, left_too) {
        return;
    }
    // SAFETY: the client's own function, on the listener's own hitbox and window.
    if !unsafe { (shared.client.hovered)(hitbox, window) } {
        return;
    }
    let server = (shared.ask.open_server)();
    // A left press keeps the client's own popout where there is no server to show.
    if button == LEFT && server.is_none() {
        return;
    }
    let panel = shared.panel.load(Ordering::Acquire);
    let (Some((user, source)), Some(handle)) = (
        shown_user(
            shared.memory.as_ref(),
            panel,
            &shared.ask,
            server,
            Some(shared.last_server.load(Ordering::Relaxed)).filter(|&id| id != 0),
        ),
        *shared.handle.lock().unwrap_or_else(PoisonError::into_inner),
    ) else {
        (shared.log)("account panel profile: the user or the workspace is not known yet");
        return;
    };
    (shared.log)(&format!(
        "account panel profile: account from {source} ({} known)",
        (shared.ask.known_users)().len()
    ));
    let args = arguments(
        server,
        user,
        position,
        handle,
        &shared.client.workspace_type,
    );
    // SAFETY: `handle.counts` is the live `Arc` of the app's entity counts, which the app holds
    // as long as it runs; the weak count raised here is the handle's, which the opener takes
    // and the client drops. `propagate_event` is a `bool` of `App`. The opener gets the
    // listener's own window and app and a block of its layout.
    unsafe {
        AtomicUsize::from_ptr((handle.counts + 8) as *mut usize).fetch_add(1, Ordering::Relaxed);
        ((app + shared.client.propagate_event) as *mut u8).write(0);
        (shared.client.open)(window, app, &args);
    }
}

pub(crate) type Listener = unsafe extern "C-unwind" fn(usize, usize, u8, usize, usize, usize);

/// A Rust `dyn Fn` vtable of a closure with nothing in it: the client frees nothing.
#[repr(C)]
pub(crate) struct VTable {
    pub(crate) drop_in_place: usize,
    pub(crate) size: usize,
    pub(crate) align: usize,
    pub(crate) call_once: Listener,
    pub(crate) call_mut: Listener,
    pub(crate) call: Listener,
}

static VTABLE: VTable = VTable {
    drop_in_place: 0,
    size: 0,
    align: 1,
    call_once: on_press,
    call_mut: on_press,
    call: on_press,
};

/// Gives the `Div` at `div` the press listener; `false`, leaving it as it was, when it has one
/// already or the client has no memory.
///
/// # Safety
/// `client`'s functions must be the client's own and `div` a `Div` `div()` has just made.
unsafe fn listen(client: &Client, div: usize) -> bool {
    // SAFETY: the caller's contract. The list is inside the interactivity; an empty one owns
    // nothing, and the buffer is the client's allocation of one listener, which it frees.
    unsafe {
        let list = ((client.interactivity)(div) + client.listeners) as *mut [usize; 3];
        if list.read() != EMPTY {
            return false;
        }
        let buffer = (client.alloc)(LISTENER, 8) as *mut [usize; 2];
        if buffer.is_null() {
            return false;
        }
        buffer.write([1, (&raw const VTABLE) as usize]);
        list.write([1, buffer as usize, 1]);
    }
    true
}

/// The hook of one view: every view looks for the workspace, the account panel also gets the
/// overlay.
pub struct Hook<M> {
    memory: M,
    builders: Builders,
    view: View,
    shared: Arc<Shared>,
    renders: AtomicU64,
    off: AtomicBool,
}

/// The surface's two hooks, on `DiscordApp` and on `PanelView`.
///
/// # Safety
/// `client` and `builders` must be the client's own, and the hooks registered only on the views
/// they are made for, in that client.
pub unsafe fn hooks<M: Memory + Clone + Send + Sync + 'static>(
    memory: M,
    builders: Builders,
    client: Client,
    ask: Ask,
    log: LogFn,
) -> Option<[(View, Hook<M>); 2]> {
    let shared = Arc::new(Shared {
        client,
        ask,
        handle: Mutex::new(None),
        memory: Box::new(memory.clone()),
        panel: AtomicUsize::new(0),
        last_server: AtomicU64::new(0),
        log,
    });
    SHARED.set(shared.clone()).ok()?;
    Some([View::App, View::AccountPanel].map(|view| {
        let hook = Hook {
            memory: memory.clone(),
            builders,
            view,
            shared: shared.clone(),
            renders: AtomicU64::new(0),
            off: AtomicBool::new(false),
        };
        (view, hook)
    }))
}

impl<M: Memory + Send + Sync + 'static> Hook<M> {
    fn look(&self, state: usize) {
        let render = self.renders.fetch_add(1, Ordering::Relaxed);
        if !render.is_multiple_of(LOOK_EVERY as u64) {
            return;
        }
        let Some(found) = find_handle(&self.memory, state, &self.shared.client.workspace_type)
        else {
            return;
        };
        let mut handle = self
            .shared
            .handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if handle.replace(found).is_none() {
            (self.shared.log)("account panel profile: the workspace is found");
        }
    }

    fn pin(&self, out: usize) {
        if !holds_element(&self.memory, out) {
            return;
        }
        let style = Style {
            width: Some(Length::Px(WIDTH)),
            height: Some(Length::Px(HEIGHT)),
            ..Style::default()
        };
        let block = Block {
            style,
            ..Block::default()
        };
        let mut listening = false;
        // SAFETY: `hooks`' contract: this runs right after `PanelView`'s render on the UI
        // thread; the listener is written into the `div` just made, and the element is appended
        // once.
        let pinned = unsafe {
            let client = &self.shared.client;
            match self
                .builders
                .block_with(&block, |div| listening = listen(client, div))
            {
                Ok(built) if built.styled && listening => self.builders.overlay_named(
                    &self.memory,
                    out,
                    &[built.element],
                    Placement {
                        top: INSET,
                        right: INSET,
                        from_bottom: true,
                        from_left: true,
                    },
                    ID,
                ),
                Ok(_) => Ok(false),
                Err(e) => Err(e),
            }
        };
        if !matches!(pinned, Ok(true)) && !self.off.swap(true, Ordering::AcqRel) {
            (self.shared.log)("account panel profile: off (the press area cannot be pinned)");
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for Hook<M> {
    fn after(&self, call: &RenderCall) {
        if self.off.load(Ordering::Acquire) || !(self.shared.ask.enabled)() {
            return;
        }
        self.look(call.state);
        if let Some(server) = (self.shared.ask.open_server)() {
            self.shared.last_server.store(server, Ordering::Relaxed);
        }
        if self.view == View::AccountPanel {
            self.shared.panel.store(call.state, Ordering::Release);
            self.pin(call.out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIND: [u8; 16] = *b"workspace-typeid";

    /// Reads the test's own memory, inside the given ranges only.
    struct Ranges(Vec<(usize, usize)>);

    impl Memory for Ranges {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let inside = self
                .0
                .iter()
                .any(|&(start, len)| addr >= start && addr + buf.len() <= start + len);
            if inside {
                // SAFETY: inside a live buffer of the test's.
                unsafe {
                    std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len());
                }
            }
            inside
        }
    }

    fn range(words: &[usize]) -> (usize, usize) {
        (words.as_ptr() as usize, size_of_val(words))
    }

    fn stored(counts: &[usize]) -> [usize; 4] {
        let half = |at: usize| usize::from_le_bytes(KIND[at..at + 8].try_into().unwrap());
        [1 << 32 | 7, counts.as_ptr() as usize, half(0), half(8)]
    }

    #[test]
    fn the_handle_is_found_in_the_state_or_in_a_box_it_points_to() {
        let counts = vec![1usize, 2];
        let mut inline = vec![0usize; 64];
        inline[9..13].copy_from_slice(&stored(&counts));
        let mem = Ranges(vec![range(&inline), range(&counts)]);
        let expected = Some(Handle {
            entity: 1 << 32 | 7,
            counts: counts.as_ptr() as usize,
        });
        assert_eq!(find_handle(&mem, range(&inline).0, &KIND), expected);

        let mut boxed = vec![0usize; 16];
        boxed[2..6].copy_from_slice(&stored(&counts));
        let mut state = vec![0usize; 8];
        state[3] = boxed.as_ptr() as usize;
        let mem = Ranges(vec![range(&state), range(&boxed), range(&counts)]);
        assert_eq!(find_handle(&mem, range(&state).0, &KIND), expected);
    }

    #[test]
    fn a_dead_or_foreign_entity_is_no_handle() {
        let counts = vec![1usize, 0];
        let mut state = vec![0usize; 16];
        state[..4].copy_from_slice(&stored(&counts));
        let mem = Ranges(vec![range(&state), range(&counts)]);
        assert_eq!(find_handle(&mem, range(&state).0, &KIND), None);
        assert_eq!(
            find_handle(&mem, range(&state).0, b"another-type-id!"),
            None
        );
    }

    const FIRST: u64 = 100_000_000_000_000_001;
    const SECOND: u64 = 100_000_000_000_000_002;

    /// Two accounts known, the fallback the second (the newest `READY`'s).
    fn ask(known: &'static [u64]) -> Ask {
        Ask {
            enabled: Box::new(|| true),
            left_too: Box::new(|| false),
            known_users: Box::new(|| known.to_vec()),
            own_user: Box::new(|_, _| Some((SECOND, "fallback"))),
            open_server: Box::new(|| None),
        }
    }

    fn shown(
        state: &[usize],
        boxed: &[usize],
        known: &'static [u64],
    ) -> Option<(u64, &'static str)> {
        let mem = Ranges(vec![range(state), range(boxed)]);
        shown_user(&mem, range(state).0, &ask(known), Some(5), None)
    }

    #[test]
    fn the_account_is_the_one_known_id_in_the_panels_state() {
        let none = vec![0usize; 16];
        let mut state = vec![0usize; 16];
        state[5] = FIRST as usize;
        // Twice the same id is still one account.
        state[9] = FIRST as usize;
        assert_eq!(
            shown(&state, &none, &[FIRST, SECOND]),
            Some((FIRST, "the panel"))
        );

        let mut boxed = vec![0usize; 16];
        boxed[3] = FIRST as usize;
        let mut state = vec![0usize; 16];
        state[2] = boxed.as_ptr() as usize;
        assert_eq!(
            shown(&state, &boxed, &[FIRST, SECOND]),
            Some((FIRST, "the panel"))
        );
    }

    #[test]
    fn two_known_ids_or_none_leave_the_fallback() {
        let none = vec![0usize; 16];
        let mut state = vec![0usize; 16];
        assert_eq!(
            shown(&state, &none, &[FIRST, SECOND]),
            Some((SECOND, "fallback"))
        );
        state[1] = FIRST as usize;
        state[2] = SECOND as usize;
        assert_eq!(
            shown(&state, &none, &[FIRST, SECOND]),
            Some((SECOND, "fallback"))
        );
    }

    #[test]
    fn one_account_or_an_unrendered_panel_is_as_before() {
        let none = vec![0usize; 16];
        let mut state = vec![0usize; 16];
        state[5] = FIRST as usize;
        assert_eq!(shown(&state, &none, &[FIRST]), Some((SECOND, "fallback")));
        assert_eq!(
            shown_user(&Ranges(Vec::new()), 0, &ask(&[FIRST, SECOND]), None, None),
            Some((SECOND, "fallback"))
        );
    }

    #[test]
    fn a_switch_between_two_presses_is_followed() {
        let counts = vec![0usize; 1];
        let mut state = vec![0usize; 16];
        state[5] = FIRST as usize;
        assert_eq!(
            shown(&state, &counts, &[FIRST, SECOND]),
            Some((FIRST, "the panel"))
        );
        state[5] = SECOND as usize;
        assert_eq!(
            shown(&state, &counts, &[FIRST, SECOND]),
            Some((SECOND, "the panel"))
        );
    }

    #[test]
    fn right_presses_open_and_left_ones_only_when_asked() {
        assert!(takes(RIGHT, BUBBLE, false));
        assert!(!takes(LEFT, BUBBLE, false));
        assert!(takes(LEFT, BUBBLE, true));
        assert!(!takes(RIGHT, 1, false));
        assert!(!takes(4, BUBBLE, true));
    }

    #[test]
    fn the_arguments_are_the_server_the_user_the_point_and_the_handle() {
        let handle = Handle {
            entity: 9,
            counts: 0x1000,
        };
        let args = arguments(Some(5), 6, (1.0, 2.0), handle, &KIND);
        assert_eq!(args[..3], [1, 5, 6]);
        assert_eq!(
            args[3],
            u64::from(1.0f32.to_bits()) | u64::from(2.0f32.to_bits()) << 32
        );
        assert_eq!(args[4..6], [9, 0x1000]);
        assert_eq!(args[6].to_le_bytes(), KIND[..8]);
        assert_eq!(args[7].to_le_bytes(), KIND[8..]);
        assert_eq!(arguments(None, 6, (0.0, 0.0), handle, &KIND)[..2], [0, 0]);
    }
}
