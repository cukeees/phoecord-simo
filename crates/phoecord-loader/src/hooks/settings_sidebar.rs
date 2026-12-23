//! PhoeCord's section in Phoenix's settings sidebar (task 2.3.24): a "PhoeCord" heading with four
//! entries, from the static pass on Phoenix `0.1.0.2208` (private recon note
//! `settings-sidebar-2.3.24-2026-12-01.md`).
//!
//! The sidebar's render builds a list of items and hands it to one function. A detour on that
//! function's entry sees the finished list, and adds to its end a divider, a heading and four page
//! rows, built by the client's own row builder and pushed by the client's own `Vec` push. The
//! open page's row is not a plain item there: it comes boxed inside an item of its own, with its
//! sub-pages, and is read through that box.
//!
//! **Which page is open is PhoeCord's own state ([`Selection`]), not the client's.** The client's
//! page value is an enum of 30 variants whose every `match` is a jump table with no range check:
//! a value of PhoeCord's own in it would send the client into memory that is not code. So each of
//! PhoeCord's rows carries a copy of a client row's click, set to the developer page
//! ([`CARRIER`], which loads nothing): the client itself navigates there and redraws, and
//! [`crate::hooks::settings_page`] draws PhoeCord's page in place of it while the selection
//! stands.
//!
//! Every page row, the client's and PhoeCord's, gets a vtable of PhoeCord's that sets the
//! selection (to none for a client row) and then calls the client's own click with the same
//! arguments. Its drop glue, size and alignment are the client's, so the client frees the box as
//! before.
//!
//! **Not run on Phoenix** (2.5.1).

use super::ProcessMemory;
use super::abi::Memory;
use super::element::{SharedString, Two, intern};
use super::guard::{Breaker, LogFn};
use super::settings_host::Host;
use crate::hook::HookError;
#[cfg(windows)]
use crate::hook::HookSet;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// The client page PhoeCord's pages are shown on: developer (`nav::settings::user`, value 16). It
/// has no sub-pages and loads nothing.
pub const CARRIER: u8 = 16;
/// The environment variable that overrides [`CARRIER`] for a live test, before `[phoenix]
/// settings_carrier` in `config.toml`.
pub const CARRIER_VAR: &str = "PHOECORD_SETTINGS_CARRIER";
/// The highest client page value an override may name (Stable 2.0.101989 lists 30).
const CARRIER_MAX: u8 = 30;

/// The client page PhoeCord's rows navigate to: [`CARRIER`] on the builds whose section render
/// draws it, the page the locator picks from the render's page table elsewhere (Stable
/// 2.0.101989: 28, System, checked live), unless [`CARRIER_VAR`] or `settings_carrier` under
/// `[phoenix]` in `config.toml` names another one (a live test). Read once.
pub fn carrier() -> u8 {
    // The tests never depend on the machine's variable, config or build.
    if cfg!(test) {
        return CARRIER;
    }
    static AT: OnceLock<u8> = OnceLock::new();
    *AT.get_or_init(|| {
        carrier_from(
            std::env::var(CARRIER_VAR).ok().as_deref(),
            configured_carrier,
            located_carrier,
        )
    })
}

/// Whether [`carrier`] is a page somebody chose, the user or the locator, and not [`CARRIER`] for
/// want of a better one; the locator's reason where it is not.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn carrier_known() -> Result<(), String> {
    let chosen = chosen_carrier(
        std::env::var(CARRIER_VAR).ok().as_deref(),
        configured_carrier,
        located_carrier,
    );
    if chosen.is_some() {
        return Ok(());
    }
    Err(match crate::structural::layouts() {
        Some(layouts) => match &layouts.settings_carrier {
            Ok(page) => format!("page {page} is out of range"),
            Err(why) => why.clone(),
        },
        None => "the build's layouts were not located".to_owned(),
    })
}

/// [`chosen_carrier`], else [`CARRIER`].
fn carrier_from(
    var: Option<&str>,
    configured: impl FnOnce() -> Option<i64>,
    located: impl FnOnce() -> Option<u8>,
) -> u8 {
    chosen_carrier(var, configured, located).unwrap_or(CARRIER)
}

/// The carrier from the variable's value, else `configured`, else `located`.
fn chosen_carrier(
    var: Option<&str>,
    configured: impl FnOnce() -> Option<i64>,
    located: impl FnOnce() -> Option<u8>,
) -> Option<u8> {
    let valid = |page: i64| u8::try_from(page).ok().filter(|&page| page <= CARRIER_MAX);
    var.and_then(|var| var.trim().parse::<i64>().ok())
        .and_then(valid)
        .or_else(|| configured().and_then(valid))
        .or_else(|| located().filter(|&page| page <= CARRIER_MAX))
}

/// The carrier the structural locator read from the section render's page table.
fn located_carrier() -> Option<u8> {
    crate::structural::layouts()?
        .settings_carrier
        .as_ref()
        .ok()
        .copied()
}

/// `settings_carrier` under `[phoenix]` in `config.toml`, read from the file as it is.
fn configured_carrier() -> Option<i64> {
    let path = phoecord_transport::config::Paths::resolve().config;
    let text = std::fs::read_to_string(path).ok()?;
    let table = text.parse::<toml::Table>().ok()?;
    table.get("phoenix")?.get("settings_carrier")?.as_integer()
}
/// How many pages the client has; its page value is below this.
const CLIENT_PAGES: u8 = 30;

/// One item of the sidebar's list.
pub const ITEM_LEN: usize = 0xa8;
/// In a page row: the click closure's box, then its vtable.
const ROW_BOX: usize = 0x50;
const ROW_VTABLE: usize = 0x58;
/// In a page row: the icon (`u16`) and whether it is shown as selected.
const ROW_ICON: usize = 0xa0;
const ROW_SELECTED: usize = 0xa2;
/// The click closure of a page row: a context (`0x30` bytes on 0.1.0.2208, `0x38` on 0.1.0.2498:
/// one more counted pointer), a weak handle to the view (`0x20`), then the page it goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureLayout {
    pub len: usize,
    /// Where the weak handle starts (the context's size).
    pub weak: usize,
    pub page: usize,
    /// The counted pointers of the context (their `Arc`s are the ones the context's clone
    /// function increments).
    pub counted: &'static [usize],
}

/// 0.1.0.2208 (`ken` 2.3.24): the context's counted pointers are at `+0x08` and `+0x20`.
pub const CAPTURES_2208: CaptureLayout = CaptureLayout {
    len: 0x58,
    weak: 0x30,
    page: 0x50,
    counted: &[0x08, 0x20],
};

/// 0.1.0.2498 (2.4.21), read from the row builder (`push 0x60` for the copy and its vtable's
/// size), the context clone (`0x1127946`: counted pointers at `+0x08`, `+0x20` and `+0x28`, plain
/// words at `+0x10`, `+0x18`, `+0x30`), the click call (`lea r14, [rcx+0x38]` for the weak handle,
/// `lea r13, [rcx+0x58]` for the page) of the page row's vtable.
pub const CAPTURES_2498: CaptureLayout = CaptureLayout {
    len: 0x60,
    weak: 0x38,
    page: 0x58,
    counted: &[0x08, 0x20, 0x28],
};

/// The captures' layout of the build `file_version` (`None` for a build nobody checked).
pub fn captures_for_build(file_version: Option<&str>) -> Option<CaptureLayout> {
    match file_version? {
        "0.1.0.2208" => Some(CAPTURES_2208),
        "0.1.0.2498" => Some(CAPTURES_2498),
        _ => structural_captures(),
    }
}

/// The layout decoded from the running build's code (`phoecord_sigs::table::settings::captures`)
/// for a build without a hand-written entry (2.0.101321 and 2.0.101329: the same as 0.1.0.2498's).
/// Its counted offsets are leaked once.
fn structural_captures() -> Option<CaptureLayout> {
    static FOUND: OnceLock<Option<CaptureLayout>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let c = crate::structural::layouts()?
            .sidebar_captures
            .as_ref()
            .ok()?
            .clone();
        (c.len <= CAPTURES_MAX && c.page < c.len && c.weak < c.page).then(|| CaptureLayout {
            len: c.len,
            weak: c.weak,
            page: c.page,
            counted: Box::leak(c.counted.into_boxed_slice()),
        })
    })
}

/// The largest click closure of any build, for the buffer that holds one.
const CAPTURES_MAX: usize = 0x60;
/// The kinds of item PhoeCord makes. A page row's own kind is 0 or 1.
const HEADING: u32 = 2;
const DIVIDER: u32 = 7;
/// The open page's row comes boxed, with its sub-pages, in an item of this kind; the box's
/// address is where a row has its own.
const OPEN_ROW: u32 = 5;
const OPEN_ROW_BOX: usize = 0x50;
/// A list longer than this is not the sidebar's.
const MAX_ITEMS: usize = 512;

/// One of PhoeCord's pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoeCordPage {
    Main,
    Plugins,
    Themes,
    Backup,
    Experiments,
    Sessions,
    Implicit,
    Quests,
}

impl PhoeCordPage {
    /// In the sidebar's order.
    pub const ALL: [PhoeCordPage; 8] = [
        PhoeCordPage::Main,
        PhoeCordPage::Plugins,
        PhoeCordPage::Themes,
        PhoeCordPage::Backup,
        PhoeCordPage::Experiments,
        PhoeCordPage::Sessions,
        PhoeCordPage::Implicit,
        PhoeCordPage::Quests,
    ];

    /// The plugin whose page this is: listed only while it is on.
    pub fn plugin(self) -> Option<&'static str> {
        match self {
            PhoeCordPage::Experiments => Some(crate::ui::plugin_pages::EXPERIMENTS),
            PhoeCordPage::Sessions => Some(crate::ui::plugin_pages::SESSIONS),
            PhoeCordPage::Implicit => Some(crate::ui::plugin_pages::IMPLICIT),
            PhoeCordPage::Quests => Some(crate::ui::plugin_pages::QUESTS),
            _ => None,
        }
    }

    /// The i18n key of the page's name, in the sidebar and as the page's heading.
    pub fn title_key(self) -> &'static str {
        match self {
            PhoeCordPage::Main => "phoenix-sidebar-phoecord",
            PhoeCordPage::Plugins => "phoenix-sidebar-plugins",
            PhoeCordPage::Themes => "phoenix-sidebar-themes",
            PhoeCordPage::Backup => "phoenix-sidebar-backup",
            PhoeCordPage::Experiments => "phoenix-sidebar-experiments",
            PhoeCordPage::Sessions => "phoenix-sidebar-sessions",
            PhoeCordPage::Implicit => "phoenix-sidebar-implicit",
            PhoeCordPage::Quests => "phoenix-sidebar-quests",
        }
    }

    /// The row's element id.
    fn element_id(self) -> &'static str {
        match self {
            PhoeCordPage::Main => "phoecord-sidebar-main",
            PhoeCordPage::Plugins => "phoecord-sidebar-plugins",
            PhoeCordPage::Themes => "phoecord-sidebar-themes",
            PhoeCordPage::Backup => "phoecord-sidebar-backup",
            PhoeCordPage::Experiments => "phoecord-sidebar-experiments",
            PhoeCordPage::Sessions => "phoecord-sidebar-sessions",
            PhoeCordPage::Implicit => "phoecord-sidebar-implicit",
            PhoeCordPage::Quests => "phoecord-sidebar-quests",
        }
    }

    /// The client pages whose rows lend their icon, the first one the client lists wins: the
    /// developer pages, appearance, data and privacy, account, messaging permissions. The
    /// developer pages are listed only to some accounts, so a plain account falls back to the
    /// later ones (Phoenix 2.0.101321 on macOS lists 17 and 21 for every account). No icon number
    /// is assumed.
    fn icon_of(self) -> &'static [u8] {
        match self {
            PhoeCordPage::Main => &[CARRIER, 17],
            PhoeCordPage::Plugins => &[23, 21],
            PhoeCordPage::Themes => &[11],
            PhoeCordPage::Backup => &[2],
            PhoeCordPage::Experiments => &[CARRIER, 17],
            PhoeCordPage::Sessions => &[1],
            PhoeCordPage::Implicit => &[3],
            PhoeCordPage::Quests => &[11],
        }
    }

    /// 1 to 8; 0 stands for no page of PhoeCord's.
    const fn number(self) -> u8 {
        self as u8 + 1
    }

    fn of_number(number: u8) -> Option<PhoeCordPage> {
        PhoeCordPage::ALL
            .into_iter()
            .find(|page| page.number() == number)
    }
}

/// Which of PhoeCord's pages is open, if any.
pub struct Selection {
    page: AtomicU8,
    /// The settings view that first drew the page; 0 until one has.
    owner: AtomicUsize,
}

impl Selection {
    pub const fn new() -> Selection {
        Selection {
            page: AtomicU8::new(0),
            owner: AtomicUsize::new(0),
        }
    }

    pub fn select(&self, page: Option<PhoeCordPage>) {
        self.page
            .store(page.map_or(0, PhoeCordPage::number), Ordering::Release);
        self.owner.store(0, Ordering::Release);
    }

    pub fn current(&self) -> Option<PhoeCordPage> {
        PhoeCordPage::of_number(self.page.load(Ordering::Acquire))
    }

    /// What the settings view `view`, showing the client page `client_page`, draws. The selection
    /// is dropped when the client has left [`CARRIER`] (a refused or later navigation), and when
    /// another view asks than the one that first drew it (settings closed and opened again).
    pub fn shown(&self, view: usize, client_page: u8) -> Option<PhoeCordPage> {
        let page = self.current()?;
        let ours = client_page == carrier()
            && match self
                .owner
                .compare_exchange(0, view, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => true,
                Err(owner) => owner == view,
            };
        if !ours {
            self.select(None);
            return None;
        }
        Some(page)
    }
}

impl Default for Selection {
    fn default() -> Selection {
        Selection::new()
    }
}

/// The process's selection: set by the rows' clicks, read by both hooks.
pub static SELECTION: Selection = Selection::new();

/// The heading and the pages' names, in [`PhoeCordPage::ALL`]'s order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Labels {
    pub heading: &'static str,
    pub pages: [&'static str; 8],
}

impl Labels {
    /// `ui` gives a key's text. `None` when a string cannot be kept ([`intern`] is full).
    pub fn new(ui: &dyn Fn(&str) -> String) -> Option<Labels> {
        let mut pages = [""; 8];
        for (slot, page) in pages.iter_mut().zip(PhoeCordPage::ALL) {
            *slot = intern(&ui(page.title_key()))?;
        }
        Some(Labels {
            heading: intern(&ui("phoenix-sidebar-heading"))?,
            pages,
        })
    }

    pub fn page(&self, page: PhoeCordPage) -> &'static str {
        self.pages[page as usize]
    }
}

/// The client's page row builder: `(out, id: *String, label: *SharedString, icon, selected, flag,
/// captures)`. It drops the `String`, moves the label and copies the captures into a box of the
/// client's.
pub type RowFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize, usize);

/// The client's functions the section is built with.
#[derive(Clone, Copy)]
pub struct Functions {
    pub row: RowFn,
    /// `Vec<Item>::push(list, item)`; the item is moved. Where `push_grows`, only the growth of a
    /// full list's buffer.
    pub push: Two,
    /// Whether the client copies and counts a pushed item in its render's own code (2.0.101652):
    /// [`Sidebar::push`] then does.
    pub push_grows: bool,
    /// `(out, captures)`: a copy of the captures' context, with its own counts. `None` where the
    /// client's render makes that copy in its own code: [`clone_counted`] then does.
    pub clone_context: Option<Two>,
    /// `(out, weak)`: a copy of the weak handle, with its own count.
    pub clone_weak: Two,
}

/// Why the section was not added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarError {
    /// The list or a row cannot be read.
    Unreadable,
    /// What was given is not the sidebar's list.
    NotAList,
    /// The list holds no page row of the client's to copy a click from.
    NoPageRow,
    /// The page rows' vtable is not shaped as the click closure's.
    OtherVtable,
}

/// The client's side of the page rows: their vtable and PhoeCord's wrappers of it.
pub struct Sidebar {
    functions: Functions,
    /// The address a client page row carries.
    row_vtable: usize,
    wrappers: &'static [VTable; 9],
    captures: CaptureLayout,
}

impl Sidebar {
    /// `row_vtable` is the address of the client's vtable of a page row's click. It is read, and
    /// refused unless it is a closure of [`CaptureLayout::len`] bytes.
    ///
    /// # Safety
    /// The functions must be the client's own, and `row_vtable` the vtable its row builder gives
    /// a row.
    pub unsafe fn new(
        mem: &dyn Memory,
        functions: Functions,
        row_vtable: usize,
        captures: CaptureLayout,
    ) -> Result<Sidebar, SidebarError> {
        let mut words = [0usize; 6];
        for (i, word) in words.iter_mut().enumerate() {
            *word = read(mem, row_vtable + 8 * i)?;
        }
        let [drop_in_place, size, align, calls @ ..] = words;
        if drop_in_place == 0 || size != captures.len || align != 8 || calls.contains(&0) {
            return Err(SidebarError::OtherVtable);
        }
        Ok(Sidebar {
            functions,
            row_vtable,
            wrappers: wrappers(drop_in_place, calls, captures.len)?,
            captures,
        })
    }

    /// Adds PhoeCord's section to the end of `list`, a `Vec` header `{cap, ptr, len}`, with
    /// `selected` shown as open. On an error the list is as it was and no client function has
    /// been called.
    ///
    /// # Safety
    /// `list` must be the sidebar's finished list, and the call made on the client's UI thread in
    /// that render, once for that list.
    pub unsafe fn extend(
        &self,
        mem: &dyn Memory,
        list: usize,
        labels: &Labels,
        pages: &[PhoeCordPage],
        selected: Option<PhoeCordPage>,
    ) -> Result<(), SidebarError> {
        // Everything is read and checked before anything is written or called.
        trace(|| format!("list {list:#x}: cap/ptr/len {}", words(list, 3)));
        let rows = self.page_rows(mem, list)?;
        if let Some(log) = LOG.get()
            && !ROWS_LOGGED.swap(true, Ordering::Relaxed)
        {
            let held = rows
                .iter()
                .map(|r| format!("{}:{}", r.page, r.icon))
                .collect::<Vec<_>>()
                .join(" ");
            log(&format!("settings sidebar: client rows (page:icon) {held}"));
        }
        trace(|| {
            format!(
                "{} client rows; row vtable {:#x}: {}; captures layout {:?}",
                rows.len(),
                self.row_vtable,
                words(self.row_vtable, 6),
                self.captures
            )
        });
        let donor = rows
            .iter()
            .find(|row| looks_like_captures(mem, row.captures, &self.captures))
            .ok_or(SidebarError::NoPageRow)?;
        let (captures, donor_icon) = (donor.captures, donor.icon);
        trace(|| format!("donor captures {captures:#x}: {}", words(captures, 12)));
        for row in &rows {
            let table = &self.wrappers[0];
            // SAFETY: the row is an item of the client's list, which is the client's to change
            // until the original runs; both fields are inside the item.
            unsafe {
                ((row.item + ROW_VTABLE) as *mut usize).write((&raw const *table) as usize);
                if selected.is_some() {
                    ((row.item + ROW_SELECTED) as *mut u8).write(0);
                }
            }
        }
        // The pushes below may move the list: no item address is used after this point.
        let mut divider = Item::of_kind(DIVIDER);
        let mut heading = Item::of_kind(HEADING);
        let name = SharedString::of(labels.heading);
        // SAFETY: the heading's text is at 8, inside the item and aligned for it.
        unsafe {
            heading
                .0
                .as_mut_ptr()
                .add(8)
                .cast::<SharedString>()
                .write(name)
        };
        for item in [&mut divider, &mut heading] {
            trace(|| {
                format!(
                    "push {:#x} (list {}) item {}",
                    self.functions.push as usize,
                    words(list, 3),
                    words(item.address(), 4)
                )
            });
            // SAFETY: forwarded from the caller's contract; each item is moved once.
            unsafe { self.push(list, item.address()) };
            trace(|| format!("pushed: list {}", words(list, 3)));
        }
        for &page in pages {
            let icon = page
                .icon_of()
                .iter()
                .find_map(|wanted| rows.iter().find(|row| row.page == *wanted))
                .map_or(donor_icon, |row| row.icon);
            // SAFETY: forwarded from the caller's contract; `captures` is a box that passed
            // `looks_like_captures`, and its owner, the client's row, is still in the list.
            let mut item = unsafe {
                self.page_row(
                    captures,
                    page,
                    labels.page(page),
                    icon,
                    selected == Some(page),
                )
            };
            let table = &self.wrappers[usize::from(page.number())];
            // SAFETY: the vtable field of the row just built.
            unsafe {
                item.0
                    .as_mut_ptr()
                    .add(ROW_VTABLE)
                    .cast::<usize>()
                    .write((&raw const *table) as usize);
                trace(|| {
                    format!(
                        "push page {} item {}; vtable word {}",
                        page.number(),
                        words(item.address(), 4),
                        words(item.address() + ROW_VTABLE, 1)
                    )
                });
                self.push(list, item.address());
            }
        }
        trace(|| "section added".to_owned());
        Ok(())
    }

    /// Moves the item at `item` to the end of `list`.
    ///
    /// # Safety
    /// `list` must be a live `Vec<Item>` header of the client's, on its UI thread, and `item` an
    /// item's bytes, not used again.
    unsafe fn push(&self, list: usize, item: usize) {
        if !self.functions.push_grows {
            // SAFETY: forwarded from the caller's contract.
            return unsafe { (self.functions.push)(list, item) };
        }
        let header = list as *mut usize;
        // SAFETY: the header is `{cap, ptr, len}`. The client grows it as its render does, only
        // when it is full, so the buffer read after that has room for one more item.
        unsafe {
            let len = *header.add(2);
            if len == *header {
                (self.functions.push)(list, item);
            }
            let end = (*header.add(1) + len * ITEM_LEN) as *mut u8;
            std::ptr::copy_nonoverlapping(item as *const u8, end, ITEM_LEN);
            *header.add(2) = len + 1;
        }
    }

    /// The client's page rows of `list`, in order.
    fn page_rows(&self, mem: &dyn Memory, list: usize) -> Result<Vec<ClientRow>, SidebarError> {
        let capacity = read(mem, list)?;
        let items = read(mem, list + 8)?;
        let len = read(mem, list + 16)?;
        if items == 0 || items % 8 != 0 || len == 0 || len > capacity || len > MAX_ITEMS {
            return Err(SidebarError::NotAList);
        }
        let mut rows = Vec::new();
        for index in 0..len {
            let item = items + index * ITEM_LEN;
            let item = match read(mem, item)? as u32 {
                // A page row's kind is 0 or 1.
                0 | 1 => item,
                OPEN_ROW => read(mem, item + OPEN_ROW_BOX)?,
                _ => continue,
            };
            // The vtable tells a page row from other rows, and from a box that holds none.
            if mem.word(item + ROW_VTABLE) != Some(self.row_vtable) {
                continue;
            }
            let captures = read(mem, item + ROW_BOX)?;
            let page = read(mem, captures + self.captures.page)? as u8;
            let icon = read(mem, item + ROW_ICON)? as u16;
            rows.push(ClientRow {
                item,
                captures,
                page,
                icon,
            });
        }
        Ok(rows)
    }

    /// A row of PhoeCord's, built by the client with a counted copy of `captures` that goes to
    /// [`CARRIER`]. Its vtable is still the client's.
    ///
    /// # Safety
    /// As [`Sidebar::extend`]; `captures` is a live page row's.
    unsafe fn page_row(
        &self,
        captures: usize,
        page: PhoeCordPage,
        label: &'static str,
        icon: u16,
        selected: bool,
    ) -> Item {
        let layout = self.captures;
        let mut copy = Captures([0; CAPTURES_MAX]);
        let to = copy.0.as_mut_ptr() as usize;
        let id = page.element_id();
        // No capacity: the client copies the text and frees nothing.
        let mut id = RustString {
            capacity: 0,
            text: id.as_ptr(),
            len: id.len(),
        };
        let mut label = SharedString::of(label);
        let mut item = Item([0; ITEM_LEN]);
        // SAFETY: forwarded from the caller's contract. Each destination is as large as what is
        // written and aligned to 8 or more. The copy's counts pass to the box the builder makes.
        unsafe {
            trace(|| {
                format!(
                    "clone_context {:#x} (to, {captures:#x})",
                    self.functions.clone_context.map_or(0, |f| f as usize)
                )
            });
            match self.functions.clone_context {
                Some(clone) => clone(to, captures),
                None => clone_counted(to, captures, &layout),
            }
            trace(|| {
                format!(
                    "clone_weak {:#x}: weak {}",
                    self.functions.clone_weak as usize,
                    words(captures + layout.weak, 2)
                )
            });
            (self.functions.clone_weak)(to + layout.weak, captures + layout.weak);
            copy.0[layout.page] = carrier();
            trace(|| {
                format!(
                    "row {:#x}: copy {}",
                    self.functions.row as usize,
                    words(to, 12)
                )
            });
            (self.functions.row)(
                item.address(),
                (&raw mut id) as usize,
                (&raw mut label) as usize,
                usize::from(icon),
                usize::from(selected),
                0,
                copy.0.as_ptr() as usize,
            );
        }
        trace(|| format!("row built: item {}", words(item.address(), 22)));
        item
    }
}

/// What the client's context clone does, for a build whose render does it in its own code
/// (2.0.101652): counts each of the context's `Arc`s once more, then copies its words. Like
/// `Arc::clone`, it aborts on a count that overflowed.
///
/// # Safety
/// `from` must be a live context of `layout`, and `to` have room for `layout.weak` bytes; both
/// aligned to 8. The counts pass to the copy.
unsafe fn clone_counted(to: usize, from: usize, layout: &CaptureLayout) {
    for offset in layout.counted {
        // SAFETY: each counted pointer is a live `Arc`'s inner block, which starts with its
        // strong count; the client's own code changes it atomically too.
        let before = unsafe {
            let strong = *((from + offset) as *const *const AtomicUsize);
            (*strong).fetch_add(1, Ordering::Relaxed)
        };
        if before > isize::MAX as usize {
            std::process::abort();
        }
    }
    // SAFETY: from the caller's contract; the two do not overlap, `to` is PhoeCord's own buffer.
    unsafe { std::ptr::copy_nonoverlapping(from as *const u8, to as *mut u8, layout.weak) };
}

/// A page row of the client's, as read from the list.
struct ClientRow {
    item: usize,
    captures: usize,
    page: u8,
    icon: u16,
}

/// Room for an item, aligned like the client's stack temporaries.
#[repr(C, align(16))]
struct Item([u8; ITEM_LEN]);

impl Item {
    /// An item of `kind` with every other byte zero.
    fn of_kind(kind: u32) -> Item {
        let mut item = Item([0; ITEM_LEN]);
        item.0[..4].copy_from_slice(&kind.to_ne_bytes());
        item
    }

    fn address(&mut self) -> usize {
        self.0.as_mut_ptr() as usize
    }
}

#[repr(C, align(16))]
struct Captures([u8; CAPTURES_MAX]);

/// A `String` as the row builder reads it.
#[repr(C)]
struct RustString {
    capacity: usize,
    text: *const u8,
    len: usize,
}

fn read(mem: &dyn Memory, at: usize) -> Result<usize, SidebarError> {
    mem.word(at).ok_or(SidebarError::Unreadable)
}

/// Whether the box at `at` looks like a page row's click: a context tag of 0 or 1, the three
/// counted pointers there, and a page the client has.
fn looks_like_captures(mem: &dyn Memory, at: usize, layout: &CaptureLayout) -> bool {
    let pointer = |offset: usize| {
        mem.word(at + offset)
            .is_some_and(|word| word != 0 && word % 8 == 0)
    };
    mem.word(at).is_some_and(|tag| tag <= 1)
        && layout.counted.iter().all(|offset| pointer(*offset))
        && pointer(layout.weak + 8)
        && mem
            .word(at + layout.page)
            .is_some_and(|page| (page as u8) < CLIENT_PAGES)
}

/// The client's three call slots, which the wrappers end in.
static CLIENT_CALLS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

/// A wrapper of one call slot: `PAGE` is the number of PhoeCord's page, 0 for a client row.
unsafe extern "C-unwind" fn forward<const PAGE: u8, const SLOT: usize>(
    data: usize,
    window: usize,
    app: usize,
    fourth: usize,
) -> usize {
    // Before the client's click, which draws again. Nothing here may unwind into the client.
    let _ = std::panic::catch_unwind(|| {
        let page = PhoeCordPage::of_number(PAGE);
        SELECTION.select(page);
        let plugin = page.and_then(PhoeCordPage::plugin);
        if crate::ui::plugin_pages::selected(plugin) {
            // The plugin answers from its own thread: watch the next frames for it.
            // SAFETY: a click runs on the client's UI thread, outside a draw.
            unsafe { crate::hooks::modal::watch_page(window) };
        }
    });
    let client = CLIENT_CALLS[SLOT].load(Ordering::Acquire);
    // SAFETY: a wrapper is only installed after `wrappers` stored the client's own function for
    // this slot, which takes what the wrapper was given.
    unsafe { std::mem::transmute::<usize, CallFn>(client)(data, window, app, fourth) }
}

fn calls<const PAGE: u8>() -> [usize; 3] {
    [
        forward::<PAGE, 0> as CallFn as usize,
        forward::<PAGE, 1> as CallFn as usize,
        forward::<PAGE, 2> as CallFn as usize,
    ]
}

/// PhoeCord's vtables, made once for the client's one: the client rows' first, then each page's
/// at its number (1 to 8), so one more than there are pages.
fn wrappers(
    drop_in_place: usize,
    client: [usize; 3],
    size: usize,
) -> Result<&'static [VTable; 9], SidebarError> {
    static WRAPPERS: OnceLock<(usize, [usize; 3], usize, [VTable; 9])> = OnceLock::new();
    let (made_drop, made_for, made_size, tables) = WRAPPERS.get_or_init(|| {
        for (slot, call) in CLIENT_CALLS.iter().zip(client) {
            slot.store(call, Ordering::Release);
        }
        let table = |calls| VTable {
            drop_in_place,
            size,
            align: 8,
            calls,
        };
        let tables = [
            table(calls::<0>()),
            table(calls::<1>()),
            table(calls::<2>()),
            table(calls::<3>()),
            table(calls::<4>()),
            table(calls::<5>()),
            table(calls::<6>()),
            table(calls::<7>()),
            table(calls::<8>()),
        ];
        (drop_in_place, client, size, tables)
    });
    if (*made_drop, *made_for, *made_size) != (drop_in_place, client, size) {
        return Err(SidebarError::OtherVtable);
    }
    Ok(tables)
}

/// A `dyn Fn` vtable: drop glue, size, alignment, `call_once`, `call_mut`, `call`.
#[repr(C)]
struct VTable {
    drop_in_place: usize,
    size: usize,
    align: usize,
    calls: [usize; 3],
}

struct State {
    log: LogFn,
    breaker: Breaker,
    sidebar: Sidebar,
    host: Arc<Host>,
}

static STATE: OnceLock<State> = OnceLock::new();
#[cfg(windows)]
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static LOGGED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
/// # Safety
/// `list_function` must be the entry of the function the sidebar's render hands its finished list
/// to, in `r9`, of this running client ([`crate::found::SettingsSidebar`]), and `sidebar` made
/// from the same client.
pub unsafe fn prepare(
    set: &mut HookSet,
    list_function: usize,
    sidebar: Sidebar,
    host: Arc<Host>,
    log: LogFn,
) -> Result<(), HookError> {
    keep_state(sidebar, host, log)?;
    // SAFETY: forwarded from the caller's contract; `entry` restores every argument register
    // and jumps to the original with the stack as it was.
    let hook = unsafe { set.add(list_function as *const (), entry as *const ()) }?;
    ORIGINAL.store(hook.original() as usize, Ordering::Release);
    Ok(())
}

fn keep_state(sidebar: Sidebar, host: Arc<Host>, log: LogFn) -> Result<(), HookError> {
    let state = State {
        log,
        breaker: Breaker::new("settings_sidebar"),
        sidebar,
        host,
    };
    if STATE.set(state).is_err() {
        return Err(HookError::Detour(
            "the settings sidebar hook is already prepared".into(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
/// The slot the redirected list call (2.0.x) dispatches through: Control Flow Guard's
/// `__guard_dispatch_icall_fptr`, which checks `rax` and jumps to it.
static LIST_SLOT: AtomicUsize = AtomicUsize::new(0);

/// [`prepare`] for a build that inlines the list's function into the render (2.0.x): the
/// section is added at the render's own call of the list's method instead
/// (`crate::found::SidebarList::Call`). Only keeps the state: [`redirect_list_call`] patches
/// the call once the other hooks are in.
pub fn prepare_list_call(sidebar: Sidebar, host: Arc<Host>, log: LogFn) -> Result<(), HookError> {
    keep_state(sidebar, host, log)
}

/// `call qword ptr [rip + disp32]`'s slot, read from its six bytes at `site`.
pub fn call_slot(site: usize, code: [u8; 6]) -> Option<usize> {
    let [0xFF, 0x15, a, b, c, d] = code else {
        return None;
    };
    let disp = i32::from_le_bytes([a, b, c, d]) as isize;
    (site + 6).checked_add_signed(disp)
}

/// The six bytes that replace the slot call at `site`: `call rel32` to `stub`, then a `nop`, so
/// the callee returns to the `nop` and then to the instruction after the old call.
pub fn call_patch(site: usize, stub: usize) -> Option<[u8; 6]> {
    let rel = i32::try_from((stub as i64).checked_sub(site as i64 + 5)?).ok()?;
    let [a, b, c, d] = rel.to_le_bytes();
    Some([0xE8, a, b, c, d, 0x90])
}

#[cfg(windows)]
/// Points the render's list call at `site` (`call qword ptr [rip + slot]`) to [`list_call_entry`]
/// through a stub within its reach. Called after [`prepare_list_call`], once every other hook of
/// the section is installed.
///
/// # Safety
/// `site` must be the list call of this running client's sidebar render
/// (`crate::found::SettingsSidebar` with `SidebarList::Call`), and [`prepare_list_call`] done.
pub unsafe fn redirect_list_call(site: usize) -> Result<(), HookError> {
    use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
    use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    if STATE.get().is_none() {
        return Err(HookError::Detour(
            "the settings sidebar list call has no state".into(),
        ));
    }
    let mut code = [0u8; 6];
    if !ProcessMemory.read(site, &mut code) {
        return Err(HookError::Detour("the list call cannot be read".into()));
    }
    let slot = call_slot(site, code).ok_or_else(|| {
        HookError::Detour(format!(
            "the list call is not a call [rip + slot] ({code:02x?})"
        ))
    })?;
    if ProcessMemory
        .word(slot)
        .is_none_or(|dispatch| dispatch == 0)
    {
        return Err(HookError::Detour(format!(
            "the list call's slot {slot:#x} holds no function"
        )));
    }
    LIST_SLOT.store(slot, Ordering::Release);
    let stub = alloc_near(site)
        .ok_or_else(|| HookError::Detour("no memory within reach of the list call".into()))?;
    // `jmp qword ptr [rip + 0]` followed by the absolute address.
    let mut jump = [0u8; 14];
    jump[..6].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    jump[6..].copy_from_slice(&(list_call_entry as *const () as u64).to_le_bytes());
    // SAFETY: `stub` is a fresh read-write-execute page of ours, at least 14 bytes.
    unsafe { std::ptr::copy_nonoverlapping(jump.as_ptr(), stub as *mut u8, jump.len()) };
    let patch = call_patch(site, stub)
        .ok_or_else(|| HookError::Detour("the stub is out of a call's reach".into()))?;
    let patched = crate::hook::while_suspended(&[site], || {
        let mut old_protect = 0;
        // SAFETY: six bytes of the client's code at `site`, made writable for the write and
        // restored; every other thread is suspended and none is inside the instruction.
        unsafe {
            if VirtualProtect(
                site as *const _,
                patch.len(),
                PAGE_EXECUTE_READWRITE,
                &mut old_protect,
            ) == 0
            {
                return false;
            }
            std::ptr::copy_nonoverlapping(patch.as_ptr(), site as *mut u8, patch.len());
            let mut tmp = 0;
            VirtualProtect(site as *const _, patch.len(), old_protect, &mut tmp);
            FlushInstructionCache(GetCurrentProcess(), site as *const _, patch.len());
        }
        true
    })?;
    if !patched {
        return Err(HookError::Detour(
            "the list call could not be made writable".into(),
        ));
    }
    Ok(())
}

#[cfg(windows)]
/// Where the redirected list call lands, through the stub: the call's return address is on the
/// stack and its first stack argument, the list, is 0x28 above it. Five pushes and
/// `sub rsp, 0x20` keep the stack aligned for the call; every argument register and `rax` (the
/// method Control Flow Guard's dispatch checks and jumps to) are restored and the dispatch is
/// jumped to with the stack as the call left it, so the method returns to the call's next byte.
#[unsafe(naked)]
unsafe extern "C" fn list_call_entry() {
    std::arch::naked_asm!(
        "push rax",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "sub rsp, 0x20",
        "mov rcx, qword ptr [rsp + 0x70]",
        "call {hook}",
        "add rsp, 0x20",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "mov r11, qword ptr [rip + {slot}]",
        "jmp qword ptr [r11]",
        hook = sym on_entry,
        slot = sym LIST_SLOT,
    );
}

#[cfg(windows)]
/// A read-write-execute page within ±2 GiB of `near` (64 KiB steps, nearest first).
fn alloc_near(near: usize) -> Option<usize> {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc,
    };
    const STEP: usize = 0x1_0000;
    const RANGE: usize = 0x7000_0000;
    let base = near & !(STEP - 1);
    for k in 1..RANGE / STEP {
        for addr in [base.checked_sub(k * STEP), base.checked_add(k * STEP)]
            .into_iter()
            .flatten()
        {
            // SAFETY: plain Win32 call; asking for a fixed address fails harmlessly when taken.
            let p = unsafe {
                VirtualAlloc(
                    addr as *const _,
                    STEP,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_EXECUTE_READWRITE,
                )
            };
            if !p.is_null() {
                return Some(p as usize);
            }
        }
    }
    None
}

#[cfg(windows)]
/// The list is the fourth argument. Four pushes and `sub rsp, 0x28` leave the stack aligned for
/// the call; the original is then jumped to, so its stack arguments are where it looks for them.
#[unsafe(naked)]
unsafe extern "C" fn entry() {
    std::arch::naked_asm!(
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "sub rsp, 0x28",
        "mov rcx, r9",
        "call {hook}",
        "add rsp, 0x28",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "jmp qword ptr [rip + {original}]",
        hook = sym on_entry,
        original = sym ORIGINAL,
    );
}

static ENTERED: AtomicBool = AtomicBool::new(false);

/// The log of the live trace (`PHOECORD_DIAG_TRACE` set): every call and pointer the section
/// uses is written just before it is used, so a crash leaves the last thing tried.
static TRACE: OnceLock<LogFn> = OnceLock::new();

/// The log, always: the few lines that say what the client's sidebar held.
static LOG: OnceLock<LogFn> = OnceLock::new();
static ROWS_LOGGED: AtomicBool = AtomicBool::new(false);

fn trace(line: impl FnOnce() -> String) {
    if let Some(log) = TRACE.get() {
        log(&format!("settings trace: {}", line()));
    }
}

fn words(at: usize, count: usize) -> String {
    (0..count)
        .map(|i| match ProcessMemory.word(at + i * 8) {
            Some(w) => format!("{w:#x}"),
            None => "??".to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Called with the sidebar's finished list, before the original takes it.
extern "C" fn on_entry(list: usize) {
    let Some(state) = STATE.get() else { return };
    let _ = LOG.set(state.log.clone());
    if std::env::var_os("PHOECORD_DIAG_TRACE").is_some() {
        let _ = TRACE.set(state.log.clone());
    }
    if !ENTERED.swap(true, Ordering::Relaxed) {
        (state.log)("settings sidebar: list hook entered (first call, before the original)");
    }
    if super::diag::sidebar() == super::diag::Mode::Pass {
        return;
    }
    state
        .breaker
        .guard(&state.log, || (), || add_section(state, list));
}

fn add_section(state: &State, list: usize) {
    let Some(labels) = state.host.sidebar_labels() else {
        return;
    };
    let pages = state.host.sidebar_pages();
    // SAFETY: forwarded from `prepare`'s contract. This is the client's UI thread, inside the
    // sidebar's render, and the list has not been given to the original yet.
    let added = unsafe {
        state
            .sidebar
            .extend(&ProcessMemory, list, &labels, &pages, SELECTION.current())
    };
    if !LOGGED.swap(true, Ordering::Relaxed) {
        (state.log)(&match added {
            Ok(()) => "settings sidebar: PhoeCord's section added".to_string(),
            Err(e) => format!("settings sidebar: nothing added ({e:?})"),
        });
    }
}

/// The method the render's `call reg` was to reach, kept by the stub that loads it (Linux), or by
/// the stub its `blr` calls (macOS).
#[cfg(any(target_os = "linux", target_os = "macos"))]
static LIST_TARGET: AtomicUsize = AtomicUsize::new(0);

/// How far around the render's `blr` the branches are read: none may land on it, since it becomes
/// the second word of the redirect.
#[cfg(target_os = "macos")]
const BRANCH_WINDOW: usize = 0x4_0000;

/// Whether a branch in the `code` read at `at` lands on `site`.
#[cfg(target_os = "macos")]
pub fn lands_on(code: &[u8], at: usize, site: usize) -> bool {
    use phoecord_sigs::arm64::{Insn, decode_all};
    decode_all(code, at).any(|(_, insn)| match insn {
        Insn::B { target }
        | Insn::Bl { target }
        | Insn::BCond { target, .. }
        | Insn::Cbz { target, .. }
        | Insn::Tbz { target, .. } => target == site,
        _ => false,
    })
}

/// The stub's observer: the list is the call's fourth argument (`x3`).
#[cfg(target_os = "macos")]
extern "C" fn list_observed(_ctx: usize, regs: &phoecord_sigs::arm64::Regs) {
    on_entry(regs.x[3] as usize);
}

/// Points the render's list call (macOS, `blr xN` at `site`, the list in `x3`) at PhoeCord's
/// section: the call and the instruction before it become `adrp x16, stub; blr x16`, and the stub
/// runs that instruction, keeps the method, lets [`on_entry`] see the list and jumps on with every
/// argument register as the call had them. `image_end` is where the client's image ends: the stub
/// is placed after it, within `adrp`'s reach. Called after [`prepare_list_call`], once every other
/// hook of the section is installed.
///
/// # Safety
/// `site` must be that call of this running client's sidebar render
/// (`crate::found::SidebarList::Register`), and [`prepare_list_call`] done.
#[cfg(target_os = "macos")]
pub unsafe fn redirect_blr(site: usize, image_end: usize) -> Result<(), HookError> {
    use crate::macos::detour;
    use phoecord_sigs::arm64::{Insn, call_site_patch, call_site_stub, decode};
    let fail = |why: &str| Err(HookError::Detour(why.to_owned()));
    if STATE.get().is_none() {
        return fail("the settings sidebar list call has no state");
    }
    let displaced_at = site - 4;
    let mut words = [0u8; 8];
    if !ProcessMemory.read(displaced_at, &mut words) {
        return fail("the list call is not readable");
    }
    let displaced = u32::from_le_bytes([words[0], words[1], words[2], words[3]]);
    let call = u32::from_le_bytes([words[4], words[5], words[6], words[7]]);
    let Insn::Blr { rn } = decode(call, site) else {
        return fail("the list call is not a blr");
    };
    let mut around = vec![0u8; 2 * BRANCH_WINDOW];
    let from = site - BRANCH_WINDOW;
    if !ProcessMemory.read(from, &mut around) {
        return fail("the code around the list call is not readable");
    }
    if lands_on(&around, from, site) {
        return fail("a branch lands on the list call");
    }
    let Some(stub) = call_site_stub(
        displaced,
        u32::from(rn),
        (&raw const LIST_TARGET) as usize,
        list_observed as *const () as usize,
        0,
    ) else {
        return fail("the instruction before the list call cannot move");
    };
    let stub = detour::place_code_near(displaced_at, image_end, &stub)
        .map_err(|e| HookError::Detour(format!("{e:?}")))?;
    let Some(patch) = call_site_patch(displaced_at, stub) else {
        return fail("the stub is out of adrp's reach");
    };
    // SAFETY: the two words are this client's own code, `patch_code` writes them with every other
    // thread held and none between them, and no branch lands on the second (`lands_on`).
    unsafe { detour::patch_code(displaced_at, &patch) }
}

/// The 64-bit register number (0 = `rax` .. 15 = `r15`) of `reg`, or `None`.
#[cfg(target_os = "linux")]
fn gpr64(reg: iced_x86::Register) -> Option<u8> {
    use iced_x86::Register;
    let n = (reg as u32).checked_sub(Register::RAX as u32)?;
    (n < 16).then_some(n as u8)
}

/// The instruction that loads the register a `call reg` at `site` calls through, from memory
/// (not `rip`-relative) and at least 5 bytes long: `(address, its bytes, the register)`. `code`
/// starts at address `at` and holds the call. The streams decoded from up to `0x100` bytes before
/// the call that land on it are tried, the longest first; between the load and the call nothing
/// writes the register and nothing branches.
#[cfg(target_os = "linux")]
pub fn dyn_call_load(code: &[u8], at: usize, site: usize) -> Option<(usize, Vec<u8>, u8)> {
    use iced_x86::{Decoder, DecoderOptions, FlowControl, Mnemonic, OpKind, Register};
    let offset = site.checked_sub(at)?;
    let call =
        Decoder::with_ip(64, code.get(offset..)?, site as u64, DecoderOptions::NONE).decode();
    if call.mnemonic() != Mnemonic::Call || call.op0_kind() != OpKind::Register {
        return None;
    }
    let reg = call.op0_register();
    let number = gpr64(reg)?;
    // `r11` carries the method's address in the stub.
    if reg == Register::R11 {
        return None;
    }
    for back in (8..=0x100usize.min(offset)).rev() {
        let start = offset - back;
        let mut decoder = Decoder::with_ip(
            64,
            &code[start..offset],
            (at + start) as u64,
            DecoderOptions::NONE,
        );
        let mut found = None;
        let mut whole = true;
        while decoder.can_decode() {
            let ins = decoder.decode();
            if ins.is_invalid() {
                whole = false;
                break;
            }
            let writes_reg = ins.op_count() > 0
                && ins.op0_kind() == OpKind::Register
                && ins.op0_register().full_register() == reg;
            if ins.mnemonic() == Mnemonic::Mov
                && writes_reg
                && ins.op1_kind() == OpKind::Memory
                && !ins.is_ip_rel_memory_operand()
                && ins.memory_base() != Register::None
                && ins.len() >= 5
            {
                let from = ins.ip() as usize - at;
                found = Some((ins.ip() as usize, code[from..from + ins.len()].to_vec()));
            } else if found.is_some()
                && (writes_reg || ins.flow_control() != FlowControl::Next)
                && ins.mnemonic() != Mnemonic::Push
            {
                found = None;
            }
        }
        // The stream must end exactly at the call.
        if whole
            && decoder.position() == back
            && let Some((address, bytes)) = found
        {
            return Some((address, bytes, number));
        }
    }
    None
}

/// The stub the load at the render's list call becomes a call of: the load itself, the method
/// kept in `slot` through `r11`, then [`list_dyn_entry`] put in the register in its place.
#[cfg(target_os = "linux")]
pub fn dyn_stub(load: &[u8], reg: u8, slot: usize, entry: usize) -> Vec<u8> {
    let mut b = load.to_vec();
    // movabs r11, slot
    b.extend([0x49, 0xBB]);
    b.extend((slot as u64).to_le_bytes());
    // mov [r11], reg
    b.extend([
        0x49 | if reg >= 8 { 0x04 } else { 0 },
        0x89,
        0x03 | ((reg & 7) << 3),
    ]);
    // movabs reg, entry
    b.extend([0x48 | if reg >= 8 { 0x01 } else { 0 }, 0xB8 + (reg & 7)]);
    b.extend((entry as u64).to_le_bytes());
    // ret
    b.push(0xC3);
    b
}

/// Points the render's list call (Linux, `call reg`, the list in `r8`) at [`list_dyn_entry`]: the
/// instruction at `load` that loads the register ([`dyn_call_load`]: `bytes`, register `reg`)
/// becomes a call of a stub that runs it, keeps the method and puts the entry there instead.
/// Called after [`prepare_list_call`], once every other hook of the section is installed.
///
/// # Safety
/// `load` must be that load of this running client's sidebar render
/// (`crate::found::SidebarList::Register`), and [`prepare_list_call`] done.
#[cfg(target_os = "linux")]
pub unsafe fn redirect_dyn_call(load: usize, bytes: &[u8], reg: u8) -> Result<(), HookError> {
    if STATE.get().is_none() {
        return Err(HookError::Detour(
            "the settings sidebar list call has no state".into(),
        ));
    }
    let stub = dyn_stub(
        bytes,
        reg,
        (&raw const LIST_TARGET) as usize,
        list_dyn_entry as *const () as usize,
    );
    let page = crate::linux::detour::near_page(load, &stub, libc::PROT_READ | libc::PROT_EXEC)?;
    let rel = crate::linux::detour::rel32(load + 5, page)
        .ok_or_else(|| HookError::Detour("the stub is out of a call's reach".into()))?;
    let mut patch = vec![0xE8];
    patch.extend(rel.to_le_bytes());
    patch.resize(bytes.len(), 0x90);
    // SAFETY: the load is one whole instruction of the client's, replaced by a call of the stub
    // (which runs it) and `nop`s up to its length; nothing branches between it and the call
    // (`dyn_call_load`).
    unsafe { crate::linux::detour::patch_code(load, load, &patch) }
}

/// Where the render's list call lands on Linux: every argument register (and `xmm0`..`xmm7`) is
/// kept while [`on_entry`] sees the list (`r8`), then the method the stub kept is jumped to with
/// the stack as the call left it. Six pushes and `sub rsp, 0x88` keep the stack aligned.
#[cfg(target_os = "linux")]
#[unsafe(naked)]
unsafe extern "C" fn list_dyn_entry() {
    std::arch::naked_asm!(
        "push rdi",
        "push rsi",
        "push rdx",
        "push rcx",
        "push r8",
        "push r9",
        "sub rsp, 0x88",
        "movdqu [rsp], xmm0",
        "movdqu [rsp + 0x10], xmm1",
        "movdqu [rsp + 0x20], xmm2",
        "movdqu [rsp + 0x30], xmm3",
        "movdqu [rsp + 0x40], xmm4",
        "movdqu [rsp + 0x50], xmm5",
        "movdqu [rsp + 0x60], xmm6",
        "movdqu [rsp + 0x70], xmm7",
        "mov rdi, r8",
        "call {hook}",
        "movdqu xmm0, [rsp]",
        "movdqu xmm1, [rsp + 0x10]",
        "movdqu xmm2, [rsp + 0x20]",
        "movdqu xmm3, [rsp + 0x30]",
        "movdqu xmm4, [rsp + 0x40]",
        "movdqu xmm5, [rsp + 0x50]",
        "movdqu xmm6, [rsp + 0x60]",
        "movdqu xmm7, [rsp + 0x70]",
        "add rsp, 0x88",
        "pop r9",
        "pop r8",
        "pop rcx",
        "pop rdx",
        "pop rsi",
        "pop rdi",
        "mov r11, qword ptr [rip + {target}]",
        "jmp r11",
        hook = sym on_entry,
        target = sym LIST_TARGET,
    );
}

/// A click closure's call, as Windows x64 passes it: the box, the window, the app (and a fourth
/// register passed through).
type CallFn = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;

#[cfg(test)]
mod list_call_tests {
    use super::{call_patch, call_slot};

    #[test]
    fn the_slot_of_a_rip_call_is_read_from_its_displacement() {
        // Stable 2.0.101321: `call qword ptr [rip + 0x176bec91]` at 0x1402f7c79.
        let code = [0xFF, 0x15, 0x91, 0xEC, 0x6B, 0x17];
        assert_eq!(call_slot(0x1_402f_7c79, code), Some(0x1_579b_6910));
        // A negative displacement.
        let back = [0xFF, 0x15, 0xF0, 0xFF, 0xFF, 0xFF];
        assert_eq!(call_slot(0x1000, back), Some(0x1000 + 6 - 0x10));
        // Not a `call [rip + slot]`: a `call rel32`, a `jmp [rip + slot]`.
        assert_eq!(call_slot(0x1000, [0xE8, 0, 0, 0, 0, 0x90]), None);
        assert_eq!(call_slot(0x1000, [0xFF, 0x25, 0, 0, 0, 0]), None);
    }

    #[test]
    fn the_patch_calls_the_stub_and_returns_to_a_nop() {
        let patch = call_patch(0x1_0000_0000, 0x1_0001_0000).unwrap();
        assert_eq!(patch[0], 0xE8);
        assert_eq!(patch[5], 0x90);
        let rel = i32::from_le_bytes([patch[1], patch[2], patch[3], patch[4]]);
        assert_eq!(0x1_0000_0000_i64 + 5 + i64::from(rel), 0x1_0001_0000);
        // Below the call too.
        let below = call_patch(0x1_0001_0000, 0x1_0000_0000).unwrap();
        let rel = i32::from_le_bytes([below[1], below[2], below[3], below[4]]);
        assert_eq!(0x1_0001_0000_i64 + 5 + i64::from(rel), 0x1_0000_0000);
        // Out of a call's reach.
        assert_eq!(call_patch(0x1_0000_0000, 0x3_0000_0000), None);
    }
}

#[cfg(test)]
mod stand_in;
#[cfg(test)]
mod tests;

#[cfg(all(test, target_os = "macos"))]
mod macos_tests {
    use super::lands_on;

    #[test]
    fn a_branch_onto_the_call_is_seen() {
        // b #8 at 0x1000 lands on 0x1008; cbz x0, #4 at 0x1004 lands on 0x1008 too.
        let b = 0x1400_0002u32.to_le_bytes();
        let cbz = 0xB400_0020u32.to_le_bytes();
        let nop = 0xD503_201Fu32.to_le_bytes();
        assert!(lands_on(&[b, nop].concat(), 0x1000, 0x1008));
        assert!(lands_on(&[nop, cbz].concat(), 0x1000, 0x1008));
        assert!(!lands_on(&[nop, nop].concat(), 0x1000, 0x1008));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod dyn_call_tests {
    use super::{dyn_call_load, dyn_stub};
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, Register};

    /// Linux 2.0.101321 from 0xac96144 to the end of the list call, `call r10` at 0xac961d0: the
    /// method is loaded into `r10` at 0xac96160 (`mov r10, [rcx+0x130]`).
    const RENDER: [u8; 0x8f] = [
        0x48, 0x8B, 0x4C, 0x24, 0x48, 0x48, 0x85, 0xC9, 0x0F, 0x84, 0xAC, 0x00, 0x00, 0x00, 0x48,
        0x8B, 0x44, 0x24, 0x38, 0x48, 0x85, 0xC0, 0x0F, 0x84, 0x9E, 0x00, 0x00, 0x00, 0x4C, 0x8B,
        0x91, 0x30, 0x01, 0x00, 0x00, 0x48, 0x8B, 0x54, 0x24, 0x40, 0x48, 0x8B, 0x4A, 0x10, 0x48,
        0xFF, 0xC9, 0x48, 0x83, 0xE1, 0xF0, 0x48, 0x8D, 0x34, 0x08, 0x48, 0x83, 0xC6, 0x10, 0x48,
        0x8B, 0x84, 0x24, 0xD8, 0x01, 0x00, 0x00, 0x48, 0x8D, 0x8C, 0x24, 0xC0, 0x12, 0x00, 0x00,
        0x48, 0x89, 0x41, 0x10, 0x0F, 0x10, 0x84, 0x24, 0xC8, 0x01, 0x00, 0x00, 0x0F, 0x29, 0x01,
        0x48, 0x8B, 0x84, 0x24, 0xD0, 0x00, 0x00, 0x00, 0x4C, 0x8D, 0x84, 0x24, 0x00, 0x0A, 0x00,
        0x00, 0x49, 0x89, 0x40, 0x10, 0x0F, 0x10, 0x84, 0x24, 0xC0, 0x00, 0x00, 0x00, 0x41, 0x0F,
        0x29, 0x00, 0x48, 0x83, 0xEC, 0x08, 0x48, 0x8D, 0xBC, 0x24, 0x38, 0x03, 0x00, 0x00, 0x4C,
        0x8B, 0x4C, 0x24, 0x18, 0x53, 0x41, 0xFF, 0xD2,
    ];
    const AT: usize = 0xac96144;

    #[test]
    fn the_load_of_the_list_calls_register_is_found() {
        let (load, bytes, reg) = dyn_call_load(&RENDER, AT, 0xac961d0).unwrap();
        assert_eq!(load, 0xac96160);
        assert_eq!(bytes, [0x4C, 0x8B, 0x91, 0x30, 0x01, 0x00, 0x00]);
        assert_eq!(reg, 10);
        // Not a `call reg` there: nothing.
        assert_eq!(dyn_call_load(&RENDER, AT, 0xac96160), None);
    }

    #[test]
    fn a_load_the_register_is_overwritten_after_is_not_taken() {
        // `mov r10, [rcx+0x130]; mov r10, rax; call r10`.
        let code = [
            0x4C, 0x8B, 0x91, 0x30, 0x01, 0x00, 0x00, 0x49, 0x89, 0xC2, 0x41, 0xFF, 0xD2,
        ];
        assert_eq!(dyn_call_load(&code, 0x1000, 0x100a), None);
    }

    #[test]
    fn the_stub_loads_keeps_and_replaces_the_register() {
        let load = [0x4C, 0x8B, 0x91, 0x30, 0x01, 0x00, 0x00];
        let stub = dyn_stub(&load, 10, 0x1122_3344_5566_7788, 0x99AA_BBCC_DDEE_FF00);
        let all: Vec<_> = Decoder::with_ip(64, &stub, 0x1000, DecoderOptions::NONE)
            .into_iter()
            .collect();
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].op0_register(), Register::R10);
        assert_eq!(
            (all[1].op0_register(), all[1].immediate64()),
            (Register::R11, 0x1122_3344_5566_7788)
        );
        assert_eq!(all[2].memory_base(), Register::R11);
        assert_eq!(all[2].op1_register(), Register::R10);
        assert_eq!(
            (all[3].op0_register(), all[3].immediate64()),
            (Register::R10, 0x99AA_BBCC_DDEE_FF00)
        );
        assert_eq!(all[4].mnemonic(), Mnemonic::Ret);
        // A low register: `rax`.
        let low = dyn_stub(&[0x48, 0x8B, 0x80, 0x30, 0x01, 0x00, 0x00], 0, 1, 2);
        let all: Vec<_> = Decoder::with_ip(64, &low, 0, DecoderOptions::NONE)
            .into_iter()
            .collect();
        assert_eq!(all[2].op1_register(), Register::RAX);
        assert_eq!(all[3].op0_register(), Register::RAX);
    }
}
