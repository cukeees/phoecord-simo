//! The theme from the client's start (task 2.4.20): a detour on `App::set_global::<ManaTheme>`,
//! which the client calls when it installs its theme at startup and on every theme change, and a
//! flush on the UI thread for everything that happens between those calls.
//!
//! [`crate::hooks::theme`] painted the palette after `App::global::<ManaTheme>()` returned, but the
//! client asks for that global only when its theme changes, so a theme set before launch showed
//! only after the first switch. Here the client's colour tables are painted as its theme goes in:
//!
//! 1. `SemanticColors::get_mut` is tested on a scratch table of the size read from the binary
//!    ([`Tokens::new`]): a known token must land on one aligned slot inside it, an unknown one
//!    must come back null, a write must touch that slot only. The token → slot mapping then comes
//!    from the running client itself, never from a list of another build ([`Tokens::resolve`]).
//! 2. When the client installs a theme, [`Engine::on_set_global`] paints the colour tables its
//!    value refers to (its colours and its pre-filter colours) in place, keeping each original,
//!    and lets the value go in as it came.
//! 3. The hook may go in after the client already installed its startup theme (the worker puts
//!    it in right after the structural locators since #1160, about a second in; before, after the
//!    view wraps). [`Engine::flush`] runs on the UI thread with the client's `&mut App`
//!    (at the start of its overlay render, and after every frame of the overlay's watch): it paints
//!    the tables of the installed global, then runs the two functions the client itself runs after
//!    a theme switch (its component theme, its per-window copies). The live reload of
//!    `theme.toml` goes the same way.
//!
//! Why in place: views read a per-window copy of the theme first (and copies pushed while a
//! subtree draws), not the global, and a window's copy can keep its own colour reference when the
//! global changes (`sync_pool`). Up to 3.4.4's VM run the hook installed a themed global of its own
//! instead: it was installed and read back, and nothing on screen changed (on Windows too, bug 4
//! of 2.5.1). Every copy shares the client's tables through their `Arc`s, so a table painted in
//! place is what each of them draws. A Nitro gradient sits in each copy, not in a table, and stays.
//!
//! Every offset and size comes from the client's code (`phoecord_sigs::locate::mana_theme`);
//! [`Shape::check`] refuses a layout that does not fit, and a value of a shape the hook does not
//! know is left as the client made it. Nothing is written at a guessed offset: anything
//! that does not decode turns off this hook only.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.

use crate::theme::Theme;
use crate::theme::tint::{self, Tint};
use crate::theme::tokens::token_names;
use phoecord_sigs::locate::mana_theme::{ManaTheme, ManaThemeLayout};
use std::collections::BTreeMap;

/// Id in the loader log (the same as the palette hook it replaces).
pub const ID: &str = "theme";

/// A token every Phoenix build has, for [`Tokens::new`]'s test.
const PROBE: &str = "background-base-low";
/// A name no build has.
const NOT_A_TOKEN: &str = "phoecord-not-a-palette-token";

/// `SemanticColors::get_mut(&mut self, name: &str) -> Option<&mut u32>`.
pub type GetMut = unsafe extern "C" fn(*mut u8, *const u8, usize) -> *mut u32;

/// An 8-byte aligned byte buffer of any length: a `ManaTheme` or a colour table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Buf {
    words: Vec<u64>,
    len: usize,
}

impl Buf {
    pub fn filled(len: usize, fill: u8) -> Buf {
        Buf {
            words: vec![u64::from_ne_bytes([fill; 8]); len.div_ceil(8)],
            len,
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Buf {
        let mut buf = Buf::filled(bytes.len(), 0);
        buf.bytes_mut().copy_from_slice(bytes);
        buf
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `words` holds at least `len` initialised bytes.
        unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast(), self.len) }
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `bytes`, borrowed mutably.
        unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast(), self.len) }
    }

    pub fn as_mut_ptr(&mut self) -> *mut u8 {
        self.words.as_mut_ptr().cast()
    }

    pub fn word(&self, at: usize) -> Option<u64> {
        let b = self.bytes().get(at..at.checked_add(8)?)?;
        Some(u64::from_le_bytes(b.try_into().ok()?))
    }

    pub fn set_word(&mut self, at: usize, value: u64) {
        if let Some(b) = self.bytes_mut().get_mut(at..at.saturating_add(8)) {
            b.copy_from_slice(&value.to_le_bytes());
        }
    }

    pub fn u32_at(&self, at: usize) -> Option<u32> {
        let b = self.bytes().get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    }

    fn set_u32(&mut self, at: usize, value: u32) -> bool {
        match self.bytes_mut().get_mut(at..at.saturating_add(4)) {
            Some(b) => {
                b.copy_from_slice(&value.to_le_bytes());
                true
            }
            None => false,
        }
    }
}

/// `ManaTheme`'s size, its colour table's size and its field offsets, as read from the binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub size: usize,
    pub colors_size: usize,
    pub layout: ManaThemeLayout,
}

impl Shape {
    pub fn of(found: &ManaTheme) -> Shape {
        Shape {
            size: found.size,
            colors_size: found.colors_size,
            layout: found.layout,
        }
    }

    /// Every offset inside the value (a tag and a pointer for each reference), sizes in the
    /// range the locator itself accepts, `Arc` payload offsets past the two counts.
    pub fn check(&self) -> Result<(), String> {
        let l = &self.layout;
        let fits = |at: usize, width: usize| at.checked_add(width).is_some_and(|e| e <= self.size);
        let ok = (0x30..=0x200).contains(&self.size)
            && self.size.is_multiple_of(8)
            && (0x400..=0x10_000).contains(&self.colors_size)
            && self.colors_size.is_multiple_of(8)
            && fits(l.theme_ref, 16)
            && fits(l.colors_ref, 16)
            && fits(l.pre_filter, 16)
            && fits(l.gradient_tag, 1)
            && fits(l.base_theme, 1)
            && l.theme_ref.is_multiple_of(8)
            && l.colors_ref.is_multiple_of(8)
            && l.pre_filter.is_multiple_of(8)
            && [l.theme_ref, l.colors_ref, l.pre_filter].iter().all(|&a| {
                [l.theme_ref, l.colors_ref, l.pre_filter]
                    .iter()
                    .filter(|&&b| b.abs_diff(a) < 16)
                    .count()
                    == 1
            })
            && (l.gradient_tag < l.colors_ref || l.gradient_tag >= l.colors_ref + 16)
            && (l.gradient_tag < l.pre_filter || l.gradient_tag >= l.pre_filter + 16)
            && (l.gradient_tag < l.theme_ref || l.gradient_tag >= l.theme_ref + 16)
            && (0x10..0x200).contains(&l.arc_theme_colors)
            && (0x10..0x200).contains(&l.arc_colors_data);
        if ok {
            Ok(())
        } else {
            Err(format!(
                "the decoded layout does not fit (size {:#x}, colours {:#x}, {:x?})",
                self.size, self.colors_size, self.layout
            ))
        }
    }
}

/// The client's `get_mut`, tested, and the size of the table it indexes.
#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    get_mut: GetMut,
    colors_size: usize,
}

/// What a theme sets, as slots of this build's colour table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Palette {
    /// `(byte offset, 0xRRGGBBAA)`, by offset.
    slots: Vec<(usize, u32)>,
    /// Names of the theme this build's table has no slot for (skipped).
    pub unknown: Vec<String>,
    /// ClientTheme (2.4.15): the colour, the slot of [`tint::BASE_TOKEN`] and the slot of every
    /// palette token, by offset. The client's own greys are recoloured before [`Self::slots`].
    tint: Option<TintSlots>,
    /// The surfaces the theme sets no colour for, derived from its background.
    surfaces: Option<Surfaces>,
}

/// The theme's background colour, the slot of the token it sets it with, and the slots of the
/// surface tokens it leaves unset (menus, popouts, modals, inputs): without these a theme that
/// sets only its backgrounds leaves every popup in the client's grey.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Surfaces {
    colour: Tint,
    source: usize,
    unset: Vec<usize>,
}

/// What [`Palette::paint`] needs to recolour the client's greys.
#[derive(Clone, Debug, PartialEq, Eq)]
struct TintSlots {
    tint: Tint,
    base: usize,
    all: Vec<usize>,
}

impl Palette {
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// Whether it changes nothing: no colour of a file's and no ClientTheme.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.tint.is_none()
    }

    /// Recolours the client's greys from the ClientTheme colour, then writes every slot into
    /// `table`; returns how many colours changed or landed.
    fn paint(&self, table: &mut Buf) -> usize {
        // Derived from the client's own colours, so read before anything is written; written
        // after the ClientTheme colour, which the theme file wins over.
        let derived = self
            .surfaces
            .as_ref()
            .map_or_else(Vec::new, |s| s.derive(table));
        let tinted = self.tint.as_ref().map_or(0, |t| t.paint(table));
        let derived = derived
            .into_iter()
            .filter(|&(at, value)| table.u32_at(at) != Some(value) && table.set_u32(at, value))
            .count();
        tinted
            + derived
            + self
                .slots
                .iter()
                .filter(|&&(at, value)| table.set_u32(at, value))
                .count()
    }

    /// The colour this palette writes at slot `at`, if it writes one there.
    pub fn value_at(&self, at: usize) -> Option<u32> {
        self.slots.iter().find(|&&(a, _)| a == at).map(|&(_, v)| v)
    }

    /// Whether ClientTheme's colour is part of this palette.
    pub fn tinted(&self) -> bool {
        self.tint.is_some()
    }
}

impl Surfaces {
    /// Each unset surface's grey moved to the theme's hue, keeping the client's own distance in
    /// lightness from the background. Nothing when the client's background is no grey, or is
    /// dark where the theme's is light (or the reverse): its texts, which the theme may not
    /// set, would then not be readable on them.
    fn derive(&self, table: &Buf) -> Vec<(usize, u32)> {
        let Some(base) = table.u32_at(self.source) else {
            return Vec::new();
        };
        let base_l = tint::lightness(base);
        let [r, g, b] = self.colour.0;
        let own_l = tint::lightness(u32::from_be_bytes([r, g, b, 0xff]));
        if !tint::is_neutral(base) || (base_l < 0.5) != (own_l < 0.5) {
            return Vec::new();
        }
        self.unset
            .iter()
            .filter_map(|&at| {
                let own = table.u32_at(at)?;
                let next = tint::tinted(own, self.colour, base_l);
                (next != own).then_some((at, next))
            })
            .collect()
    }
}

impl TintSlots {
    /// The client's own colours of every token (the table holds them before anything is
    /// written), recoloured against the client's own base; 0 when the base is not a grey.
    fn paint(&self, table: &mut Buf) -> usize {
        let Some(base) = table.u32_at(self.base) else {
            return 0;
        };
        let mut colours: Vec<u32> = self.all.iter().filter_map(|&at| table.u32_at(at)).collect();
        if colours.len() != self.all.len()
            || tint::tint_all(&mut colours, self.tint, base).is_none()
        {
            return 0;
        }
        self.all
            .iter()
            .zip(colours)
            .filter(|&(&at, value)| table.u32_at(at) != Some(value) && table.set_u32(at, value))
            .count()
    }
}

impl Tokens {
    /// Tests `get_mut` on a scratch table of `colors_size` bytes (see the module docs).
    ///
    /// # Safety
    /// `get_mut` is the client's `SemanticColors::get_mut` located in this process, or a
    /// function with its signature.
    pub unsafe fn new(get_mut: GetMut, colors_size: usize) -> Result<Tokens, String> {
        const FILL: u8 = 0x5a;
        const SENTINEL: u32 = 0xdead_beef;
        if !(0x400..=0x10_000).contains(&colors_size) {
            return Err(format!("colour table of {colors_size:#x} bytes"));
        }
        let tokens = Tokens {
            get_mut,
            colors_size,
        };
        let mut table = Buf::filled(colors_size, FILL);
        let at = tokens
            .offset_in(&mut table, PROBE)
            .ok_or_else(|| format!("get_mut has no slot for {PROBE} inside the table"))?;
        if tokens.offset_in(&mut table, NOT_A_TOKEN).is_some() {
            return Err("get_mut found a slot for a name that is no token".into());
        }
        if !table.bytes().iter().all(|&b| b == FILL) {
            return Err("get_mut wrote into the table".into());
        }
        table.set_u32(at, SENTINEL);
        let bytes = table.bytes();
        if bytes[..at]
            .iter()
            .chain(&bytes[at + 4..])
            .any(|&b| b != FILL)
            || table.u32_at(at) != Some(SENTINEL)
        {
            return Err("the slot get_mut returned is not one 4-byte colour".into());
        }
        Ok(tokens)
    }

    pub fn colors_size(&self) -> usize {
        self.colors_size
    }

    /// The offset of `name`'s colour in a table at `table`, when the client has such a token and
    /// it lands on one aligned slot inside the table.
    fn offset_in(&self, table: &mut Buf, name: &str) -> Option<usize> {
        let start = table.as_mut_ptr() as usize;
        // SAFETY: the contract of `new`; `table` is `colors_size` bytes of our own, and `name`
        // is valid for `name.len()` bytes. What comes back is only compared, never followed.
        let slot = unsafe { (self.get_mut)(table.as_mut_ptr(), name.as_ptr(), name.len()) };
        let at = (slot as usize).checked_sub(start)?;
        (at.is_multiple_of(4) && at.checked_add(4)? <= table.len()).then_some(at)
    }

    /// The slot of every colour `theme` sets; a name this build has no slot for is skipped.
    pub fn resolve(&self, theme: &Theme) -> Palette {
        let mut scratch = Buf::filled(self.colors_size, 0);
        let mut slots = BTreeMap::new();
        let mut unknown = Vec::new();
        for (name, colour) in &theme.colors {
            match self.offset_in(&mut scratch, name) {
                Some(at) => {
                    slots.insert(at, colour.to_packed_rgba());
                }
                None => unknown.push(name.clone()),
            }
        }
        let tint = theme.tint.and_then(|tint| {
            let base = self.offset_in(&mut scratch, tint::BASE_TOKEN)?;
            let mut all: Vec<usize> = token_names()
                .iter()
                .filter_map(|name| self.offset_in(&mut scratch, name))
                .collect();
            all.sort_unstable();
            all.dedup();
            Some(TintSlots { tint, base, all })
        });
        let surfaces = tint::SURFACE_SOURCES.iter().find_map(|&name| {
            let rgba = theme.colors.get(name)?.to_packed_rgba();
            let [r, g, b, _] = rgba.to_be_bytes();
            let source = self.offset_in(&mut scratch, name)?;
            let mut unset: Vec<usize> = token_names()
                .iter()
                .filter(|name| tint::is_surface(name))
                .filter_map(|name| self.offset_in(&mut scratch, name))
                .filter(|at| !slots.contains_key(at))
                .collect();
            unset.sort_unstable();
            unset.dedup();
            Some(Surfaces {
                colour: Tint([r, g, b]),
                source,
                unset,
            })
        });
        Palette {
            slots: slots.into_iter().collect(),
            unknown,
            tint,
            surfaces,
        }
    }
}

/// What the engine asks of the client. On Windows and Linux these are the client's own functions
/// and this process's memory; the tests stand them in over plain buffers.
pub trait Client {
    /// Fills `buf` from the client's memory at `addr`; `false` when unreadable.
    fn read(&self, addr: usize, buf: &mut [u8]) -> bool;
    /// Writes `bytes` at `addr`, a colour table of the client's (made writable for the write when
    /// it is read-only); `false` when it could not be written.
    ///
    /// # Safety
    /// `addr..addr + bytes.len()` is a colour table the engine read there and keeps alive.
    unsafe fn write(&self, addr: usize, bytes: &[u8]) -> bool;
    /// The strong count of the `ArcInner` at `arc`, when it reads as a live one.
    fn strong(&self, arc: usize) -> Option<usize>;
    /// Counts one more strong reference to the `ArcInner` at `arc`.
    ///
    /// # Safety
    /// [`Client::strong`] read `arc` as a live `ArcInner`.
    unsafe fn bump(&self, arc: usize);
    /// `App::set_global::<ManaTheme>(app, value)` (the original, not the detour), which moves
    /// `value` out and drops the value it replaces.
    ///
    /// # Safety
    /// `app` is the client's `&mut App` on its UI thread; `theme` a `ManaTheme` the caller owns,
    /// every reference in it counted for it.
    unsafe fn set_global(&self, app: usize, theme: *mut u8);
    /// What the client runs after a theme switch: its component theme, then its window copies.
    ///
    /// # Safety
    /// `app` is the client's `&mut App` on its UI thread.
    unsafe fn sync(&self, app: usize);
    /// `App::global::<ManaTheme>(app)`: the installed value.
    ///
    /// # Safety
    /// As [`Client::sync`], and the client has installed its theme.
    unsafe fn global(&self, app: usize) -> usize;
}

/// A colour table of the client's that the engine paints: where it is, the `ArcInner` that holds
/// it (one count of it is the engine's) and what it held.
struct Painted {
    at: usize,
    arc: Option<usize>,
    original: Buf,
}

/// What [`Engine::on_set_global`] did; the client's value goes in as it came either way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    /// Nothing to paint (no theme, and nothing painted before).
    Passed,
    /// Its colour tables were painted with this many colours.
    Themed(usize),
    /// Its colour tables hold the client's own colours again (the theme was emptied).
    Restored,
    /// The value is not of a shape the hook knows: left alone.
    Unknown(String),
}

/// What [`Engine::flush`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Flushed {
    /// Nothing waited.
    Idle,
    /// Nothing to change.
    Unchanged,
    Themed(usize),
    Restored,
    /// The installed global could not be read: nothing was painted.
    Refused(String),
}

/// The installed global as [`Engine::read_back`] found it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadBack {
    Read {
        /// Its colour table is one the engine paints.
        ours: bool,
        /// Its colour reference's tag: 0 a plain reference, 1 and 2 an `Arc` of the client's.
        tag: u64,
        gradient: u8,
        /// The colour at the probe token's slot, `0xRRGGBBAA`.
        probe: Option<u32>,
        /// The theme reference's tag: 0 a plain reference, 1 an `Arc` of the client's theme.
        theme_tag: u64,
        /// The colour at the probe slot in the theme reference's own table (an `Arc` theme
        /// only; read, never written), to tell whether a view that reads the theme itself and
        /// not the colour reference sees the painted colours.
        theme_probe: Option<u32>,
    },
    Unreadable(String),
}

impl ReadBack {
    /// The client's `Option<GradientTheme>` tag, when the global was read.
    pub fn gradient(&self) -> Option<u8> {
        match self {
            ReadBack::Read { gradient, .. } => Some(*gradient),
            ReadBack::Unreadable(_) => None,
        }
    }

    /// One log line: `expected` is the colour the theme writes at the probe slot.
    pub fn line(&self, expected: Option<u32>) -> String {
        match self {
            ReadBack::Read {
                ours,
                tag,
                gradient,
                probe,
                theme_tag,
                theme_probe,
            } => {
                let hex = |v: Option<u32>| v.map_or("none".to_string(), |v| format!("#{v:08x}"));
                format!(
                    "{} colours (tag {tag}), gradient tag {gradient}, {PROBE} {} (the theme's {}), \
                     theme reference tag {theme_tag}, its {PROBE} {}",
                    if *ours { "painted" } else { "unpainted" },
                    hex(*probe),
                    hex(expected),
                    hex(*theme_probe)
                )
            }
            ReadBack::Unreadable(why) => format!("unreadable ({why})"),
        }
    }
}

/// The hook's state: the theme and every colour table of the client's it paints.
///
/// The client keeps more than one `ManaTheme`: the global, a copy per window that its views
/// read first (`sync_pool` refreshes them, and may leave a window's own colours in place), and
/// copies on a stack while a subtree draws. All of them share the client's colour tables through
/// their `Arc`s, so the colours are written into those tables themselves (VM run on Linux Stable
/// 2.0.101321: a themed global of our own was installed and read back, and nothing on screen
/// changed). Each table's original is kept to paint it again or give it back, and an `Arc`
/// holding one gets one strong reference of ours, so it is never freed under the engine.
pub struct Engine {
    shape: Shape,
    palette: Palette,
    tables: Vec<Painted>,
    /// The client has installed its theme and the engine has seen it.
    seen: bool,
    /// The tables hold the theme's colours (not their originals).
    themed: bool,
    pending: bool,
}

/// Most tables the engine keeps ([`Engine::forget_dropped`] makes room); a client that uses more
/// at once is not painted further.
const MAX_TABLES: usize = 64;

impl Engine {
    /// An engine for a client of `shape` (checked by [`Shape::check`] first). A palette that
    /// sets something waits for the next [`Engine::flush`].
    pub fn new(shape: Shape, palette: Palette) -> Engine {
        Engine {
            pending: !palette.is_empty(),
            shape,
            palette,
            tables: Vec::new(),
            seen: false,
            themed: false,
        }
    }

    /// Swaps the theme; the next [`Engine::flush`] paints it.
    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
        self.pending = true;
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The value of the client's `Option<GradientTheme>` tag that means `None` (no Nitro colour
    /// theme); any other value is a gradient theme in the client's own copy of the theme.
    pub fn gradient_none(&self) -> u8 {
        self.shape.layout.gradient_none
    }

    /// Whether the client's installed theme has been seen: [`Client::global`] has one to give.
    pub fn has_base(&self) -> bool {
        self.seen
    }

    /// How many tables are painted.
    pub fn tables(&self) -> usize {
        self.tables.len()
    }

    /// The colour tables `raw` refers to (its colours and its pre-filter colours): each one's
    /// address and the `ArcInner` that holds it, if any.
    fn tables_of(&self, raw: &Buf) -> Result<Vec<(usize, Option<usize>)>, String> {
        let l = &self.shape.layout;
        match (raw.word(l.theme_ref), raw.word(l.theme_ref + 8)) {
            (Some(0), _) => {}
            (Some(1), Some(p)) if p != 0 => {}
            (tag, _) => return Err(format!("theme reference tag {tag:?}")),
        }
        let mut found = Vec::new();
        for (at, optional) in [(l.colors_ref, false), (l.pre_filter, true)] {
            let tag = raw.word(at).unwrap_or(u64::MAX - 1);
            let ptr = raw.word(at + 8).unwrap_or(0) as usize;
            if optional && tag == u64::MAX {
                continue;
            }
            let table = match tag {
                _ if ptr == 0 => None,
                0 => Some((ptr, None)),
                1 => ptr.checked_add(l.arc_theme_colors).map(|t| (t, Some(ptr))),
                2 => ptr.checked_add(l.arc_colors_data).map(|t| (t, Some(ptr))),
                _ => None,
            };
            match table {
                Some(t) => found.push(t),
                None => return Err(format!("colour reference tag {tag} at {ptr:#x}")),
            }
        }
        Ok(found)
    }

    /// Reads the value at `at`.
    fn read_raw(&self, c: &impl Client, at: usize) -> Result<Buf, String> {
        let mut raw = Buf::filled(self.shape.size, 0);
        if !c.read(at, raw.bytes_mut()) {
            return Err(format!("the value at {at:#x} is unreadable"));
        }
        Ok(raw)
    }

    /// Takes on every table of `raw` not painted yet: its original read, its `Arc` counted once
    /// more. A table already painted is known by its address.
    fn adopt(&mut self, c: &impl Client, raw: &Buf) -> Result<(), String> {
        for (at, arc) in self.tables_of(raw)? {
            if self.tables.iter().any(|t| t.at == at) {
                continue;
            }
            if self.tables.len() >= MAX_TABLES {
                self.forget_dropped(c);
            }
            if self.tables.len() >= MAX_TABLES {
                return Err(format!("{MAX_TABLES} colour tables painted already"));
            }
            if let Some(arc) = arc
                && !c.strong(arc).is_some_and(|n| (1..1 << 40).contains(&n))
            {
                return Err(format!("the Arc at {arc:#x} does not read as a live one"));
            }
            let mut original = Buf::filled(self.shape.colors_size, 0);
            if !c.read(at, original.bytes_mut()) {
                return Err(format!("the colour table at {at:#x} is unreadable"));
            }
            if let Some(arc) = arc {
                // SAFETY: `strong` read it as a live `ArcInner` just now.
                unsafe { c.bump(arc) };
            }
            self.tables.push(Painted { at, arc, original });
        }
        self.seen = true;
        Ok(())
    }

    /// Forgets the tables only the engine still holds: the client makes a new one for every Nitro
    /// colour theme and filter it computes, and drops the last. The engine's count is not given
    /// back (the client's allocator would have to free the table), so each stays as a few KB.
    fn forget_dropped(&mut self, c: &impl Client) {
        self.tables
            .retain(|t| t.arc.is_none_or(|arc| c.strong(arc) != Some(1)));
    }

    /// Writes the theme (or, without one, the originals) into every table; how many colours the
    /// theme set in the first. A table that already holds what it should is not written.
    fn paint_all(&mut self, c: &impl Client) -> usize {
        let mut hits = None;
        for t in &self.tables {
            let mut target = t.original.clone();
            let n = self.palette.paint(&mut target);
            hits.get_or_insert(n);
            let mut now = Buf::filled(target.len(), 0);
            if c.read(t.at, now.bytes_mut()) && now == target {
                continue;
            }
            // SAFETY: a table the engine read there, its `Arc` (if any) held by the engine.
            unsafe { c.write(t.at, target.bytes()) };
        }
        hits.unwrap_or(0)
    }

    /// Paints and says what changed: themed, restored or nothing.
    fn repaint(&mut self, c: &impl Client) -> Option<Result<usize, ()>> {
        let hits = self.paint_all(c);
        let was = std::mem::replace(&mut self.themed, hits > 0);
        match (hits, was) {
            (0, false) => None,
            (0, true) => Some(Err(())),
            (n, _) => Some(Ok(n)),
        }
    }

    /// The client installs `incoming` (a `ManaTheme` it owns, on its way into the call): its
    /// colour tables are painted before it goes in. The value itself is not changed.
    pub fn on_set_global(&mut self, c: &impl Client, incoming: usize) -> Installed {
        let adopted = self
            .read_raw(c, incoming)
            .and_then(|raw| self.adopt(c, &raw));
        if let Err(why) = adopted {
            return Installed::Unknown(why);
        }
        self.pending = false;
        match self.repaint(c) {
            None => Installed::Passed,
            Some(Ok(n)) => Installed::Themed(n),
            Some(Err(())) => Installed::Restored,
        }
    }

    /// Paints the theme that waits, on the client's UI thread with its `&mut App`, then runs what
    /// the client runs after a theme switch, so its copies and component theme take it up.
    ///
    /// # Safety
    /// `app` is the client's `&mut App` on its UI thread, the client has installed its theme,
    /// and `c` calls the client's original functions.
    pub unsafe fn flush(&mut self, c: &impl Client, app: usize) -> Flushed {
        if !self.pending {
            return Flushed::Idle;
        }
        self.pending = false;
        // SAFETY: the caller's contract.
        let at = unsafe { c.global(app) };
        if at == 0 {
            return Flushed::Refused("no installed theme".into());
        }
        if let Err(why) = self.read_raw(c, at).and_then(|raw| self.adopt(c, &raw)) {
            return Flushed::Refused(why);
        }
        let done = match self.repaint(c) {
            None => return Flushed::Unchanged,
            Some(Ok(n)) => Flushed::Themed(n),
            Some(Err(())) => Flushed::Restored,
        };
        // The client's own switch: its value goes in again, so every view that observes the
        // theme draws again (the tables alone repaint only what redraws anyway), then the syncs.
        // SAFETY: the caller's contract.
        if let Err(why) = unsafe { self.reinstall(c, app, at) } {
            return Flushed::Refused(why);
        }
        // SAFETY: the caller's contract.
        unsafe { c.sync(app) };
        done
    }

    /// Installs a copy of the global at `at` (the value the client installed, its tables painted
    /// now) through the client's own `set_global`: its theme, colours and pre-filter references
    /// are counted once more for the copy, and the client drops the value it replaces.
    ///
    /// # Safety
    /// As [`Engine::flush`]; `at` is the installed global.
    unsafe fn reinstall(&self, c: &impl Client, app: usize, at: usize) -> Result<(), String> {
        let l = &self.shape.layout;
        let mut copy = self.read_raw(c, at)?;
        let mut arcs = Vec::new();
        if copy.word(l.theme_ref) == Some(1) {
            arcs.extend(copy.word(l.theme_ref + 8));
        }
        for r in [l.colors_ref, l.pre_filter] {
            if matches!(copy.word(r), Some(1 | 2)) {
                arcs.extend(copy.word(r + 8));
            }
        }
        let arcs: Vec<usize> = arcs.into_iter().map(|p| p as usize).collect();
        if let Some(bad) = arcs
            .iter()
            .find(|&&a| a == 0 || !c.strong(a).is_some_and(|n| (1..1 << 40).contains(&n)))
        {
            return Err(format!("the Arc at {bad:#x} does not read as a live one"));
        }
        for a in arcs {
            // SAFETY: `strong` read it as a live `ArcInner` just now.
            unsafe { c.bump(a) };
        }
        // SAFETY: the caller's contract; the copy's references are counted for it.
        unsafe { c.set_global(app, copy.as_mut_ptr()) };
        Ok(())
    }

    /// What the installed global holds, read back at `at` (`App::global::<ManaTheme>`): whether
    /// its colours are a table the engine paints, and the colour at slot `probe` in them.
    pub fn read_back(&self, c: &impl Client, at: usize, probe: Option<usize>) -> ReadBack {
        let l = &self.shape.layout;
        let raw = match self.read_raw(c, at) {
            Ok(raw) => raw,
            Err(why) => return ReadBack::Unreadable(why),
        };
        let table = match self.tables_of(&raw) {
            Ok(t) => t.first().map(|&(at, _)| at),
            Err(why) => return ReadBack::Unreadable(why),
        };
        let probe_at = probe;
        let probe = table.zip(probe).and_then(|(t, p)| {
            let mut b = [0u8; 4];
            c.read(t + p, &mut b).then(|| u32::from_le_bytes(b))
        });
        let theme_tag = raw.word(l.theme_ref).unwrap_or(u64::MAX);
        let theme_probe = match (theme_tag, raw.word(l.theme_ref + 8), probe_at) {
            (1, Some(ptr), Some(p)) if ptr != 0 => (ptr as usize)
                .checked_add(l.arc_theme_colors + p)
                .and_then(|a| {
                    let mut b = [0u8; 4];
                    c.read(a, &mut b).then(|| u32::from_le_bytes(b))
                }),
            _ => None,
        };
        ReadBack::Read {
            ours: table.is_some_and(|t| self.tables.iter().any(|p| p.at == t)),
            tag: raw.word(l.colors_ref).unwrap_or(u64::MAX),
            gradient: raw.bytes()[l.gradient_tag],
            probe,
            theme_tag,
            theme_probe,
        }
    }
}

#[cfg(native_hooks)]
pub use install::{Targets, apply_now, log_line, on_frame, prepare, set_theme, settings_opened};

/// Plain Rust detours and calls, C-like signatures: the same on Windows and Linux (3.4.4). On
/// Linux 2.0.101321 `set_global` takes `(app, value)` in `rdi`/`rsi`, `global` and `sync_theme`
/// the app in `rdi`, `sync_pool` `(0, app)`, `get_mut` `(table, name, len)`, as on Windows; the
/// overlay render is a 5-argument shim whose last argument is the context.
#[cfg(native_hooks)]
mod install {
    use super::{Buf, Client, Engine, Flushed, ID, Installed, PROBE, ReadBack, Shape, Tokens};
    use crate::hook::{HookError, HookSet};
    use crate::hooks::ProcessMemory;
    // Linux's `ProcessMemory` has the same methods of its own.
    #[cfg(windows)]
    use crate::hooks::abi::Memory;
    use crate::hooks::guard::LogFn;
    use crate::hooks::icon_colour;
    use crate::theme::Theme;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
    use std::sync::{Mutex, OnceLock, PoisonError};

    type SetGlobal = unsafe extern "C-unwind" fn(usize, usize);
    type Global = unsafe extern "C-unwind" fn(usize) -> usize;
    type SyncTheme = unsafe extern "C-unwind" fn(usize);
    type SyncPool = unsafe extern "C-unwind" fn(usize, usize) -> bool;
    /// The overlay render with room for its five arguments and one more; the rest are passed on
    /// as they came (a callee ignores what it does not take).
    type Overlay = unsafe extern "C-unwind" fn(usize, usize, usize, usize, usize, usize) -> usize;

    /// How many installs are logged before the log goes quiet; a theme switch always logs.
    const LOGGED: usize = 16;
    /// How often [`on_frame`] reads the installed global back, and how many changes it logs.
    const CHECK_EVERY_MS: u32 = 3000;
    const CHECKS_LOGGED: usize = 24;

    /// The client's functions and the overlay render's arity, as addresses in this process.
    #[derive(Clone, Copy, Debug)]
    pub struct Targets {
        pub set_global: usize,
        pub global: usize,
        pub sync_theme: usize,
        pub sync_pool: usize,
        pub drop_in_place: usize,
        pub get_mut: usize,
        /// `(address, arguments counting the return slot)`; `None`: the theme changes only when
        /// the client installs its own.
        pub overlay: Option<(usize, usize)>,
    }

    struct Live {
        global: Global,
        sync_theme: SyncTheme,
        sync_pool: SyncPool,
    }

    impl Client for Live {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            ProcessMemory.read(addr, buf)
        }

        fn strong(&self, arc: usize) -> Option<usize> {
            ProcessMemory.word(arc)
        }

        unsafe fn bump(&self, arc: usize) {
            // SAFETY: the trait's contract: a live `ArcInner`, whose first word is its strong
            // count, updated atomically as `Arc::clone` does.
            unsafe { (*(arc as *const AtomicUsize)).fetch_add(1, Ordering::Relaxed) };
        }

        #[cfg(windows)]
        unsafe fn write(&self, addr: usize, bytes: &[u8]) -> bool {
            use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
            let mut old = 0;
            // SAFETY: the trait's contract: a colour table of the client's, data the engine
            // read there; read-write while it is written, its protection put back after.
            unsafe {
                if VirtualProtect(addr as *const _, bytes.len(), PAGE_READWRITE, &mut old) == 0 {
                    return false;
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len());
                let mut ignored = 0;
                VirtualProtect(addr as *const _, bytes.len(), old, &mut ignored);
            }
            true
        }

        #[cfg(target_os = "linux")]
        unsafe fn write(&self, addr: usize, bytes: &[u8]) -> bool {
            // SAFETY: the trait's contract; written on the client's UI thread, the one that
            // reads its colours.
            unsafe { crate::linux::memory::write_protected(addr, bytes) }.is_ok()
        }

        #[cfg(target_os = "macos")]
        unsafe fn write(&self, addr: usize, bytes: &[u8]) -> bool {
            // SAFETY: the trait's contract; written on the client's UI thread, the one that
            // reads its colours.
            unsafe { crate::macos::memory::write_data(addr, bytes) }
        }

        unsafe fn set_global(&self, app: usize, theme: *mut u8) {
            let original = ORIGINAL.load(Ordering::Acquire);
            // SAFETY: the trampoline of the client's `set_global`, stored before the detour went
            // on; the trait's contract for the arguments.
            unsafe {
                let original: SetGlobal = std::mem::transmute(original);
                original(app, theme as usize);
            }
        }

        unsafe fn sync(&self, app: usize) {
            // SAFETY: the trait's contract; what the client's own theme switches call right after
            // `set_global`, a null first argument as in all of them.
            unsafe {
                (self.sync_theme)(app);
                (self.sync_pool)(0, app);
            }
        }

        unsafe fn global(&self, app: usize) -> usize {
            // SAFETY: the trait's contract: `App::global::<ManaTheme>(&App)`, read on 0.1.0.2498
            // as taking only the app and returning the value's address.
            unsafe { (self.global)(app) }
        }
    }

    /// The theme's icon colours ([`icon_colour`]), from the table the engine paints.
    fn remember_icons(state: &State, engine: &Engine, at: usize) {
        let [rest, hover] =
            state.icon_slots.map(
                |slot| match engine.read_back(&state.live, at, Some(slot?)) {
                    ReadBack::Read { probe, .. } => probe,
                    _ => None,
                },
            );
        icon_colour::remember(rest, hover);
    }

    struct State {
        /// The slots of [`icon_colour::REST_TOKEN`] and [`icon_colour::HOVER_TOKEN`].
        icon_slots: [Option<usize>; 2],
        engine: Mutex<Engine>,
        tokens: Tokens,
        /// The slot of [`PROBE`] in this build's table, for the read-back.
        probe: Option<usize>,
        /// The last read-back logged, and how many were.
        checked: Mutex<Option<ReadBack>>,
        checks: AtomicUsize,
        /// When [`on_frame`] last read back ([`crate::hooks::frames::now_ms`]).
        checked_at: AtomicU32,
        live: Live,
        log: LogFn,
        /// The overlay render's arity (0: not hooked).
        overlay_args: usize,
        off: AtomicBool,
        logged: AtomicUsize,
    }

    // SAFETY: `Live` holds function pointers only.
    unsafe impl Sync for State {}
    // SAFETY: as above.
    unsafe impl Send for State {}

    static STATE: OnceLock<State> = OnceLock::new();
    static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
    static OVERLAY: AtomicUsize = AtomicUsize::new(0);
    /// A theme waits for the UI thread: the overlay render checks this one load.
    static PENDING: AtomicBool = AtomicBool::new(false);
    /// The client's `&mut App` the overlay render last passed in: one for the life of the process.
    static APP: AtomicUsize = AtomicUsize::new(0);
    /// The settings modal drew for the first time: the next frame reads the theme back and logs it.
    static SETTINGS_OPENED: AtomicBool = AtomicBool::new(false);
    /// How many times the client installed a theme through the detour.
    static INSTALLS: AtomicUsize = AtomicUsize::new(0);

    /// The settings modal's first draw (`settings_page`): the next frame logs what the installed
    /// theme holds then, with how many themes the client installed since the start, so a modal
    /// drawn in other colours than the window shows which table it reads.
    pub fn settings_opened() {
        SETTINGS_OPENED.store(true, Ordering::Release);
    }

    thread_local! {
        static INSIDE: Cell<bool> = const { Cell::new(false) };
    }

    /// Checks the shape and `get_mut`, then prepares the detours (active once the set is
    /// installed). Works once per process. Returns how many of `theme`'s colours this build has
    /// no slot for.
    ///
    /// # Safety
    /// Every address in `targets` is the client function the structural locators found in this
    /// process, `shape` read from the same build.
    pub unsafe fn prepare(
        set: &mut HookSet,
        targets: Targets,
        shape: Shape,
        theme: &Theme,
        log: LogFn,
    ) -> Result<Vec<String>, HookError> {
        shape.check().map_err(HookError::Detour)?;
        if let Some((_, args)) = targets.overlay
            && !(3..=6).contains(&args)
        {
            return Err(HookError::Detour(format!(
                "overlay render of {args} arguments"
            )));
        }
        // SAFETY: the caller's contract: the located `get_mut`; it is only tested on our buffer.
        let get_mut = unsafe { std::mem::transmute::<usize, super::GetMut>(targets.get_mut) };
        // A wrong function may fault or unwind in its test: neither reaches the client.
        let tokens =
            std::panic::catch_unwind(|| unsafe { Tokens::new(get_mut, shape.colors_size) })
                .unwrap_or_else(|_| Err("get_mut panicked".into()))
                .map_err(|e| HookError::Detour(format!("get_mut refused its test: {e}")))?;
        let palette = tokens.resolve(theme);
        let unknown = palette.unknown.clone();
        let icon_slots = [icon_colour::REST_TOKEN, icon_colour::HOVER_TOKEN]
            .map(|name| tokens.offset_in(&mut Buf::filled(shape.colors_size, 0), name));
        let probe = tokens.offset_in(&mut Buf::filled(shape.colors_size, 0), PROBE);
        PENDING.store(!palette.is_empty(), Ordering::Release);
        // SAFETY: the caller's contract: each is that function of the client.
        let live = unsafe {
            Live {
                global: std::mem::transmute::<usize, Global>(targets.global),
                sync_theme: std::mem::transmute::<usize, SyncTheme>(targets.sync_theme),
                sync_pool: std::mem::transmute::<usize, SyncPool>(targets.sync_pool),
            }
        };
        let state = State {
            engine: Mutex::new(Engine::new(shape, palette)),
            tokens,
            probe,
            icon_slots,
            checked: Mutex::new(None),
            checks: AtomicUsize::new(0),
            checked_at: AtomicU32::new(0),
            live,
            log,
            overlay_args: targets.overlay.map_or(0, |(_, n)| n),
            off: AtomicBool::new(false),
            logged: AtomicUsize::new(0),
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour(
                "the theme detour is already prepared".into(),
            ));
        }
        // SAFETY: the caller's contract; `set_global_entry` passes the client's value on, or a
        // value of the same type, exactly once.
        let hook = unsafe {
            set.add(
                targets.set_global as *const (),
                set_global_entry as SetGlobal as *const (),
            )
        }?;
        ORIGINAL.store(hook.original() as usize, Ordering::Release);
        if let Some((at, _)) = targets.overlay {
            // macOS (P.89): the render returns through `x8`, which a plain detour would clobber:
            // a stub hands the entry the slot first, and the original is called through a thunk
            // that moves it back to `x8`.
            #[cfg(target_os = "macos")]
            let entry =
                crate::macos::call::sret_entry(overlay_entry as Overlay as *const () as usize)
                    .map_err(|e| HookError::Detour(format!("{e:?}")))?;
            #[cfg(not(target_os = "macos"))]
            let entry = overlay_entry as Overlay as *const () as usize;
            // SAFETY: the caller's contract; `overlay_entry` passes every argument on.
            let hook = unsafe { set.add(at as *const (), entry as *const ()) }?;
            #[cfg(target_os = "macos")]
            let original = crate::macos::call::sret_thunk(hook.original() as usize)
                .map_err(|e| HookError::Detour(format!("{e:?}")))?;
            #[cfg(not(target_os = "macos"))]
            let original = hook.original() as usize;
            OVERLAY.store(original, Ordering::Release);
        }
        Ok(unknown)
    }

    /// Swaps the theme (the live reload): installed at the next overlay render, or when the
    /// client next installs its own. `None` before [`prepare`]; else the names this build has
    /// no slot for.
    pub fn set_theme(theme: &Theme) -> Option<Vec<String>> {
        let state = STATE.get()?;
        let palette = state.tokens.resolve(theme);
        let unknown = palette.unknown.clone();
        state
            .engine
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .set_palette(palette);
        state.logged.store(0, Ordering::Relaxed);
        PENDING.store(true, Ordering::Release);
        Some(unknown)
    }

    /// A line in the hook's log (`loader.log`), once the hook is prepared.
    pub fn log_line(line: &str) {
        if let Some(state) = STATE.get() {
            (state.log)(line);
        }
    }

    fn note(state: &State, line: &str) {
        let seen = state.logged.fetch_add(1, Ordering::Relaxed);
        if seen < LOGGED {
            (state.log)(&format!("{ID}: {line}"));
        } else if seen == LOGGED {
            (state.log)(&format!("{ID}: further installs are not logged"));
        }
    }

    fn turn_off(state: &State, why: &str) {
        if !state.off.swap(true, Ordering::Relaxed) {
            (state.log)(&format!(
                "{ID}: off ({why}); the client keeps its own colours"
            ));
        }
    }

    unsafe extern "C-unwind" fn set_global_entry(app: usize, incoming: usize) {
        let original = ORIGINAL.load(Ordering::Acquire);
        let pass = || {
            // SAFETY: the trampoline, stored before the detour went on; the client's arguments.
            unsafe {
                let original: SetGlobal = std::mem::transmute(original);
                original(app, incoming);
            }
        };
        let Some(state) = STATE.get() else {
            return pass();
        };
        if incoming == 0 || state.off.load(Ordering::Relaxed) || INSIDE.with(Cell::get) {
            return pass();
        }
        INSTALLS.fetch_add(1, Ordering::Relaxed);
        INSIDE.with(|i| i.set(true));
        let mut engine = state.engine.lock().unwrap_or_else(PoisonError::into_inner);
        // The client's value goes in as it came, its colour tables painted first.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let done = engine.on_set_global(&state.live, incoming);
            remember_icons(state, &engine, incoming);
            done
        }));
        PENDING.store(engine.pending(), Ordering::Release);
        drop(engine);
        pass();
        if matches!(done, Ok(Installed::Themed(_) | Installed::Restored)) {
            let engine = state.engine.lock().unwrap_or_else(PoisonError::into_inner);
            // SAFETY: the client's own call on its UI thread, its theme just installed.
            unsafe { read_back(state, &engine, app, "after the client's install") };
        }
        INSIDE.with(|i| i.set(false));
        match done {
            Ok(Installed::Passed) => {}
            Ok(Installed::Themed(n)) => note(
                state,
                &format!("the client installed its theme: {n} colours painted"),
            ),
            Ok(Installed::Restored) => note(state, "the client's own colours are back"),
            Ok(Installed::Unknown(why)) => {
                note(state, &format!("a theme value left as it was ({why})"))
            }
            Err(_) => turn_off(state, "panicked while the client installed its theme"),
        }
    }

    unsafe extern "C-unwind" fn overlay_entry(
        a0: usize,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
    ) -> usize {
        if let Some(state) = STATE.get() {
            if PENDING.load(Ordering::Acquire) {
                flush(state, [a0, a1, a2, a3, a4, a5]);
            } else if APP.load(Ordering::Relaxed) == 0 && state.overlay_args != 0 {
                // No theme waits yet (the default one at start): the app is kept all the same,
                // for a pick made in the settings page before any later render.
                let args = [a0, a1, a2, a3, a4, a5];
                if let Some(app) = ProcessMemory
                    .word(args[state.overlay_args - 1])
                    .filter(|&app| app != 0)
                {
                    APP.store(app, Ordering::Release);
                }
            }
        }
        // SAFETY: the trampoline, stored before the detour went on; every argument passed on.
        unsafe {
            let original: Overlay = std::mem::transmute(OVERLAY.load(Ordering::Acquire));
            original(a0, a1, a2, a3, a4, a5)
        }
    }

    /// Installs the waiting theme with the `&mut App` the overlay render's context holds.
    fn flush(state: &State, args: [usize; 6]) {
        if state.off.load(Ordering::Relaxed) || state.overlay_args == 0 {
            PENDING.store(false, Ordering::Release);
            return;
        }
        let Some(app) = ProcessMemory
            .word(args[state.overlay_args - 1])
            .filter(|&a| a != 0)
        else {
            PENDING.store(false, Ordering::Release);
            return turn_off(state, "the overlay render's context holds no app");
        };
        APP.store(app, Ordering::Release);
        // SAFETY: the overlay render runs on the UI thread with the app of its context, and the
        // main window draws only once the client installed its theme.
        unsafe { flush_with(state, app, "overlay render") };
    }

    /// Installs the waiting theme at once, from the themes picker's click on the UI thread, with
    /// the app the overlay render passed in earlier: the client's settings page does not draw
    /// the overlay render, so the theme would wait until the page is left. `false` when none
    /// waits or no render has run yet (the next one installs it as before).
    pub fn apply_now() -> bool {
        let app = APP.load(Ordering::Acquire);
        let Some(state) = STATE.get() else {
            return false;
        };
        if app == 0
            || !PENDING.load(Ordering::Acquire)
            || state.off.load(Ordering::Relaxed)
            || INSIDE.with(Cell::get)
        {
            return false;
        }
        // SAFETY: the picker's click runs on the client's UI thread, as the client's own theme
        // switches do; `app` is the client's app, which lives as long as the process.
        unsafe { flush_with(state, app, "themes picker") }
    }

    /// Installs the waiting theme with the client's `&mut App`, then reads it back.
    ///
    /// # Safety
    /// On the client's UI thread with its own app, the client's theme installed.
    unsafe fn flush_with(state: &State, app: usize, from: &str) -> bool {
        PENDING.store(false, Ordering::Release);
        if state.off.load(Ordering::Relaxed) {
            return false;
        }
        INSIDE.with(|i| i.set(true));
        let mut engine = state.engine.lock().unwrap_or_else(PoisonError::into_inner);
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: the caller's contract.
            unsafe { engine.flush(&state.live, app) }
        }));
        if matches!(done, Ok(Flushed::Themed(_) | Flushed::Restored)) {
            // SAFETY: the caller's contract; the theme was just installed.
            unsafe { read_back(state, &engine, app, "after our install") };
        }
        drop(engine);
        INSIDE.with(|i| i.set(false));
        let went_in = matches!(done, Ok(Flushed::Themed(_) | Flushed::Restored));
        match done {
            Ok(Flushed::Idle | Flushed::Unchanged) => {}
            Ok(Flushed::Themed(n)) => note(
                state,
                &format!(
                    "installed: {n} colours painted, the global installed again (from the {from})"
                ),
            ),
            Ok(Flushed::Restored) => note(
                state,
                &format!(
                    "installed: the client's own colours, the global installed again (from the \
                     {from})"
                ),
            ),
            Ok(Flushed::Refused(why)) => turn_off(state, &why),
            Err(_) => turn_off(state, "panicked while installing the theme"),
        }
        went_in
    }

    /// After every frame of the overlay's watch, outside a draw on the UI thread with the
    /// client's `&mut App` (`crate::hooks::overlay::on_frame`): installs a theme that waits (the
    /// client's overlay render is not drawn on an idle window, so a live reload waited there for
    /// a click), and every few seconds reads the installed global back, logging what changed.
    /// `true` when a theme went in: the caller then has the root view drawn again.
    pub fn on_frame(app: usize) -> bool {
        let Some(state) = STATE.get() else {
            return false;
        };
        if state.off.load(Ordering::Relaxed) || INSIDE.with(Cell::get) {
            return false;
        }
        // The watch runs once the root view has drawn, so the client's theme is installed: a
        // theme that waits goes in, even when none was set at start (nothing seen yet).
        if PENDING.load(Ordering::Acquire) {
            // SAFETY: the frame callback runs on the UI thread, outside a draw, with its app.
            return unsafe { flush_with(state, app, "frame watch") };
        }
        match state.engine.try_lock() {
            Ok(engine) if engine.has_base() => {}
            _ => return false,
        }
        if SETTINGS_OPENED.swap(false, Ordering::AcqRel)
            && let Ok(engine) = state.engine.try_lock()
        {
            // SAFETY: as above.
            unsafe { read_back(state, &engine, app, "the settings modal's first draw") };
            return false;
        }
        let now = crate::hooks::frames::now_ms();
        let last = state.checked_at.load(Ordering::Relaxed);
        if last != 0 && !crate::hooks::frames::has_come(now, last.wrapping_add(CHECK_EVERY_MS)) {
            return false;
        }
        state.checked_at.store(now.max(1), Ordering::Relaxed);
        let Ok(engine) = state.engine.try_lock() else {
            return false;
        };
        // SAFETY: as above.
        unsafe { read_back(state, &engine, app, "a later frame") };
        false
    }

    /// Reads the installed global back and logs it when it differs from the last line logged.
    ///
    /// # Safety
    /// On the client's UI thread with its own app, the client's theme installed.
    unsafe fn read_back(state: &State, engine: &Engine, app: usize, when: &str) {
        let forced = when.starts_with("the settings");
        let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: the caller's contract.
            let at = unsafe { state.live.global(app) };
            if at == 0 {
                return ReadBack::Unreadable("no installed theme".into());
            }
            remember_icons(state, engine, at);
            engine.read_back(&state.live, at, state.probe)
        }))
        .unwrap_or_else(|_| ReadBack::Unreadable("App::global panicked".into()));
        // Whether a Nitro colour theme is on is kept for the Themes page and its toast, logged
        // or not.
        if let Some(tag) = read.gradient() {
            crate::ui::theme_hint::note_client(tag, engine.gradient_none());
        }
        if !forced && state.checks.load(Ordering::Relaxed) >= CHECKS_LOGGED {
            return;
        }
        let mut last = state.checked.lock().unwrap_or_else(PoisonError::into_inner);
        if last.as_ref() == Some(&read) && !forced {
            return;
        }
        let expected = state.probe.and_then(|p| engine.palette().value_at(p));
        (state.log)(&format!(
            "{ID}: read back {when}: {} ({} installs seen, {} tables painted)",
            read.line(expected),
            INSTALLS.load(Ordering::Relaxed),
            engine.tables()
        ));
        if forced {
            *last = Some(read);
            return;
        }
        *last = Some(read);
        if state.checks.fetch_add(1, Ordering::Relaxed) + 1 == CHECKS_LOGGED {
            (state.log)(&format!("{ID}: further read-backs are not logged"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// The layout `phoecord sigs` reads on 0.1.0.2208 and 0.1.0.2498 alike.
    const LAYOUT: ManaThemeLayout = ManaThemeLayout {
        theme_ref: 0,
        colors_ref: 0x10,
        pre_filter: 0x20,
        arc_theme_colors: 0x40,
        arc_colors_data: 0x10,
        base_theme: 0xb8,
        gradient_tag: 0xa0,
        gradient_none: 2,
    };
    const SHAPE: Shape = Shape {
        size: 0xc0,
        colors_size: 0xbb8,
        layout: LAYOUT,
    };

    /// A stand-in `get_mut`: the 2208 list's order, one `u32` per name.
    unsafe extern "C" fn fake_get_mut(table: *mut u8, name: *const u8, len: usize) -> *mut u32 {
        // SAFETY: the engine passes a valid name.
        let name = unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(name, len)) };
        match crate::theme::tokens::token_index(name) {
            // SAFETY: `index * 4` is inside a table of `0xbb8` bytes.
            Some(index) => unsafe { table.add(index * 4).cast() },
            None => std::ptr::null_mut(),
        }
    }

    /// A broken one: every name lands past the table.
    unsafe extern "C" fn past_the_end(table: *mut u8, _: *const u8, _: usize) -> *mut u32 {
        table.wrapping_add(0x4000).cast()
    }

    /// A broken one: knows every name.
    unsafe extern "C" fn knows_all(table: *mut u8, _: *const u8, _: usize) -> *mut u32 {
        table.cast()
    }

    fn tokens() -> Tokens {
        // SAFETY: a function of this test with `get_mut`'s signature.
        unsafe { Tokens::new(fake_get_mut, SHAPE.colors_size) }.unwrap()
    }

    fn theme(toml: &str) -> Theme {
        Theme::from_toml(toml, "t").unwrap().0
    }

    fn at(name: &str) -> usize {
        crate::theme::tokens::token_index(name).unwrap() * 4
    }

    #[test]
    fn the_layout_both_builds_have_passes_and_a_wrong_one_does_not() {
        assert_eq!(SHAPE.check(), Ok(()));
        for broken in [
            Shape {
                size: 0x18,
                ..SHAPE
            },
            Shape {
                colors_size: 0x100,
                ..SHAPE
            },
            Shape {
                layout: ManaThemeLayout {
                    pre_filter: 0xb8,
                    ..LAYOUT
                },
                ..SHAPE
            },
            Shape {
                layout: ManaThemeLayout {
                    colors_ref: 0x8,
                    ..LAYOUT
                },
                ..SHAPE
            },
            Shape {
                layout: ManaThemeLayout {
                    gradient_tag: 0x14,
                    ..LAYOUT
                },
                ..SHAPE
            },
            Shape {
                layout: ManaThemeLayout {
                    arc_colors_data: 0,
                    ..LAYOUT
                },
                ..SHAPE
            },
        ] {
            assert!(broken.check().is_err(), "{broken:x?}");
        }
    }

    #[test]
    fn get_mut_is_tested_before_it_is_trusted() {
        assert!(tokens().colors_size() == 0xbb8);
        // SAFETY: functions of this test with `get_mut`'s signature.
        unsafe {
            assert!(Tokens::new(past_the_end, 0xbb8).is_err());
            assert!(Tokens::new(knows_all, 0xbb8).is_err());
            assert!(Tokens::new(fake_get_mut, 0x10).is_err());
        }
    }

    #[test]
    fn a_theme_resolves_to_the_slots_the_client_names() {
        let t = theme("[colors]\nbackground-brand = \"#ff0000\"\ntext-link = \"#00ff00\"\n");
        let p = tokens().resolve(&t);
        assert_eq!(
            p.slots,
            vec![
                (at("background-brand"), 0xff0000ff),
                (at("text-link"), 0x00ff00ff)
            ]
        );
        assert!(p.unknown.is_empty());
        // A name the parser takes but this build's `get_mut` does not know is left out.
        // SAFETY: a function of this test with `get_mut`'s signature.
        unsafe extern "C" fn no_link(table: *mut u8, name: *const u8, len: usize) -> *mut u32 {
            // SAFETY: the engine passes a valid name.
            if unsafe { std::slice::from_raw_parts(name, len) } == b"text-link" {
                return std::ptr::null_mut();
            }
            // SAFETY: as `fake_get_mut`.
            unsafe { fake_get_mut(table, name, len) }
        }
        let p = unsafe { Tokens::new(no_link, 0xbb8) }.unwrap().resolve(&t);
        assert_eq!(p.len(), 1);
        assert_eq!(p.unknown, vec!["text-link".to_string()]);
    }

    #[test]
    fn client_theme_recolours_the_clients_greys_and_the_file_still_wins() {
        let mut t = theme(
            "[colors]
background-base-lowest = \"#ff0000\"
",
        );
        t.tint = crate::theme::tint::Tint::parse("1a2b4c");
        let p = tokens().resolve(&t);
        assert!(p.tinted());
        let mut table = Buf::filled(SHAPE.colors_size, 0);
        table.set_u32(at("chat-background"), 0x313338ff);
        table.set_u32(at("background-base-lower"), 0x2b2d31ff);
        table.set_u32(at("background-base-lowest"), 0x1e1f22ff);
        table.set_u32(at("background-brand"), 0x5865f2ff);
        assert!(p.paint(&mut table) > 0);
        // The base becomes the picked colour, a grey keeps its distance, an accent stays, and
        // the file's own colour is written over the tint.
        assert_eq!(table.u32_at(at("chat-background")), Some(0x1a2b4cff));
        let lower = table.u32_at(at("background-base-lower")).unwrap();
        assert_ne!(lower, 0x2b2d31ff);
        assert!(crate::theme::tint::lightness(lower) < crate::theme::tint::lightness(0x1a2b4cff));
        assert_eq!(table.u32_at(at("background-brand")), Some(0x5865f2ff));
        assert_eq!(table.u32_at(at("background-base-lowest")), Some(0xff0000ff));

        // A client theme whose base is no grey is left as it is.
        let mut odd = Buf::filled(SHAPE.colors_size, 0);
        odd.set_u32(at("chat-background"), 0x5865f2ff);
        odd.set_u32(at("background-base-lower"), 0x2b2d31ff);
        let no_file = Theme {
            tint: t.tint,
            ..Theme::default()
        };
        assert_eq!(tokens().resolve(&no_file).paint(&mut odd), 0);
        assert_eq!(odd.u32_at(at("background-base-lower")), Some(0x2b2d31ff));
        // Without ClientTheme nothing but the file's colours is written.
        assert!(!tokens().resolve(&theme("")).tinted());
    }

    #[test]
    fn surfaces_a_theme_leaves_unset_follow_its_background() {
        let p = tokens().resolve(&theme(
            "[colors]
background-base-low = \"#23161c\"
background-surface-highest = \"#ff0000\"
",
        ));
        let client = |base: u32| {
            let mut table = Buf::filled(SHAPE.colors_size, 0);
            table.set_u32(at("background-base-low"), base);
            table.set_u32(at("background-surface-high"), 0x242429ff);
            table.set_u32(at("background-surface-highest"), 0x2c2d32ff);
            table.set_u32(at("background-brand"), 0x5865f2ff);
            table.set_u32(at("text-default"), 0xdbdee1ff);
            table
        };
        let mut table = client(0x1a1a1eff);
        assert!(p.paint(&mut table) > 0);
        let high = table.u32_at(at("background-surface-high")).unwrap();
        let [r, g, b, a] = high.to_be_bytes();
        // The theme's hue, a little lighter than its background as the client's was.
        assert!(r > g && r > b && a == 0xff, "{high:08x}");
        assert!(tint::lightness(high) > tint::lightness(0x23161cff));
        // The file's own colour wins, and accents and texts stay.
        assert_eq!(
            table.u32_at(at("background-surface-highest")),
            Some(0xff0000ff)
        );
        assert_eq!(table.u32_at(at("background-brand")), Some(0x5865f2ff));
        assert_eq!(table.u32_at(at("text-default")), Some(0xdbdee1ff));

        // A dark theme over the client's light colours derives nothing.
        let mut light = client(0xfbfbfbff);
        p.paint(&mut light);
        assert_eq!(
            light.u32_at(at("background-surface-high")),
            Some(0x242429ff)
        );
    }

    /// The client over real buffers of this test: `Arc`s are `[strong, weak, data..]`, the
    /// installed global is a copy kept here.
    struct Fake {
        global: RefCell<Option<Buf>>,
        syncs: Cell<usize>,
        writes: Cell<usize>,
        installs: Cell<usize>,
    }

    impl Fake {
        fn new() -> Fake {
            Fake {
                global: RefCell::new(None),
                syncs: Cell::new(0),
                writes: Cell::new(0),
                installs: Cell::new(0),
            }
        }

        /// What a value gives back when it is dropped: one count of each `Arc` it holds.
        fn release(&self, raw: &Buf) {
            let mut arcs = Vec::new();
            if raw.word(LAYOUT.theme_ref) == Some(1) {
                arcs.extend(raw.word(LAYOUT.theme_ref + 8));
            }
            for r in [LAYOUT.colors_ref, LAYOUT.pre_filter] {
                if matches!(raw.word(r), Some(1 | 2)) {
                    arcs.extend(raw.word(r + 8));
                }
            }
            for a in arcs {
                // SAFETY: an `Arc` buffer of this test.
                unsafe { *(a as *mut u64) -= 1 };
            }
        }

        fn current(&self) -> Buf {
            self.global.borrow().clone().unwrap()
        }

        /// The client's own `set_global`, after the detour let the value through.
        fn install(&self, value: Buf) {
            if let Some(old) = self.global.borrow_mut().replace(value) {
                self.release(&old);
            }
        }
    }

    impl Client for Fake {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            // SAFETY: the tests only hand out addresses of their own live buffers.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }

        unsafe fn write(&self, addr: usize, bytes: &[u8]) -> bool {
            self.writes.set(self.writes.get() + 1);
            // SAFETY: as `read`.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), addr as *mut u8, bytes.len()) };
            true
        }

        fn strong(&self, arc: usize) -> Option<usize> {
            // SAFETY: as `read`.
            Some(unsafe { *(arc as *const u64) } as usize)
        }

        unsafe fn bump(&self, arc: usize) {
            // SAFETY: as `read`.
            unsafe { *(arc as *mut u64) += 1 };
        }

        unsafe fn set_global(&self, _app: usize, theme: *mut u8) {
            self.installs.set(self.installs.get() + 1);
            // SAFETY: a value of `SHAPE.size` bytes.
            let bytes = unsafe { std::slice::from_raw_parts(theme, SHAPE.size) };
            self.install(Buf::from_bytes(bytes));
        }

        unsafe fn sync(&self, _app: usize) {
            self.syncs.set(self.syncs.get() + 1);
        }

        unsafe fn global(&self, _app: usize) -> usize {
            self.global
                .borrow()
                .as_ref()
                .map_or(0, |g| g.bytes().as_ptr() as usize)
        }
    }

    /// The client's theme: a theme `Arc`, its colours in an `Arc<SemanticColors>` (tag 2), a
    /// pre-filter `Arc<SemanticColors>`, a gradient.
    struct Client0 {
        theme_arc: Box<[u64; 4]>,
        colors_arc: Vec<u64>,
        pre_arc: Vec<u64>,
    }

    fn colours_arc() -> Vec<u64> {
        let mut arc = vec![0u64; 2 + SHAPE.colors_size / 8];
        arc[0] = 1;
        for (i, w) in arc[2..].iter_mut().enumerate() {
            *w = 0x1111_1111_0000_0000 | i as u64;
        }
        arc
    }

    impl Client0 {
        fn new() -> Client0 {
            Client0 {
                theme_arc: Box::new([1, 1, 0, 0]),
                colors_arc: colours_arc(),
                pre_arc: colours_arc(),
            }
        }

        fn value(&self) -> Buf {
            let mut v = Buf::filled(SHAPE.size, 0);
            v.set_word(LAYOUT.theme_ref, 1);
            v.set_word(LAYOUT.theme_ref + 8, self.theme_arc.as_ptr() as u64);
            v.set_word(LAYOUT.colors_ref, 2);
            v.set_word(LAYOUT.colors_ref + 8, self.colors_arc.as_ptr() as u64);
            v.set_word(LAYOUT.pre_filter, 2);
            v.set_word(LAYOUT.pre_filter + 8, self.pre_arc.as_ptr() as u64);
            v.bytes_mut()[LAYOUT.gradient_tag] = 0;
            v
        }

        /// The colour at `at` in the client's own table (`pre`: the pre-filter one).
        fn colour(&self, at: usize, pre: bool) -> u32 {
            let arc = if pre { &self.pre_arc } else { &self.colors_arc };
            let mut t = Buf::filled(SHAPE.colors_size, 0);
            Fake::new().read(arc.as_ptr() as usize + 0x10, t.bytes_mut());
            t.u32_at(at).unwrap()
        }

        /// The strong counts of the colours and pre-filter `Arc`s.
        fn counts(&self) -> (u64, u64) {
            (self.colors_arc[0], self.pre_arc[0])
        }
    }

    /// What the colour at `at` was before anything was painted.
    fn original(at: usize) -> u32 {
        let arc = colours_arc();
        let mut t = Buf::filled(SHAPE.colors_size, 0);
        Fake::new().read(arc.as_ptr() as usize + 0x10, t.bytes_mut());
        t.u32_at(at).unwrap()
    }

    const BRAND: &str = "[colors]\nbackground-brand = \"#ff0000\"\n";

    /// The client installs its theme while the hook is on: its own tables (colours and
    /// pre-filter) are painted in place, each `Arc` counted once more, the value goes in as it came.
    #[test]
    fn the_startup_install_paints_the_clients_tables_in_place() {
        let client = Client0::new();
        let fake = Fake::new();
        let mut engine = Engine::new(SHAPE, tokens().resolve(&theme(BRAND)));
        let incoming = client.value();
        let done = engine.on_set_global(&fake, incoming.bytes().as_ptr() as usize);
        fake.install(incoming.clone());
        assert_eq!(done, Installed::Themed(1));
        assert!(
            !engine.pending(),
            "nothing waits for the UI thread any more"
        );
        let brand = at("background-brand");
        assert_eq!(client.colour(brand, false), 0xff0000ff);
        assert_eq!(client.colour(brand, true), 0xff0000ff);
        let other = at("text-link");
        assert_eq!(
            client.colour(other, false),
            original(other),
            "the rest is the client's"
        );
        assert_eq!(
            client.counts(),
            (2, 2),
            "one reference of the engine's on each table"
        );
        assert_eq!(
            fake.global.borrow().as_ref(),
            Some(&incoming),
            "the value is untouched"
        );
        assert_eq!(engine.tables(), 2);
        // The same value again: nothing more is counted or written.
        let writes = fake.writes.get();
        assert_eq!(
            engine.on_set_global(&fake, incoming.bytes().as_ptr() as usize),
            Installed::Themed(1)
        );
        assert_eq!(client.counts(), (2, 2));
        assert_eq!(fake.writes.get(), writes);
    }

    /// The hook went in after the client installed its theme: the first flush paints the
    /// installed one and syncs; the live reload then switches and gives the colours back.
    #[test]
    fn a_late_hook_paints_the_installed_global_and_the_reload_gives_colours_back() {
        let client = Client0::new();
        let fake = Fake::new();
        fake.install(client.value());
        let mut engine = Engine::new(SHAPE, tokens().resolve(&theme(BRAND)));
        assert!(engine.pending());
        assert!(!engine.has_base());
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Themed(1));
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Idle);
        assert!(engine.has_base());
        let brand = at("background-brand");
        assert_eq!(client.colour(brand, false), 0xff0000ff);
        assert_eq!(fake.syncs.get(), 1);
        assert_eq!(
            fake.installs.get(),
            1,
            "the value goes in again, so the views draw again"
        );
        assert_eq!(fake.current(), client.value(), "the same value");

        engine.set_palette(tokens().resolve(&theme("[colors]\nbackground-brand = \"#0000ff\"\n")));
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Themed(1));
        assert_eq!(client.colour(brand, false), 0x0000ffff);
        assert_eq!(client.colour(brand, true), 0x0000ffff);

        // The theme emptied: the client's own colours come back.
        engine.set_palette(Palette::default());
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Restored);
        assert_eq!(client.colour(brand, false), original(brand));
        assert_eq!(client.colour(brand, true), original(brand));
        assert_eq!(fake.syncs.get(), 3);
        assert_eq!(fake.installs.get(), 3);
        engine.set_palette(Palette::default());
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Unchanged);
        assert_eq!(
            client.counts(),
            (2, 2),
            "counted once, whatever the flushes"
        );
    }

    /// ClientTheme alone, with no colour of a theme file's, waits for the first flush too: the
    /// hook goes in after the client installed its theme.
    #[test]
    fn client_theme_without_a_theme_file_is_painted_at_the_start() {
        let mut client = Client0::new();
        let mut table = Buf::filled(SHAPE.colors_size, 0);
        table.set_u32(at("chat-background"), 0x313338ff);
        for (i, word) in client.colors_arc[2..].iter_mut().enumerate() {
            *word = table.word(i * 8).unwrap();
        }
        let fake = Fake::new();
        fake.install(client.value());
        let only = Theme {
            tint: crate::theme::tint::Tint::parse("1a2b4c"),
            ..Theme::default()
        };
        let mut engine = Engine::new(SHAPE, tokens().resolve(&only));
        assert!(engine.pending());
        assert!(matches!(
            unsafe { engine.flush(&fake, 1) },
            Flushed::Themed(_)
        ));
        assert_eq!(client.colour(at("chat-background"), false), 0x1a2b4cff);
    }

    /// A theme picked when none was set at start is painted by the flush, not only once the
    /// client installs a theme of its own.
    #[test]
    fn a_theme_picked_later_is_painted_at_the_next_flush() {
        let client = Client0::new();
        let fake = Fake::new();
        let mut engine = Engine::new(SHAPE, Palette::default());
        assert!(!engine.pending());
        let incoming = client.value();
        assert_eq!(
            engine.on_set_global(&fake, incoming.bytes().as_ptr() as usize),
            Installed::Passed
        );
        fake.install(incoming);
        assert_eq!(fake.writes.get(), 0, "nothing written without a theme");
        engine.set_palette(tokens().resolve(&theme(BRAND)));
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Themed(1));
        assert_eq!(client.colour(at("background-brand"), false), 0xff0000ff);
    }

    /// The client switches to another theme of its own: its new tables are painted too, the old
    /// ones stay painted (copies may still use them).
    #[test]
    fn a_new_client_theme_is_painted_and_the_old_tables_stay_painted() {
        let first = Client0::new();
        let second = Client0::new();
        let fake = Fake::new();
        let mut engine = Engine::new(SHAPE, tokens().resolve(&theme(BRAND)));
        let brand = at("background-brand");
        engine.on_set_global(&fake, first.value().bytes().as_ptr() as usize);
        let value = second.value();
        assert_eq!(
            engine.on_set_global(&fake, value.bytes().as_ptr() as usize),
            Installed::Themed(1)
        );
        assert_eq!(engine.tables(), 4);
        assert_eq!(first.colour(brand, false), 0xff0000ff);
        assert_eq!(second.colour(brand, false), 0xff0000ff);
        engine.set_palette(Palette::default());
        fake.install(value);
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Restored);
        assert_eq!(first.colour(brand, false), original(brand));
        assert_eq!(second.colour(brand, false), original(brand));
    }

    /// A client that makes a new table for each theme (Nitro colour themes, one after another)
    /// keeps being painted: the tables it dropped make room.
    #[test]
    fn tables_the_client_dropped_make_room_for_new_ones() {
        let clients: Vec<Client0> = (0..MAX_TABLES).map(|_| Client0::new()).collect();
        let fake = Fake::new();
        let mut engine = Engine::new(SHAPE, tokens().resolve(&theme(BRAND)));
        for (n, client) in clients.iter().enumerate() {
            let value = client.value();
            assert_eq!(
                engine.on_set_global(&fake, value.bytes().as_ptr() as usize),
                Installed::Themed(1),
                "theme {n}"
            );
            // The client's own counts of the value it replaces are given back.
            fake.install(value);
            assert_eq!(client.colour(at("background-brand"), false), 0xff0000ff);
        }
        assert!(engine.tables() <= MAX_TABLES);
    }

    /// A value of a shape the hook does not know is left alone, and nothing is written.
    #[test]
    fn an_unknown_tag_is_left_alone() {
        let client = Client0::new();
        let fake = Fake::new();
        let mut engine = Engine::new(SHAPE, tokens().resolve(&theme(BRAND)));
        let mut odd = client.value();
        odd.set_word(LAYOUT.colors_ref, 7);
        let done = engine.on_set_global(&fake, odd.bytes().as_ptr() as usize);
        assert!(matches!(done, Installed::Unknown(_)), "{done:?}");
        assert_eq!(fake.writes.get(), 0);
        assert_eq!(client.counts(), (1, 1));
        fake.install(odd);
        assert!(matches!(
            unsafe { engine.flush(&fake, 1) },
            Flushed::Refused(_)
        ));
    }

    /// A plain reference (tag 0) with no pre-filter is painted where it points, with no count.
    #[test]
    fn a_plain_table_without_pre_filter_is_painted_where_it_is() {
        let client = Client0::new();
        let fake = Fake::new();
        let mut table = colours_arc();
        let mut value = client.value();
        value.set_word(LAYOUT.colors_ref, 0);
        value.set_word(LAYOUT.colors_ref + 8, table.as_mut_ptr() as u64 + 0x10);
        value.set_word(LAYOUT.pre_filter, u64::MAX);
        let mut engine = Engine::new(SHAPE, tokens().resolve(&theme(BRAND)));
        assert_eq!(
            engine.on_set_global(&fake, value.bytes().as_ptr() as usize),
            Installed::Themed(1)
        );
        assert_eq!(engine.tables(), 1);
        assert_eq!(table[0], 1, "no Arc behind a plain reference");
        let mut t = Buf::filled(SHAPE.colors_size, 0);
        fake.read(table.as_ptr() as usize + 0x10, t.bytes_mut());
        assert_eq!(t.u32_at(at("background-brand")), Some(0xff0000ff));
    }

    /// The read-back tells a painted table from one the engine has not seen, with the probe.
    #[test]
    fn the_read_back_tells_a_nitro_colour_theme_from_none() {
        use crate::ui::theme_hint::colour_theme_on;
        let fake = Fake::new();
        let client = Client0::new();
        let engine = Engine::new(SHAPE, Palette::default());
        let tag_of = |gradient: u8| {
            let mut v = client.value();
            v.bytes_mut()[LAYOUT.gradient_tag] = gradient;
            fake.install(v);
            engine
                .read_back(&fake, unsafe { fake.global(1) }, None)
                .gradient()
        };
        // A gradient variant: the client's colour theme is on. The layout's `None`: it is not.
        let on = tag_of(0).unwrap();
        assert!(colour_theme_on(on, engine.gradient_none()));
        let off = tag_of(LAYOUT.gradient_none).unwrap();
        assert!(!colour_theme_on(off, engine.gradient_none()));
        assert_eq!(
            ReadBack::Unreadable("x".into()).gradient(),
            None,
            "an unread global says nothing"
        );
    }

    #[test]
    fn the_read_back_tells_a_painted_table_from_another() {
        let client = Client0::new();
        let other = Client0::new();
        let fake = Fake::new();
        fake.install(client.value());
        let probe = Some(at(PROBE));
        let mut engine = Engine::new(
            SHAPE,
            tokens().resolve(&theme("[colors]\nbackground-base-low = \"#ff00ff\"\n")),
        );
        let before = engine.read_back(&fake, unsafe { fake.global(1) }, probe);
        assert!(
            matches!(before, ReadBack::Read { ours: false, .. }),
            "{before:?}"
        );
        assert_eq!(unsafe { engine.flush(&fake, 1) }, Flushed::Themed(1));
        let read = engine.read_back(&fake, unsafe { fake.global(1) }, probe);
        assert!(
            matches!(
                read,
                ReadBack::Read {
                    ours: true,
                    tag: 2,
                    probe: Some(0xff00ffff),
                    ..
                }
            ),
            "{read:?}"
        );
        assert_eq!(engine.palette().value_at(at(PROBE)), Some(0xff00ffff));
        assert!(
            read.line(Some(0xff00ffff))
                .starts_with("painted colours (tag 2)")
        );
        assert!(
            read.line(None)
                .contains("theme reference tag 1, its background-base-low #"),
            "{}",
            read.line(None)
        );
        let fresh = other.value();
        let unseen = engine.read_back(&fake, fresh.bytes().as_ptr() as usize, probe);
        assert!(
            matches!(unseen, ReadBack::Read { ours: false, .. }),
            "{unseen:?}"
        );
    }

    /// The theme targets resolve, and their shape passes [`Shape::check`], on real builds. Runs
    /// only when `PHOECORD_PHOENIX_EXE` names local `Discord.exe` files (separated like `PATH`):
    /// client binaries never go into the repository.
    #[test]
    fn the_theme_targets_resolve_on_the_given_builds() {
        let Some(paths) = std::env::var_os("PHOECORD_PHOENIX_EXE") else {
            eprintln!("PHOECORD_PHOENIX_EXE is not set: nothing to check");
            return;
        };
        for path in std::env::split_paths(&paths) {
            let name = path.display().to_string();
            let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            let pe = crate::pe::Pe::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
            let targets = crate::structural::locate(&pe, pe.image_base as usize, None)
                .unwrap_or_else(|| panic!("{name}: no function table"));
            let found = targets
                .mana_theme
                .unwrap_or_else(|e| panic!("{name}: mana theme: {e}"));
            assert_eq!(Shape::of(&found).check(), Ok(()), "{name}");
            let functions = [
                found.set_global,
                found.global,
                found.sync_theme,
                found.sync_pool,
                found.drop_in_place,
                found.get_mut,
            ];
            assert!(
                functions.iter().all(|&rva| rva != 0 && rva < 0x2000_0000),
                "{name}: {found:x?}"
            );
            let overlay = targets
                .overlay_render
                .unwrap_or_else(|e| panic!("{name}: overlay render: {e}"));
            assert!((3..=6).contains(&overlay.args), "{name}: {overlay:x?}");
        }
    }
}
