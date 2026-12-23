//! Adding children to the element a view's render returned: the one wrap every UI surface
//! shares. It uses the client's own GPUI functions ([`crate::found::ElementBuilders`] and
//! [`crate::found::ElementText`]), as the private recon note
//! `re-2-3-10-render-abi-2026-11-29.md` (static, 0.1.0.2208) gives them:
//!
//! 1. a render leaves an `AnyElement` of four words in its output: arena, data, vtable, zero.
//!    Check this for your view's render before you wrap it (done for `ProfileView`);
//! 2. `div(out, location)` writes a `Div` handle of `0x88` bytes;
//! 3. a child, an `AnyElement`, is moved onto the children at [`CHILDREN`] of a `Div`;
//! 4. `into_any_element(out, div)` consumes the `Div`;
//! 5. text is `into_any_element` of a 24-byte `SharedString`, used here only in its
//!    `&'static str` form.
//!
//! So the output is read, put into a new unstyled `Div` before PhoeCord's [`Child`]ren, and that
//! `Div` is written back as the output.
//!
//! # Using it
//!
//! Build [`Builders`] once ([`Builders::at`], then [`Builders::with_text`] if the surface writes
//! text), and in a hook's `after` call [`Builders::append`] with the children. Text made at run
//! time goes through [`intern`] first.
//!
//! # Marking
//!
//! [`Builders::mark`] also strikes the client's element through and dims it, and keeps lines
//! invisible until the pointer is over the whole thing. With [`Builders::with_styling`] it writes
//! a few fields of the fresh `Div`s it makes, as the private recon note
//! `re-2-3-4-style-and-hover-2026-11-30.md` (static, 0.1.0.2208) gives them: the base style's
//! strike-through and opacity, a group name on the outer `Div`, and on the hidden one a
//! `group_hover` style in a box from the client's allocator, which the client frees with the
//! element. A hover can change how a `Div` is painted, not the room it takes: the hidden lines
//! keep theirs. A `Div` whose fields do not look fresh is not written into; its lines are then
//! shown unstyled. Without styling everything is shown and nothing is struck through.
//!
//! **Not run on Phoenix** (2.5.1): whether the client's message text takes the inherited
//! strike-through is not known.
//!
//! # PhoeCord's own divs
//!
//! [`Builders::block`] builds a `div` of PhoeCord's own for its pages (2.3.24): layout and colours
//! ([`crate::hooks::style`], with [`Builders::with_layout`]) and a click
//! ([`crate::hooks::click`], with [`Builders::with_clicks`]). What cannot be done is left out and
//! said in [`Built`]. [`Builders::text_input`] ([`Builders::with_inputs`]) is a child too: the
//! client's text field ([`crate::hooks::input`]).

use crate::div_layout::{Groups, NAME_LEN};
use crate::hooks::abi::Memory;
use crate::hooks::click::Clicks;
use crate::hooks::input::{Draw, Fields, Inputs};
use crate::hooks::style::{self, Style};
use phoecord_sigs::locate::gpui_layout::DivLayout;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Where a `Div` keeps its children: the first argument of the push.
pub const CHILDREN: usize = 0x40;

/// Size of a `StyleRefinement`; its alignment is 8.
pub(crate) const STYLE_SIZE: usize = 0x280;
/// In a `StyleRefinement`: the strike-through's tag (`u32`; 0 is on with the text's colour, 2 is
/// unset).
const STYLE_STRIKE: usize = 0x40;
/// The strike-through's thickness (`f32`).
const STYLE_STRIKE_THICKNESS: usize = 0x54;
/// The opacity's tag (`u32`; 0 is unset, 1 set); the `f32` is four bytes after it.
const STYLE_OPACITY: usize = 0x100;
/// In a `StyleRefinement`: the insets from the top and the right, and the width and height,
/// each an `Option<Length>`: a `u32` tag ([`PIXELS`], [`RELATIVE`], [`NO_LENGTH`] for `None`)
/// and an `f32`.
const STYLE_TOP: usize = 0x1c8;
const STYLE_RIGHT: usize = 0x1d0;
/// The inset's third edge: GPUI's `Edges` run top, right, bottom, left (between `STYLE_RIGHT` and
/// `STYLE_WIDTH`).
const STYLE_BOTTOM: usize = 0x1d8;
/// The inset's fourth edge (the left one was unset on the account panel's root, read live on
/// 0.1.0.2208, 2026-12-04).
const STYLE_LEFT: usize = 0x1e0;
pub(crate) const STYLE_WIDTH: usize = 0x1e8;
pub(crate) const STYLE_HEIGHT: usize = 0x1f0;
/// A length in pixels.
pub(crate) const PIXELS: u32 = 0;
/// A length in rems: Discord's zoom changes the rem (16 px at 100 %).
pub(crate) const REMS: u32 = 1;
/// A length as a part of the parent's (`1.0` is all of it).
pub(crate) const RELATIVE: u32 = 2;
const NO_LENGTH: u32 = 0xffff_fffe;
/// In a `StyleRefinement`: the position, one byte: [`ABSOLUTE`], or [`NO_POSITION`].
const STYLE_POSITION: usize = 0x275;
/// `Display` and `FlexDirection`, one byte each (as `hooks::style` writes them).
const STYLE_DISPLAY: usize = 0x277;
const STYLE_DIRECTION: usize = 0x278;
pub(crate) const FLEX_DISPLAY: u8 = 1;
const COLUMN: u8 = 1;
pub(crate) const ABSOLUTE: u8 = 1;
const NO_POSITION: u8 = 2;
/// In a `Div`'s interactivity: the byte (0 unset) that stops a hit from reaching what is under
/// the `Div`, as `occlude()` does (its `HitboxBehavior`, `BlockMouse` = 1). Found live on
/// 0.1.0.2208 (ken, 2026-12-04): with 1 here a block over the title bar's drag area made
/// `WM_NCHITTEST` answer "client" and a click reached the switch in it; the byte at 0x4d9
/// written before did neither.
#[cfg(test)]
const BLOCKS_HITS: usize = crate::div_layout::FIRST.groups.blocks_hits;

/// Where the running build keeps [`GROUP`], [`GROUP_HOVER`] and [`BLOCKS_HITS`] in a `Div`'s
/// interactivity (`crate::div_layout`); `None`, said once in the log, where that is not known:
/// then nothing is written there. 2.0.101321 moved the byte to `0x4e7` (the interactivity grew by
/// a word in its tail), Stable 2.0.101989 all three by `0x38`, where the fixed offsets wrote over
/// its element id.
fn groups() -> Option<Groups> {
    static AT: OnceLock<Option<Groups>> = OnceLock::new();
    // Before the locators have run, and where they cannot read the client: the signature table's
    // builds.
    let Some(layouts) = crate::structural::layouts() else {
        return Some(crate::div_layout::FIRST.groups);
    };
    *AT.get_or_init(|| {
        crate::div_layout::groups(layouts, crate::structural::build())
            .map_err(|e| {
                crate::log::Logger::from_env().log(&format!(
                    "element: no hover groups and no blocks that stop a click on this build ({e})"
                ));
            })
            .ok()
    })
}

/// What keeps this build's `Div` from the handles PhoeCord makes it in, if anything: it is larger
/// than their room, or keeps its children elsewhere.
pub fn div_moved(div: &DivLayout) -> Option<String> {
    if div.size > DIV_ROOM {
        return Some(format!(
            "a Div is {:#x} bytes, PhoeCord has room for {DIV_ROOM:#x}",
            div.size
        ));
    }
    (div.children != CHILDREN).then(|| {
        format!(
            "a Div's children are at {:#x}, PhoeCord's are at {CHILDREN:#x}",
            div.children
        )
    })
}

/// In a `Div`'s interactivity: its group's name, a `SharedString` whose first byte `0xff` is
/// unset.
#[cfg(test)]
const GROUP: usize = crate::div_layout::FIRST.groups.group;
/// The group hover style: the group's name, unset as [`GROUP`], then at [`GROUP_HOVER_STYLE`]
/// a boxed `StyleRefinement`.
#[cfg(test)]
const GROUP_HOVER: usize = crate::div_layout::FIRST.groups.hover;
#[cfg(test)]
const GROUP_HOVER_STYLE: usize = GROUP_HOVER + NAME_LEN;

/// The group of a marked element and of the lines it reveals. The client keeps a stack for each
/// name, so every marked element may use the same one.
pub const HOVER_GROUP: &str = "phoecord-marked";
/// How opaque a struck element stays.
pub const STRUCK_OPACITY: f32 = 0.6;
/// The group of a veiled element ([`Builders::veil`]), apart from [`HOVER_GROUP`] so that the
/// two can sit one inside the other.
pub const VEIL_GROUP: &str = "phoecord-veiled";
/// How opaque a veiled element is until hovered: enough to see that something is there, not
/// what.
pub const VEILED_OPACITY: f32 = 0.03;

/// A function of two pointers, which all three builders are on Windows x64.
pub type Two = unsafe extern "C-unwind" fn(usize, usize);

/// The client's functions an element is built with.
#[derive(Clone, Copy)]
pub struct Builders {
    /// `div(out, location)`.
    pub div: Two,
    /// Pushes the `AnyElement` at the second argument onto the children at the first.
    pub push_child: Two,
    /// `into_any_element(out, div)`.
    pub into_any: Two,
    /// `into_any_element(out, shared_string)` of a `SharedString`; `None` when not located.
    pub text: Option<Two>,
    /// What [`Builders::mark`] styles with; `None` when not located.
    pub styling: Option<Styling>,
    /// Whether [`Builders::block`] may write a [`Style`] ([`Builders::with_layout`]).
    pub layout: bool,
    /// What makes a [`Builders::block`] clickable; `None` when not located.
    pub clicks: Option<Clicks>,
    /// What [`Builders::text_input`] draws with; `None` when not located.
    pub inputs: Option<Inputs>,
    /// What [`Builders::image`] builds pictures with (2.4.12); `None` when not located.
    pub images: Option<crate::hooks::image::Images>,
    /// What [`Builders::icon`] builds the client's bundled icons with; `None` when not located.
    pub icons: Option<Icons>,
}

/// The client's `Svg` element builders (`phoecord_sigs::locate::svg`), as functions of this
/// process.
#[derive(Clone, Copy)]
pub struct Icons {
    /// `svg()`: `(out, location)`.
    pub new: Two,
    /// `Svg::path`: `(out, svg, ptr, len)`.
    pub path: unsafe extern "C-unwind" fn(usize, usize, *const u8, usize),
    /// `Svg::into_any_element`: `(out, svg)`.
    pub into_any: Two,
    /// Where `Svg` keeps its boxed `StyleRefinement`.
    pub style_box: usize,
    /// `Svg`'s size.
    pub size: usize,
}

/// Room for an `Svg` (its size is below `0x1000`).
#[repr(C, align(16))]
struct SvgSlot([u8; 0x1000]);

/// A `div` of PhoeCord's own ([`Builders::block`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Block<'a> {
    pub style: Style,
    pub click: Option<Click>,
    pub children: &'a [Child],
    /// How it takes part in a group hover (2.4.9).
    pub hover: Hover,
    /// An element id without a click (2.4.10): what a scrolling block ([`Style::scroll_y`])
    /// keeps its offset under between frames. Unique among the blocks drawn at once; a click's
    /// id wins when both are given. Needs [`Builders::with_clicks`].
    pub id: Option<&'static str>,
}

/// A [`Block`] and the pointer: GPUI's group hover, which changes how a `Div` is painted (not
/// the room it takes) while the pointer is over any `Div` of the group.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Hover {
    #[default]
    None,
    /// The block names a group: hovering it reveals the blocks that wait on that name.
    Group(&'static str),
    /// The block has the opacity `until` while its group is not hovered, and full opacity while
    /// it is. The block's own `Style::opacity` is left out: the two share a field.
    Reveal { group: &'static str, until: f32 },
    /// Both on the one block: it names the group and has the opacity `until` while the pointer
    /// is not over it, full while it is. A button's or a card's answer to the pointer.
    Lift { group: &'static str, until: f32 },
}

/// What a click on a [`Block`] reports ([`crate::hooks::click`]).
#[derive(Clone, Copy, Debug)]
pub struct Click {
    /// Different for each clickable block drawn at once ([`Clicks::attach`]).
    pub id: &'static str,
    /// What [`crate::hooks::click::set_handler`]'s handler is told.
    pub key: usize,
}

/// A built [`Block`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Built {
    /// The block, a [`Child::Ready`]: use it once.
    pub element: Child,
    /// All of the asked style is on it. `false`: none of it is.
    pub styled: bool,
    /// It reports a click. `false` when none was asked for, too.
    pub clickable: bool,
    /// Its [`Hover`] is on it. `false` when none was asked for, too.
    pub hovers: bool,
}

/// A function of a pointer to a `Div` that returns a pointer into it.
pub type Accessor = unsafe extern "C-unwind" fn(usize) -> usize;

/// The client's functions a `Div` is styled with.
#[derive(Clone, Copy)]
pub struct Styling {
    /// The base style of a `Div`: `Styled::style`.
    pub style: Accessor,
    /// A `Div`'s interactivity.
    pub interactivity: Accessor,
    /// `StyleRefinement::default()` into [`STYLE_SIZE`] bytes.
    pub default_style: unsafe extern "C-unwind" fn(usize),
    /// The client's `__rust_alloc(size, align)`; null on failure.
    pub alloc: unsafe extern "C-unwind" fn(usize, usize) -> usize,
}

impl Styling {
    /// The functions at these addresses.
    ///
    /// # Safety
    /// Each address must be the entry of that client function in this process.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn at(
        style: usize,
        interactivity: usize,
        default_style: usize,
        alloc: usize,
    ) -> Styling {
        // SAFETY: forwarded from the caller's contract; a function pointer is one address.
        unsafe {
            Styling {
                style: std::mem::transmute::<usize, Accessor>(style),
                interactivity: std::mem::transmute::<usize, Accessor>(interactivity),
                default_style: std::mem::transmute::<usize, unsafe extern "C-unwind" fn(usize)>(
                    // Its value is large: on arm64 the slot goes in `x8`.
                    returns_through_slot(default_style),
                ),
                alloc: std::mem::transmute::<
                    usize,
                    unsafe extern "C-unwind" fn(usize, usize) -> usize,
                >(alloc),
            }
        }
    }

    /// Makes the `Div` as wide and as high as its parent; `false`, leaving it as it was, when
    /// its size is not unset.
    ///
    /// # Safety
    /// `div` is a `Div` `div()` has just made.
    unsafe fn fill(&self, div: usize) -> bool {
        // SAFETY: the caller's contract; the pointer is the `Div`'s own style.
        unsafe {
            let style = (self.style)(div) as *mut u8;
            if !length_unset(style, STYLE_WIDTH) || !length_unset(style, STYLE_HEIGHT) {
                return false;
            }
            set_length(style, STYLE_WIDTH, RELATIVE, 1.0);
            set_length(style, STYLE_HEIGHT, RELATIVE, 1.0);
        }
        true
    }

    /// Makes the `Div` a flex column, whatever it was.
    ///
    /// # Safety
    /// `div` is a live `Div`.
    unsafe fn column(&self, div: usize) {
        // SAFETY: the caller's contract; both bytes are inside the `Div`'s own style.
        unsafe {
            let style = (self.style)(div) as *mut u8;
            style.add(STYLE_DISPLAY).write(FLEX_DISPLAY);
            style.add(STYLE_DIRECTION).write(COLUMN);
        }
    }

    /// As [`Styling::fill`], and a flex column too, so a child made to fill a flex parent
    /// (`flex-1`, as `DiscordApp`'s content element) keeps its height inside it.
    ///
    /// # Safety
    /// As [`Styling::fill`].
    unsafe fn fill_column(&self, div: usize) -> bool {
        // SAFETY: the caller's contract; both bytes are inside the `Div`'s own style.
        unsafe {
            if !self.fill(div) {
                return false;
            }
            let style = (self.style)(div) as *mut u8;
            style.add(STYLE_DISPLAY).write(FLEX_DISPLAY);
            style.add(STYLE_DIRECTION).write(COLUMN);
        }
        true
    }

    /// Places the `Div` absolutely at `at`, whose pixels are Discord's at 100 % zoom: they are
    /// written as rems and follow the zoom as its own lengths do. `false`, leaving it as it was,
    /// when its position or those insets are not unset.
    ///
    /// # Safety
    /// `div` is a `Div` `div()` has just made.
    unsafe fn pin(&self, div: usize, at: Placement) -> bool {
        // SAFETY: forwarded.
        unsafe { self.pin_as(div, at, true) }
    }

    /// As [`Styling::pin`]; without `rems`, the insets are pixels as drawn (a place measured in
    /// the window).
    ///
    /// # Safety
    /// As [`Styling::pin`].
    unsafe fn pin_as(&self, div: usize, at: Placement, rems: bool) -> bool {
        let (tag, scale) = if rems {
            (REMS, 1.0 / 16.0)
        } else {
            (PIXELS, 1.0)
        };
        // SAFETY: the caller's contract; the pointer is the `Div`'s own style, and every field
        // is inside it.
        unsafe {
            let style = (self.style)(div) as *mut u8;
            let vertical = if at.from_bottom {
                STYLE_BOTTOM
            } else {
                STYLE_TOP
            };
            let horizontal = if at.from_left {
                STYLE_LEFT
            } else {
                STYLE_RIGHT
            };
            if style.add(STYLE_POSITION).read() != NO_POSITION
                || !length_unset(style, vertical)
                || !length_unset(style, horizontal)
            {
                return false;
            }
            style.add(STYLE_POSITION).write(ABSOLUTE);
            set_length(style, vertical, tag, at.top * scale);
            set_length(style, horizontal, tag, at.right * scale);
        }
        true
    }

    /// Strikes the `Div`'s text through, with all it holds, and dims it. Does nothing when its
    /// style does not look fresh.
    ///
    /// # Safety
    /// `div` is a `Div` `div()` has just made.
    unsafe fn strike(&self, div: usize) {
        // SAFETY: the caller's contract; the pointer is the `Div`'s own style, `STYLE_SIZE`
        // bytes and aligned to 8, and every write is inside it.
        unsafe {
            let style = (self.style)(div) as *mut u8;
            if style.add(STYLE_STRIKE).cast::<u32>().read() != 2
                || style.add(STYLE_OPACITY).cast::<u32>().read() != 0
            {
                return;
            }
            style.add(STYLE_STRIKE).cast::<u32>().write(0);
            style.add(STYLE_STRIKE_THICKNESS).cast::<f32>().write(1.0);
            set_opacity(style, STRUCK_OPACITY);
        }
    }

    /// Names the `Div`'s group `name`; `false` when its group is not unset.
    ///
    /// # Safety
    /// `div` is a `Div` `div()` has just made.
    unsafe fn name_group(&self, div: usize, name: &'static str) -> bool {
        let Some(at) = groups() else {
            return false;
        };
        // SAFETY: the caller's contract; the field is 24 bytes inside the interactivity,
        // aligned to 8. An unset name owns nothing, and the static form nothing either.
        unsafe {
            let group = ((self.interactivity)(div) as *mut u8).add(at.group);
            if group.read() != 0xff {
                return false;
            }
            group.cast::<SharedString>().write(SharedString::of(name));
        }
        true
    }

    /// Gives the `Div` the opacity `until` while the group `name` is not hovered, and full
    /// opacity while it is. `false`, leaving it as it was, when it does not look fresh or the
    /// client has no memory for the hover style.
    ///
    /// # Safety
    /// `div` is a `Div` `div()` has just made, and a `Div` of the group `name` will hold it.
    unsafe fn reveal_on_hover(&self, div: usize, name: &'static str, until: f32) -> bool {
        let Some(at) = groups() else {
            return false;
        };
        // SAFETY: the caller's contract. The fields written are inside the style and the
        // interactivity and own nothing before; the box is the client's own allocation of a
        // `StyleRefinement`, filled by its `default()`, which the client frees with the `Div`.
        unsafe {
            let style = (self.style)(div) as *mut u8;
            let hover = ((self.interactivity)(div) as *mut u8).add(at.hover);
            if style.add(STYLE_OPACITY).cast::<u32>().read() != 0 || hover.read() != 0xff {
                return false;
            }
            let shown = (self.alloc)(STYLE_SIZE, 8) as *mut u8;
            if shown.is_null() {
                return false;
            }
            (self.default_style)(shown as usize);
            set_opacity(shown, 1.0);
            hover.cast::<SharedString>().write(SharedString::of(name));
            hover.add(NAME_LEN).cast::<*mut u8>().write(shown);
            set_opacity(style, until);
        }
        true
    }
}

/// # Safety
/// `style` is a `StyleRefinement` whose opacity is unset.
unsafe fn set_opacity(style: *mut u8, opacity: f32) {
    // SAFETY: both fields are inside the style and aligned.
    unsafe {
        style.add(STYLE_OPACITY).cast::<u32>().write(1);
        style.add(STYLE_OPACITY + 4).cast::<f32>().write(opacity);
    }
}

/// The most children a `Div` is believed to have; more is a wrong reading.
const MOST_CHILDREN: usize = 4096;
/// No heap address is below this (the first 64 KiB are never mapped on Windows).
const LOWEST_ADDRESS: usize = 0x1_0000;
/// The words of a `Div` from its children's field on: the span the layout is looked for in.
const CHILD_AREA_WORDS: usize = 10;
/// How many elements [`Builders::probe_children`] pushes: more than any inline capacity fits in
/// a `Div`.
const PROBE_PUSHES: usize = 4;

/// How the client keeps a `Div`'s children, found by [`Builders::probe_children`] from the
/// client's own push on a `Div` of ours: a small inline form and a spilled one, as `SmallVec`
/// has, or only the spilled one. All offsets are in words from [`CHILDREN`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChildrenLayout {
    /// Spilled: where the element array's address and the count are.
    pub ptr: usize,
    pub len: usize,
    /// Inline: the count's word, where the elements start, and how many fit.
    pub inline: Option<Inline>,
    /// Whether an element's fourth word is zero (as the returned `AnyElement`'s is).
    pub tail_zero: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inline {
    pub len: usize,
    pub data: usize,
    pub cap: usize,
}

/// The children of a `Div` as read from memory.
struct ChildList {
    /// Where the elements are.
    ptr: usize,
    len: usize,
    items: Vec<[u64; ANY_ELEMENT_WORDS]>,
}

impl ChildList {
    fn last(&self) -> Option<[u64; ANY_ELEMENT_WORDS]> {
        self.items.last().copied()
    }
}

fn words_of(raw: &[u8]) -> Vec<u64> {
    raw.chunks(8)
        .map(|c| {
            let mut bytes = [0u8; 8];
            bytes[..c.len()].copy_from_slice(c);
            u64::from_le_bytes(bytes)
        })
        .collect()
}

/// Reads the children of the `Div` at `div` as `layout` says: `Err` with what was seen unless
/// they are readable and every child reads as an element (first three words set, the fourth zero
/// when `layout` says it is). `base` turns vtables into RVAs in the message.
fn children_of(
    mem: &dyn Memory,
    div: usize,
    layout: &ChildrenLayout,
    base: usize,
) -> Result<ChildList, String> {
    let at = div + CHILDREN;
    let mut area = vec![0u8; 8 * CHILD_AREA_WORDS];
    if !mem.read(at, &mut area) {
        return Err("the children's field is not readable".into());
    }
    let area = words_of(&area);
    let (ptr, len, form) = match layout.inline {
        Some(inline) if area[inline.len] as usize <= inline.cap => {
            (at + 8 * inline.data, area[inline.len] as usize, "inline")
        }
        _ => (area[layout.ptr] as usize, area[layout.len] as usize, "heap"),
    };
    if len == 0 {
        return Ok(ChildList {
            ptr,
            len,
            items: Vec::new(),
        });
    }
    if len > MOST_CHILDREN || ptr < LOWEST_ADDRESS || !ptr.is_multiple_of(8) {
        return Err(format!("{form}: count {len}, address {ptr:#x}"));
    }
    let mut raw = vec![0u8; len * 8 * ANY_ELEMENT_WORDS];
    if !mem.read(ptr, &mut raw) {
        return Err(format!(
            "{form}: {len} children at {ptr:#x} are not readable"
        ));
    }
    let all = words_of(&raw);
    let items: Vec<[u64; ANY_ELEMENT_WORDS]> = (0..len)
        .map(|n| std::array::from_fn(|k| all[n * ANY_ELEMENT_WORDS + k]))
        .collect();
    let mut why = Vec::new();
    for (i, [a, d, v, z]) in items.iter().enumerate() {
        let mut bad = Vec::new();
        if *a == 0 {
            bad.push("word 0 is 0");
        }
        if *d == 0 {
            bad.push("word 1 is 0");
        }
        if *v == 0 {
            bad.push("word 2 is 0");
        }
        if layout.tail_zero && *z != 0 {
            bad.push("word 3 is not 0");
        }
        if !bad.is_empty() {
            why.push(format!(
                "child {i} [{a:#x} {d:#x} {v:#x} {z:#x}] (word 2 rva {:#x}): {}",
                (*v as usize).wrapping_sub(base),
                bad.join(", ")
            ));
        }
    }
    if why.is_empty() {
        Ok(ChildList { ptr, len, items })
    } else {
        Err(format!("{form}: {len} children; {}", why.join("; ")))
    }
}

/// Where [`Builders::overlay`] pins its children: pixels from the top (or, with `from_bottom`,
/// the bottom) and the right (or, with `from_left`, the left) edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub top: f32,
    pub right: f32,
    /// `top` counts from the bottom edge: for a block whose top holds things of varying height,
    /// such as a message row with a date divider or a channel's opening header.
    pub from_bottom: bool,
    /// `right` counts from the left edge (2.3.17, 2.3.23: the account panel and the title bar's
    /// left part, whose places do not move with the window's width).
    pub from_left: bool,
}

/// # Safety
/// `style` is a `StyleRefinement`, and `field` one of its `Option<Length>`s.
pub(crate) unsafe fn length_unset(style: *const u8, field: usize) -> bool {
    // SAFETY: the field is inside the style and aligned.
    unsafe { style.add(field).cast::<u32>().read() == NO_LENGTH }
}

/// # Safety
/// As [`length_unset`], and the length is unset.
pub(crate) unsafe fn set_length(style: *mut u8, field: usize, tag: u32, value: f32) {
    // SAFETY: both words are inside the style and aligned.
    unsafe {
        style.add(field).cast::<u32>().write(tag);
        style.add(field + 4).cast::<f32>().write(value);
    }
}

/// What [`Builders::compose`] makes of a view's element (2.4.9): a root `div` holding the
/// children above the element, the element (wrapped in a styled `div`, or left out), the
/// children below it, and children pinned over it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Composed<'a> {
    /// The style of a `div` around the client's element (red text, a wash). `None`: no wrapper.
    pub around: Option<Style>,
    /// Leave the client's element out (a collapsed deleted message). It is not dropped here: it
    /// stays in the frame's arena, which drops it with the frame.
    pub hide: bool,
    /// The root names this hover group, so pinned children can wait on it.
    pub group: Option<&'static str>,
    /// Above the element, in order (PinDMs' category header over a DM row).
    pub above: &'a [Child],
    /// Below the element, in order.
    pub below: &'a [Child],
    /// Pinned over the element at this place (a hover button).
    pub pinned: Option<(&'a [Child], Placement)>,
    /// A tint behind the element and the children (MessageLogger's red overlay on a deleted
    /// message): an absolutely placed `div` that covers the root, the root's first child, so the
    /// client's element and its floating children (the hover toolbar, which lay under a tint
    /// painted last: live on 2.0.101321, 2026-12-13) are drawn over it. It has no handler, so
    /// GPUI gives it no hitbox and the pointer goes through to the row.
    pub tint: Option<style::Hsla>,
    /// A tint over the element and the lines below, under the pinned children: the same layer
    /// as [`Composed::tint`] but pushed after the content, so what the client draws over a
    /// tint behind it (a picture) is covered too. No handler, so no hitbox: clicks reach the
    /// row. The pinned children (the hover button) stay over it, undimmed.
    pub cover: Option<style::Hsla>,
    /// Pixels the children below are moved right, into the message text's column: they go into
    /// one column `div` with this left padding. `0.0`: straight into the root.
    pub indent: f32,
    /// The root is as tall as the slot too, for an element that is (the chat's video player fills
    /// its place): in a root of its content's height such an element has no height of its own to
    /// take a part of, and nothing of it shows. Where the slot has no height of its own, this is
    /// the content's height again.
    pub fill: bool,
}

/// The column the children below go into with [`Composed::indent`]: as wide as the root, its
/// left padding the indent, and the same on the right as Discord's message text keeps.
pub fn indented(indent: f32) -> Style {
    Style {
        flex: Some(style::Direction::Column),
        width: Some(style::Length::Fraction(1.0)),
        padding: Some(style::Edges {
            top: 0.0,
            right: INDENT_RIGHT,
            bottom: 0.0,
            left: indent,
        }),
        ..Style::default()
    }
}

/// The right padding of [`indented`].
const INDENT_RIGHT: f32 = 16.0;

/// The layer of [`Composed::tint`]: placed at every edge of the root, so it covers all of it.
pub fn tint_style(color: style::Hsla) -> Style {
    Style {
        inset: Some([Some(0.0); 4]),
        background: Some(color),
        ..Style::default()
    }
}

/// What [`Builders::mark`] does to a view's element.
#[derive(Clone, Copy, Debug)]
pub struct Marking<'a> {
    /// Strike the client's element through and dim it.
    pub struck: bool,
    /// Lines after it, always shown.
    pub lines: &'a [Child],
    /// Lines after those, shown while the pointer is over the element or any line.
    pub on_hover: &'a [Child],
}

/// The `core::panic::Location` PhoeCord gives `div()`: a file string, a line and a column.
#[repr(C)]
struct Location {
    file: *const u8,
    file_len: usize,
    line: u32,
    column: u32,
}

// SAFETY: the one pointer is to a `'static` string, and nothing is ever written.
unsafe impl Sync for Location {}

/// With a NUL after it, outside the length, as the compiler's own file strings have.
const FILE: &str = "phoecord\0";

static LOCATION: Location = Location {
    file: FILE.as_ptr(),
    file_len: FILE.len() - 1,
    line: 1,
    column: 1,
};

/// A `SharedString` in its `&'static str` form: the tag byte `0x18`, then the pointer at 8 and
/// the length at 16.
#[repr(C)]
pub(crate) struct SharedString {
    form: [u8; 8],
    text: *const u8,
    len: usize,
}

impl SharedString {
    pub(crate) fn of(text: &'static str) -> SharedString {
        SharedString {
            form: [0x18, 0, 0, 0, 0, 0, 0, 0],
            text: text.as_ptr(),
            len: text.len(),
        }
    }
}

/// Room for a `Div` handle: the client's own temporaries are this far apart, 16-byte aligned. A
/// `Div` is 0x88 bytes on every build read; [`div_moved`] tells a larger one.
const DIV_ROOM: usize = 0x90;

#[repr(C, align(16))]
struct DivSlot([u8; DIV_ROOM]);

/// An `AnyElement`.
#[repr(C, align(16))]
struct AnySlot([usize; 4]);

fn address<T>(slot: &mut T) -> usize {
    (&raw mut *slot) as usize
}

/// The words of an `AnyElement`.
pub const ANY_ELEMENT_WORDS: usize = 4;

/// A child PhoeCord adds to an element.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Child {
    /// An unstyled, empty `div`.
    EmptyDiv,
    /// A text element. For a string made at run time see [`intern`].
    Text(&'static str),
    /// An `AnyElement` already built in this draw (a switch row, 2.3.3). It is moved: use the
    /// value in one call of [`Builders::append`] or [`Builders::mark`] only.
    Ready([usize; ANY_ELEMENT_WORDS]),
}

/// The most strings [`intern`] keeps: weeks of translations, edits and code in one session.
pub const INTERNED_STRINGS: usize = 1 << 17;
/// The most bytes [`intern`] keeps, all strings together.
pub const INTERNED_BYTES: usize = 16 * 1024 * 1024;
/// The longest string [`intern`] keeps; a longer one is cut and ends in `…`.
pub const INTERNED_LEN: usize = 1024;

#[derive(Default)]
struct Interner {
    kept: HashSet<&'static str>,
    /// The length of each kept string by its address: painting asks for it many times a frame.
    at: HashMap<usize, usize>,
    bytes: usize,
}

impl Interner {
    fn intern(&mut self, text: &str) -> Option<&'static str> {
        const ELLIPSIS: &str = "…";
        let cut;
        let text = if text.len() > INTERNED_LEN {
            let mut end = INTERNED_LEN - ELLIPSIS.len();
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            cut = format!("{}{ELLIPSIS}", &text[..end]);
            &cut
        } else {
            text
        };
        if let Some(kept) = self.kept.get(text) {
            return Some(kept);
        }
        if self.kept.len() >= INTERNED_STRINGS || self.bytes + text.len() > INTERNED_BYTES {
            return None;
        }
        let kept: &'static str = Box::leak(Box::from(text));
        self.bytes += kept.len();
        self.kept.insert(kept);
        self.at.insert(kept.as_ptr() as usize, kept.len());
        Some(kept)
    }

    fn holds(&self, ptr: usize, len: usize) -> bool {
        self.at.get(&ptr) == Some(&len)
    }
}

/// `text` as a `'static` string, for a [`Child::Text`] made at run time (a Fluent message, a
/// name). The client keeps only a pointer to a text element's string and says nothing about when
/// it is done with it, so a kept string is **never freed**. That is why the store is bounded:
/// equal strings are kept once, a string over [`INTERNED_LEN`] bytes is cut, and when
/// [`INTERNED_STRINGS`] strings or [`INTERNED_BYTES`] bytes are kept a new string gets `None`
/// (leave that text out). Do not give it text that changes every frame, such as a running timer.
pub fn intern(text: &str) -> Option<&'static str> {
    let kept = KEPT
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .intern(text);
    if kept.is_none() && !FULL.swap(true, Ordering::Relaxed) {
        crate::log::Logger::from_env().log(
            "texts: the string store is full; texts not shown before are left out until a restart",
        );
    }
    kept
}

/// Whether [`intern`] had no room for a string.
static FULL: AtomicBool = AtomicBool::new(false);

/// Whether an element may be missing only because [`intern`] had no room for its text. A surface
/// then leaves this draw out and tries again at the next, instead of turning itself off: a text
/// that was kept before can still be drawn.
pub fn strings_full() -> bool {
    FULL.load(Ordering::Relaxed)
}

/// The strings [`intern`] keeps.
static KEPT: OnceLock<Mutex<Interner>> = OnceLock::new();

/// Whether the `len` bytes at `ptr` are a string [`intern`] keeps: the element rules engine reads
/// such a name off the window's ID stack, though it lies outside Discord's image.
pub fn interned_at(ptr: usize, len: usize) -> bool {
    KEPT.get().is_some_and(|kept| {
        kept.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .holds(ptr, len)
    })
}

/// Why nothing was added; the element is as the client left it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElementError {
    /// `out` cannot be read.
    Unreadable,
    /// `out` does not hold an `AnyElement`.
    NotAnElement,
    /// Text was asked for and the client's text element was not found.
    NoText,
}

/// Whether `out` holds an `AnyElement`: three non-zero words and a zero one. For a hook that must
/// know before it builds children for [`Builders::append`].
pub fn holds_element(mem: &dyn Memory, out: usize) -> bool {
    let mut words = [0; ANY_ELEMENT_WORDS];
    for (i, word) in words.iter_mut().enumerate() {
        let Some(read) = mem.word(out + 8 * i) else {
            return false;
        };
        *word = read;
    }
    let [arena, data, vtable, zero] = words;
    arena != 0 && data != 0 && vtable != 0 && zero == 0
}

/// Whether `out` holds the empty element the gift button's render returns while HideComposerButtons
/// skips it: a zero first word (the other words are not written). [`Builders::beside`] puts its
/// children in its place.
pub fn holds_nothing(mem: &dyn Memory, out: usize) -> bool {
    mem.word(out) == Some(0)
}

/// How the hooks call a client function that returns a large value, given as `(out, args...)`
/// the x86-64 way: the function itself on x86-64; on arm64 (macOS, P.89), where the slot goes in
/// `x8`, a thunk that moves it there (`crate::macos::call::x86_shaped`).
#[cfg(target_os = "macos")]
pub fn returns_through_slot(function: usize) -> usize {
    crate::macos::call::x86_shaped(function)
}

/// How the hooks call a client function that returns a large value, given as `(out, args...)`
/// the x86-64 way: the function itself on x86-64; on arm64 (macOS, P.89), where the slot goes in
/// `x8`, a thunk that moves it there (`crate::macos::call::x86_shaped`).
#[cfg(not(target_os = "macos"))]
pub fn returns_through_slot(function: usize) -> usize {
    function
}

impl Builders {
    /// The builders at these addresses, without the text element ([`Builders::with_text`]).
    ///
    /// # Safety
    /// Each address must be the entry of that client function in this process.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn at(div: usize, push_child: usize, into_any: usize) -> Builders {
        // SAFETY: forwarded from the caller's contract; a function pointer is one address.
        let function = |at: usize| unsafe { std::mem::transmute::<usize, Two>(at) };
        Builders {
            div: function(returns_through_slot(div)),
            push_child: function(push_child),
            into_any: function(returns_through_slot(into_any)),
            text: None,
            styling: None,
            layout: false,
            clicks: None,
            inputs: None,
            images: None,
            icons: None,
        }
    }

    /// These builders, also able to make a [`Builders::text_input`].
    pub fn with_images(self, images: crate::hooks::image::Images) -> Builders {
        Builders {
            images: Some(images),
            ..self
        }
    }

    /// The picture at `url`, `width` by `height` pixels at 100 % zoom, as a child ([`crate::hooks::image`]);
    /// `None` without the image functions, for a URL that is not `https` or a size that is none.
    ///
    /// # Safety
    /// As the other builders: the client's functions, on its UI thread inside a draw; the child is
    /// used once, in that draw.
    pub unsafe fn image(&self, url: &str, width: f32, height: f32) -> Option<Child> {
        let images = self.images?;
        let size = crate::hooks::image::Size::Pixels { width, height };
        // SAFETY: forwarded from the caller's contract.
        unsafe { images.image(url, size) }.map(|image| image.element)
    }

    /// These builders, also able to make a [`Builders::icon`].
    pub fn with_icons(self, icons: Icons) -> Builders {
        Builders {
            icons: Some(icons),
            ..self
        }
    }

    /// The client's bundled icon at `path` (`icons/Bell.svg`), `size` pixels square, in `color`
    /// (`0xRRGGBB`); `None` without the `Svg` builders.
    ///
    /// # Safety
    /// As [`Builders::image`].
    pub unsafe fn icon(&self, path: &'static str, size: f32, color: u32) -> Option<Child> {
        let icons = self.icons?;
        if icons.size > 0x1000 || icons.style_box + 8 > icons.size {
            return None;
        }
        let location = (&raw const LOCATION) as usize;
        let mut first = Box::new(SvgSlot([0; 0x1000]));
        let mut second = Box::new(SvgSlot([0; 0x1000]));
        let mut element = AnySlot([0; 4]);
        let style = Style {
            width: Some(style::Length::Px(size)),
            height: Some(style::Length::Px(size)),
            shrink: Some(0.0),
            text_color: Some(style::Hsla::rgb(color, 1.0)),
            ..Style::default()
        };
        // SAFETY: the caller's contract; each `Svg` is moved once, and its boxed style (set up
        // by `svg()`) is written before it becomes an element.
        unsafe {
            (icons.new)(address(&mut first.0), location);
            (icons.path)(
                address(&mut second.0),
                address(&mut first.0),
                path.as_ptr(),
                path.len(),
            );
            let boxed = *((address(&mut second.0) + icons.style_box) as *const usize);
            if boxed < 0x10000 {
                return None;
            }
            style::write(boxed as *mut u8, &style);
            (icons.into_any)(address(&mut element), address(&mut second.0));
        }
        Some(Child::Ready(element.0))
    }

    pub fn with_inputs(self, inputs: Inputs) -> Builders {
        Builders {
            inputs: Some(inputs),
            ..self
        }
    }

    /// Whether a new text field holds its value ([`Inputs::holds_value`]).
    pub fn fields_hold_values(&self) -> bool {
        self.inputs.is_some_and(|inputs| inputs.holds_value())
    }

    /// The text field `key` of `fields`, holding `value` when it is new, as a child for a
    /// [`Block`]; `on_change` is told the text when the user changed it ([`Inputs::draw`], which
    /// says what `value` must be). `None` without [`Builders::with_inputs`] or when the field
    /// cannot be drawn.
    ///
    /// # Safety
    /// As [`Inputs::draw`].
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn text_input(
        &self,
        mem: &dyn Memory,
        fields: &mut Fields,
        at: Draw,
        key: usize,
        value: &str,
        placeholder: &str,
        on_change: impl FnOnce(&str),
    ) -> Option<Child> {
        let inputs = self.inputs?;
        // SAFETY: forwarded from the caller's contract.
        unsafe { inputs.draw(mem, fields, at, key, value, placeholder, on_change) }
            .map(Child::Ready)
    }

    /// These builders, also able to lay out and colour a [`Builders::block`]. It also needs
    /// [`Builders::with_styling`].
    ///
    /// # Safety
    /// [`crate::found::ElementLayout`] must have been located in the client's build.
    pub unsafe fn with_layout(self) -> Builders {
        Builders {
            layout: true,
            ..self
        }
    }

    /// These builders, also able to make a [`Builders::block`] clickable.
    pub fn with_clicks(self, clicks: Clicks) -> Builders {
        Builders {
            clicks: Some(clicks),
            ..self
        }
    }

    /// These builders, also able to strike through and to show on hover.
    pub fn with_styling(self, styling: Styling) -> Builders {
        Builders {
            styling: Some(styling),
            ..self
        }
    }

    /// These builders, also able to make text.
    ///
    /// # Safety
    /// `text` must be the entry of the client's `into_any_element` of a `SharedString`.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn with_text(self, text: usize) -> Builders {
        // SAFETY: forwarded from the caller's contract; a function pointer is one address.
        let text = unsafe { std::mem::transmute::<usize, Two>(returns_through_slot(text)) };
        Builders {
            text: Some(text),
            ..self
        }
    }

    /// Replaces the element at `out` with an unstyled `div` holding it and then `children`, in
    /// order. With no children nothing happens. On an error no client function has been called.
    ///
    /// # Safety
    /// The functions must be the client's own, `out` the output of the render that has just
    /// returned, and the call made on the client's UI thread during that draw.
    pub unsafe fn append(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
    ) -> Result<(), ElementError> {
        let marking = Marking {
            struck: false,
            lines: children,
            on_hover: &[],
        };
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.mark(mem, out, &marking) }
    }

    /// Pushes `child` onto the children of the `Div` at `div`, which is not yet an element: it is
    /// drawn inside that `div`, after what it already holds.
    ///
    /// # Safety
    /// As [`Builders::append`], with `div` a live `Div` of the render that is running.
    pub unsafe fn push_into(&self, div: usize, child: Child) -> Result<(), ElementError> {
        // SAFETY: forwarded from the caller's contract; the push consumes the element made here.
        unsafe {
            let mut element = self.make(child)?;
            (self.push_child)(div + CHILDREN, address(&mut element));
        }
        Ok(())
    }

    /// Where a `Div` element keeps its `Div`: the element vtable of a `Div` and how far into the
    /// element's data the `Div` lies, learnt from one empty `div` made here and found again, by
    /// its boxed `Interactivity` at `interactivity`, within four `Div` sizes (`size`) of the data.
    ///
    /// # Safety
    /// As [`Builders::styled_div`]: during a draw, on the client's UI thread.
    pub unsafe fn div_shape(&self, interactivity: usize, size: usize) -> Option<(usize, usize)> {
        let mut div = DivSlot([0; DIV_ROOM]);
        let mut element = AnySlot([0; 4]);
        // SAFETY: forwarded from the caller's contract; the `Div` is made, read and consumed once,
        // and its element's data is read within the allocation that holds the moved `Div`.
        unsafe {
            (self.div)(address(&mut div), (&raw const LOCATION) as usize);
            let boxed = (address(&mut div) + interactivity) as *const usize;
            let boxed = boxed.read_unaligned();
            (self.into_any)(address(&mut element), address(&mut div));
            let [_, data, vtable, _] = element.0;
            if data == 0 || boxed == 0 {
                return None;
            }
            let at = (0..size * 4 / 8)
                .find(|word| ((data + word * 8) as *const usize).read_unaligned() == boxed)?;
            Some((vtable, (at * 8).checked_sub(interactivity)?))
        }
    }

    /// A new `div` of the client's own whose base `StyleRefinement` `style` writes, holding
    /// `text` when given, as an element: the element rules' `::before` and `::after`. `None`
    /// without the style functions, or text asked for without the text element.
    ///
    /// # Safety
    /// As [`Builders::push_into`]: the functions are the client's own and the call is made on its
    /// UI thread during a layout. `style` writes only inside the refinement it is given.
    pub unsafe fn styled_div(
        &self,
        style: impl FnOnce(*mut u8),
        text: Option<&'static str>,
    ) -> Option<[usize; ANY_ELEMENT_WORDS]> {
        let styling = self.styling?;
        if text.is_some() && self.text.is_none() {
            return None;
        }
        let mut div = DivSlot([0; DIV_ROOM]);
        let mut element = AnySlot([0; 4]);
        // SAFETY: forwarded from the caller's contract. The `Div` has just been made, so its
        // style is the client's default; the text element is moved once onto its children and
        // the `Div` is consumed once.
        unsafe {
            (self.div)(address(&mut div), (&raw const LOCATION) as usize);
            let refinement = (styling.style)(address(&mut div)) as *mut u8;
            if !refinement.is_null() {
                style(refinement);
            }
            if let Some(text) = text {
                let mut child = self.make(Child::Text(text)).ok()?;
                (self.push_child)(address(&mut div) + CHILDREN, address(&mut child));
            }
            (self.into_any)(address(&mut element), address(&mut div));
        }
        Some(element.0)
    }

    /// Pushes onto the children of the `Div` at `div`, which is not yet an element, a new `div`
    /// pinned at `at` (counted from that `div`'s own edges) that holds `children`: they lie over
    /// what `div` holds and take no room in it. `at` is in pixels at Discord's 100 % zoom and
    /// follows the zoom. `Ok(false)`, with `div` left as it was, when there
    /// is nothing to add, no styling, or a fresh `Div` does not look as expected. On an error
    /// nothing has been pushed.
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn pin_into(
        &self,
        div: usize,
        children: &[Child],
        at: Placement,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.pin_children(div, children, at, false, true) }
    }

    /// As [`Builders::pin_into`], the place in pixels as drawn: it was measured in the window,
    /// so the zoom is already in it.
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn pin_into_drawn(
        &self,
        div: usize,
        children: &[Child],
        at: Placement,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.pin_children(div, children, at, false, false) }
    }

    /// As [`Builders::pin_into`], with the pinned `div` as wide as `div` (a card that fills the
    /// stack's width, pinned from its left edge).
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn pin_into_wide(
        &self,
        div: usize,
        children: &[Child],
        at: Placement,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.pin_children(div, children, at, true, true) }
    }

    /// # Safety
    /// As [`Builders::push_into`].
    unsafe fn pin_children(
        &self,
        div: usize,
        children: &[Child],
        at: Placement,
        wide: bool,
        rems: bool,
    ) -> Result<bool, ElementError> {
        let Some(styling) = self.styling else {
            return Ok(false);
        };
        if children.is_empty() {
            return Ok(false);
        }
        if self.text.is_none() && children.iter().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        let location = (&raw const LOCATION) as usize;
        let mut holder = DivSlot([0; DIV_ROOM]);
        // SAFETY: forwarded from the caller's contract; the holder has just been made, and a
        // holder that cannot be pinned is given up unused (it stays in the frame's arena).
        unsafe {
            (self.div)(address(&mut holder), location);
            if !styling.pin_as(address(&mut holder), at, rems) {
                return Ok(false);
            }
            if wide {
                let wide = Style {
                    width: Some(style::Length::Fraction(1.0)),
                    ..Style::default()
                };
                let holder_style = (styling.style)(address(&mut holder)) as *mut u8;
                if !self.layout || !style::write(holder_style, &wide) {
                    return Ok(false);
                }
            }
        }
        let mut made = Vec::with_capacity(children.len());
        for child in children {
            // SAFETY: forwarded from the caller's contract.
            made.push(unsafe { self.make(*child)? });
        }
        let mut element = AnySlot([0; 4]);
        // SAFETY: each value is moved once: a push consumes an `AnyElement`, `into_any` the
        // holder, and the last push the holder's element.
        unsafe {
            for child in &mut made {
                (self.push_child)(address(&mut holder) + CHILDREN, address(child));
            }
            (self.into_any)(address(&mut element), address(&mut holder));
            (self.push_child)(div + CHILDREN, address(&mut element));
        }
        Ok(true)
    }

    /// Makes the `Div` at `div` stack its children from top to bottom; `false`, leaving it as
    /// it was, without the style functions and their layout.
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn stack_children(&self, div: usize) -> bool {
        let Some(styling) = self.styling.filter(|_| self.layout) else {
            return false;
        };
        // SAFETY: forwarded from the caller's contract.
        unsafe { styling.column(div) };
        true
    }

    /// [`Builders::append`] of the lines, with the client's element struck through and the hover
    /// lines hidden as [`Marking`] says. With nothing to add or to strike nothing happens. On an
    /// error no client function has been called.
    ///
    /// # Safety
    /// As [`Builders::append`]; with [`Builders::styling`] its functions must be the client's
    /// own too.
    pub unsafe fn mark(
        &self,
        mem: &dyn Memory,
        out: usize,
        marking: &Marking<'_>,
    ) -> Result<(), ElementError> {
        let struck = self.styling.filter(|_| marking.struck);
        let all = || marking.lines.iter().chain(marking.on_hover);
        if struck.is_none() && all().next().is_none() {
            return Ok(());
        }
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        if self.text.is_none() && all().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        // Without styling the hover lines are shown with the others.
        let hidden = match self.styling {
            Some(styling) if !marking.on_hover.is_empty() => Some(styling),
            _ => None,
        };
        let shown = match hidden {
            Some(_) => &[][..],
            None => marking.on_hover,
        };
        let location = (&raw const LOCATION) as usize;
        let mut made = Vec::with_capacity(marking.lines.len() + shown.len() + 1);
        for child in marking.lines.iter().chain(shown) {
            // SAFETY: forwarded from the caller's contract.
            made.push(unsafe { self.make(*child)? });
        }
        let mut hover_lines = Vec::new();
        if hidden.is_some() {
            for child in marking.on_hover {
                // SAFETY: forwarded from the caller's contract.
                hover_lines.push(unsafe { self.make(*child)? });
            }
        }
        if let Some(styling) = struck {
            let mut wrapper = DivSlot([0; DIV_ROOM]);
            let mut element = AnySlot([0; 4]);
            // SAFETY: forwarded from the caller's contract. `original` is moved into the
            // wrapper, and the wrapper's element takes its place.
            unsafe {
                (self.div)(address(&mut wrapper), location);
                styling.strike(address(&mut wrapper));
                (self.push_child)(address(&mut wrapper) + CHILDREN, address(&mut original));
                (self.into_any)(address(&mut element), address(&mut wrapper));
            }
            original = element;
        }
        let mut root = DivSlot([0; DIV_ROOM]);
        // SAFETY: forwarded from the caller's contract.
        unsafe { (self.div)(address(&mut root), location) };
        if let Some(styling) = hidden {
            // SAFETY: forwarded from the caller's contract; the root has just been made.
            let grouped = unsafe { styling.name_group(address(&mut root), HOVER_GROUP) };
            let mut holder = DivSlot([0; DIV_ROOM]);
            let mut element = AnySlot([0; 4]);
            // SAFETY: as above. The holder is hidden only when the root, which will hold it,
            // has the group that shows it again.
            unsafe {
                (self.div)(address(&mut holder), location);
                if grouped {
                    styling.reveal_on_hover(address(&mut holder), HOVER_GROUP, 0.0);
                }
                for line in &mut hover_lines {
                    (self.push_child)(address(&mut holder) + CHILDREN, address(line));
                }
                (self.into_any)(address(&mut element), address(&mut holder));
            }
            made.push(element);
        }
        // SAFETY: forwarded from the caller's contract. The slot holds a `Div` handle, and each
        // value is used once, as a move: a push consumes an `AnyElement`, `into_any` the `Div`.
        // `original` is moved into `root` before `out` is written over.
        unsafe {
            let list = address(&mut root) + CHILDREN;
            (self.push_child)(list, address(&mut original));
            for element in &mut made {
                (self.push_child)(list, address(element));
            }
            (self.into_any)(out, address(&mut root));
        }
        Ok(())
    }

    /// Replaces the element at `out` with a root `div` as `composed` says. A part that cannot be
    /// styled is left out: without styling there is no wrapper style, no group and nothing
    /// pinned (unpinned children would take the element's room), and the element is never hidden
    /// (what cannot be shown again stays shown). `Ok(false)` when nothing was asked for that can
    /// be done; then the element is as it was. On an error no client function has been called.
    ///
    /// # Safety
    /// As [`Builders::mark`]; every [`Child::Ready`] is used here and nowhere else.
    pub unsafe fn compose(
        &self,
        mem: &dyn Memory,
        out: usize,
        composed: &Composed<'_>,
    ) -> Result<bool, ElementError> {
        let styling = self.styling.filter(|_| self.layout);
        let around = composed.around.filter(|_| styling.is_some());
        let pinned = composed
            .pinned
            .filter(|(children, _)| styling.is_some() && !children.is_empty());
        let hide = composed.hide && styling.is_some();
        let tint = composed.tint.filter(|_| styling.is_some());
        let cover = composed.cover.filter(|_| styling.is_some());
        if around.is_none()
            && pinned.is_none()
            && tint.is_none()
            && cover.is_none()
            && !hide
            && composed.above.is_empty()
            && composed.below.is_empty()
        {
            return Ok(false);
        }
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        let texts = composed
            .above
            .iter()
            .chain(composed.below)
            .chain(pinned.iter().flat_map(|(c, _)| c.iter()));
        if self.text.is_none() && texts.into_iter().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        let location = (&raw const LOCATION) as usize;
        let mut made_above = Vec::with_capacity(composed.above.len());
        for child in composed.above {
            // SAFETY: forwarded from the caller's contract.
            made_above.push(unsafe { self.make(*child)? });
        }
        let mut made = Vec::with_capacity(composed.below.len());
        for child in composed.below {
            // SAFETY: forwarded from the caller's contract.
            made.push(unsafe { self.make(*child)? });
        }
        // SAFETY: forwarded from the caller's contract. Every `Div` is fresh when styled; each
        // value is moved once (a push consumes an `AnyElement`, `into_any` a `Div`); `original`
        // is moved into the root, or left alone when hidden, before `out` is written over.
        unsafe {
            if let (Some(style), Some(styling)) = (around, styling) {
                let mut wrapper = DivSlot([0; DIV_ROOM]);
                let mut element = AnySlot([0; 4]);
                (self.div)(address(&mut wrapper), location);
                // As wide as the slot, like the root below, unless the caller says otherwise.
                let style = Style {
                    width: style.width.or(Some(style::Length::Fraction(1.0))),
                    ..style
                };
                style::write((styling.style)(address(&mut wrapper)) as *mut u8, &style);
                (self.push_child)(address(&mut wrapper) + CHILDREN, address(&mut original));
                (self.into_any)(address(&mut element), address(&mut wrapper));
                original = element;
            }
            let mut root = DivSlot([0; DIV_ROOM]);
            (self.div)(address(&mut root), location);
            let mut grouped = false;
            if let Some(styling) = styling {
                style::write(
                    (styling.style)(address(&mut root)) as *mut u8,
                    // As wide as the slot the client's element had: a list row is laid out in a
                    // column that does not stretch it, so a root sized to its content shrank the
                    // row (the client's hover toolbar went left, a right click on the empty part
                    // missed it) and a pinned child placed from the right edge drifted left
                    // (seen live on 0.1.0.2208, 2026-12-03).
                    &Style {
                        flex: Some(style::Direction::Column),
                        width: Some(style::Length::Fraction(1.0)),
                        height: composed.fill.then_some(style::Length::Fraction(1.0)),
                        ..Style::default()
                    },
                );
                if let Some(name) = composed.group {
                    grouped = styling.name_group(address(&mut root), name);
                }
            }
            let list = address(&mut root) + CHILDREN;
            if let (Some(color), Some(styling)) = (tint, styling) {
                let mut layer = DivSlot([0; DIV_ROOM]);
                (self.div)(address(&mut layer), location);
                style::write(
                    (styling.style)(address(&mut layer)) as *mut u8,
                    &tint_style(color),
                );
                let mut element = AnySlot([0; 4]);
                (self.into_any)(address(&mut element), address(&mut layer));
                // First in the root, so everything after it (the client's element with its hover
                // toolbar, the lines) is painted over it.
                (self.push_child)(list, address(&mut element));
            }
            for element in &mut made_above {
                (self.push_child)(list, address(element));
            }
            if !hide {
                (self.push_child)(list, address(&mut original));
            }
            match styling {
                Some(styling) if composed.indent > 0.0 && !made.is_empty() => {
                    let mut column = DivSlot([0; DIV_ROOM]);
                    (self.div)(address(&mut column), location);
                    style::write(
                        (styling.style)(address(&mut column)) as *mut u8,
                        &indented(composed.indent),
                    );
                    for element in &mut made {
                        (self.push_child)(address(&mut column) + CHILDREN, address(element));
                    }
                    let mut element = AnySlot([0; 4]);
                    (self.into_any)(address(&mut element), address(&mut column));
                    (self.push_child)(list, address(&mut element));
                }
                _ => {
                    for element in &mut made {
                        (self.push_child)(list, address(element));
                    }
                }
            }
            if let (Some(color), Some(styling)) = (cover, styling) {
                let mut layer = DivSlot([0; DIV_ROOM]);
                (self.div)(address(&mut layer), location);
                style::write(
                    (styling.style)(address(&mut layer)) as *mut u8,
                    &tint_style(color),
                );
                let mut element = AnySlot([0; 4]);
                (self.into_any)(address(&mut element), address(&mut layer));
                // After the content, before the pinned children: painted over the pictures.
                (self.push_child)(list, address(&mut element));
            }
            if let (Some((children, at)), Some(styling)) = (pinned, styling) {
                let mut holder = DivSlot([0; DIV_ROOM]);
                (self.div)(address(&mut holder), location);
                if styling.pin(address(&mut holder), at) && (grouped || composed.group.is_none()) {
                    for child in children {
                        let mut element = self.make(*child)?;
                        (self.push_child)(address(&mut holder) + CHILDREN, address(&mut element));
                    }
                    let mut element = AnySlot([0; 4]);
                    (self.into_any)(address(&mut element), address(&mut holder));
                    (self.push_child)(list, address(&mut element));
                }
            }
            (self.into_any)(out, address(&mut root));
        }
        Ok(true)
    }

    /// Makes the element at `out` nearly invisible until the pointer is over it. `Ok(false)`,
    /// with the element left as it was, when there is no styling or a fresh `Div` does not look
    /// as expected: what cannot be hidden is shown.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn veil(&self, mem: &dyn Memory, out: usize) -> Result<bool, ElementError> {
        let Some(styling) = self.styling else {
            return Ok(false);
        };
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        let location = (&raw const LOCATION) as usize;
        let mut root = DivSlot([0; DIV_ROOM]);
        let mut holder = DivSlot([0; DIV_ROOM]);
        // SAFETY: forwarded from the caller's contract; both `Div`s have just been made, and the
        // root, of the group, will hold the holder. Nothing is moved until both took their
        // styles: a `Div` given up here stays in the frame's arena unused.
        let styled = unsafe {
            (self.div)(address(&mut root), location);
            (self.div)(address(&mut holder), location);
            styling.name_group(address(&mut root), VEIL_GROUP)
                && styling.reveal_on_hover(address(&mut holder), VEIL_GROUP, VEILED_OPACITY)
        };
        if !styled {
            return Ok(false);
        }
        let mut element = AnySlot([0; 4]);
        // SAFETY: as in `mark`: each value is moved once, and `original` is moved into the holder
        // before `out` is written over.
        unsafe {
            (self.push_child)(address(&mut holder) + CHILDREN, address(&mut original));
            (self.into_any)(address(&mut element), address(&mut holder));
            (self.push_child)(address(&mut root) + CHILDREN, address(&mut element));
            (self.into_any)(out, address(&mut root));
        }
        Ok(true)
    }

    /// Puts `children` over the element at `out`, pinned at `at`: a new `div` as large as its
    /// parent holds the element and an absolutely placed `div` with the children. `Ok(false)`,
    /// with the element left as it was, when there is nothing to add, no styling, or a fresh
    /// `Div` does not look as expected: unpinned children would take the element's room.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn overlay(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        at: Placement,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.pinned(mem, out, children, at, false, None) }
    }

    /// As [`Builders::overlay`], with the pinned `div` (the one at `at`, which a rule's `top`,
    /// `left`, `right`, `bottom`, `width` or `display` moves or hides) named `id`: PhoeCord's own
    /// element ID, which the element rules and the recorder see on the window's ID stack. The
    /// rules are written into the style when the layout begins, after `at`, so they win. The
    /// name is left off, with the overlay as without it, when the client's click functions are
    /// not located ([`Builders::with_clicks`]) or the string table is full.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn overlay_named(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        at: Placement,
        id: &str,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.pinned(mem, out, children, at, false, Some(id)) }
    }

    /// As [`Builders::overlay_column`], named as [`Builders::overlay_named`].
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn overlay_column_named(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        at: Placement,
        id: &str,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.pinned(mem, out, children, at, true, Some(id)) }
    }

    /// As [`Builders::overlay`], with the new `div` a flex column: for an element laid out as
    /// the flexible child of a column (`DiscordApp`'s content, 2.3.21), which a plain `div`
    /// leaves short of its height.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn overlay_column(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        at: Placement,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.pinned(mem, out, children, at, true, None) }
    }

    /// Puts `children` in a row just left of the element at `out`: a new flex-row `div` that does
    /// not shrink holds, in flow, a row with the children (centred, `gap` pixels apart, as high as
    /// the element) and then the element. The row takes its own width in the parent's layout, so
    /// whatever shares the parent (the chat input's text field) gets narrower and wraps before the
    /// children, as before the client's own buttons (it was an absolutely placed row on the
    /// element's left edge, which took no width, so long text ran under the children). For the
    /// chat bar's plugin buttons beside the client's own input buttons: they follow the client's
    /// row wherever the chat input puts it. `Ok(false)`, with the element left as it was, when
    /// there is nothing to add, no styling, or a fresh `Div` does not look as expected.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn beside(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        gap: f32,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.beside_as(mem, out, children, gap, None) }
    }

    /// As [`Builders::beside`], with the new in-flow row named `id`, as [`Builders::overlay_named`]
    /// names its pinned `div`.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn beside_named(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        gap: f32,
        id: &str,
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.beside_as(mem, out, children, gap, Some(id)) }
    }

    unsafe fn beside_as(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        gap: f32,
        id: Option<&str>,
    ) -> Result<bool, ElementError> {
        let Some(styling) = self.styling.filter(|_| self.layout) else {
            return Ok(false);
        };
        if children.is_empty() {
            return Ok(false);
        }
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        // The function this wraps is the gift button's render (the one holding `gift-button.wrap`):
        // with HideComposerButtons' patch it returns an empty element (a zero first word, the rest
        // unwritten) instead of the button. There is then nothing to put the children beside: they
        // take its place on their own, so the bar does not vanish with the gift.
        let empty = arena == 0;
        if !empty && (data == 0 || vtable == 0 || zero != 0) {
            return Err(ElementError::NotAnElement);
        }
        if self.text.is_none() && children.iter().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        let location = (&raw const LOCATION) as usize;
        let mut root = DivSlot([0; DIV_ROOM]);
        let mut holder = DivSlot([0; DIV_ROOM]);
        // `align: Center`: the client's own row keeps its height and sits in the middle of the
        // root, which is as high as the taller of it and the children. Stretched (the default),
        // a row shorter than the children's 32 px slots grew with them and its icons (GIF,
        // stickers, emoji) rode a couple of pixels higher than the children and the gift.
        let root_style = Style {
            flex: Some(style::Direction::Row),
            align: Some(style::Align::Center),
            shrink: Some(0.0),
            ..Style::default()
        };
        let holder_style = Style {
            flex: Some(style::Direction::Row),
            align: Some(style::Align::Center),
            gap: Some(gap),
            shrink: Some(0.0),
            ..Style::default()
        };
        // SAFETY: forwarded from the caller's contract; both `Div`s have just been made, and
        // their styles are theirs. Nothing is moved until both took their styles: a `Div` given
        // up here stays in the frame's arena unused.
        let styled = unsafe {
            (self.div)(address(&mut root), location);
            (self.div)(address(&mut holder), location);
            let root_at = (styling.style)(address(&mut root)) as *mut u8;
            let holder_at = (styling.style)(address(&mut holder)) as *mut u8;
            style::write(root_at, &root_style) && style::write(holder_at, &holder_style)
        };
        if !styled {
            return Ok(false);
        }
        if let (Some(id), Some(clicks)) = (id.and_then(intern), self.clicks) {
            // SAFETY: as above: `root` is a `Div` just made, with no id yet.
            unsafe { clicks.name(address(&mut root), id) };
        }
        // SAFETY: as in `mark`: each value is moved once, and `original` is moved into the root
        // before `out` is written over.
        unsafe {
            for child in children {
                let mut element = self.make(*child)?;
                (self.push_child)(address(&mut holder) + CHILDREN, address(&mut element));
            }
            let mut element = AnySlot([0; 4]);
            (self.into_any)(address(&mut element), address(&mut holder));
            let list = address(&mut root) + CHILDREN;
            (self.push_child)(list, address(&mut element));
            if !empty {
                (self.push_child)(list, address(&mut original));
            }
            (self.into_any)(out, address(&mut root));
        }
        Ok(true)
    }

    /// The layout fields of the style of the `Div` at `div`, as a line for the log; `None` when
    /// it cannot be read or does not look like a style.
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn describe_div(&self, mem: &dyn Memory, div: usize) -> Option<String> {
        let styling = self.styling?;
        // SAFETY: the caller's contract: `div` is a live `Div`.
        let at = unsafe { (styling.style)(div) };
        let mut bytes = vec![0u8; STYLE_SIZE];
        (mem.read(at, &mut bytes) && style::looks_like_refinement(&bytes))
            .then(|| style::describe(&bytes))
    }

    /// The width in pixels the style of the `Div` at `div` sets, when it sets one.
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn width_of(&self, mem: &dyn Memory, div: usize) -> Option<f32> {
        let styling = self.styling?;
        // SAFETY: the caller's contract: `div` is a live `Div`.
        let at = unsafe { (styling.style)(div) };
        let mut bytes = vec![0u8; STYLE_SIZE];
        (mem.read(at, &mut bytes) && style::looks_like_refinement(&bytes))
            .then(|| style::width_in(&bytes))?
    }

    /// A picture of PhoeCord's own ([`crate::theme::serve::serve_icons`]), `size` pixels square;
    /// `None` without the image builders or for another URL.
    ///
    /// # Safety
    /// As [`Builders::image`].
    pub unsafe fn own_icon(&self, url: &str, size: f32) -> Option<Child> {
        let images = self.images?;
        let size = crate::hooks::image::Size::Pixels {
            width: size,
            height: size,
        };
        // SAFETY: forwarded from the caller's contract.
        unsafe { images.served_image(url, size) }.map(|image| image.element)
    }

    /// Finds how the client keeps a `Div`'s children, from its own push: a fresh `Div` of ours
    /// gets four elements (one at a time) and its children's field is read after each, to see
    /// where the count and the elements' address are, and whether the first ones are kept inline.
    /// Run once, on the UI thread while the client draws; the `Div` is given up unused (what its
    /// children point at is the frame's, and nothing drops it).
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn probe_children(&self, mem: &dyn Memory) -> Result<ChildrenLayout, String> {
        let location = (&raw const LOCATION) as usize;
        let mut div = DivSlot([0; DIV_ROOM]);
        let at = address(&mut div);
        let read = || -> Result<Vec<u64>, String> {
            let mut raw = vec![0u8; 8 * CHILD_AREA_WORDS];
            if mem.read(at + CHILDREN, &mut raw) {
                Ok(words_of(&raw))
            } else {
                Err("the probe's children are not readable".to_string())
            }
        };
        let mut seen = Vec::new();
        let mut made = Vec::new();
        // SAFETY: forwarded from the caller's contract; each element is moved once, onto the
        // children of the `Div` made here.
        unsafe {
            (self.div)(at, location);
            for _ in 0..PROBE_PUSHES {
                let mut element = self.make(Child::EmptyDiv).map_err(|e| format!("{e:?}"))?;
                made.push(element.0.map(|w| w as u64));
                (self.push_child)(at + CHILDREN, address(&mut element));
                seen.push(read()?);
            }
        }
        let dump = || {
            seen.iter()
                .map(|s| format!("{s:x?}"))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let lens = |i: usize, from: usize| (from..PROBE_PUSHES).all(|k| seen[k][i] == k as u64 + 1);
        let spilled_len = (0..CHILD_AREA_WORDS).find(|&i| lens(i, 2));
        let spilled_ptr = (0..CHILD_AREA_WORDS).find(|&i| {
            let p = seen[PROBE_PUSHES - 1][i] as usize;
            if p < LOWEST_ADDRESS || !p.is_multiple_of(8) {
                return false;
            }
            let mut raw = vec![0u8; 8 * ANY_ELEMENT_WORDS * PROBE_PUSHES];
            let read = mem.read(p, &mut raw);
            let all = words_of(&raw);
            read && made.iter().enumerate().all(|(n, m)| {
                (0..ANY_ELEMENT_WORDS).all(|k| all[n * ANY_ELEMENT_WORDS + k] == m[k])
            })
        });
        let (Some(len), Some(ptr)) = (spilled_len, spilled_ptr) else {
            return Err(format!(
                "no spilled form found (count word {spilled_len:?}, address word {spilled_ptr:?}); words after each push: {}",
                dump()
            ));
        };
        let inline = (0..CHILD_AREA_WORDS).find_map(|data| {
            let holds = |k: usize, n: usize| {
                seen[k]
                    .get(data + n * ANY_ELEMENT_WORDS..data + (n + 1) * ANY_ELEMENT_WORDS)
                    .is_some_and(|w| w == made[n])
            };
            if !holds(0, 0) {
                return None;
            }
            let len = (0..CHILD_AREA_WORDS).find(|&i| seen[0][i] == 1 && seen[1][i] == 2)?;
            let cap = if holds(1, 1) { 2 } else { 1 };
            Some(Inline { len, data, cap })
        });
        Ok(ChildrenLayout {
            ptr,
            len,
            inline,
            tail_zero: made[0][3] == 0,
        })
    }

    /// What the children of the `Div` at `div` look like, for the log when
    /// [`Builders::push_first`] gave up: the words of the children's field and around it, the
    /// form read and why a child was refused.
    pub fn explain_children(
        &self,
        mem: &dyn Memory,
        div: usize,
        layout: Option<&ChildrenLayout>,
        base: usize,
    ) -> String {
        let mut raw = vec![0u8; 8 * 8];
        let around = if mem.read(div + CHILDREN - 0x10, &mut raw) {
            words_of(&raw)
                .iter()
                .map(|w| format!("{w:#x}"))
                .collect::<Vec<_>>()
                .join(" ")
        } else {
            "unreadable".into()
        };
        let read = match layout {
            Some(layout) => match children_of(mem, div, layout, base) {
                Ok(list) => format!("read as {} children", list.len),
                Err(why) => why,
            },
            None => "no layout probed".into(),
        };
        format!("words at +0x30..+0x70: [{around}]; layout {layout:?}; {read}")
    }

    /// Puts `child` first among the children of the `Div` at `div`, which is not yet an element
    /// (the Spotify card's room at the top of the user panel stack). The client's push only
    /// appends, so the child is pushed and then moved to the front in the children's own
    /// storage, which `layout` ([`Builders::probe_children`]) describes. All of it is checked
    /// first, read-only (every child must read as an element), and `Ok(false)` leaves `div` as
    /// it was when it does not look like that. An `Err` after the push cannot happen unless the
    /// client's push did something else than append.
    ///
    /// # Safety
    /// As [`Builders::push_into`].
    pub unsafe fn push_first(
        &self,
        mem: &dyn Memory,
        layout: &ChildrenLayout,
        div: usize,
        child: Child,
    ) -> Result<bool, ElementError> {
        if div == 0 || !div.is_multiple_of(8) || mem.word(div).is_none() {
            return Err(ElementError::Unreadable);
        }
        let Ok(before) = children_of(mem, div, layout, 0) else {
            return Ok(false);
        };
        // SAFETY: forwarded from the caller's contract; the push consumes the element made here.
        let words = unsafe {
            let mut element = self.make(child)?;
            let words = element.0.map(|w| w as u64);
            (self.push_child)(div + CHILDREN, address(&mut element));
            words
        };
        let after = children_of(mem, div, layout, 0).map_err(|_| ElementError::NotAnElement)?;
        if after.len != before.len + 1 || after.last() != Some(words) {
            return Err(ElementError::NotAnElement);
        }
        let mut moved = vec![words];
        moved.extend(&after.items[..before.len]);
        // SAFETY: `after.ptr` holds `after.len` elements (read just now), owned by the `Div`; the
        // same words, in a new order, are written back over them, so nothing is lost or doubled.
        unsafe {
            std::ptr::copy_nonoverlapping(
                moved.as_ptr().cast::<u8>(),
                after.ptr as *mut u8,
                moved.len() * 8 * ANY_ELEMENT_WORDS,
            );
        }
        Ok(true)
    }

    /// Puts `children` in the middle of the element at `out`, over it (P.85, RadialStatus's ring
    /// on an avatar): a new `div` as large as the element (not as its parent, unlike
    /// [`Builders::cover`]) holds it and a `div` pinned to all four of its edges that centres the
    /// children both ways. The children take no room; an element larger than its picture (a
    /// profile's avatar with its cut-out border) keeps them centred on it. `Ok(false)`, with the
    /// element left as it was, when there is nothing to add, no styling, or a fresh `Div` does not
    /// look as expected.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn centre_over(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.centre_in(mem, out, children, None) }
    }

    /// As [`Builders::centre_over`], with `pad` pixels of padding on each side of the root (P.85:
    /// an avatar whose picture is drawn smaller by twice `pad` keeps its footprint, whatever its
    /// element adds around the picture, such as a profile's cut-out border; the ring stays
    /// centred on the element, so ring, border and picture are concentric).
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn centre_in(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        pad: Option<f32>,
    ) -> Result<bool, ElementError> {
        let Some(styling) = self.styling.filter(|_| self.layout) else {
            return Ok(false);
        };
        if children.is_empty() {
            return Ok(false);
        }
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        if self.text.is_none() && children.iter().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        let location = (&raw const LOCATION) as usize;
        let mut root = DivSlot([0; DIV_ROOM]);
        let mut holder = DivSlot([0; DIV_ROOM]);
        // The root is a row as large as the element: it neither grows nor shrinks in its parent,
        // and the element sits in its middle should the parent stretch it.
        let root_style = Style {
            flex: Some(style::Direction::Row),
            align: Some(style::Align::Center),
            justify: Some(style::Justify::Center),
            shrink: Some(0.0),
            padding: pad.map(style::Edges::all),
            ..Style::default()
        };
        let holder_style = Style {
            flex: Some(style::Direction::Row),
            align: Some(style::Align::Center),
            justify: Some(style::Justify::Center),
            inset: Some([Some(0.0); 4]),
            ..Style::default()
        };
        // SAFETY: forwarded from the caller's contract; both `Div`s have just been made, and
        // their styles are theirs. Nothing is moved until both took their styles: a `Div` given
        // up here stays in the frame's arena unused.
        let styled = unsafe {
            (self.div)(address(&mut root), location);
            (self.div)(address(&mut holder), location);
            let root_at = (styling.style)(address(&mut root)) as *mut u8;
            let holder_at = (styling.style)(address(&mut holder)) as *mut u8;
            style::write(root_at, &root_style) && style::write(holder_at, &holder_style)
        };
        if !styled {
            return Ok(false);
        }
        // SAFETY: as in `mark`: each value is moved once, and `original` is moved into the root
        // before `out` is written over; the pinned holder comes last, so it is drawn over it.
        unsafe {
            for child in children {
                let mut element = self.make(*child)?;
                (self.push_child)(address(&mut holder) + CHILDREN, address(&mut element));
            }
            let mut element = AnySlot([0; 4]);
            (self.into_any)(address(&mut element), address(&mut holder));
            let list = address(&mut root) + CHILDREN;
            (self.push_child)(list, address(&mut original));
            (self.push_child)(list, address(&mut element));
            (self.into_any)(out, address(&mut root));
        }
        Ok(true)
    }

    /// Puts the element at `out` in a new `div` as large as it (a row that neither grows nor
    /// shrinks, the element in its middle) that draws nothing of it outside its own box (P.85:
    /// the profile's custom status bubble without the tail circles that stand out of it).
    /// `Ok(false)`, with the element left as it was, without styling or when a fresh `Div` does
    /// not look as expected.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn clip(&self, mem: &dyn Memory, out: usize) -> Result<bool, ElementError> {
        let Some(styling) = self.styling.filter(|_| self.layout) else {
            return Ok(false);
        };
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        let root_style = Style {
            flex: Some(style::Direction::Row),
            align: Some(style::Align::Center),
            justify: Some(style::Justify::Center),
            shrink: Some(0.0),
            clip: true,
            ..Style::default()
        };
        let mut root = DivSlot([0; DIV_ROOM]);
        // SAFETY: forwarded from the caller's contract; the `Div` has just been made and its
        // style is its own. A `Div` given up here stays in the frame's arena unused.
        let styled = unsafe {
            (self.div)(address(&mut root), (&raw const LOCATION) as usize);
            style::write((styling.style)(address(&mut root)) as *mut u8, &root_style)
        };
        if !styled {
            return Ok(false);
        }
        // SAFETY: as in `mark`: `original` is moved into the root before `out` is written over.
        unsafe {
            (self.push_child)(address(&mut root) + CHILDREN, address(&mut original));
            (self.into_any)(out, address(&mut root));
        }
        Ok(true)
    }

    unsafe fn pinned(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        at: Placement,
        column: bool,
        id: Option<&str>,
    ) -> Result<bool, ElementError> {
        let Some(styling) = self.styling else {
            return Ok(false);
        };
        if children.is_empty() {
            return Ok(false);
        }
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        if self.text.is_none() && children.iter().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        let location = (&raw const LOCATION) as usize;
        let mut root = DivSlot([0; DIV_ROOM]);
        let mut holder = DivSlot([0; DIV_ROOM]);
        // SAFETY: forwarded from the caller's contract; both `Div`s have just been made. Nothing
        // is moved until both took their styles: a `Div` given up here stays in the frame's
        // arena unused.
        let styled = unsafe {
            (self.div)(address(&mut root), location);
            (self.div)(address(&mut holder), location);
            let filled = if column {
                styling.fill_column(address(&mut root))
            } else {
                styling.fill(address(&mut root))
            };
            filled && styling.pin(address(&mut holder), at)
        };
        if !styled {
            return Ok(false);
        }
        if let (Some(id), Some(clicks)) = (id.and_then(intern), self.clicks) {
            // SAFETY: as above: `holder` is a `Div` just made, with no id yet.
            unsafe { clicks.name(address(&mut holder), id) };
        }
        // SAFETY: as in `mark`: each value is moved once, and `original` is moved into the root
        // before `out` is written over.
        unsafe {
            for child in children {
                let mut element = self.make(*child)?;
                (self.push_child)(address(&mut holder) + CHILDREN, address(&mut element));
            }
            let mut element = AnySlot([0; 4]);
            (self.into_any)(address(&mut element), address(&mut holder));
            let list = address(&mut root) + CHILDREN;
            (self.push_child)(list, address(&mut original));
            (self.push_child)(list, address(&mut element));
            (self.into_any)(out, address(&mut root));
        }
        Ok(true)
    }

    /// Puts `children` over the whole of the element at `out` (2.3.12, a modal over the layer
    /// stack): a new `div` as large as its parent holds the element and an absolutely placed
    /// `div` that covers all of it, with the children in it. Like [`Builders::overlay`], but the
    /// pinned `div` is as large as the element, so a scrim in it dims all of it. The new `div` is a
    /// flex column, as with [`Builders::overlay_column`]: the element it holds (`DiscordApp`'s
    /// content) keeps its height. `Ok(false)`, with the element left as it was, when there is
    /// nothing to add, no styling, or a fresh `Div` does not look as expected.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn cover(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.layer(mem, out, children, false) }
    }

    /// Puts `children` behind the whole of the element at `out` (3.1.4, a theme's background
    /// picture behind `DiscordApp`'s content): as [`Builders::cover`], but the pinned `div` is the
    /// root's first child, so it is painted first and the element over it. It takes no room in
    /// the column. The element shows the children only where it is itself translucent.
    ///
    /// # Safety
    /// As [`Builders::mark`].
    pub unsafe fn underlay(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
    ) -> Result<bool, ElementError> {
        // SAFETY: forwarded.
        unsafe { self.layer(mem, out, children, true) }
    }

    /// [`Builders::cover`] or, `behind`, [`Builders::underlay`].
    unsafe fn layer(
        &self,
        mem: &dyn Memory,
        out: usize,
        children: &[Child],
        behind: bool,
    ) -> Result<bool, ElementError> {
        let Some(styling) = self.styling else {
            return Ok(false);
        };
        if children.is_empty() {
            return Ok(false);
        }
        let mut original = AnySlot([0; 4]);
        for (i, word) in original.0.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original.0;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        if self.text.is_none() && children.iter().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        let location = (&raw const LOCATION) as usize;
        let mut root = DivSlot([0; DIV_ROOM]);
        let mut holder = DivSlot([0; DIV_ROOM]);
        // SAFETY: forwarded from the caller's contract; both `Div`s have just been made. Nothing
        // is moved until both took their styles: a `Div` given up here stays in the frame's
        // arena unused.
        let styled = unsafe {
            (self.div)(address(&mut root), location);
            (self.div)(address(&mut holder), location);
            styling.fill_column(address(&mut root))
                && styling.fill(address(&mut holder))
                && styling.pin(
                    address(&mut holder),
                    Placement {
                        top: 0.0,
                        right: 0.0,
                        from_bottom: false,
                        from_left: false,
                    },
                )
        };
        if !styled {
            return Ok(false);
        }
        // SAFETY: as in `overlay`: each value is moved once, and `original` is moved into the
        // root before `out` is written over.
        unsafe {
            for child in children {
                let mut element = self.make(*child)?;
                (self.push_child)(address(&mut holder) + CHILDREN, address(&mut element));
            }
            let mut element = AnySlot([0; 4]);
            (self.into_any)(address(&mut element), address(&mut holder));
            let list = address(&mut root) + CHILDREN;
            if behind {
                (self.push_child)(list, address(&mut element));
                (self.push_child)(list, address(&mut original));
            } else {
                (self.push_child)(list, address(&mut original));
                (self.push_child)(list, address(&mut element));
            }
            (self.into_any)(out, address(&mut root));
        }
        Ok(true)
    }

    /// A new `div` as `block` says, holding its children in order. Without the style functions
    /// or [`Builders::with_layout`] it is unstyled, and without [`Builders::with_clicks`] it
    /// takes no click: [`Built`] says which, so a caller can leave out a button that would do
    /// nothing. A clickable block gets the pointing-hand cursor. On an error no client function
    /// has been called.
    ///
    /// # Safety
    /// As [`Builders::mark`]: the functions are the client's own, and the call is made on its UI
    /// thread during a draw. Each [`Child::Ready`] is used here and nowhere else.
    pub unsafe fn block(&self, block: &Block<'_>) -> Result<Built, ElementError> {
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.block_with(block, |_| {}) }
    }

    /// As [`Builders::block`], with `adorn` given the finished `Div` before it becomes an
    /// element: for listeners a [`Block`] has no field for.
    ///
    /// # Safety
    /// As [`Builders::block`]; `adorn` may only write into the `Div` it is given.
    pub unsafe fn block_with(
        &self,
        block: &Block<'_>,
        adorn: impl FnOnce(usize),
    ) -> Result<Built, ElementError> {
        if self.text.is_none() && block.children.iter().any(|c| matches!(c, Child::Text(_))) {
            return Err(ElementError::NoText);
        }
        let mut children = Vec::with_capacity(block.children.len());
        for child in block.children {
            // SAFETY: forwarded from the caller's contract.
            children.push(unsafe { self.make(*child)? });
        }
        let click = block.click.zip(self.clicks);
        let mut wanted = block.style;
        // The cursor also makes sure GPUI gives the `Div` a hitbox.
        wanted.pointer |= click.is_some();
        if matches!(block.hover, Hover::Reveal { .. } | Hover::Lift { .. }) {
            wanted.opacity = None;
        }
        let mut div = DivSlot([0; DIV_ROOM]);
        let mut element = AnySlot([0; 4]);
        // SAFETY: forwarded from the caller's contract. The `Div` has just been made, so its
        // style is the client's default and its interactivity empty; each child is moved once,
        // and the `Div` is consumed once.
        let (styled, clickable, hovers) = unsafe {
            (self.div)(address(&mut div), (&raw const LOCATION) as usize);
            let styled = match self.styling.filter(|_| self.layout) {
                Some(styling) => {
                    style::write((styling.style)(address(&mut div)) as *mut u8, &wanted)
                }
                None => block.style == Style::default(),
            };
            if block.style.blocks_hits
                && let Some(styling) = self.styling
                && let Some(at) = groups()
            {
                let hits =
                    ((styling.interactivity)(address(&mut div)) as *mut u8).add(at.blocks_hits);
                if hits.read() == 0 {
                    hits.write(1);
                }
            }
            let clickable = click.is_some_and(|(click, clicks)| {
                clicks.attach(address(&mut div), click.id, click.key)
            });
            if !clickable && let (Some(id), Some(clicks)) = (block.id, self.clicks) {
                clicks.name(address(&mut div), id);
            }
            let hovers = match (block.hover, self.styling) {
                (Hover::None, _) | (_, None) => false,
                (Hover::Group(name), Some(styling)) => styling.name_group(address(&mut div), name),
                (Hover::Reveal { group, until }, Some(styling)) => {
                    styling.reveal_on_hover(address(&mut div), group, until)
                }
                (Hover::Lift { group, until }, Some(styling)) => {
                    styling.name_group(address(&mut div), group)
                        && styling.reveal_on_hover(address(&mut div), group, until)
                }
            };
            for child in &mut children {
                (self.push_child)(address(&mut div) + CHILDREN, address(child));
            }
            adorn(address(&mut div));
            (self.into_any)(address(&mut element), address(&mut div));
            (styled, clickable, hovers)
        };
        Ok(Built {
            element: Child::Ready(element.0),
            styled,
            clickable,
            hovers,
        })
    }

    /// Makes the element at `out` report `click` (2.4.16, a click on the client's avatar): it is
    /// moved into a new, otherwise unstyled `div` that takes the click, and that `div` is written
    /// to `out`. `Ok(false)`, with the element left as it was, without the click functions. Once
    /// the element is moved, `out` always gets the new `div`, even when the click could not be
    /// attached (`Ok(false)` then too). On an error no client function has been called.
    ///
    /// # Safety
    /// As [`Builders::mark`]: `out` holds the `AnyElement` the hooked function has just written.
    pub unsafe fn clickable(
        &self,
        mem: &dyn Memory,
        out: usize,
        click: Click,
    ) -> Result<bool, ElementError> {
        if self.clicks.is_none() {
            return Ok(false);
        }
        let mut original = [0usize; ANY_ELEMENT_WORDS];
        for (i, word) in original.iter_mut().enumerate() {
            *word = mem.word(out + 8 * i).ok_or(ElementError::Unreadable)?;
        }
        let [arena, data, vtable, zero] = original;
        if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
            return Err(ElementError::NotAnElement);
        }
        let block = Block {
            click: Some(click),
            children: &[Child::Ready(original)],
            ..Block::default()
        };
        // SAFETY: forwarded from the caller's contract; the client's element is moved into the
        // block once.
        let built = unsafe { self.block(&block)? };
        let Child::Ready(words) = built.element else {
            return Err(ElementError::NotAnElement);
        };
        // SAFETY: `out` holds an `AnyElement` (checked above), four words the hooked function
        // wrote and its caller owns; the element that was there now lives in the block, so it is
        // written over without being dropped.
        unsafe { (out as *mut [usize; ANY_ELEMENT_WORDS]).write(words) };
        Ok(built.clickable)
    }

    /// Fallback for an inactive component. Always initializes its return slot.
    ///
    /// # Safety
    /// As [`Builders::append`].
    #[cfg(all(native_hooks, feature = "dll"))]
    pub(super) unsafe fn empty_element(&self) -> [usize; 4] {
        // SAFETY: the component is running on the GPUI thread with the live builders.
        unsafe {
            self.make(Child::EmptyDiv)
                .expect("empty Div needs no optional builders")
                .0
        }
    }

    /// One child as an `AnyElement`.
    ///
    /// # Safety
    /// As [`Builders::append`].
    unsafe fn make(&self, child: Child) -> Result<AnySlot, ElementError> {
        let mut element = AnySlot([0; 4]);
        match child {
            Child::EmptyDiv => {
                let mut div = DivSlot([0; DIV_ROOM]);
                // SAFETY: forwarded from the caller's contract. Both slots are as large as what
                // is written and aligned as the client aligns them; the `Div` is consumed once.
                unsafe {
                    (self.div)(address(&mut div), (&raw const LOCATION) as usize);
                    (self.into_any)(address(&mut element), address(&mut div));
                }
            }
            Child::Ready(words) => element.0 = words,
            Child::Text(text) => {
                let Some(convert) = self.text else {
                    return Err(ElementError::NoText);
                };
                let mut string = SharedString::of(text);
                // SAFETY: forwarded from the caller's contract. The converter moves the 24
                // bytes, which point at a string that is never freed and own nothing.
                unsafe { convert(address(&mut element), address(&mut string)) };
            }
        }
        Ok(element)
    }

    /// Puts an empty `div` in place of the element at `out`, as a view's render returns when it
    /// has nothing to show (HideNitroClutter's quest card). The element given up stays in the
    /// frame's arena unused, as [`Builders::veil`]'s spare `Div`s do. `Err`, with `out` left as it
    /// was, when `out` holds no element.
    ///
    /// # Safety
    /// As [`Builders::append`].
    pub unsafe fn blank(&self, mem: &dyn Memory, out: usize) -> Result<(), ElementError> {
        if !holds_element(mem, out) {
            return Err(ElementError::NotAnElement);
        }
        let mut div = DivSlot([0; DIV_ROOM]);
        // SAFETY: forwarded from the caller's contract: `div` and `into_any` are the client's own,
        // `div` fills the fresh slot and `into_any` moves it into `out`, which the client's render
        // has just written and the caller owns until it returns.
        unsafe {
            (self.div)(address(&mut div), (&raw const LOCATION) as usize);
            (self.into_any)(out, address(&mut div));
        }
        Ok(())
    }

    /// [`Builders::append`] of one empty `div`: PhoeCord's mark on a view while a surface has
    /// nothing else to draw.
    ///
    /// # Safety
    /// As [`Builders::append`].
    pub unsafe fn append_empty_div(
        &self,
        mem: &dyn Memory,
        out: usize,
    ) -> Result<(), ElementError> {
        // SAFETY: forwarded from the caller's contract.
        unsafe { self.append(mem, out, &[Child::EmptyDiv]) }
    }
}

#[cfg(test)]
pub(crate) mod stand_in {
    //! Functions with the builders' calling convention that write down what they are given.

    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Debug, PartialEq)]
    pub enum Call {
        /// `div`: the slot it filled, and the line of its `Location`.
        Div { out: usize, line: u32 },
        /// A push: the children address and the child's four words.
        Push { children: usize, child: [u64; 4] },
        /// `into_any`: where to, and from which `Div`.
        IntoAny { out: usize, div: usize },
        /// `text`: the string's first eight bytes (the form's tag, then zeroes) and its text.
        Text { head: [u8; 8], text: String },
    }

    /// The element the stand-in `text` makes for `text`.
    pub fn text_element(text: &'static str) -> [u64; 4] {
        [0x7E, text.as_ptr() as u64, text.len() as u64, 0]
    }

    /// `align-items`, as `hooks::style` writes it (a [`style::Align`] byte).
    const STYLE_ALIGN: usize = 0x279;
    /// `min-width` and `flex-shrink`, as `hooks::style` writes them.
    const STYLE_MIN_WIDTH: usize = 0x1f8;
    const STYLE_SHRINK: usize = 0xf8;

    /// What a `Div` looked like when it was turned into an element.
    #[derive(Debug, Default, PartialEq)]
    pub struct Look {
        pub div: usize,
        pub struck: bool,
        pub opacity: Option<f32>,
        pub group: Option<String>,
        /// The group watched, and the opacity the element takes while it is hovered.
        pub group_hover: Option<(String, Option<f32>)>,
        pub layout: Layout,
    }

    /// The position byte and the lengths as `(tag, value)`.
    #[derive(Debug, PartialEq)]
    pub struct Layout {
        pub position: u8,
        pub top: (u32, f32),
        pub bottom: (u32, f32),
        pub right: (u32, f32),
        pub left: (u32, f32),
        pub width: (u32, f32),
        pub height: (u32, f32),
        /// The `Display` and `FlexDirection` bytes.
        pub display: u8,
        pub direction: u8,
        /// The `align-items` byte.
        pub align: u8,
        pub min_width: (u32, f32),
        /// `flex-shrink` as an `Option<f32>`'s tag and value.
        pub shrink: (u32, f32),
    }

    /// A style nobody wrote to.
    impl Default for Layout {
        fn default() -> Layout {
            let unset = (NO_LENGTH, 0.0);
            Layout {
                position: NO_POSITION,
                top: unset,
                bottom: unset,
                right: unset,
                left: unset,
                width: unset,
                height: unset,
                display: u8::MAX,
                direction: u8::MAX,
                align: u8::MAX,
                min_width: unset,
                shrink: (0, 0.0),
            }
        }
    }

    unsafe fn read_length(style: *const u8, field: usize) -> (u32, f32) {
        // SAFETY: inside a stand-in style, and aligned.
        unsafe {
            (
                style.add(field).cast::<u32>().read(),
                style.add(field + 4).cast::<f32>().read(),
            )
        }
    }

    /// The memory behind a `Div` handle, as far as PhoeCord touches it.
    #[repr(C, align(16))]
    struct Arena {
        interactivity: [u8; 0x4e8],
        style: [u8; STYLE_SIZE],
    }

    thread_local! {
        /// Each `Div`'s style and interactivity as they were when it became an element.
        static RAW: RefCell<Vec<(Vec<u8>, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
        pub static CALLS: RefCell<Vec<Call>> = const { RefCell::new(Vec::new()) };
        static LOOKS: RefCell<Vec<Look>> = const { RefCell::new(Vec::new()) };
        /// Makes the stand-in allocator fail.
        pub static NO_MEMORY: Cell<bool> = const { Cell::new(false) };
        /// Makes `div()` hand out a layout PhoeCord does not know.
        pub static OTHER_LAYOUT: Cell<bool> = const { Cell::new(false) };
    }

    pub fn take_raw() -> Vec<(Vec<u8>, Vec<u8>)> {
        RAW.with(|r| std::mem::take(&mut *r.borrow_mut()))
    }

    pub fn take_looks() -> Vec<Look> {
        LOOKS.with(|l| std::mem::take(&mut *l.borrow_mut()))
    }

    /// `StyleRefinement::default()`, as far as PhoeCord reads it.
    unsafe fn fresh_style(at: *mut u8) {
        // SAFETY: the caller passes `STYLE_SIZE` writable bytes.
        unsafe {
            at.write_bytes(0, STYLE_SIZE);
            crate::hooks::style::stand_in::unset(at);
            at.add(STYLE_STRIKE).cast::<u32>().write(2);
            at.add(STYLE_POSITION).write(NO_POSITION);
            for field in [
                STYLE_TOP,
                STYLE_RIGHT,
                STYLE_BOTTOM,
                STYLE_LEFT,
                STYLE_WIDTH,
                STYLE_HEIGHT,
            ] {
                at.add(field).cast::<u32>().write(NO_LENGTH);
            }
        }
    }

    unsafe fn read_opacity(style: *const u8) -> Option<f32> {
        // SAFETY: inside a stand-in style, and aligned.
        unsafe {
            (style.add(STYLE_OPACITY).cast::<u32>().read() == 1)
                .then(|| style.add(STYLE_OPACITY + 4).cast::<f32>().read())
        }
    }

    unsafe fn read_shared(at: *const u8) -> Option<String> {
        // SAFETY: a `None` (first byte `0xff`) or a `SharedString` in the static form.
        unsafe {
            if *at == 0xff || (OTHER_LAYOUT.get() && *at == 0) {
                return None;
            }
            assert_eq!(*at, 0x18, "only the static form is written");
            let text = at.add(8).cast::<*const u8>().read();
            let len = at.add(16).cast::<usize>().read();
            Some(String::from_utf8_lossy(std::slice::from_raw_parts(text, len)).into_owned())
        }
    }

    unsafe fn look(div: usize) -> Look {
        // SAFETY: `div` is a handle the stand-in `div` filled.
        unsafe {
            let arena = *((div + 8) as *const *const Arena);
            let style = (*arena).style.as_ptr();
            let inter = (*arena).interactivity.as_ptr();
            let struck = style.add(STYLE_STRIKE).cast::<u32>().read() == 0
                && style.add(STYLE_STRIKE_THICKNESS).cast::<f32>().read() == 1.0;
            let group_hover = read_shared(inter.add(GROUP_HOVER)).map(|name| {
                let boxed = inter.add(GROUP_HOVER_STYLE).cast::<*const u8>().read();
                (name, read_opacity(boxed))
            });
            Look {
                div,
                struck,
                opacity: read_opacity(style),
                group: read_shared(inter.add(GROUP)),
                group_hover,
                layout: Layout {
                    position: style.add(STYLE_POSITION).read(),
                    top: read_length(style, STYLE_TOP),
                    bottom: read_length(style, STYLE_BOTTOM),
                    right: read_length(style, STYLE_RIGHT),
                    left: read_length(style, STYLE_LEFT),
                    width: read_length(style, STYLE_WIDTH),
                    height: read_length(style, STYLE_HEIGHT),
                    display: style.add(STYLE_DISPLAY).read(),
                    direction: style.add(STYLE_DIRECTION).read(),
                    align: style.add(STYLE_ALIGN).read(),
                    min_width: read_length(style, STYLE_MIN_WIDTH),
                    shrink: read_length(style, STYLE_SHRINK),
                },
            }
        }
    }

    unsafe extern "C-unwind" fn style(div: usize) -> usize {
        // SAFETY: a handle the stand-in `div` filled.
        unsafe {
            let arena = *((div + 8) as *const *mut Arena);
            (&raw mut (*arena).style) as usize
        }
    }

    unsafe extern "C-unwind" fn interactivity(div: usize) -> usize {
        // SAFETY: a handle the stand-in `div` filled.
        unsafe { *((div + 8) as *const usize) }
    }

    unsafe extern "C-unwind" fn default_style(out: usize) {
        // SAFETY: the code under test passes a box of `STYLE_SIZE` bytes from `alloc`.
        unsafe { fresh_style(out as *mut u8) }
    }

    unsafe extern "C-unwind" fn alloc(size: usize, align: usize) -> usize {
        assert!(size == STYLE_SIZE || size == 16, "a style or one listener");
        assert_eq!(align, 8);
        if NO_MEMORY.get() {
            return 0;
        }
        // Never freed: the client would free it with its element.
        Box::leak(Box::new([0u64; STYLE_SIZE / 8])).as_mut_ptr() as usize
    }

    pub const STYLING: Styling = Styling {
        style,
        interactivity,
        default_style,
        alloc,
    };

    pub const CLICKS: Clicks = Clicks {
        interactivity,
        alloc,
    };

    fn note(call: Call) {
        CALLS.with(|c| c.borrow_mut().push(call));
    }

    pub fn take() -> Vec<Call> {
        CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
    }

    unsafe extern "C-unwind" fn div(out: usize, location: usize) {
        // SAFETY: the code under test passes its own `Location` (file pointer, length, line,
        // column) and a slot of at least four words.
        unsafe {
            let line = *((location + 16) as *const u32);
            (out as *mut u64).write(0xD1);
            let mut arena = Box::new(Arena {
                interactivity: [0; 0x4e8],
                style: [0; STYLE_SIZE],
            });
            fresh_style(arena.style.as_mut_ptr());
            arena.interactivity[GROUP] = 0xff;
            arena.interactivity[GROUP_HOVER] = 0xff;
            arena.interactivity[crate::hooks::click::ELEMENT_ID] = 0xff;
            // An empty `Vec`: its pointer is the alignment.
            arena.interactivity[crate::hooks::click::CLICK_LISTENERS + 8] = 8;
            if OTHER_LAYOUT.get() {
                arena.interactivity.fill(0);
                arena.style.fill(7);
            }
            // Never freed, as the client's arena outlives the call.
            ((out + 8) as *mut *mut Arena).write(Box::leak(arena));
            note(Call::Div { out, line });
        }
    }

    unsafe extern "C-unwind" fn push_child(children: usize, child: usize) {
        // SAFETY: the code under test passes an `AnyElement` it owns.
        let child = unsafe { *(child as *const [u64; 4]) };
        note(Call::Push { children, child });
    }

    /// As `push_child`, and the element is kept in the `Div`'s children as the client keeps it
    /// (a spilled `SmallVec`: capacity, pointer, length), for what reads them back.
    unsafe extern "C-unwind" fn push_child_stored(children: usize, child: usize) {
        // SAFETY: the code under test passes the children of a `Div` it made in real memory (at
        // least `CHILDREN + 24` bytes) and an `AnyElement` it owns.
        unsafe {
            let words = children as *mut u64;
            if words.read() == 0 {
                let heap = Box::leak(Box::new([[0u64; 4]; 64]));
                words.write(64);
                words.add(1).write(heap.as_mut_ptr() as u64);
                words.add(2).write(0);
            }
            let len = words.add(2).read() as usize;
            (words.add(1).read() as *mut [u64; 4])
                .add(len)
                .write(*(child as *const [u64; 4]));
            words.add(2).write(len as u64 + 1);
        }
        // SAFETY: as above.
        unsafe { push_child(children, child) };
    }

    /// As `push_child_stored`, in the form of a `SmallVec<[AnyElement; 2]>`: the count in the
    /// first word and the elements right after it up to two, then the capacity, the address and
    /// the count.
    unsafe extern "C-unwind" fn push_child_smallvec(children: usize, child: usize) {
        // SAFETY: as `push_child_stored`.
        unsafe {
            let words = children as *mut u64;
            let element = *(child as *const [u64; 4]);
            let first = words.read() as usize;
            if first < 2 {
                (words.add(1) as *mut [u64; 4]).add(first).write(element);
                words.write(first as u64 + 1);
            } else if first == 2 {
                let heap = Box::leak(Box::new([[0u64; 4]; 8]));
                heap[0] = (words.add(1) as *const [u64; 4]).read();
                heap[1] = (words.add(1) as *const [u64; 4]).add(1).read();
                heap[2] = element;
                words.write(8);
                words.add(1).write(heap.as_mut_ptr() as u64);
                words.add(2).write(3);
            } else {
                let len = words.add(2).read() as usize;
                (words.add(1).read() as *mut [u64; 4])
                    .add(len)
                    .write(element);
                words.add(2).write(len as u64 + 1);
            }
        }
        // SAFETY: as above.
        unsafe { push_child(children, child) };
    }

    unsafe extern "C-unwind" fn into_any(out: usize, div: usize) {
        // SAFETY: the code under test passes a slot of four words and a `Div` slot it filled.
        unsafe {
            let tag = *(div as *const u64);
            let arena = *((div + 8) as *const *const Arena);
            let raw = ((*arena).style.to_vec(), (*arena).interactivity.to_vec());
            RAW.with(|r| r.borrow_mut().push(raw));
            let looked = look(div);
            LOOKS.with(|l| l.borrow_mut().push(looked));
            (out as *mut [u64; 4]).write([0xA0, tag, 0xA2, 0]);
        }
        note(Call::IntoAny { out, div });
    }

    unsafe extern "C-unwind" fn text(out: usize, string: usize) {
        // SAFETY: the code under test passes a 24-byte `SharedString` in the static form (tag,
        // then a pointer at 8 and a length at 16) and a slot of four words.
        unsafe {
            let head = *(string as *const [u8; 8]);
            let at = *((string + 8) as *const usize);
            let len = *((string + 16) as *const usize);
            let bytes = std::slice::from_raw_parts(at as *const u8, len);
            (out as *mut [u64; 4]).write([0x7E, at as u64, len as u64, 0]);
            note(Call::Text {
                head,
                text: String::from_utf8_lossy(bytes).into_owned(),
            });
        }
    }

    pub const BUILDERS: Builders = Builders {
        div,
        push_child,
        into_any,
        text: Some(text),
        styling: Some(STYLING),
        layout: true,
        clicks: Some(CLICKS),
        inputs: Some(crate::hooks::input::stand_in::INPUTS),
        images: None,
        icons: None,
    };

    /// [`BUILDERS`] whose pushes are kept in the `Div`'s children.
    pub const STORING: Builders = Builders {
        push_child: push_child_stored,
        ..BUILDERS
    };

    /// [`BUILDERS`] whose pushes are kept in the `Div`'s children like a `SmallVec`'s.
    pub const SMALLVEC: Builders = Builders {
        push_child: push_child_smallvec,
        ..BUILDERS
    };

    /// The calls of one append onto the element `original`, checked; panics when they differ.
    pub fn assert_wrapped(calls: &[Call], out: usize, original: [u64; 4]) {
        let [
            Call::Div { out: ours, line: a },
            Call::IntoAny {
                out: ours_any,
                div: from_ours,
            },
            Call::Div { out: root, line: b },
            Call::Push {
                children: first_into,
                child: first,
            },
            Call::Push {
                children: second_into,
                child: second,
            },
            Call::IntoAny {
                out: last_out,
                div: last_div,
            },
        ] = calls
        else {
            panic!("unexpected calls: {calls:?}");
        };
        assert_ne!(ours, root);
        assert_ne!(ours_any, root);
        assert!(*a > 0 && *b > 0);
        assert_eq!(from_ours, ours);
        assert_eq!(*first_into, root + CHILDREN);
        assert_eq!(*second_into, root + CHILDREN);
        assert_eq!(*first, original, "the client's element comes first");
        assert_eq!(*second, [0xA0, 0xD1, 0xA2, 0], "then the empty div");
        assert_eq!((*last_out, last_div), (out, root));
        // `movaps` in the client: every slot is 16-byte aligned.
        assert!([ours, ours_any, root].iter().all(|s| *s % 16 == 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads that succeed only inside the four words at `at`, as copied before the call.
    struct Words {
        at: usize,
        words: [u64; 4],
    }

    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let bytes: Vec<u8> = self.words.iter().flat_map(|w| w.to_le_bytes()).collect();
            let found = addr
                .checked_sub(self.at)
                .and_then(|off| bytes.get(off..off + buf.len()));
            found.map(|src| buf.copy_from_slice(src)).is_some()
        }
    }

    /// Appends onto `words`; returns the result, the output's address and what it holds after.
    fn run(words: [u64; 4], readable: bool) -> (Result<(), ElementError>, usize, [u64; 4]) {
        let mut out = words;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at: if readable { at } else { 0x10 },
            words,
        };
        stand_in::take();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let result = unsafe { stand_in::BUILDERS.append_empty_div(&mem, at) };
        (result, at, out)
    }

    #[test]
    fn the_clients_element_and_an_empty_div_go_into_a_new_root() {
        let original = [0x11, 0x22, 0x33, 0];
        let (result, at, out) = run(original, true);
        assert_eq!(result, Ok(()));
        stand_in::assert_wrapped(&stand_in::take(), at, original);
        assert_eq!(out, [0xA0, 0xD1, 0xA2, 0], "`out` holds the new root");
    }

    #[test]
    fn a_blanked_element_is_one_empty_div() {
        let original = [0x11, 0x22, 0x33, 0];
        let mut out = original;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: original,
        };
        stand_in::take();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let result = unsafe { stand_in::BUILDERS.blank(&mem, at) };
        assert_eq!(result, Ok(()));
        let calls = stand_in::take();
        let [
            stand_in::Call::Div { out: div, .. },
            stand_in::Call::IntoAny {
                out: into,
                div: from,
            },
        ] = calls.as_slice()
        else {
            panic!("unexpected calls: {calls:?}");
        };
        assert_eq!((*into, *from), (at, *div));
        assert!(
            div.is_multiple_of(16),
            "the client's `movaps` needs the slot aligned"
        );
        assert_eq!(out, [0xA0, 0xD1, 0xA2, 0], "`out` holds the empty div");
    }

    #[test]
    fn nothing_is_blanked_where_there_is_no_element() {
        let words = [0, 0, 0, 0];
        let mut out = words;
        let at = (&raw mut out) as usize;
        let mem = Words { at, words };
        stand_in::take();
        // SAFETY: as above.
        let result = unsafe { stand_in::BUILDERS.blank(&mem, at) };
        assert_eq!(result, Err(ElementError::NotAnElement));
        assert!(stand_in::take().is_empty());
        assert_eq!(out, words);
    }

    /// As [`run`], with a list of children.
    fn append(
        builders: Builders,
        words: [u64; 4],
        children: &[Child],
    ) -> (Result<(), ElementError>, usize, [u64; 4]) {
        let mut out = words;
        let at = (&raw mut out) as usize;
        let mem = Words { at, words };
        stand_in::take();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let result = unsafe { builders.append(&mem, at, children) };
        (result, at, out)
    }

    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];

    fn text_call(text: &str) -> stand_in::Call {
        stand_in::Call::Text {
            head: [0x18, 0, 0, 0, 0, 0, 0, 0],
            text: text.into(),
        }
    }

    #[test]
    fn a_placement_from_the_bottom_sets_the_bottom_inset_not_the_top() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        let pinned = [Child::EmptyDiv];
        let composed = Composed {
            pinned: Some((
                &pinned,
                Placement {
                    top: 2.0,
                    right: 16.0,
                    from_bottom: true,
                    from_left: false,
                },
            )),
            ..Composed::default()
        };
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.compose(&mem, at, &composed) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let holder = &looks
            .iter()
            .find(|l| l.layout.position == ABSOLUTE)
            .expect("one div is pinned")
            .layout;
        assert_eq!(holder.bottom, (REMS, 2.0 / 16.0));
        assert_eq!(holder.right, (REMS, 16.0 / 16.0));
        assert_eq!(holder.top.0, NO_LENGTH, "the top stays unset");
    }

    /// The cover is a layer after the content and before the pinned children: the pictures the
    /// client draws are under it, the hover button over it.
    #[test]
    fn a_cover_is_a_layer_after_the_content_and_before_the_pinned_children() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        stand_in::take_raw();
        let pinned = [Child::EmptyDiv];
        let composed = Composed {
            cover: Some(style::Hsla::rgb(0xF2_3F43, 0.25)),
            pinned: Some((
                &pinned,
                Placement {
                    top: 0.0,
                    right: 0.0,
                    from_bottom: false,
                    from_left: false,
                },
            )),
            ..Composed::default()
        };
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.compose(&mem, at, &composed) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let raw = stand_in::take_raw();
        let layer = looks
            .iter()
            .position(|l| l.layout.position == ABSOLUTE && l.layout.top == (REMS, 0.0))
            .expect("a div placed at every edge");
        let alpha = style::stand_in::background_alpha(&raw[layer].0).expect("a background");
        assert!((alpha - 0.25).abs() < 1e-6, "{alpha}");
        let calls = stand_in::take();
        let root = calls
            .iter()
            .find_map(|c| match c {
                stand_in::Call::IntoAny { out: o, div } if *o == at => Some(*div),
                _ => None,
            })
            .expect("a root");
        let pushed: Vec<[u64; 4]> = calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Push { children, child } if *children == root + CHILDREN => {
                    Some(*child)
                }
                _ => None,
            })
            .collect();
        // The client's element, the cover, the pinned holder.
        assert_eq!(pushed.len(), 3, "{pushed:?}");
        assert_eq!(pushed[0], ORIGINAL, "the content comes first");
    }

    /// MessageLogger's overlay (live on 2.0.101321, 2026-12-13: a background behind the row was
    /// hidden by the row's own; then the tint over the row dimmed the hover toolbar): a `div` placed
    /// at every edge of the root, pushed before the element and the lines below, so they are
    /// painted over it, with the tint as its background.
    #[test]
    fn a_tint_is_a_layer_under_the_element_and_the_lines_below() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        stand_in::take_raw();
        let below = [Child::EmptyDiv];
        let composed = Composed {
            below: &below,
            tint: Some(style::Hsla::rgb(0xF2_3F43, 0.15)),
            ..Composed::default()
        };
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.compose(&mem, at, &composed) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let raw = stand_in::take_raw();
        let layer = looks
            .iter()
            .position(|l| l.layout.position == ABSOLUTE)
            .expect("one div is placed over the root");
        let edges = &looks[layer].layout;
        for edge in [edges.top, edges.right, edges.bottom, edges.left] {
            assert_eq!(edge, (REMS, 0.0), "at every edge: {edges:?}");
        }
        let alpha = style::stand_in::background_alpha(&raw[layer].0).expect("a background");
        assert!((alpha - 0.15).abs() < 1e-6, "{alpha}");
        // Pushed into the root before the element and the line below it.
        let calls = stand_in::take();
        // The root is what ends up in `out`.
        let root = calls
            .iter()
            .find_map(|c| match c {
                stand_in::Call::IntoAny { out: o, div } if *o == at => Some(*div),
                _ => None,
            })
            .expect("a root");
        let pushed: Vec<[u64; 4]> = calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Push { children, child } if *children == root + CHILDREN => {
                    Some(*child)
                }
                _ => None,
            })
            .collect();
        assert_eq!(pushed.len(), 3, "{pushed:?}");
        assert_ne!(pushed[0], ORIGINAL, "the tint layer comes first");
        assert_eq!(
            pushed[1], ORIGINAL,
            "then the client's element, with its toolbar"
        );
        // A tint alone is something to do; without styling it is left out.
        let tint_only = Composed {
            tint: Some(style::Hsla::rgb(0xF2_3F43, 0.15)),
            ..Composed::default()
        };
        // SAFETY: as above.
        assert_eq!(
            unsafe { stand_in::BUILDERS.compose(&mem, at, &tint_only) },
            Ok(true)
        );
        let unstyled = Builders {
            styling: None,
            ..stand_in::BUILDERS
        };
        // SAFETY: as above.
        assert_eq!(unsafe { unstyled.compose(&mem, at, &tint_only) }, Ok(false));
    }

    /// What goes under a message starts in its text column (live on 2.0.101321, 2026-12-13: it
    /// sat at the row's left edge): the lines go into one column padded on the left.
    #[test]
    fn an_indent_puts_the_lines_below_in_a_padded_column() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_raw();
        let below = [Child::EmptyDiv, Child::EmptyDiv];
        let composed = Composed {
            below: &below,
            indent: 72.0,
            ..Composed::default()
        };
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.compose(&mem, at, &composed) };
        assert_eq!(done, Ok(true));
        let raw = stand_in::take_raw();
        assert!(
            raw.iter()
                .any(|(style, _)| style::stand_in::padding_left(style) == Some(72.0)),
            "a column padded by the indent"
        );
        let calls = stand_in::take();
        // The root is what ends up in `out`.
        let root = calls
            .iter()
            .find_map(|c| match c {
                stand_in::Call::IntoAny { out: o, div } if *o == at => Some(*div),
                _ => None,
            })
            .expect("a root");
        let into_root = calls
            .iter()
            .filter(|c| matches!(c, stand_in::Call::Push { children, .. } if *children == root + CHILDREN))
            .count();
        assert_eq!(into_root, 2, "the element, then the one column");
        assert_eq!(indented(72.0).padding.map(|p| p.left), Some(72.0));
    }

    /// Seen live on 0.1.0.2208 (2026-12-03): a composed row sized to its content shrank, so the
    /// client's hover toolbar went left and a button pinned from the right edge drifted.
    #[test]
    fn a_composed_element_and_its_wrapper_are_as_wide_as_the_slot() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        let pinned = [Child::EmptyDiv];
        let composed = Composed {
            around: Some(Style {
                opacity: Some(0.5),
                ..Style::default()
            }),
            pinned: Some((
                &pinned,
                Placement {
                    top: 2.0,
                    right: 132.0,
                    from_bottom: false,
                    from_left: false,
                },
            )),
            ..Composed::default()
        };
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.compose(&mem, at, &composed) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let full = looks
            .iter()
            .filter(|l| l.layout.position != ABSOLUTE && l.layout.width == (RELATIVE, 1.0))
            .count();
        assert_eq!(
            full, 2,
            "the wrapper and the root fill the width: {looks:?}"
        );
        assert!(
            looks
                .iter()
                .any(|l| l.layout.position == ABSOLUTE && l.layout.right.0 == REMS),
            "the button is still pinned from the right edge"
        );
    }

    /// PinDMs' category header: a child above the row, and a collapsed row left out under it.
    #[test]
    fn children_above_go_before_the_element_and_a_hidden_one_leaves_them_alone() {
        let compose = |hide: bool| {
            let mut out = ORIGINAL;
            let at = (&raw mut out) as usize;
            let mem = Words {
                at,
                words: ORIGINAL,
            };
            stand_in::take();
            let above = [Child::EmptyDiv];
            let composed = Composed {
                above: &above,
                hide,
                ..Composed::default()
            };
            // SAFETY: the builders are the stand-ins and `out` is four writable words.
            let done = unsafe { stand_in::BUILDERS.compose(&mem, at, &composed) };
            assert_eq!(done, Ok(true));
            let calls = stand_in::take();
            // What went into the root, the last `Div` made.
            let root = calls
                .iter()
                .rev()
                .find_map(|c| match c {
                    stand_in::Call::Div { out, .. } => Some(*out),
                    _ => None,
                })
                .expect("a root");
            calls
                .iter()
                .filter_map(|c| match c {
                    stand_in::Call::Push { children, child } if *children == root + CHILDREN => {
                        Some(*child)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let shown = compose(false);
        assert_eq!(shown.len(), 2);
        assert_ne!(shown[0], ORIGINAL, "the header first");
        assert_eq!(shown[1], ORIGINAL);
        let hidden = compose(true);
        assert_eq!(hidden.len(), 1);
        assert_ne!(hidden[0], ORIGINAL, "only the header");
    }

    #[test]
    fn a_cover_holds_the_element_and_a_div_pinned_over_all_of_it() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.cover(&mem, at, &[Child::EmptyDiv]) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let holder = &looks
            .iter()
            .find(|l| l.layout.position == ABSOLUTE)
            .expect("one div is pinned")
            .layout;
        let large = looks
            .iter()
            .filter(|l| l.layout.width.0 == RELATIVE && l.layout.height.0 == RELATIVE)
            .count();
        assert_eq!(
            large, 2,
            "the root and the pinned div are as large as the parent"
        );
        assert_eq!((holder.width.0, holder.height.0), (RELATIVE, RELATIVE));
        assert_eq!((holder.top.0, holder.right.0), (REMS, REMS));
        let root = &looks
            .iter()
            .find(|l| l.layout.position != ABSOLUTE && l.layout.width.0 == RELATIVE)
            .expect("the root fills its parent")
            .layout;
        assert_eq!(
            (root.display, root.direction),
            (FLEX_DISPLAY, COLUMN),
            "the root is a flex column, so the element keeps its height"
        );
        let calls = stand_in::take();
        let Some(stand_in::Call::Push { child, .. }) = calls
            .iter()
            .find(|c| matches!(c, stand_in::Call::Push { child, .. } if *child == ORIGINAL))
        else {
            panic!("the client's element is moved into the root: {calls:?}");
        };
        assert_eq!(*child, ORIGINAL);
        assert_ne!(out, ORIGINAL, "`out` holds the new root");
    }

    #[test]
    fn an_underlay_pushes_the_pinned_div_before_the_element() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.underlay(&mem, at, &[Child::EmptyDiv]) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        assert!(
            looks.iter().any(|l| l.layout.position == ABSOLUTE
                && (l.layout.width.0, l.layout.height.0) == (RELATIVE, RELATIVE)),
            "a div as large as the parent is pinned"
        );
        let calls = stand_in::take();
        let last = calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Push { children, child } => Some((*children, *child)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let root_list = last.last().unwrap().0;
        let into_root: Vec<_> = last.iter().filter(|(l, _)| *l == root_list).collect();
        assert_eq!(
            into_root.len(),
            2,
            "the root holds the pinned div and the element"
        );
        assert_ne!(into_root[0].1, ORIGINAL, "the pinned div is painted first");
        assert_eq!(into_root[1].1, ORIGINAL, "the element is painted over it");
        assert_ne!(out, ORIGINAL, "`out` holds the new root");
    }

    #[test]
    fn a_named_overlay_gives_the_pinned_div_the_id_and_a_plain_one_none() {
        let id_of = |raw: &(Vec<u8>, Vec<u8>)| {
            let at = crate::hooks::click::ELEMENT_ID;
            (raw.1[at] == 2).then(|| {
                let ptr = usize::from_ne_bytes(raw.1[at + 16..at + 24].try_into().unwrap());
                let len = usize::from_ne_bytes(raw.1[at + 24..at + 32].try_into().unwrap());
                // SAFETY: the stand-in wrote an interned (leaked, static) string.
                unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }.to_vec()
            })
        };
        let at_place = Placement {
            top: 4.0,
            right: 200.0,
            from_bottom: false,
            from_left: true,
        };
        for (name, want) in [(Some("phoecord-title-buttons"), 1), (None, 0)] {
            let mut out = ORIGINAL;
            let at = (&raw mut out) as usize;
            let mem = Words {
                at,
                words: ORIGINAL,
            };
            stand_in::take();
            stand_in::take_raw();
            // SAFETY: the builders are the stand-ins and `out` is four writable words.
            let done = unsafe {
                match name {
                    Some(id) => {
                        stand_in::BUILDERS.overlay_named(&mem, at, &[Child::EmptyDiv], at_place, id)
                    }
                    None => stand_in::BUILDERS.overlay(&mem, at, &[Child::EmptyDiv], at_place),
                }
            };
            assert_eq!(done, Ok(true));
            let ids: Vec<_> = stand_in::take_raw().iter().filter_map(id_of).collect();
            assert_eq!(ids.len(), want, "{name:?}: {ids:?}");
            if name.is_some() {
                assert_eq!(ids[0], b"phoecord-title-buttons");
            }
        }
    }

    #[test]
    fn a_column_overlay_makes_its_root_a_flex_column_and_pins_from_the_bottom() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        let corner = Placement {
            top: 88.0,
            right: 24.0,
            from_bottom: true,
            from_left: false,
        };
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: as above.
        let done =
            unsafe { stand_in::BUILDERS.overlay_column(&mem, at, &[Child::EmptyDiv], corner) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let root = &looks
            .iter()
            .find(|l| l.layout.width.0 == RELATIVE && l.layout.position != ABSOLUTE)
            .expect("the root fills its parent")
            .layout;
        assert_eq!((root.display, root.direction), (FLEX_DISPLAY, COLUMN));
        let pinned = &looks
            .iter()
            .find(|l| l.layout.position == ABSOLUTE)
            .expect("one div is pinned")
            .layout;
        assert_eq!(pinned.bottom, (REMS, 88.0 / 16.0));
        assert_eq!(pinned.right, (REMS, 24.0 / 16.0));
        assert_ne!(out, ORIGINAL, "`out` holds the new root");
    }

    #[test]
    fn a_div_pinned_into_another_is_its_last_child_and_lies_from_its_top_left() {
        let div = 0x1000;
        let at = Placement {
            top: 8.0,
            right: 156.0,
            from_bottom: false,
            from_left: true,
        };
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: the builders are the stand-ins; `div` is only an address they record.
        let done = unsafe { stand_in::BUILDERS.pin_into(div, &[Child::EmptyDiv], at) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let pinned = &looks
            .iter()
            .find(|l| l.layout.position == ABSOLUTE)
            .expect("one div is pinned")
            .layout;
        assert_eq!(pinned.top, (REMS, 8.0 / 16.0));
        assert_eq!(pinned.left, (REMS, 156.0 / 16.0));
        let calls = stand_in::take();
        let Some(stand_in::Call::Push { children, .. }) = calls.last() else {
            panic!("the pinned element is pushed last: {calls:?}");
        };
        assert_eq!(*children, div + CHILDREN, "onto the div's own children");
        assert_eq!(
            calls
                .iter()
                .filter(|c| matches!(c, stand_in::Call::Push { .. }))
                .count(),
            2,
            "the child into the holder, the holder into the div"
        );
    }

    #[test]
    fn nothing_is_pinned_into_a_div_without_children_or_styling() {
        let at = Placement {
            top: 0.0,
            right: 0.0,
            from_bottom: false,
            from_left: true,
        };
        stand_in::take();
        // SAFETY: as above.
        unsafe {
            assert_eq!(stand_in::BUILDERS.pin_into(0x1000, &[], at), Ok(false));
            let bare = Builders {
                styling: None,
                ..stand_in::BUILDERS
            };
            assert_eq!(bare.pin_into(0x1000, &[Child::EmptyDiv], at), Ok(false));
        }
        assert!(stand_in::take().is_empty());
    }

    #[test]
    fn children_beside_an_element_sit_left_of_it_and_take_width() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.beside(&mem, at, &[Child::EmptyDiv], 6.0) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        assert!(
            looks.iter().all(|l| l.layout.position != ABSOLUTE),
            "nothing is pinned: the children take width in the row"
        );
        assert!(
            looks.iter().all(|l| l.layout.right.0 != RELATIVE),
            "no `right: 100%`"
        );
        let root = &looks
            .iter()
            .find(|l| l.layout.display == FLEX_DISPLAY)
            .expect("the root is a flex row")
            .layout;
        assert_ne!(root.direction, COLUMN);
        assert_eq!(
            root.align,
            style::Align::Center as u8,
            "the client's row is centred in the root, not stretched to the children's height"
        );
        let holders: Vec<_> = looks
            .iter()
            .filter(|l| l.layout.display == FLEX_DISPLAY)
            .collect();
        assert!(
            holders
                .iter()
                .all(|l| l.layout.align == style::Align::Center as u8),
            "the root and the children's row both centre what they hold"
        );
        assert_eq!(
            root.width.0, NO_LENGTH,
            "as wide as its content, not its parent"
        );
        let calls = stand_in::take();
        let pushes: Vec<_> = calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Push { children, child } => Some((*children, *child)),
                _ => None,
            })
            .collect();
        let root_list = pushes.last().unwrap().0;
        let into_root: Vec<_> = pushes.iter().filter(|(l, _)| *l == root_list).collect();
        assert_eq!(into_root.len(), 2);
        assert_eq!(
            into_root[1].1, ORIGINAL,
            "the element last, right of the children, keeping its words"
        );
        assert_ne!(out, ORIGINAL, "`out` holds the new root");

        // Without styling the element is left as it was.
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        let plain = Builders {
            styling: None,
            ..stand_in::BUILDERS
        };
        // SAFETY: as above.
        let done = unsafe { plain.beside(&mem, at, &[Child::EmptyDiv], 6.0) };
        assert_eq!(done, Ok(false));
        assert_eq!(out, ORIGINAL);
    }

    #[test]
    fn children_beside_an_empty_element_take_its_place() {
        // The gift button's render returns an empty element (first word zero, the rest whatever
        // the stack held) while HideComposerButtons' patch skips the button.
        let empty = [0, 0xdead, 0xbeef, 0x1234];
        let mut out = empty;
        let at = (&raw mut out) as usize;
        let mem = Words { at, words: empty };
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let done = unsafe { stand_in::BUILDERS.beside(&mem, at, &[Child::EmptyDiv], 6.0) };
        assert_eq!(
            done,
            Ok(true),
            "the children are shown with no element beside them"
        );
        assert_ne!(out, empty, "`out` holds the new root");
        assert_ne!(out[0], 0);
        let calls = stand_in::take();
        let pushes: Vec<_> = calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Push { children, child } => Some((*children, *child)),
                _ => None,
            })
            .collect();
        let root_list = pushes.last().unwrap().0;
        let into_root: Vec<_> = pushes.iter().filter(|(l, _)| *l == root_list).collect();
        assert_eq!(into_root.len(), 1, "only the children's row: {pushes:?}");
        assert!(
            pushes.iter().all(|(_, child)| *child != empty),
            "the empty element is not pushed as a child"
        );
    }

    #[test]
    fn a_plain_overlay_leaves_its_roots_display_alone() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        let corner = Placement {
            top: 8.0,
            right: 8.0,
            from_bottom: false,
            from_left: false,
        };
        stand_in::take_looks();
        // SAFETY: as above.
        let done = unsafe { stand_in::BUILDERS.overlay(&mem, at, &[Child::EmptyDiv], corner) };
        assert_eq!(done, Ok(true));
        let looks = stand_in::take_looks();
        let root = &looks
            .iter()
            .find(|l| l.layout.width.0 == RELATIVE && l.layout.position != ABSOLUTE)
            .expect("the root fills its parent")
            .layout;
        assert_ne!(root.display, FLEX_DISPLAY);
    }

    #[test]
    fn a_cover_of_nothing_leaves_the_element_alone() {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        // SAFETY: as above.
        let done = unsafe { stand_in::BUILDERS.cover(&mem, at, &[]) };
        assert_eq!(done, Ok(false));
        assert_eq!(out, ORIGINAL);
    }

    #[test]
    fn the_children_follow_the_clients_element_in_the_order_given() {
        use stand_in::Call;
        let (first, second) = ("Привет", "");
        let (result, at, out) = append(
            stand_in::BUILDERS,
            ORIGINAL,
            &[Child::Text(first), Child::EmptyDiv, Child::Text(second)],
        );
        assert_eq!(result, Ok(()));
        let calls = stand_in::take();
        // The children are made first, then the new root.
        assert_eq!(calls[0], text_call(first));
        assert!(matches!(calls[1], Call::Div { .. }));
        assert!(matches!(calls[2], Call::IntoAny { .. }));
        assert_eq!(calls[3], text_call(second));
        let Call::Div { out: root, .. } = calls[4] else {
            panic!("{calls:?}");
        };
        let children = root + CHILDREN;
        assert_eq!(
            calls[5..],
            [
                Call::Push {
                    children,
                    child: ORIGINAL
                },
                Call::Push {
                    children,
                    child: stand_in::text_element(first)
                },
                Call::Push {
                    children,
                    child: [0xA0, 0xD1, 0xA2, 0]
                },
                Call::Push {
                    children,
                    child: stand_in::text_element(second)
                },
                Call::IntoAny { out: at, div: root },
            ]
        );
        assert_eq!(out, [0xA0, 0xD1, 0xA2, 0]);
    }

    #[test]
    fn with_no_children_the_element_is_not_touched() {
        let (result, _, out) = append(stand_in::BUILDERS, ORIGINAL, &[]);
        assert_eq!((result, out), (Ok(()), ORIGINAL));
        assert!(stand_in::take().is_empty());
    }

    #[test]
    fn text_without_the_converter_or_an_element_calls_nothing() {
        let plain = Builders {
            text: None,
            ..stand_in::BUILDERS
        };
        let wanted = [Child::EmptyDiv, Child::Text("a")];
        let (result, _, out) = append(plain, ORIGINAL, &wanted);
        assert_eq!((result, out), (Err(ElementError::NoText), ORIGINAL));
        assert!(stand_in::take().is_empty());
        let (result, _, _) = append(plain, ORIGINAL, &[Child::EmptyDiv]);
        assert_eq!(result, Ok(()), "a div needs no converter");
        let broken = [0x11, 0, 0x33, 0];
        let (result, _, out) = append(stand_in::BUILDERS, broken, &wanted);
        assert_eq!((result, out), (Err(ElementError::NotAnElement), broken));
        assert!(stand_in::take().is_empty());
    }

    #[test]
    fn an_interned_string_is_kept_once() {
        let mut interner = Interner::default();
        let first = interner.intern("Отзывы").unwrap();
        let again = interner.intern(&String::from("Отзывы")).unwrap();
        assert_eq!(first, "Отзывы");
        assert!(std::ptr::eq(first, again));
        assert_eq!((interner.kept.len(), interner.bytes), (1, first.len()));
        assert_eq!(intern("shared"), Some("shared"));
    }

    /// Painting asks for names many times a frame: with a full store each lookup went through
    /// all of it.
    #[test]
    fn a_kept_string_is_known_by_its_address_without_a_walk_over_the_store() {
        let mut interner = Interner::default();
        let kept: Vec<&'static str> = (0..INTERNED_STRINGS)
            .map(|i| interner.intern(&i.to_string()).unwrap())
            .collect();
        let started = std::time::Instant::now();
        for text in &kept {
            assert!(interner.holds(text.as_ptr() as usize, text.len()));
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        let last = kept[INTERNED_STRINGS - 1];
        assert!(!interner.holds(last.as_ptr() as usize, last.len() - 1));
        let elsewhere = String::from(last);
        assert!(!interner.holds(elsewhere.as_ptr() as usize, elsewhere.len()));
    }

    #[test]
    fn a_long_string_is_cut_at_a_character() {
        let mut interner = Interner::default();
        // Two bytes a letter: the limit falls inside one.
        let cut = interner.intern(&"я".repeat(INTERNED_LEN)).unwrap();
        assert!(
            cut.len() <= INTERNED_LEN && cut.len() > INTERNED_LEN - 8,
            "{}",
            cut.len()
        );
        assert!(cut.ends_with('…') && cut.starts_with("яя"));
        let exact = "a".repeat(INTERNED_LEN);
        assert_eq!(interner.intern(&exact), Some(exact.as_str()));
    }

    #[test]
    fn a_full_interner_keeps_what_it_has_and_takes_no_more() {
        let mut interner = Interner::default();
        for i in 0..INTERNED_STRINGS {
            assert!(interner.intern(&i.to_string()).is_some(), "{i}");
        }
        assert_eq!(interner.intern("one more"), None);
        assert_eq!(
            interner.intern("5"),
            Some("5"),
            "what is kept is still given"
        );
        let mut interner = Interner::default();
        let long = |i: usize| format!("{i:0>width$}", width = INTERNED_LEN);
        let fit = INTERNED_BYTES / INTERNED_LEN;
        for i in 0..fit {
            assert!(interner.intern(&long(i)).is_some(), "{i}");
        }
        assert_eq!(interner.intern(&long(fit)), None);
        assert!(interner.bytes <= INTERNED_BYTES);
    }

    use stand_in::Look;

    /// Marks `ORIGINAL` and returns the result, the calls and what each `Div` looked like.
    fn mark(
        builders: Builders,
        marking: &Marking<'_>,
    ) -> (Result<(), ElementError>, Vec<stand_in::Call>, Vec<Look>) {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mem = Words {
            at,
            words: ORIGINAL,
        };
        stand_in::take();
        stand_in::take_looks();
        // SAFETY: the builders are the stand-ins and `out` is four writable words.
        let result = unsafe { builders.mark(&mem, at, marking) };
        (result, stand_in::take(), stand_in::take_looks())
    }

    /// The children pushed onto the `Div` at `div` since it was last made, in order.
    fn children_of(calls: &[stand_in::Call], div: usize) -> Vec<[u64; 4]> {
        calls
            .iter()
            .filter_map(|call| match call {
                stand_in::Call::Push { children, child } if *children == div + CHILDREN => {
                    Some(*child)
                }
                _ => None,
            })
            .collect()
    }

    const A_DIV: [u64; 4] = [0xA0, 0xD1, 0xA2, 0];

    /// The `Div` pushes go to, one entry for each run of pushes to the same one, in call order.
    /// Stack slots may be reused between `Div`s, so the tests go by order, not by address.
    fn push_runs(calls: &[stand_in::Call]) -> Vec<Vec<[u64; 4]>> {
        let mut runs: Vec<Vec<[u64; 4]>> = Vec::new();
        let mut open = false;
        for call in calls {
            match call {
                stand_in::Call::Push { child, .. } => {
                    if !open {
                        runs.push(Vec::new());
                        open = true;
                    }
                    if let Some(run) = runs.last_mut() {
                        run.push(*child);
                    }
                }
                _ => open = false,
            }
        }
        runs
    }

    #[test]
    fn a_struck_element_is_wrapped_struck_through_and_dimmed_and_the_line_is_not() {
        let label = "Deleted";
        let marking = Marking {
            struck: true,
            lines: &[Child::Text(label)],
            on_hover: &[],
        };
        let (result, calls, looks) = mark(stand_in::BUILDERS, &marking);
        assert_eq!(result, Ok(()));
        let [inner, root] = &looks[..] else {
            panic!("two divs: {looks:?}");
        };
        assert_eq!((inner.struck, inner.opacity), (true, Some(STRUCK_OPACITY)));
        assert_eq!(
            (root.struck, root.opacity, &root.group, &root.group_hover),
            (false, None, &None, &None)
        );
        assert_eq!(
            push_runs(&calls),
            [vec![ORIGINAL], vec![A_DIV, stand_in::text_element(label)]]
        );
    }

    #[test]
    fn hover_lines_are_invisible_until_the_whole_element_is_hovered() {
        let (label, was) = ("Edited", "Was: before");
        let marking = Marking {
            struck: false,
            lines: &[Child::Text(label)],
            on_hover: &[Child::Text(was)],
        };
        let (result, calls, looks) = mark(stand_in::BUILDERS, &marking);
        assert_eq!(result, Ok(()));
        let [hover, root] = &looks[..] else {
            panic!("two divs: {looks:?}");
        };
        assert_eq!(hover.opacity, Some(0.0));
        assert_eq!(
            hover.group_hover,
            Some((HOVER_GROUP.to_string(), Some(1.0)))
        );
        assert_eq!(root.group.as_deref(), Some(HOVER_GROUP));
        assert_eq!((root.struck, root.opacity), (false, None));
        assert_eq!(
            push_runs(&calls),
            [
                vec![stand_in::text_element(was)],
                vec![ORIGINAL, stand_in::text_element(label), A_DIV]
            ]
        );
    }

    #[test]
    fn without_the_style_functions_every_line_is_shown_and_nothing_is_styled() {
        let plain = Builders {
            styling: None,
            ..stand_in::BUILDERS
        };
        let (label, was) = ("Edited", "Was: before");
        let marking = Marking {
            struck: true,
            lines: &[Child::Text(label)],
            on_hover: &[Child::Text(was)],
        };
        let (result, calls, looks) = mark(plain, &marking);
        assert_eq!(result, Ok(()));
        let [root] = &looks[..] else {
            panic!("one div: {looks:?}");
        };
        assert_eq!(
            *root,
            Look {
                div: root.div,
                ..Look::default()
            }
        );
        assert_eq!(
            children_of(&calls, root.div),
            [
                ORIGINAL,
                stand_in::text_element(label),
                stand_in::text_element(was)
            ]
        );
    }

    #[test]
    fn with_no_memory_for_the_hover_style_the_lines_stay_visible() {
        stand_in::NO_MEMORY.set(true);
        let marking = Marking {
            struck: false,
            lines: &[],
            on_hover: &[Child::Text("Was: before")],
        };
        let (result, _, looks) = mark(stand_in::BUILDERS, &marking);
        stand_in::NO_MEMORY.set(false);
        assert_eq!(result, Ok(()));
        let hover = &looks[0];
        assert_eq!((hover.opacity, &hover.group_hover), (None, &None));
    }

    #[test]
    fn a_div_laid_out_differently_is_not_written_into() {
        stand_in::OTHER_LAYOUT.set(true);
        let marking = Marking {
            struck: true,
            lines: &[Child::EmptyDiv],
            on_hover: &[Child::EmptyDiv],
        };
        // The stand-in `look` would assert on a half-written `SharedString`.
        let (result, _, looks) = mark(stand_in::BUILDERS, &marking);
        stand_in::OTHER_LAYOUT.set(false);
        assert_eq!(result, Ok(()));
        for look in looks {
            assert!(!look.struck, "{look:?}");
        }
    }

    /// Builds `block` and returns it with the calls and the last `Div`'s style and
    /// interactivity.
    fn build(builders: Builders, block: &Block<'_>) -> (Built, Vec<stand_in::Call>, Raw) {
        stand_in::take();
        stand_in::take_looks();
        stand_in::take_raw();
        // SAFETY: the builders are the stand-ins.
        let built = unsafe { builders.block(block) }.expect("built");
        let raw = stand_in::take_raw().pop().expect("a div");
        (built, stand_in::take(), raw)
    }

    /// A `Div`'s style and interactivity.
    type Raw = (Vec<u8>, Vec<u8>);

    /// A swatch: a size and a background, with a click.
    fn swatch<'a>(children: &'a [Child]) -> Block<'a> {
        Block {
            style: Style {
                width: Some(style::Length::Px(24.0)),
                background: Some(style::Hsla::rgb(0x5865f2, 1.0)),
                ..Style::default()
            },
            click: Some(Click {
                id: "swatch",
                key: 5,
            }),
            children,
            ..Block::default()
        }
    }

    fn listeners(interactivity: &[u8]) -> u8 {
        interactivity[crate::hooks::click::CLICK_LISTENERS + 16]
    }

    #[test]
    fn a_block_is_a_new_div_with_its_style_its_click_and_its_children() {
        let children = [Child::Text("Open"), Child::EmptyDiv];
        let (built, calls, (style, interactivity)) = build(stand_in::BUILDERS, &swatch(&children));
        assert!(built.styled && built.clickable);
        assert_eq!(built.element, Child::Ready([0xA0, 0xD1, 0xA2, 0]));
        assert_eq!(
            push_runs(&calls),
            [vec![stand_in::text_element("Open"), A_DIV]]
        );
        assert_eq!(style[0x1e8..0x1f0], [1, 0, 0, 0, 0, 0, 0xc0, 0x3f], "24 px");
        assert_eq!(style[0x27d], 5, "the pointer");
        assert_eq!(interactivity[crate::hooks::click::ELEMENT_ID], 2);
        assert_eq!(listeners(&interactivity), 1);
        assert_eq!(
            interactivity[BLOCKS_HITS], 0,
            "hits are not blocked unless asked"
        );
        let (_, _, (_, interactivity)) = build(
            stand_in::BUILDERS,
            &Block {
                style: Style {
                    blocks_hits: true,
                    ..Style::default()
                },
                ..Block::default()
            },
        );
        assert_eq!(interactivity[BLOCKS_HITS], 1);
    }

    #[test]
    fn without_the_layout_or_the_clicks_a_block_says_what_it_lacks() {
        let unstyled = Builders {
            layout: false,
            ..stand_in::BUILDERS
        };
        let (built, _, (style, interactivity)) = build(unstyled, &swatch(&[]));
        assert_eq!((built.styled, built.clickable), (false, true));
        assert_eq!(style[0x27d], 0xff, "nothing is written");
        assert_eq!(listeners(&interactivity), 1);
        let unclickable = Builders {
            clicks: None,
            ..stand_in::BUILDERS
        };
        let (built, _, (style, interactivity)) = build(unclickable, &swatch(&[]));
        assert_eq!((built.styled, built.clickable), (true, false));
        assert_eq!(style[0x27d], 0xff, "no hand over what takes no click");
        assert_eq!(listeners(&interactivity), 0);
        // With nothing asked for, nothing is lacking.
        let (built, _, _) = build(unstyled, &Block::default());
        assert_eq!((built.styled, built.clickable), (true, false));
    }

    #[test]
    fn a_blocks_text_without_the_converter_calls_nothing() {
        let plain = Builders {
            text: None,
            ..stand_in::BUILDERS
        };
        let children = [Child::EmptyDiv, Child::Text("a")];
        stand_in::take();
        // SAFETY: the builders are the stand-ins.
        let built = unsafe { plain.block(&swatch(&children)) };
        assert_eq!(built, Err(ElementError::NoText));
        assert!(stand_in::take().is_empty());
    }

    #[test]
    fn a_text_field_is_a_child_and_is_left_out_without_its_functions() {
        use crate::hooks::input::stand_in::All;
        let mut fields = Fields::default();
        let at = Draw {
            app: 0xA99,
            window: 1,
        };
        let plain = Builders {
            inputs: None,
            images: None,
            icons: None,
            ..stand_in::BUILDERS
        };
        // SAFETY: the builders are the stand-ins.
        unsafe {
            assert_eq!(
                plain.text_input(&All, &mut fields, at, 1, "a", "", |_| {}),
                None
            );
            assert_eq!(
                stand_in::BUILDERS.text_input(&All, &mut fields, at, 1, "a", "", |_| {}),
                Some(Child::Ready([0x1B, 1, 0x3B, 0]))
            );
        }
    }

    #[test]
    fn marking_nothing_leaves_the_element_alone() {
        let nothing = Marking {
            struck: false,
            lines: &[],
            on_hover: &[],
        };
        let (result, calls, _) = mark(stand_in::BUILDERS, &nothing);
        assert_eq!((result, calls.len()), (Ok(()), 0));
        let struck = Marking {
            struck: true,
            ..nothing
        };
        let (result, calls, looks) = mark(stand_in::BUILDERS, &struck);
        assert_eq!(result, Ok(()));
        assert_eq!(looks.len(), 2, "struck alone still wraps: {calls:?}");
        // Without the style functions there is nothing to add.
        let plain = Builders {
            styling: None,
            ..stand_in::BUILDERS
        };
        let (result, calls, _) = mark(plain, &struck);
        assert_eq!((result, calls.len()), (Ok(()), 0));
    }

    #[test]
    fn what_is_not_an_element_is_left_alone() {
        for words in [
            [0, 0x22, 0x33, 0],
            [0x11, 0, 0x33, 0],
            [0x11, 0x22, 0, 0],
            [0x11, 0x22, 0x33, 1],
        ] {
            let (result, _, out) = run(words, true);
            assert_eq!(result, Err(ElementError::NotAnElement), "{words:x?}");
            assert_eq!(out, words);
            assert!(stand_in::take().is_empty(), "no client function is called");
        }
        let (result, _, _) = run([0x11, 0x22, 0x33, 0], false);
        assert_eq!(result, Err(ElementError::Unreadable));
        assert!(stand_in::take().is_empty());
    }
}

#[cfg(test)]
mod push_first_tests {
    use super::*;

    struct Local;

    impl Memory for Local {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            if addr == 0 {
                return false;
            }
            // SAFETY: only addresses of live stand-in `Div`s and their children are passed.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }

    fn div() -> Box<[u64; 0x90 / 8]> {
        let mut div = Box::new([0u64; 0x90 / 8]);
        let location = [0u64; 4];
        // SAFETY: the stand-in `div` fills the slot and reads the location's line.
        unsafe { (stand_in::STORING.div)(div.as_mut_ptr() as usize, location.as_ptr() as usize) };
        div
    }

    fn kept(div: &[u64; 0x90 / 8]) -> Vec<[u64; 4]> {
        let (ptr, len) = (div[9] as *const [u64; 4], div[10] as usize);
        // SAFETY: the stand-in push keeps `len` elements at `ptr`.
        (0..len).map(|i| unsafe { ptr.add(i).read() }).collect()
    }

    #[test]
    fn a_child_goes_first_and_the_others_keep_their_order() {
        let mut div = div();
        let at = div.as_mut_ptr() as usize;
        // SAFETY: the stand-in builders over a stand-in `Div`.
        unsafe {
            let layout = stand_in::STORING.probe_children(&Local).unwrap();
            assert_eq!(layout.inline, None);
            for text in ["a", "b", "c"] {
                stand_in::STORING.push_into(at, Child::Text(text)).unwrap();
            }
            let before = kept(&div);
            assert_eq!(before.len(), 3);
            assert_eq!(
                stand_in::STORING.push_first(&Local, &layout, at, Child::Text("first")),
                Ok(true)
            );
        }
        let after = kept(&div);
        assert_eq!(after.len(), 4);
        assert_eq!(after[0], stand_in::text_element("first"));
        assert_eq!(after[1], stand_in::text_element("a"));
        assert_eq!(after[3], stand_in::text_element("c"));
    }

    #[test]
    fn a_smallvec_is_found_by_its_push_and_goes_first_inline_and_spilled() {
        // SAFETY: the stand-in builders over stand-in `Div`s.
        unsafe {
            let layout = stand_in::SMALLVEC.probe_children(&Local).unwrap();
            assert_eq!(
                layout.inline,
                Some(Inline {
                    len: 0,
                    data: 1,
                    cap: 2
                })
            );
            assert_eq!((layout.len, layout.ptr), (2, 1));
            for n in 0..4usize {
                let mut div = div();
                let at = div.as_mut_ptr() as usize;
                let names = ["a", "b", "c", "d"];
                for text in &names[..n] {
                    stand_in::SMALLVEC.push_into(at, Child::Text(text)).unwrap();
                }
                assert_eq!(
                    stand_in::SMALLVEC.push_first(&Local, &layout, at, Child::Text("first")),
                    Ok(true),
                    "{n} children"
                );
                let list = children_of(&Local, at, &layout, 0).unwrap();
                let mut want = vec![stand_in::text_element("first")];
                want.extend(names[..n].iter().map(|t| stand_in::text_element(t)));
                assert_eq!(list.items, want, "{n} children");
            }
        }
    }

    #[test]
    fn what_was_seen_is_said_when_the_children_are_not_as_expected() {
        let mut div = div();
        let at = div.as_mut_ptr() as usize;
        // SAFETY: as above.
        let layout = unsafe { stand_in::STORING.probe_children(&Local) }.unwrap();
        // Two children whose third word is empty.
        let heap = Box::leak(Box::new([[1u64, 2, 0, 0]; 2]));
        div[8] = 4;
        div[9] = heap.as_ptr() as u64;
        div[10] = 2;
        let said = stand_in::STORING.explain_children(&Local, at, Some(&layout), 0);
        assert!(said.contains("child 0"), "{said}");
        assert!(said.contains("word 2 is 0"), "{said}");
        assert!(said.contains("words at +0x30..+0x70"), "{said}");
        // SAFETY: as above.
        let done = unsafe { stand_in::STORING.push_first(&Local, &layout, at, Child::Text("x")) };
        assert_eq!(done, Ok(false));
    }

    #[test]
    fn children_that_do_not_read_as_elements_are_left_alone() {
        let mut div = div();
        let at = div.as_mut_ptr() as usize;
        div[8] = 7; // a capacity, with no pointer behind it
        div[9] = 0;
        div[10] = 2;
        stand_in::take();
        // SAFETY: as above.
        let layout = unsafe { stand_in::STORING.probe_children(&Local) }.unwrap();
        stand_in::take();
        // SAFETY: as above.
        let done = unsafe { stand_in::STORING.push_first(&Local, &layout, at, Child::Text("x")) };
        assert_eq!(done, Ok(false));
        assert!(stand_in::take().is_empty());
        // A non-zero but wrong layout is not touched either.
        let mut div = self::div();
        let at = div.as_mut_ptr() as usize;
        div[8] = 9;
        div[9] = 0x1000;
        div[10] = 1_000_000;
        // SAFETY: as above.
        let done = unsafe { stand_in::STORING.push_first(&Local, &layout, at, Child::Text("x")) };
        assert_eq!(done, Ok(false));
    }
}
