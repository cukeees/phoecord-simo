//! The client's switch row (Mana's labelled toggle) as an element with PhoeCord's own click
//! (task 2.3.3), from the static pass on Phoenix `0.1.0.2208` (private recon note
//! `ken-static-2.3.3-switch-row-2026-11-30.md`). Three client functions, in order:
//!
//! 1. **row** `(out, id_ptr, id_len, checked)` writes a row of [`RowLayout::len`] bytes whose
//!    `ElementId` is a `&'static str`, switched to `checked`;
//! 2. **label** `(out, row, shared_string)` sets a plain `SharedString` label on the row and
//!    writes the row's first [`RowLayout::labelled`] bytes to `out`;
//! 3. **into_any** `(out, row)` consumes the row and writes its 32-byte `AnyElement`.
//!
//! The row keeps its `on_change` at [`RowLayout::on_change`]: an `Option<Rc<dyn Fn(bool, &mut Window,
//! &mut App)>>` (two words, zero for none). PhoeCord writes its own `Rc` there: a static-shaped
//! `RcBox` of its own memory whose strong count is so large that the client can never bring it to
//! zero, so the client never frees it (and never needs PhoeCord to allocate with the client's
//! allocator). The vtable's `call` gets the data pointer in `rcx`, the new state in `dl`, and the
//! window and app in `r8` and `r9`; the client's own listener reads exactly these.
//!
//! The click only tells [`set_handler`]'s handler a [`key`](callback) and the new state. The page
//! shows the change at its next render, which GPUI's click handling asks for (`window.refresh()`
//! on mouse up); that last part is **not confirmed on a running Phoenix** (2.5.1).

use super::element::{ANY_ELEMENT_WORDS, SharedString, returns_through_slot};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Room for the largest row of any build ([`RowLayout::len`] is the build's own), for the buffers
/// that hold one. Stable 2.0.101989's row is `0x260` (0.1.0.2498's `0x258` was the old ceiling,
/// so its decoded layout was refused and the settings page stayed off); the headroom lets a
/// build whose row grows a little more still pass.
pub const ROW_MAX: usize = 0x400;

/// The switch row's layout in one Phoenix build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowLayout {
    /// The row the client's switch builder writes.
    pub len: usize,
    /// The part of the row the label setter writes back.
    pub labelled: usize,
    /// Where the row keeps its `on_change`: the `Rc` pointer, then the vtable.
    pub on_change: usize,
}

/// 0.1.0.2208 (ken's static pass, 2.3.3).
pub const LAYOUT_2208: RowLayout = RowLayout {
    len: 0x248,
    labelled: 0x1d8,
    on_change: 0x230,
};

/// 0.1.0.2498 (2.4.21): the row grew by 0x10 bytes inside its labelled part, so every field after
/// it moved by as much. Read from the builder (`mov ecx, 0x1e8` for the copy, `and qword
/// [rbx+0x240], 0` for the empty `on_change`), the label setter (copies `0x1e8`) and the by-value
/// wrapper the section render calls (copies `0x1e8` in, returns `0x258`).
pub const LAYOUT_2498: RowLayout = RowLayout {
    len: 0x258,
    labelled: 0x1e8,
    on_change: 0x240,
};

/// The row layout of the build `file_version` (`None` for a build nobody checked).
pub fn layout_for_build(file_version: Option<&str>) -> Option<RowLayout> {
    match file_version? {
        "0.1.0.2208" => Some(LAYOUT_2208),
        "0.1.0.2498" => Some(LAYOUT_2498),
        _ => structural_layout(),
    }
}

/// The row layout decoded from the running build's code (2.0.x Stable and Canary), when it fits
/// [`ROW_MAX`].
fn structural_layout() -> Option<RowLayout> {
    let row = crate::structural::layouts()?.switch_row.as_ref().ok()?;
    (row.len <= ROW_MAX && row.labelled < row.on_change && row.on_change + 16 <= row.len).then_some(
        RowLayout {
            len: row.len,
            labelled: row.labelled,
            on_change: row.on_change,
        },
    )
}
/// The most distinct callbacks [`callback`] makes; each is a few words, never freed.
pub const CALLBACKS: usize = 4096;
/// So large that the client's counting never reaches zero.
const STRONG: usize = 1 << 60;

/// `(out, id_ptr, id_len, checked)`.
pub type RowFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize);
/// `(out, row, label)`.
pub type LabelFn = unsafe extern "C-unwind" fn(usize, usize, usize);
/// `(out, row)`.
pub type IntoAnyFn = unsafe extern "C-unwind" fn(usize, usize);
/// `Fn::call(data, value, window, app)`; only the low byte of `value` is the `bool`.
type CallFn = unsafe extern "C-unwind" fn(*const usize, usize, usize, usize);

/// A Rust `dyn Fn` vtable: no drop glue, size, alignment, `call_once`, `call_mut`, `call`.
#[repr(C)]
struct VTable {
    drop_in_place: usize,
    size: usize,
    align: usize,
    call_once: CallFn,
    call_mut: CallFn,
    call: CallFn,
}

static VTABLE: VTable = VTable {
    drop_in_place: 0,
    size: size_of::<usize>(),
    align: align_of::<usize>(),
    call_once: on_change,
    call_mut: on_change,
    call: on_change,
};

/// The `RcBox` behind a callback: both counts, then the closure's data (the key).
#[repr(C)]
struct RcBox {
    strong: usize,
    weak: usize,
    key: usize,
}

type Handler = Box<dyn Fn(usize, bool, usize) + Send + Sync>;
static HANDLER: OnceLock<Handler> = OnceLock::new();

/// What a click does: `handler(key, new_state, app)`, `app` the client's `&mut App` (the switch's
/// listener is `Fn(&bool, &mut Window, &mut App)`; checked live on 0.1.0.2208, 2026-12-04: the
/// window and the app a render of the same window was given), on the UI thread outside a draw.
/// The first call wins.
pub fn set_handler(handler: impl Fn(usize, bool, usize) + Send + Sync + 'static) {
    let _ = HANDLER.set(Box::new(handler));
}

unsafe extern "C-unwind" fn on_change(
    data: *const usize,
    value: usize,
    _window: usize,
    app: usize,
) {
    // SAFETY: the client calls this through `VTABLE` only, with `data` pointing at the `key` of
    // one of the boxes `callback` leaked.
    let key = unsafe { *data };
    let on = value & 0xff != 0;
    // Nothing may unwind into the client's click dispatch.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(handler) = HANDLER.get() {
            handler(key, on, app);
        }
    }));
}

/// The `Rc<dyn Fn>` that reports `key`: the address of its box. One box per key, kept for the life
/// of the process; `None` once [`CALLBACKS`] keys have one.
fn callback(key: usize) -> Option<usize> {
    static BOXES: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    let mut boxes = BOXES
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if let Some(at) = boxes.get(&key) {
        return Some(*at);
    }
    if boxes.len() >= CALLBACKS {
        return None;
    }
    let boxed: &'static mut RcBox = Box::leak(Box::new(RcBox {
        strong: STRONG,
        weak: 1,
        key,
    }));
    let at = (&raw mut *boxed) as usize;
    boxes.insert(key, at);
    Some(at)
}

/// The client's switch row functions.
#[derive(Clone, Copy)]
pub struct Switches {
    pub row: RowFn,
    pub label: LabelFn,
    pub into_any: IntoAnyFn,
    pub layout: RowLayout,
}

/// Room for a row, aligned like the client's stack temporaries.
#[repr(C, align(16))]
struct Row([u8; ROW_MAX]);

#[repr(C, align(16))]
struct Any([usize; ANY_ELEMENT_WORDS]);

impl Switches {
    /// The functions at these addresses (each called through a thunk on arm64:
    /// [`returns_through_slot`]).
    ///
    /// # Safety
    /// Each address must be the entry of that client function in this process.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn at(row: usize, label: usize, into_any: usize, layout: RowLayout) -> Switches {
        // SAFETY: forwarded from the caller's contract; a function pointer is one address.
        unsafe {
            Switches {
                row: std::mem::transmute::<usize, RowFn>(returns_through_slot(row)),
                label: std::mem::transmute::<usize, LabelFn>(returns_through_slot(label)),
                into_any: std::mem::transmute::<usize, IntoAnyFn>(returns_through_slot(into_any)),
                layout,
            }
        }
    }

    /// The `AnyElement` of a switch row with `id` (unique on the page), `label`, switched to
    /// `on`; a click calls the handler with `key`. `None` when no callback can be made: nothing
    /// was built then.
    ///
    /// # Safety
    /// The functions must be the client's own, and the call made on the client's UI thread inside
    /// a draw; the element must be used once, in that draw.
    pub unsafe fn element(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        key: usize,
    ) -> Option<[usize; ANY_ELEMENT_WORDS]> {
        let on_change = callback(key)?;
        let RowLayout {
            labelled: labelled_len,
            on_change: at,
            ..
        } = self.layout;
        let mut row = Row([0; ROW_MAX]);
        let mut labelled = Row([0; ROW_MAX]);
        let mut text = SharedString::of(label);
        let mut any = Any([0; ANY_ELEMENT_WORDS]);
        // SAFETY: forwarded from the caller's contract. Every buffer is as large as what the
        // client writes and aligned as it aligns them. The row and the label are moved: each is
        // used once. The `on_change` words are written while the row's own are still `None`.
        unsafe {
            (self.row)(
                (&raw mut row) as usize,
                id.as_ptr() as usize,
                id.len(),
                usize::from(on),
            );
            (self.label)(
                (&raw mut labelled) as usize,
                (&raw mut row) as usize,
                (&raw mut text) as usize,
            );
        }
        row.0[..labelled_len].copy_from_slice(&labelled.0[..labelled_len]);
        row.0[at..at + 8].copy_from_slice(&on_change.to_ne_bytes());
        let vtable = (&raw const VTABLE) as usize;
        row.0[at + 8..at + 16].copy_from_slice(&vtable.to_ne_bytes());
        // SAFETY: as above; the row is consumed.
        unsafe { (self.into_any)((&raw mut any) as usize, (&raw mut row) as usize) };
        Some(any.0)
    }
}

#[cfg(test)]
pub(crate) mod stand_in {
    //! Switch functions with the client's calling convention that keep what they are given.

    use super::*;
    use std::cell::RefCell;

    /// One row as the stand-ins saw it.
    #[derive(Debug, Default, Clone, PartialEq)]
    pub struct Seen {
        pub id: String,
        pub on: bool,
        pub label: String,
        /// The `Rc` and vtable words of the finished row.
        pub on_change: [usize; 2],
    }

    thread_local! {
        pub static ROWS: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
        /// The build the stand-ins pretend to be, per test thread.
        static BUILD: std::cell::Cell<RowLayout> = const { std::cell::Cell::new(LAYOUT_2208) };
    }

    /// The stand-ins as `layout`'s build lays its row out (until the thread asks for another).
    pub fn switches(layout: RowLayout) -> Switches {
        BUILD.with(|b| b.set(layout));
        Switches { layout, ..SWITCHES }
    }

    pub fn take() -> Vec<Seen> {
        ROWS.with(|r| std::mem::take(&mut *r.borrow_mut()))
    }

    unsafe fn text(ptr: usize, len: usize) -> String {
        // SAFETY: the code under test passes a `'static` string's pointer and length.
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        String::from_utf8_lossy(bytes).into_owned()
    }

    unsafe extern "C-unwind" fn row(out: usize, id: usize, len: usize, on: usize) {
        // SAFETY: `out` is a row buffer; its first byte marks it as built.
        unsafe {
            (out as *mut u8).write_bytes(0, BUILD.with(|b| b.get()).len);
            (out as *mut u8).write(0x5A);
            ROWS.with(|r| {
                r.borrow_mut().push(Seen {
                    id: text(id, len),
                    on: on & 0xff != 0,
                    ..Seen::default()
                })
            });
        }
    }

    unsafe extern "C-unwind" fn label(out: usize, row: usize, string: usize) {
        // SAFETY: `row` was filled by `row`, `string` is a static-form `SharedString`.
        unsafe {
            assert_eq!(*(string as *const u8), 0x18);
            let label = text(
                *((string + 8) as *const usize),
                *((string + 16) as *const usize),
            );
            std::ptr::copy(
                row as *const u8,
                out as *mut u8,
                BUILD.with(|b| b.get()).labelled,
            );
            ((out + 1) as *mut u8).write(0x7B);
            ROWS.with(|r| r.borrow_mut().last_mut().expect("a row").label = label);
        }
    }

    unsafe extern "C-unwind" fn into_any(out: usize, row: usize) {
        // SAFETY: `row` is a finished row, `out` four words.
        unsafe {
            assert_eq!(*(row as *const u8), 0x5A, "the row the builder made");
            assert_eq!(*((row + 1) as *const u8), 0x7B, "with the labelled part");
            let on_change = *((row + BUILD.with(|b| b.get()).on_change) as *const [usize; 2]);
            let n = ROWS.with(|r| {
                let mut r = r.borrow_mut();
                r.last_mut().expect("a row").on_change = on_change;
                r.len()
            });
            (out as *mut [usize; 4]).write([0x51, n, 0x53, 0]);
        }
    }

    pub const SWITCHES: Switches = Switches {
        row,
        label,
        into_any,
        layout: LAYOUT_2208,
    };

    /// What the client does on a click: read the `Rc`, call through the vtable.
    ///
    /// # Safety
    /// `on_change` must be the words of a row [`SWITCHES`] finished.
    /// The `&mut App` a stand-in click passes.
    pub const APP: usize = 0xa99;

    pub unsafe fn click(on_change: [usize; 2], value: usize) {
        let [rc, vtable] = on_change;
        // SAFETY: forwarded from the caller's contract; the data follows the two counts.
        unsafe {
            let vtable = vtable as *const VTable;
            ((*vtable).call)((rc + 16) as *const usize, value, 0, APP);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_built_labelled_and_given_our_callback() {
        stand_in::take();
        // SAFETY: the switch functions are the stand-ins.
        let element = unsafe { stand_in::SWITCHES.element("phoecord-a", "Первый", true, 7) };
        assert_eq!(element, Some([0x51, 1, 0x53, 0]));
        let rows = stand_in::take();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].id.as_str(), rows[0].label.as_str(), rows[0].on),
            ("phoecord-a", "Первый", true)
        );
        assert_ne!(rows[0].on_change[0], 0, "an Rc");
        assert_eq!(rows[0].on_change[1], (&raw const VTABLE) as usize);
    }

    #[test]
    fn a_row_gets_its_callback_at_each_checked_builds_offset() {
        // 2.0.101989's, as `phoecord sigs` decodes it (`switch row layout`).
        let stable_101989 = RowLayout {
            len: 0x260,
            labelled: 0x1f0,
            on_change: 0x248,
        };
        for (build, layout) in [
            ("2208", LAYOUT_2208),
            ("2498", LAYOUT_2498),
            ("101989", stable_101989),
        ] {
            assert!(layout.len <= ROW_MAX, "{build}");
            assert!(layout.on_change + 16 <= layout.len, "{build}");
            assert!(layout.labelled <= layout.on_change, "{build}");
            stand_in::take();
            let switches = stand_in::switches(layout);
            // SAFETY: the switch functions are the stand-ins.
            let element = unsafe { switches.element("phoecord-b", "Второй", false, 8) };
            assert_eq!(element, Some([0x51, 1, 0x53, 0]), "{build}");
            let rows = stand_in::take();
            assert_eq!(rows[0].label, "Второй", "{build}");
            assert_ne!(rows[0].on_change[0], 0, "{build}: an Rc");
            assert_eq!(
                rows[0].on_change[1],
                (&raw const VTABLE) as usize,
                "{build}"
            );
        }
        assert_eq!(layout_for_build(Some("0.1.0.2208")), Some(LAYOUT_2208));
        assert_eq!(layout_for_build(Some("0.1.0.2498")), Some(LAYOUT_2498));
        assert_eq!(layout_for_build(Some("0.1.0.1")), None);
        assert_eq!(layout_for_build(None), None);
    }

    #[test]
    fn a_key_keeps_one_box_and_a_click_reports_it_with_the_new_state() {
        static CLICKS: Mutex<Vec<(usize, bool)>> = Mutex::new(Vec::new());
        set_handler(|key, on, app| {
            assert_eq!(app, stand_in::APP);
            CLICKS.lock().unwrap().push((key, on));
            assert_ne!(key, 9003, "a panic stays on this side");
        });
        stand_in::take();
        // SAFETY: the switch functions are the stand-ins.
        unsafe {
            stand_in::SWITCHES.element("a", "A", false, 9001);
            stand_in::SWITCHES.element("a", "A", true, 9001);
            stand_in::SWITCHES.element("c", "C", false, 9003);
        }
        let rows = stand_in::take();
        assert_eq!(rows[0].on_change, rows[1].on_change);
        assert_ne!(rows[0].on_change, rows[2].on_change);
        // SAFETY: each is the `on_change` of a finished row. Garbage above the low byte is what
        // a `bool` in `dl` leaves in `rdx`.
        unsafe {
            stand_in::click(rows[0].on_change, 0xAB00_0001);
            stand_in::click(rows[0].on_change, 0xAB00);
            stand_in::click(rows[2].on_change, 1);
        }
        let clicks = CLICKS.lock().unwrap();
        assert_eq!(*clicks, [(9001, true), (9001, false), (9003, true)]);
        let counts = rows[0].on_change[0] as *const usize;
        // SAFETY: the leaked box starts with its two counts.
        assert_eq!(unsafe { (*counts, *counts.add(1)) }, (STRONG, 1));
    }
}
