//! BetterRoleContext's entries in the client's own role menus.
//!
//! Phoenix has two: the right click on a role pill of a profile ("Copy Role ID" alone), and on a
//! role mention in the chat ("Mention", "Open in Server Settings", "Copy Role ID"). Both hand the
//! menu a `Vec` of the records the other context menus have (`ui::context_menu`), so the added
//! entries are real ones: copies of the menu's last entry with PhoeCord's label, icon and click.
//!
//! * **Pill:** one function builds "Copy Role ID" from the role's id, and one opens the menu with
//!   the finished `Vec`. The first detour keeps the id, the second adds the entries.
//! * **Mention:** one function returns the finished `Vec`, and has both ids.
//!
//! An entry's click is a closure of PhoeCord's with the entry, the server and the role in it.
//! "Edit Role" runs the client's own click of "Open in Server Settings"; the mention's menu has
//! that entry already and gets no second one. That click is made for the client's `Workspace`
//! view, and a click in a profile comes with the profile, so it is run in an update of the
//! workspace, found by its type in the app's entity map. "View Role Icon" opens the client's own
//! picture viewer ([`crate::hooks::avatar_viewer::show`]), or a window where that is not
//! possible. The role's colour and picture, and whether you may
//! manage roles, come from the names model ([`phoecord_plugins::names::Names::role`]); a role it
//! does not know gets no entry.
//!
//! Windows x64, Discord 2.0.x. The functions come from `phoecord_sigs::locate::role_menu`; a
//! build where they are not found keeps its own menus.

#![cfg_attr(not(all(windows, target_arch = "x86_64")), allow(dead_code))]

use crate::ui::context_menu::{RecordShape, inline_id, known_label_form, write_icon};
use phoecord_plugins::better_role_context::{self as plugin, Entry};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// The plugin's table in `config.toml`.
pub const ID: &str = plugin::PLUGIN_ID;

/// The first word of a record that is a plain entry.
const ACTION: usize = 2;
/// What a record shows before its label: a tag, then for a plain icon the icon's id.
const LEADING: usize = 0x20;
const LEADING_NONE: usize = usize::MAX - 1;
const LEADING_ICON: usize = 5;
/// More entries than a role's menu ever has: a wrong reading.
const MANY: usize = 32;
/// The most clicks kept (one for each entry of each role whose menu was opened).
const CLICKS: usize = 4096;
/// A reference count the client never brings down to nothing.
const PINNED: u64 = 1 << 40;

/// The records of the role menus. Their labels are compact strings, written whole.
fn shape(size: usize) -> RecordShape {
    RecordShape {
        static_label: true,
        ..RecordShape::ITEM.sized(size)
    }
}

fn word(record: &[u8], at: usize) -> Option<usize> {
    let bytes = record.get(at..at.checked_add(8)?)?;
    Some(usize::from_le_bytes(bytes.try_into().ok()?))
}

/// What an added entry shows and runs.
struct Added {
    label: &'static str,
    icon: u16,
    /// Its click: the `RcBox` and the vtable.
    click: (usize, usize),
    /// Its element id.
    id: &'static str,
}

/// The record of `added`, made from `template`, an entry of the same menu; `None` when that one
/// is not a plain entry in the form this was written for. `field` is where a record without a
/// leading icon keeps its icon.
fn record(template: &[u8], field: usize, added: &Added) -> Option<Vec<u8>> {
    let shape = shape(template.len());
    let (rc, vtable) = shape.handler?;
    let plain = word(template, 0)? == ACTION
        && word(template, rc)? != 0
        && word(template, vtable)? != 0
        && known_label_form(&shape, template);
    if !plain {
        return None;
    }
    // Anything else before the label could own memory a copy must not free again.
    let icon = match word(template, LEADING)? {
        LEADING_ICON => LEADING + 8,
        LEADING_NONE => field,
        _ => return None,
    };
    let mut record = shape.build(
        template,
        added.click,
        added.label.as_ptr() as usize,
        added.label.len(),
        &inline_id(added.id)?,
    );
    write_icon(&mut record, icon, added.icon).then_some(record)
}

/// Moves the menu's `Vec` of records at `items` (capacity, pointer, length) to a new buffer with
/// `before` in front of its last record and `after` behind it. `false`, and nothing changed, when
/// the allocator refused.
///
/// # Safety
/// `items` must be a live, non-empty `Vec` of records of `size` bytes owned by the client code
/// the hook runs in, every added record of that size, and `alloc` / `dealloc` its allocator.
unsafe fn insert(
    (alloc, dealloc): (usize, usize),
    items: *mut usize,
    size: usize,
    before: &[Vec<u8>],
    after: &[Vec<u8>],
) -> bool {
    const ALIGN: usize = 8;
    // SAFETY: the caller guarantees the `Vec`. The new buffer is filled before the `Vec` points at
    // it, and the old one, whose records were moved, is freed with its own size.
    unsafe {
        let alloc: unsafe extern "C" fn(usize, usize) -> *mut u8 = std::mem::transmute(alloc);
        let dealloc: unsafe extern "C" fn(*mut u8, usize, usize) = std::mem::transmute(dealloc);
        let (cap, old, len) = (
            items.read(),
            items.add(1).read() as *mut u8,
            items.add(2).read(),
        );
        let total = len + before.len() + after.len();
        let buffer = alloc(total * size, ALIGN);
        if buffer.is_null() {
            return false;
        }
        let head = (len - 1) * size;
        std::ptr::copy_nonoverlapping(old, buffer, head);
        let mut at = buffer.add(head);
        for record in before {
            std::ptr::copy_nonoverlapping(record.as_ptr(), at, size);
            at = at.add(size);
        }
        std::ptr::copy_nonoverlapping(old.add(head), at, size);
        for record in after {
            at = at.add(size);
            std::ptr::copy_nonoverlapping(record.as_ptr(), at, size);
        }
        items.write(total);
        items.add(1).write(buffer as usize);
        items.add(2).write(total);
        if cap > 0 {
            dealloc(old, cap * size, ALIGN);
        }
    }
    true
}

/// The last record of the `Vec` at `items`; `None` for no `Vec` (its capacity is none) or an empty
/// one.
///
/// # Safety
/// `items` must be a live `Vec` of records of `size` bytes, or the client's `None` for one.
unsafe fn last<'a>(items: *const usize, size: usize) -> Option<&'a [u8]> {
    // SAFETY: the caller guarantees the three words, and `len` records behind the pointer.
    unsafe {
        let (cap, at, len) = (items.read(), items.add(1).read(), items.add(2).read());
        if cap > isize::MAX as usize || at == 0 || len == 0 || len > MANY {
            return None;
        }
        let last = (at + (len - 1) * size) as *const u8;
        Some(std::slice::from_raw_parts(last, size))
    }
}

/// The clicks made so far, each a pinned `RcBox` of an entry, a server and a role.
static MADE: Mutex<Option<HashMap<[u64; 3], usize>>> = Mutex::new(None);

/// The `RcBox` for a click on `entry` of `role` in `guild`.
fn click_of(entry: Entry, guild: u64, role: u64) -> Option<usize> {
    let index = Entry::ALL.iter().position(|known| *known == entry)? as u64;
    let value = [index, guild, role];
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    let made = made.get_or_insert_with(HashMap::new);
    if let Some(&known) = made.get(&value) {
        return Some(known);
    }
    if made.len() >= CLICKS {
        return None;
    }
    let pinned = Box::leak(Box::new([PINNED, PINNED, index, guild, role]));
    let at = pinned.as_ptr() as usize;
    made.insert(value, at);
    Some(at)
}

/// The entry, server and role of a click's `value`.
fn clicked(value: [u64; 3]) -> Option<(Entry, u64, u64)> {
    let entry = *Entry::ALL.get(usize::try_from(value[0]).ok()?)?;
    Some((entry, value[1], value[2]))
}

/// The element id of `entry` in a menu.
fn element_id(entry: Entry) -> &'static str {
    match entry {
        Entry::EditRole => "phoecord-edit",
        Entry::CopyColor => "phoecord-color",
        Entry::ViewIcon => "phoecord-icon",
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{Parts, Workspace, prepare};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{Added, ID, click_of, clicked, element_id, insert, last, record};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::element::intern;
    use crate::hooks::guard::{Breaker, LogFn};
    use phoecord_plugins::better_role_context::{
        Entry, KEY_FORMAT, SIDE, color_text, entries, format_of, icon_url, window,
    };
    use phoecord_plugins::names::shared_names;
    use phoecord_transport::modal::ModalSink;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    /// `copy_id(out, role) -> out`.
    type CopyIdFn = unsafe extern "C-unwind" fn(usize, u64) -> usize;
    /// `open(window, id, x, y, items, cx)`.
    type OpenFn = unsafe extern "C-unwind" fn(usize, usize, f32, f32, *mut usize, usize);
    /// `mention(out, flag, guild, role, _, _, _) -> out`.
    type MentionFn =
        unsafe extern "C-unwind" fn(*mut usize, usize, u64, u64, usize, usize, usize) -> *mut usize;
    /// A click: `Fn(&ClickEvent, &mut Window, &mut App)` with its value first.
    type ClickFn = unsafe extern "C-unwind" fn(*const u64, usize, usize, usize);

    /// The type name the client passes with its workspace (only used in its messages).
    const WORKSPACE: &[u8] = b"discord_desktop_workspace::workspace::Workspace";

    /// The client's workspace view, as addresses in this process.
    pub struct Workspace {
        /// `App::update_entity`.
        pub update: usize,
        /// Where the image has the workspace's `TypeId`.
        pub type_id: usize,
    }

    /// The client's functions, as addresses in this process, and how its records look.
    pub struct Parts {
        pub copy_id: usize,
        pub open: usize,
        pub mention: usize,
        /// The vtable of the click that opens a role in the server's settings.
        pub settings: usize,
        /// What that click is made for; `None`: "Edit Role" is not offered.
        pub workspace: Option<Workspace>,
        /// The client's `__rust_alloc` and `__rust_dealloc`.
        pub allocator: (usize, usize),
        /// A record's size and where it keeps its icon.
        pub size: usize,
        pub icon_field: usize,
        /// The id of the client's icon of a name, or its "no icon".
        pub icon: Box<dyn Fn(&str) -> u16 + Send + Sync>,
    }

    struct State {
        parts: Parts,
        vtable: usize,
        log: LogFn,
        breaker: Breaker,
        logged: AtomicBool,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static COPY_ID: AtomicUsize = AtomicUsize::new(0);
    static OPEN: AtomicUsize = AtomicUsize::new(0);
    static MENTION: AtomicUsize = AtomicUsize::new(0);
    /// The role of the pill whose menu is being built.
    static PILL: AtomicU64 = AtomicU64::new(0);

    /// `update(app, entity, type name, its length, f, f's vtable)`: `App::update_entity`, which
    /// calls `f` with the entity's state.
    type UpdateFn =
        unsafe extern "C-unwind" fn(usize, *const [usize; 4], usize, usize, *const Opening, usize);

    /// A role whose settings the client's workspace is to open.
    struct Opening {
        /// The server and the role: the value of the client's own click.
        ids: [u64; 2],
        click: ClickFn,
        window: usize,
        /// The workspace's `Entity`: its id, the app's reference counts, its type.
        entity: [usize; 4],
    }

    /// The vtable of [`Opening`] as an `FnMut(&mut dyn Any, &mut App)`: nothing to drop, size,
    /// alignment, then the function for both ways to call it.
    static OPENING: [AtomicUsize; 5] = [const { AtomicUsize::new(0) }; 5];

    /// The closure [`UpdateFn`] calls: the client's click, with the workspace and its context.
    unsafe extern "C-unwind" fn opening(
        this: *const Opening,
        workspace: usize,
        _any: usize,
        app: usize,
    ) {
        // SAFETY: `update` passes on the `Opening` that `edit_role` holds, the state of the entity
        // it was asked for, whose type `edit_role` checked, and the app. The context is the app
        // and the entity's weak handle, borrowed: the client only reads it and clones from it.
        unsafe {
            let this = &*this;
            let [id, counts, t0, t1] = this.entity;
            let cx = [app, id, counts, t0, t1];
            (this.click)(
                this.ids.as_ptr(),
                workspace,
                this.window,
                cx.as_ptr() as usize,
            );
        }
    }

    /// Opens the settings of `role` as the client's own "Open in Server Settings" does: in an
    /// update of its workspace, which that click is made for. An error, and nothing opened, when
    /// the app has no single workspace or it is being updated.
    ///
    /// # Safety
    /// On the UI thread in a click: `window` and `cx` are its `&mut Window` and `&mut Context`.
    unsafe fn edit_role(
        state: &State,
        guild: u64,
        role: u64,
        window: usize,
        cx: usize,
    ) -> Result<(), &'static str> {
        use crate::hooks::abi::Memory;
        use crate::hooks::input_handler::{entities_of, image_range};
        let mem = crate::hooks::ProcessMemory;
        let workspace = state
            .parts
            .workspace
            .as_ref()
            .ok_or("no workspace on this build")?;
        // A context is the app and the weak handle of its entity: the id, then the counts.
        let (Some(app), Some(counts)) = (mem.word(cx), mem.word(cx + 0x10)) else {
            return Err("the click has no context");
        };
        let mut kind = [0u8; 16];
        if !mem.read(workspace.type_id, &mut kind) {
            return Err("the workspace's type cannot be read");
        }
        let image = image_range().ok_or("no image")?;
        let id = match entities_of(&mem, &image, app, &kind)[..] {
            [id] => id,
            [] => return Err("no workspace that can be used now"),
            _ => return Err("several workspaces"),
        };
        let word = |at: usize| usize::from_ne_bytes(kind[at..at + 8].try_into().unwrap());
        // SAFETY: the locator matched the click's vtable, whose third way to call it takes the
        // value by reference, and `update` by how the client calls it with a workspace. `id` is a
        // live entity of that type in this app, and `opening` outlives the call.
        unsafe {
            let click: ClickFn =
                std::mem::transmute((state.parts.settings as *const usize).add(5).read());
            let update: UpdateFn = std::mem::transmute(workspace.update);
            let opening = Opening {
                ids: [guild, role],
                click,
                window,
                entity: [id, counts, word(0), word(8)],
            };
            update(
                app,
                &raw const opening.entity,
                WORKSPACE.as_ptr() as usize,
                WORKSPACE.len(),
                &raw const opening,
                OPENING.as_ptr() as usize,
            );
        }
        Ok(())
    }

    /// Prepares the three detours; the caller installs the set.
    ///
    /// # Safety
    /// `parts` must be the functions and the vtable `phoecord_sigs::locate::role_menu` found, the
    /// client's allocator, and the size and icon field of this build's menu records.
    pub unsafe fn prepare(set: &mut HookSet, parts: Parts, log: LogFn) -> Result<(), HookError> {
        let vtable: &'static [usize; 6] = Box::leak(Box::new([
            keep as *const () as usize,
            size_of::<[u64; 3]>(),
            align_of::<u64>(),
            click as *const () as usize,
            click as *const () as usize,
            click as *const () as usize,
        ]));
        let at = (parts.copy_id, parts.open, parts.mention);
        let ways = [
            0,
            size_of::<Opening>(),
            align_of::<Opening>(),
            opening as *const () as usize,
            opening as *const () as usize,
        ];
        for (slot, word) in OPENING.iter().zip(ways) {
            slot.store(word, Ordering::Release);
        }
        let state = State {
            parts,
            vtable: vtable.as_ptr() as usize,
            log,
            breaker: Breaker::new(ID),
            logged: AtomicBool::new(false),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("already prepared".into()));
        }
        // SAFETY: forwarded from the caller's contract; each detour has the signature of the
        // function it covers and passes every argument on.
        unsafe {
            let hook = set.add(at.0 as *const (), copy_id as CopyIdFn as *const ())?;
            COPY_ID.store(hook.original() as usize, Ordering::Release);
            let hook = set.add(at.1 as *const (), open as OpenFn as *const ())?;
            OPEN.store(hook.original() as usize, Ordering::Release);
            let hook = set.add(at.2 as *const (), mention as MentionFn as *const ())?;
            MENTION.store(hook.original() as usize, Ordering::Release);
        }
        Ok(())
    }

    /// The accounts on screen among the signed-in ones: the account panel's, which
    /// [`crate::hooks::shown_account`] says also in this process.
    fn on_screen(known: &std::collections::BTreeSet<u64>) -> Vec<u64> {
        phoecord_transport::on_screen::shown(known, None)
    }

    /// Adds the entries for `role` to the finished menu at `items`. `editable`: the menu has no
    /// entry that opens the role's settings.
    ///
    /// # Safety
    /// `items` must be the `Vec` of records a client's role menu is about to show, or its `None`.
    unsafe fn extend(state: &State, items: *mut usize, role: u64, editable: bool) {
        let parts = &state.parts;
        // The plugin can be switched off while the client runs.
        let Some(engine) = crate::start::engine().filter(|e| e.cfg().is_enabled(ID)) else {
            return;
        };
        let Some(facts) = shared_names().role(role, on_screen) else {
            return;
        };
        // SAFETY: forwarded from the caller's contract.
        let Some(template) = (unsafe { last(items, parts.size) }) else {
            return;
        };
        let made = |entries: Vec<Entry>| -> Option<Vec<Vec<u8>>> {
            entries
                .into_iter()
                .map(|entry| {
                    let added = Added {
                        label: intern(&engine.plugin_text(ID, entry.label()))?,
                        icon: (parts.icon)(entry.icon()),
                        click: (click_of(entry, facts.guild, role)?, state.vtable),
                        id: element_id(entry),
                    };
                    record(template, parts.icon_field, &added)
                })
                .collect()
        };
        let (before, after) = entries(&facts, editable);
        let (Some(before), Some(after)) = (made(before), made(after)) else {
            if !state.logged.swap(true, Ordering::Relaxed) {
                (state.log)(&format!("{ID}: a role menu's entry is in no known form"));
            }
            return;
        };
        let count = before.len() + after.len();
        if count == 0 {
            return;
        }
        // SAFETY: forwarded from the caller's contract; `last` found a record, and every added
        // one is a copy of it.
        let put = unsafe { insert(parts.allocator, items, parts.size, &before, &after) };
        if put && !state.logged.swap(true, Ordering::Relaxed) {
            (state.log)(&format!("{ID}: {count} entries added to a role's menu"));
        }
    }

    unsafe extern "C-unwind" fn copy_id(out: usize, role: u64) -> usize {
        PILL.store(role, Ordering::Release);
        // SAFETY: stored by `prepare` before the hook was installed; Phoenix's own arguments.
        unsafe {
            let original: CopyIdFn = std::mem::transmute(COPY_ID.load(Ordering::Acquire));
            original(out, role)
        }
    }

    unsafe extern "C-unwind" fn open(
        window: usize,
        id: usize,
        x: f32,
        y: f32,
        items: *mut usize,
        cx: usize,
    ) {
        let role = PILL.swap(0, Ordering::AcqRel);
        if let Some(state) = STATE.get().filter(|_| role != 0) {
            state.breaker.guard(
                &state.log,
                || (),
                // SAFETY: `items` is the finished `Vec` the menu takes over from here.
                || unsafe { extend(state, items, role, state.parts.workspace.is_some()) },
            );
        }
        // SAFETY: stored by `prepare` before the hook was installed; Phoenix's own arguments.
        unsafe {
            let original: OpenFn = std::mem::transmute(OPEN.load(Ordering::Acquire));
            original(window, id, x, y, items, cx);
        }
    }

    unsafe extern "C-unwind" fn mention(
        out: *mut usize,
        flag: usize,
        guild: u64,
        role: u64,
        a4: usize,
        a5: usize,
        a6: usize,
    ) -> *mut usize {
        // SAFETY: stored by `prepare` before the hook was installed; Phoenix's own arguments.
        let made = unsafe {
            let original: MentionFn = std::mem::transmute(MENTION.load(Ordering::Acquire));
            original(out, flag, guild, role, a4, a5, a6)
        };
        if let Some(state) = STATE.get() {
            state.breaker.guard(
                &state.log,
                || (),
                // SAFETY: `made` is the `Vec` the original just built, or its `None`.
                || unsafe { extend(state, made, role, false) },
            );
        }
        made
    }

    /// Drop of a click's value: nothing to free (it is pinned).
    extern "C" fn keep(_value: usize) {}

    /// A click on an added entry.
    unsafe extern "C-unwind" fn click(value: *const u64, _: usize, win: usize, app: usize) {
        let Some(state) = STATE.get() else { return };
        // SAFETY: the client hands the click the value of the `RcBox` `click_of` pinned.
        let value = unsafe { value.cast::<[u64; 3]>().read() };
        let Some((entry, guild, role)) = clicked(value) else {
            return;
        };
        if entry == Entry::EditRole {
            // SAFETY: on the UI thread, with the window and the context of a click.
            let said = match unsafe { edit_role(state, guild, role, win, app) } {
                Ok(()) => "opened",
                Err(why) => why,
            };
            (state.log)(&format!("{ID}: edit role: {said}"));
            return;
        }
        state.breaker.guard(
            &state.log,
            || (),
            || {
                let Some(facts) = shared_names().role(role, on_screen) else {
                    return;
                };
                if entry == Entry::CopyColor {
                    crate::ui::clipboard::copy_later(&color_text(facts.color));
                    return;
                }
                let (Some(hash), Some(engine)) = (facts.icon, crate::start::engine()) else {
                    return;
                };
                let config = engine.cfg();
                let format = config
                    .plugins
                    .get(ID)
                    .and_then(|table| table.get(KEY_FORMAT));
                let format = format_of(format.and_then(|value| value.as_str()));
                // In the client's own picture viewer, as in Vencord. Only with the app and the
                // window the main window is drawn with: anything else is not what is expected.
                // SAFETY: a click's last argument is its context, whose first word is the app.
                let cx = unsafe { (app as *const usize).read() };
                let main = |known: &AtomicUsize, is| is != 0 && known.load(Ordering::Relaxed) == is;
                if let Some(me) = facts.me
                    && main(&crate::hooks::modal::LAYER_APP, cx)
                    && main(&crate::hooks::modal::LAYER_WINDOW, win)
                    // SAFETY: a click runs on the UI thread; both were just checked.
                    && unsafe {
                        let url = icon_url(role, &hash, format);
                        crate::hooks::avatar_viewer::show(&url, SIDE, me, win, cx)
                    }
                {
                    return;
                }
                let modal = window(|key| engine.plugin_text(ID, key), role, &hash, format);
                if let Err(e) = crate::ui::modal::SharedSink.open(ID, modal) {
                    (state.log)(&format!("{ID}: no window for the icon ({e})"));
                    return;
                }
                // SAFETY: a click runs on the UI thread, outside a draw, with its own window.
                unsafe { crate::hooks::modal::watch(win) };
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::context_menu::STATIC_FORM;
    use std::alloc::Layout;

    const SIZE: usize = 0x220;
    const FIELD: usize = 0x1f8;

    extern "C" fn alloc(size: usize, align: usize) -> *mut u8 {
        // SAFETY: the tests ask for a non-zero size and a power of two.
        unsafe { std::alloc::alloc(Layout::from_size_align(size, align).unwrap()) }
    }

    extern "C" fn dealloc(ptr: *mut u8, size: usize, align: usize) {
        // SAFETY: `ptr` came from `alloc` with this layout.
        unsafe { std::alloc::dealloc(ptr, Layout::from_size_align(size, align).unwrap()) }
    }

    /// A "Copy Role ID" of the client's: `leading` says what is before its label.
    fn native(leading: usize) -> Vec<u8> {
        let mut r = vec![0u8; SIZE];
        let mut put = |at: usize, v: usize| r[at..at + 8].copy_from_slice(&v.to_le_bytes());
        put(0, ACTION);
        put(0x10, 0x1000);
        put(0x18, 0x2000);
        put(LEADING, leading);
        put(0xb8, 0x3000);
        put(0xc0, 12);
        r[0xb0] = STATIC_FORM;
        r[0xc8] = 0xff;
        r
    }

    fn added() -> Added {
        Added {
            label: "Copy Role Color",
            icon: 0x123,
            click: (0x4000, 0x5000),
            id: element_id(Entry::CopyColor),
        }
    }

    #[test]
    fn an_entry_has_its_own_label_click_id_and_icon() {
        for (leading, icon) in [(LEADING_ICON, LEADING + 8), (LEADING_NONE, FIELD)] {
            let r = record(&native(leading), FIELD, &added()).unwrap();
            assert_eq!(word(&r, 0x10), Some(0x4000));
            assert_eq!(word(&r, 0x18), Some(0x5000));
            assert_eq!(word(&r, 0xc0), Some("Copy Role Color".len()));
            assert_eq!(shape(SIZE).id_of(&r), Some("phoecord-color"));
            assert_eq!(r[icon..icon + 2], 0x123u16.to_le_bytes());
            assert_eq!(word(&r, LEADING), Some(leading));
        }
    }

    #[test]
    fn a_record_in_another_form_is_not_copied() {
        assert!(record(&native(0), FIELD, &added()).is_none(), "leading");
        let mut other = native(LEADING_ICON);
        other[0] = 4;
        assert!(record(&other, FIELD, &added()).is_none(), "a separator");
        let mut other = native(LEADING_ICON);
        other[0xb0] = 0x40;
        assert!(record(&other, FIELD, &added()).is_none(), "the label");
        assert!(record(&[0; 16], FIELD, &added()).is_none(), "too short");
    }

    #[test]
    fn the_entries_go_around_the_last_one() {
        let filled = |b: u8| vec![b; SIZE];
        let shims = (alloc as *const () as usize, dealloc as *const () as usize);
        let old = alloc(2 * SIZE, 8);
        // SAFETY: a `Vec` of two records in a buffer of the shims' allocator, which `insert`
        // frees; the new one is read and freed here with the size it was made with.
        unsafe {
            old.write_bytes(1, SIZE);
            old.add(SIZE).write_bytes(2, SIZE);
            let mut items = [2, old as usize, 2];
            assert_eq!(last(items.as_ptr(), SIZE).unwrap()[0], 2);
            let (before, after) = ([filled(7), filled(8)], [filled(9)]);
            assert!(insert(shims, items.as_mut_ptr(), SIZE, &before, &after));
            assert_eq!((items[0], items[2]), (5, 5));
            let now = std::slice::from_raw_parts(items[1] as *const u8, 5 * SIZE);
            let order: Vec<u8> = now.chunks(SIZE).map(|r| r[SIZE - 1]).collect();
            assert_eq!(order, [1, 7, 8, 2, 9]);
            dealloc(items[1] as *mut u8, 5 * SIZE, 8);
        }
    }

    #[test]
    fn no_menu_and_an_empty_one_have_no_last_entry() {
        // SAFETY: neither has records that would be read.
        unsafe {
            assert!(last([usize::MAX, 0, 0].as_ptr(), SIZE).is_none());
            assert!(last([0, 8, 0].as_ptr(), SIZE).is_none());
        }
    }

    #[test]
    fn a_click_knows_its_entry_and_ids_and_is_made_once() {
        let at = click_of(Entry::ViewIcon, 10, 301).unwrap();
        // SAFETY: a pinned box of five words: two counts, then the value.
        let value = unsafe { ((at + 16) as *const [u64; 3]).read() };
        assert_eq!(clicked(value), Some((Entry::ViewIcon, 10, 301)));
        assert_eq!(click_of(Entry::ViewIcon, 10, 301), Some(at));
        assert_ne!(click_of(Entry::CopyColor, 10, 301), Some(at));
        assert_eq!(clicked([9, 0, 0]), None);
    }
}
