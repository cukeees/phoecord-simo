//! The client's sidebar functions, its list and its page rows' vtable, as far as PhoeCord
//! touches them.

use super::*;
use std::cell::RefCell;
use std::sync::OnceLock;

/// A row as the stand-in builder got it.
#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub icon: u16,
    pub selected: bool,
    pub flag: usize,
    pub captures: [u8; CAPTURES_2208.len],
}

/// A click that reached the client.
#[derive(Debug)]
pub struct Click {
    pub slot: usize,
    pub data: usize,
    pub window: usize,
    pub app: usize,
    pub selected_then: Option<PhoeCordPage>,
}

#[derive(Debug, Default)]
pub struct Seen {
    pub rows: Vec<Row>,
    pub clicks: Vec<Click>,
    pub context_clones: usize,
    pub weak_clones: usize,
}

thread_local! {
    static SEEN: RefCell<Seen> = RefCell::new(Seen::default());
}

pub fn take() -> Seen {
    SEEN.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

/// The pointer at `at` and the length after it, of a string that is never freed.
unsafe fn string(at: usize) -> String {
    // SAFETY: the caller's contract.
    unsafe {
        let ptr = *(at as *const *const u8);
        let len = *((at + 8) as *const usize);
        String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
    }
}

/// An item of the list.
#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct Item(pub [u8; ITEM_LEN]);

impl Item {
    pub fn kind(&self) -> u32 {
        u32::from_ne_bytes(std::array::from_fn(|i| self.0[i]))
    }

    pub fn byte(&self, at: usize) -> u8 {
        self.0[at]
    }

    pub fn word(&self, at: usize) -> u64 {
        u64::from_ne_bytes(std::array::from_fn(|i| self.0[at + i]))
    }

    /// The text of the `&'static str` form of a `SharedString` at `at`.
    pub fn text_at(&self, at: usize) -> String {
        assert_eq!(self.0[at], 0x18);
        // SAFETY: the static form: the pointer at 8, the length at 16.
        unsafe { string(self.0.as_ptr() as usize + at + 8) }
    }
}

const ROOM: usize = 32;

/// A `Vec` header `{cap, ptr, len}` over a buffer of its own. All access after `new` goes
/// through the pointers the header holds, as the client's does.
pub struct List {
    header: *mut [u64; 3],
}

impl List {
    pub fn new() -> List {
        let buffer = Box::leak(Box::new([Item([0; ITEM_LEN]); ROOM]));
        let header = Box::leak(Box::new([ROOM as u64, buffer.as_mut_ptr() as u64, 0]));
        List { header }
    }

    pub fn address(&mut self) -> usize {
        self.header as usize
    }

    fn parts(&self) -> (*mut Item, usize) {
        // SAFETY: the leaked header.
        let [_, ptr, len] = unsafe { self.header.read() };
        (ptr as *mut Item, len as usize)
    }

    pub fn items(&self) -> Vec<Item> {
        let (ptr, len) = self.parts();
        // SAFETY: the leaked buffer holds `len` items.
        (0..len).map(|i| unsafe { ptr.add(i).read() }).collect()
    }

    fn add(&mut self, item: Item) {
        // SAFETY: as in `push`.
        unsafe { push(self.header as usize, (&raw const item) as usize) };
    }

    pub fn push_kind(&mut self, kind: u32) {
        let mut item = Item([0xCC; ITEM_LEN]);
        item.0[..4].copy_from_slice(&kind.to_ne_bytes());
        self.add(item);
    }

    pub fn push_row(&mut self, page: u8, icon: u16, selected: bool) {
        let boxed = Box::leak(Box::new(Captures(captures(page))));
        self.add(row_item(boxed.0.as_ptr() as usize, icon, selected));
    }

    /// The open page's row as the client pushes it: boxed inside an item of kind 5, with its
    /// sub-pages.
    pub fn push_open_row(&mut self, page: u8, icon: u16) {
        let boxed = Box::leak(Box::new(Captures(captures(page))));
        let row = Box::leak(Box::new(row_item(boxed.0.as_ptr() as usize, icon, true)));
        let mut item = Item([0xCC; ITEM_LEN]);
        item.0[..4].copy_from_slice(&5u32.to_ne_bytes());
        let at = (&raw mut *row) as u64;
        item.0[ROW_BOX..ROW_BOX + 8].copy_from_slice(&at.to_ne_bytes());
        self.add(item);
    }

    /// The row boxed in the open row at `index`.
    pub fn open_row(&self, index: usize) -> Item {
        let item = self.items()[index];
        assert_eq!(item.kind(), 5);
        // SAFETY: `push_open_row` put a leaked row's address there.
        unsafe { (item.word(ROW_BOX) as usize as *const Item).read_volatile() }
    }

    pub fn set_word(&mut self, index: usize, at: usize, value: u64) {
        let (ptr, len) = self.parts();
        assert!(index < len && at + 8 <= ITEM_LEN);
        // SAFETY: a word inside one of the buffer's items.
        unsafe {
            ptr.add(index)
                .cast::<u8>()
                .add(at)
                .cast::<u64>()
                .write_unaligned(value)
        };
    }

    /// Writes `value` over the word at `at` of a row's captures.
    pub fn set_captured(&mut self, index: usize, at: usize, value: u64) {
        let boxed = self.items()[index].word(ROW_BOX) as usize;
        assert!(at + 8 <= CAPTURES_2208.len);
        // SAFETY: a leaked box of `CAPTURES_2208.len` bytes; `at` is a word inside it.
        unsafe { ((boxed + at) as *mut u64).write_unaligned(value) };
    }
}

#[repr(C, align(8))]
struct Captures([u8; CAPTURES_2208.len]);

/// What a client row for `page` captures.
pub fn captures(page: u8) -> [u8; CAPTURES_2208.len] {
    let mut out = [0; CAPTURES_2208.len];
    // The context's tag, then words that stand for its counted pointers and the rest.
    for (i, word) in out.as_chunks_mut::<8>().0.iter_mut().take(10).enumerate() {
        let value: u64 = if i == 0 { 1 } else { 0x1000 + 8 * i as u64 };
        word.copy_from_slice(&value.to_ne_bytes());
    }
    out[CAPTURES_2208.page] = page;
    out
}

fn row_item(boxed: usize, icon: u16, selected: bool) -> Item {
    let mut item = Item([0; ITEM_LEN]);
    item.0[ROW_BOX..ROW_BOX + 8].copy_from_slice(&(boxed as u64).to_ne_bytes());
    item.0[ROW_VTABLE..ROW_VTABLE + 8].copy_from_slice(&(vtable() as u64).to_ne_bytes());
    item.0[ROW_ICON..ROW_ICON + 2].copy_from_slice(&icon.to_ne_bytes());
    item.0[ROW_SELECTED] = u8::from(selected);
    item
}

unsafe extern "C-unwind" fn row(
    out: usize,
    id: usize,
    label: usize,
    icon: usize,
    selected: usize,
    flag: usize,
    captured: usize,
) {
    // SAFETY: the code under test passes a `String` `{cap, ptr, len}` of no capacity, a
    // static-form `SharedString`, `CAPTURES_2208.len` bytes and room for an item.
    unsafe {
        assert_eq!(
            *(id as *const usize),
            0,
            "a String the client must not free"
        );
        assert_eq!(*(label as *const u8), 0x18);
        let captures = *(captured as *const [u8; CAPTURES_2208.len]);
        let boxed = Box::leak(Box::new(Captures(captures)));
        (out as *mut Item).write(row_item(
            boxed.0.as_ptr() as usize,
            icon as u16,
            selected & 0xff != 0,
        ));
        let seen = Row {
            id: string(id + 8),
            label: string(label + 8),
            icon: icon as u16,
            selected: selected & 0xff != 0,
            flag: flag & 0xff,
            captures,
        };
        SEEN.with(|s| s.borrow_mut().rows.push(seen));
    }
}

unsafe extern "C-unwind" fn push(list: usize, item: usize) {
    // SAFETY: `list` is a `List`'s header and `item` an item's bytes.
    unsafe {
        let header = list as *mut u64;
        let (cap, ptr, len) = (*header, *header.add(1), *header.add(2));
        assert!(len < cap, "the stand-in list does not grow");
        std::ptr::copy_nonoverlapping(
            item as *const u8,
            (ptr as usize + len as usize * ITEM_LEN) as *mut u8,
            ITEM_LEN,
        );
        header.add(2).write(len + 1);
    }
}

/// 2.0.101652's push: a bigger buffer for a full list, its length as it was. The old buffer is
/// left to the stand-in list that made it.
pub unsafe extern "C-unwind" fn grow(list: usize, _item: usize) {
    // SAFETY: `list` is a `List`'s header.
    unsafe {
        let header = list as *mut usize;
        let (cap, ptr, len) = (*header, *header.add(1), *header.add(2));
        assert_eq!(cap, len, "the client grows a full list only");
        let items = Vec::leak(vec![Item([0xEE; ITEM_LEN]); (cap * 2).max(4)]);
        std::ptr::copy_nonoverlapping(ptr as *const Item, items.as_mut_ptr(), len);
        *header = items.len();
        *header.add(1) = items.as_mut_ptr() as usize;
    }
}

unsafe extern "C-unwind" fn clone_context(out: usize, from: usize) {
    // SAFETY: room for and a source of the context's bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(from as *const u8, out as *mut u8, CAPTURES_2208.weak);
    }
    SEEN.with(|s| s.borrow_mut().context_clones += 1);
}

unsafe extern "C-unwind" fn clone_weak(out: usize, from: usize) {
    // SAFETY: as above, for the weak handle.
    unsafe {
        std::ptr::copy_nonoverlapping(
            from as *const u8,
            out as *mut u8,
            CAPTURES_2208.page - CAPTURES_2208.weak,
        );
    }
    SEEN.with(|s| s.borrow_mut().weak_clones += 1);
}

pub const FUNCTIONS: Functions = Functions {
    row,
    push,
    push_grows: false,
    clone_context: Some(clone_context),
    clone_weak,
};

unsafe extern "C-unwind" fn client_call<const SLOT: usize>(
    data: usize,
    window: usize,
    app: usize,
    _: usize,
) -> usize {
    let click = Click {
        slot: SLOT,
        data,
        window,
        app,
        selected_then: SELECTION.current(),
    };
    SEEN.with(|s| s.borrow_mut().clicks.push(click));
    0x5107 + SLOT
}

/// The address of the client's page row vtable: one for the process, as the client's is.
pub fn vtable() -> usize {
    static TABLE: OnceLock<[usize; 6]> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            [
                0xD809,
                CAPTURES_2208.len,
                8,
                client_call::<0> as CallFn as usize,
                client_call::<1> as CallFn as usize,
                client_call::<2> as CallFn as usize,
            ]
        })
        .as_ptr() as usize
}

/// What the client does on a click: calls slot `slot` of a row's vtable with its box.
///
/// # Safety
/// `item` must be a page row [`FUNCTIONS`] built or [`List::push_row`] made.
pub unsafe fn click(item: &Item, slot: usize, window: usize, app: usize) -> usize {
    // SAFETY: the vtable has three call slots after drop, size and alignment.
    unsafe {
        let table = item.word(ROW_VTABLE) as usize as *const usize;
        let call = std::mem::transmute::<usize, CallFn>(*table.add(3 + slot));
        call(item.word(ROW_BOX) as usize, window, app, 0)
    }
}
