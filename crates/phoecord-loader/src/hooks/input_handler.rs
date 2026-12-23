//! The composer's draft, read from the client's memory with no call into the client (task P.29).
//!
//! The draft is the text of the composer editor's `RichTextState` entity: the client's own
//! `RichTextState::text_for_range` reads it as `[state+0x38]` (pointer) and `[state+0x40]` (byte
//! length) (Stable 2.0.101321, ledger 2026-12-12). Calling the editor's `InputHandler` to get it
//! crashed the client (the call leases the entity, and a lease of an entity already being
//! updated, or dropped, panics, and a panic aborts this client), so nothing here calls client
//! code: every step is a read through [`Memory`], which refuses an unreadable address instead
//! of faulting. A read that does not check out is skipped, never trusted.
//!
//! How the editor is found and read:
//!
//! 1. **The entity map, read as the client indexes it** ([`entity_slot`]): `App+0x28` is the map,
//!    its slots at `[map+0x8]` (count `[map+0x10]`), 24 bytes each: a tag byte (0 = holds its
//!    state), the version (the id's low half) at +4, the state's `Box<dyn Any>` at +8/+0x10. The
//!    slot index is the id's high half. A leased slot (tag 1, same version) is skipped.
//! 2. **The type, from bytes** ([`type_id_of`]): each `Any` vtable's `type_id` (vtable+0x18) is
//!    `mov rax,rcx; movups xmm0,[rip+X]; movups [rcx],xmm0; ret`; for `RichTextState` the
//!    16-byte id at `X` is followed by the type's name ([`RICH_TEXT_STATE`]). Only a state whose
//!    vtable's `type_id` loads that id is read as a `RichTextState`.
//! 3. **Which editor** ([`DraftReader`]): the window's input handler (a `(data, vtable)` pair
//!    in the window state, found by a read-only walk from the window, [`locate`]) holds the
//!    edited `Entity<RichTextState>` at its data's start (id, the entity map's `Weak`, the type
//!    id). That entity is taken as the composer's editor only when the composer view's render
//!    reaches the same entity reference ([`reaches`]), so a context menu's or a search field's
//!    editor is never counted. Once known, the editor is read by its id every round, with or
//!    without the handler; it is dropped when its entity is gone, and replaced when the handler
//!    holds another editor a composer view reaches.
//! 4. **The text** ([`rich_text`]): a heap pointer, a length of at most [`DRAFT_MAX`] bytes, the
//!    bytes readable and valid UTF-8.
//!
//! `PHOECORD_DRAFT_READER=off` turns the reader (and the counter) off; `=any` counts whichever
//! `RichTextState` has the input handler, without the composer check (for a live diagnosis).

use crate::hooks::abi::Memory;
use crate::hooks::guard::LogFn;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::time::{Duration, Instant};

/// The kill switch and mode: `off`, `any`, or unset (the composer's editor only).
pub const VAR: &str = "PHOECORD_DRAFT_READER";

/// The type name the client passes for the editor's state, which follows its type id in the
/// image (2.0.101321: id at image+0x14e3b590, name at image+0x14e3b5a0).
pub const RICH_TEXT_STATE: &[u8] = b"mana_gpui::components::rich_text::state::RichTextState";

/// The longest draft read, in bytes: 4000 characters of up to four bytes.
pub const DRAFT_MAX: usize = 4000 * 4;

/// `App`'s entity map (`lea rax,[app+0x28]` before every `EntityMap::get`).
const APP_ENTITIES: usize = 0x28;
/// In the map: the slots' pointer and count.
const MAP_SLOTS: usize = 0x8;
const MAP_LEN: usize = 0x10;
/// One slot: tag byte, version at +4, the state's data and vtable.
const SLOT_SIZE: usize = 24;
const SLOT_VERSION: usize = 4;
const SLOT_DATA: usize = 8;
const SLOT_VTABLE: usize = 0x10;
/// More slots than any app has: a count past it is not a map.
const MAX_SLOTS: usize = 1 << 22;

/// `Any::type_id` in a vtable.
const ANY_TYPE_ID: usize = 0x18;
/// `mov rax,rcx; movups xmm0,[rip+disp32]; movups [rcx],xmm0; ret`; `None` is the displacement.
const TYPE_ID_FN: [Option<u8>; 14] = [
    Some(0x48),
    Some(0x89),
    Some(0xc8),
    Some(0x0f),
    Some(0x10),
    Some(0x05),
    None,
    None,
    None,
    None,
    Some(0x0f),
    Some(0x11),
    Some(0x01),
    Some(0xc3),
];
/// Where the displacement is, and the end of the `movups` load it is relative to.
const TYPE_ID_DISP: usize = 6;
const TYPE_ID_RIP: usize = 10;

/// An `Entity` reference: id, the entity map's `Weak`, the 16-byte type id.
const ENTITY_MAP: usize = 8;
const ENTITY_TYPE: usize = 0x10;
const ENTITY_LEN: usize = 0x20;

/// In a `RichTextState`: its text, as `text_for_range` reads it.
const RICH_TEXT: usize = 0x38;
const RICH_LEN: usize = 0x40;

/// From a `PlatformInputHandler`'s first word (the app's cell) to its `Box<dyn InputHandler>`.
const HANDLER_PAIR: usize = 0x90;
/// Bytes read of the window, of a block one hop from it, then two.
const WINDOW_SCAN: usize = 0x3000;
const STATE_SCAN: usize = 0x1000;
const BLOCK_SCAN: usize = 0x400;
/// How many blocks the search for the handler reads at most.
const READS: usize = 40_000;
/// How long one round of the search may take on the UI thread; the next round goes on from there.
/// Tests count the rounds, so a busy PC must not split one there.
const SEARCH_BUDGET: Duration = Duration::from_millis(if cfg!(test) { 60_000 } else { 2 });
/// How long the search may take at once when somebody waits for the draft ([`DraftReader::hurry`]).
const HURRY_BUDGET: Duration = Duration::from_millis(if cfg!(test) { 60_000 } else { 60 });
/// How often the handler is looked for while no editor is known, and after many misses.
const SEARCH_EVERY: Duration = Duration::from_secs(1);
const SLOW_EVERY: Duration = Duration::from_secs(5);
/// The slow pace while a composer is on the screen: a draft typed there is asked for soon.
const SHOWN_EVERY: Duration = Duration::from_secs(2);
/// A composer drawn this long ago still counts as on the screen.
const SHOWN_FOR: Duration = Duration::from_secs(5);
const SLOW_AFTER: u32 = 30;

/// The walk from the composer view: bytes of the view and of each entity state, of a block
/// behind a plain pointer, how deep, and how many reads.
const VIEW_SCAN: usize = 0x1000;
const WALK_STATE_SCAN: usize = 0x1000;
const WALK_BLOCK_SCAN: usize = 0x200;
const WALK_DEPTH: usize = 4;
/// Plain pointers (not entity references) are followed this many levels from the view.
const WALK_POINTER_DEPTH: usize = 2;
const WALK_READS: usize = 6000;

/// How many lines of one kind are logged.
const LOG_LINES: u32 = 40;

fn pointer_like(word: usize) -> bool {
    word > 0x1_0000 && word < 0x8000_0000_0000 && word.is_multiple_of(8)
}

fn word_at(bytes: &[u8], at: usize) -> usize {
    bytes
        .get(at..at + 8)
        .map_or(0, |b| usize::from_le_bytes(b.try_into().unwrap()))
}

/// What the entity map holds for an id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// The state is in its slot: its `Box<dyn Any>`.
    Live { state: usize, vtable: usize },
    /// The slot is the entity's but its state is out (the entity is being updated).
    Busy,
    /// No such entity now (dropped, the slot reused, or the map not readable).
    Gone,
}

/// The entity `id` in `app`'s entity map, read as the client's `EntityMap::get` indexes it.
pub fn entity_slot(mem: &dyn Memory, app: usize, id: usize) -> Slot {
    let map = app.wrapping_add(APP_ENTITIES);
    let (Some(slots), Some(len)) = (mem.word(map + MAP_SLOTS), mem.word(map + MAP_LEN)) else {
        return Slot::Gone;
    };
    let index = id >> 32;
    if id == 0 || !pointer_like(slots) || len > MAX_SLOTS || index >= len {
        return Slot::Gone;
    }
    let mut slot = [0u8; SLOT_SIZE];
    if !mem.read(slots + index * SLOT_SIZE, &mut slot) {
        return Slot::Gone;
    }
    let version = u32::from_le_bytes(slot[SLOT_VERSION..SLOT_VERSION + 4].try_into().unwrap());
    if version != id as u32 {
        return Slot::Gone;
    }
    if slot[0] != 0 {
        return Slot::Busy;
    }
    let (state, vtable) = (word_at(&slot, SLOT_DATA), word_at(&slot, SLOT_VTABLE));
    if !pointer_like(state) || vtable == 0 {
        return Slot::Gone;
    }
    Slot::Live { state, vtable }
}

/// The ids of the entities in `app` whose state is of the type `kind` and in its slot (one that is
/// being updated is left out). Reads only.
pub fn entities_of(
    mem: &dyn Memory,
    image: &Range<usize>,
    app: usize,
    kind: &[u8; 16],
) -> Vec<usize> {
    let map = app.wrapping_add(APP_ENTITIES);
    let (Some(slots), Some(len)) = (mem.word(map + MAP_SLOTS), mem.word(map + MAP_LEN)) else {
        return Vec::new();
    };
    if !pointer_like(slots) || len > MAX_SLOTS {
        return Vec::new();
    }
    // Few types, many entities.
    let mut known = std::collections::HashMap::new();
    let mut found = Vec::new();
    for index in 0..len {
        let mut slot = [0u8; SLOT_SIZE];
        if !mem.read(slots + index * SLOT_SIZE, &mut slot) || slot[0] != 0 {
            continue;
        }
        let vtable = word_at(&slot, SLOT_VTABLE);
        let same = *known
            .entry(vtable)
            .or_insert_with(|| type_id_of(mem, image, vtable).is_some_and(|(_, id)| id == *kind));
        let version = u32::from_le_bytes(slot[SLOT_VERSION..SLOT_VERSION + 4].try_into().unwrap());
        let id = index << 32 | version as usize;
        if same && matches!(entity_slot(mem, app, id), Slot::Live { .. }) {
            found.push(id);
        }
    }
    found
}

/// The 16-byte type id an `Any` vtable's `type_id` returns, and where it is loaded from, read
/// from the function's bytes (it must be the [`TYPE_ID_FN`] shape, all of it in the image).
pub fn type_id_of(
    mem: &dyn Memory,
    image: &Range<usize>,
    vtable: usize,
) -> Option<(usize, [u8; 16])> {
    if !image.contains(&vtable) {
        return None;
    }
    let f = mem
        .word(vtable + ANY_TYPE_ID)
        .filter(|f| image.contains(f))?;
    let mut code = [0u8; TYPE_ID_FN.len()];
    if !mem.read(f, &mut code) {
        return None;
    }
    let shaped = code
        .iter()
        .zip(TYPE_ID_FN)
        .all(|(b, want)| want.is_none_or(|w| *b == w));
    if !shaped {
        return None;
    }
    let disp = i32::from_le_bytes(code[TYPE_ID_DISP..TYPE_ID_DISP + 4].try_into().unwrap());
    let at = (f + TYPE_ID_RIP).checked_add_signed(disp as isize)?;
    if !image.contains(&at) {
        return None;
    }
    let mut id = [0u8; 16];
    mem.read(at, &mut id).then_some((at, id))
}

/// Whether the type id at `at` is `RichTextState`'s: its name follows it.
fn names_rich_text_state(mem: &dyn Memory, at: usize) -> bool {
    let mut name = [0u8; RICH_TEXT_STATE.len()];
    mem.read(at + 16, &mut name) && name == RICH_TEXT_STATE
}

/// Whether an `Any` vtable is `RichTextState`'s: its `type_id` loads an id followed by the type's
/// name. Reads only.
pub fn is_rich_text_state(mem: &dyn Memory, image: &Range<usize>, vtable: usize) -> bool {
    type_id_of(mem, image, vtable).is_some_and(|(at, _)| names_rich_text_state(mem, at))
}

/// Why a state's text was not taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BadText {
    Unreadable,
    TooLong(usize),
    BadPointer(usize),
    NotUtf8,
}

/// The text of a `RichTextState` at `state`: the pointer and length `text_for_range` reads,
/// checked (length at most [`DRAFT_MAX`], a heap pointer, readable, UTF-8).
pub fn rich_text(mem: &dyn Memory, state: usize) -> Result<String, BadText> {
    let (Some(ptr), Some(len)) = (mem.word(state + RICH_TEXT), mem.word(state + RICH_LEN)) else {
        return Err(BadText::Unreadable);
    };
    if len > DRAFT_MAX {
        return Err(BadText::TooLong(len));
    }
    if len == 0 {
        return Ok(String::new());
    }
    if !(0x1_0000..0x8000_0000_0000).contains(&ptr) {
        return Err(BadText::BadPointer(ptr));
    }
    let mut bytes = vec![0u8; len];
    if !mem.read(ptr, &mut bytes) {
        return Err(BadText::Unreadable);
    }
    String::from_utf8(bytes).map_err(|_| BadText::NotUtf8)
}

/// An `Entity` reference read from memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntityRef {
    pub id: usize,
    /// The entity map's `Weak`, shared by every entity of the app.
    pub map: usize,
    pub ty: [u8; 16],
}

impl EntityRef {
    fn read(mem: &dyn Memory, at: usize) -> Option<EntityRef> {
        let mut b = [0u8; ENTITY_LEN];
        mem.read(at, &mut b).then(|| EntityRef {
            id: word_at(&b, 0),
            map: word_at(&b, ENTITY_MAP),
            ty: b[ENTITY_TYPE..ENTITY_LEN].try_into().unwrap(),
        })
    }
}

/// What a walk from the composer view found.
#[derive(Debug, PartialEq, Eq)]
pub enum Reach {
    /// The entity reference, at the offsets from the view (`e` for an entity hop, `p` for a
    /// pointer).
    Found(String),
    /// Not within reach: how many blocks were read.
    NotFound(usize),
}

/// Whether the memory reachable from `view` holds a reference to entity `id` of map `map`:
/// the view and the states of the entities it refers to ([`WALK_DEPTH`] entity hops, their
/// states found in the entity map) first, then blocks behind plain heap pointers (two hops from
/// the view, one from an entity's state), which is how a view keeps children in `Rc`s and
/// `Vec`s. Reads only, at most [`WALK_READS`] blocks.
pub fn reaches(
    mem: &dyn Memory,
    image: &Range<usize>,
    app: usize,
    view: usize,
    (id, map): (usize, usize),
) -> Reach {
    struct Block {
        base: usize,
        /// Entity hops, and plain pointer hops since the last entity.
        depth: usize,
        pointers: usize,
        scan: usize,
        path: String,
    }
    let mut states = VecDeque::from([Block {
        base: view,
        depth: 0,
        pointers: 0,
        scan: VIEW_SCAN,
        path: String::new(),
    }]);
    let mut blocks: VecDeque<Block> = VecDeque::new();
    let mut seen = HashSet::from([view]);
    let mut entities = HashSet::new();
    let mut reads = 0usize;
    let mut buf = vec![0u8; VIEW_SCAN.max(WALK_STATE_SCAN)];
    while let Some(b) = states.pop_front().or_else(|| blocks.pop_front()) {
        if reads >= WALK_READS {
            break;
        }
        reads += 1;
        // A block near the end of its mapping: read a smaller piece of it.
        let Some(n) = [b.scan, WALK_BLOCK_SCAN]
            .into_iter()
            .find(|n| mem.read(b.base, &mut buf[..*n]))
        else {
            continue;
        };
        let bytes = &buf[..n];
        let pointer_hops = if b.depth == 0 { WALK_POINTER_DEPTH } else { 1 };
        for off in (0..n.saturating_sub(15)).step_by(8) {
            let (w, next) = (word_at(bytes, off), word_at(bytes, off + 8));
            if next == map && w != 0 {
                if w == id {
                    return Reach::Found(format!("{} +{off:#x}", b.path));
                }
                if b.depth < WALK_DEPTH
                    && entities.insert(w)
                    && let Slot::Live { state, .. } = entity_slot(mem, app, w)
                    && seen.insert(state)
                {
                    states.push_back(Block {
                        base: state,
                        depth: b.depth + 1,
                        pointers: 0,
                        scan: WALK_STATE_SCAN,
                        path: format!("{} +{off:#x}e", b.path),
                    });
                }
            } else if b.pointers < pointer_hops
                && pointer_like(w)
                && !image.contains(&w)
                && seen.insert(w)
            {
                blocks.push_back(Block {
                    base: w,
                    depth: b.depth,
                    pointers: b.pointers + 1,
                    scan: WALK_BLOCK_SCAN,
                    path: format!("{} +{off:#x}p", b.path),
                });
            }
        }
    }
    Reach::NotFound(reads)
}

/// How many entities a path of [`reaches`] goes through.
fn entity_hops(path: &str) -> usize {
    path.split(' ').filter(|part| part.ends_with('e')).count()
}

/// Whether `cell` is the `Weak<AppCell>` a `PlatformInputHandler` of this app holds in its first
/// word: a heap pointer a little below the `&mut App` the client's code derives from it (the
/// wrapper at image+0x9de5d00 passes `cell + 0x80` on as the app).
fn is_app_cell(cell: usize, app: usize) -> bool {
    pointer_like(cell) && app > cell && app - cell < 0x1000
}

/// A vtable of a trait object: a drop function (or none), a size, a power-of-two alignment,
/// then method pointers into the image.
fn vtable_like(mem: &dyn Memory, image: &Range<usize>, vt: usize) -> bool {
    if !image.contains(&vt) || !vt.is_multiple_of(8) {
        return false;
    }
    let w = |i: usize| mem.word(vt + 8 * i);
    let (Some(drop), Some(size), Some(align)) = (w(0), w(1), w(2)) else {
        return false;
    };
    (drop == 0 || image.contains(&drop))
        && (8..0x400).contains(&size)
        && matches!(align, 8 | 16)
        && (0..6).all(|i| w(3 + i).is_some_and(|f| image.contains(&f)))
}

/// The search for every place, reachable from the window within two hops, that holds a
/// `PlatformInputHandler`'s `Box<dyn InputHandler>`: the client's `handle_ime_composition`
/// (image+0xd411410) and the wrapper it calls (image+0x9de5d00) read the app's cell in the first
/// word and the `(data, vtable)` pair at `+0x90`, kept in the window's state at `+0x220`.
/// Reads only, a slice at a time ([`Locate::go_on`]): the window may be closed between two, and
/// every address is read through [`Memory`] and every find checked again before it is used.
struct Locate {
    window: usize,
    app: usize,
    queue: VecDeque<(usize, usize)>,
    seen: HashSet<usize>,
    found: Vec<usize>,
    reads: usize,
    buf: Vec<u8>,
}

impl Locate {
    fn new(window: usize, app: usize) -> Locate {
        Locate {
            window,
            app,
            queue: VecDeque::from([(window, 0)]),
            seen: HashSet::from([window]),
            found: Vec::new(),
            reads: 0,
            buf: vec![0; WINDOW_SCAN],
        }
    }

    /// Reads blocks for about `budget`, at least one; whether the search is over.
    fn go_on(&mut self, mem: &dyn Memory, image: &Range<usize>, budget: Duration) -> bool {
        let started = Instant::now();
        while self.reads < READS
            && let Some((base, depth)) = self.queue.pop_front()
        {
            self.block(mem, image, base, depth);
            if started.elapsed() >= budget {
                break;
            }
        }
        self.reads >= READS || self.queue.is_empty()
    }

    fn block(&mut self, mem: &dyn Memory, image: &Range<usize>, base: usize, depth: usize) {
        let n = [WINDOW_SCAN, STATE_SCAN, BLOCK_SCAN][depth];
        if !mem.read(base, &mut self.buf[..n]) {
            return;
        }
        self.reads += 1;
        let word = |i: usize| word_at(&self.buf, i);
        for off in (HANDLER_PAIR..n - 8).step_by(8) {
            let (d, vt) = (word(off), word(off + 8));
            if pointer_like(d)
                && !image.contains(&d)
                && image.contains(&vt)
                && is_app_cell(word(off - HANDLER_PAIR), self.app)
                && !self.found.contains(&(base + off))
                && vtable_like(mem, image, vt)
            {
                self.found.push(base + off);
            }
        }
        if depth + 1 < 3 {
            for off in (0..n).step_by(8) {
                let w = word(off);
                if pointer_like(w) && !image.contains(&w) && self.seen.insert(w) {
                    self.queue.push_back((w, depth + 1));
                }
            }
        }
    }
}

/// What the kill switch asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The composer's editor only (the default).
    Composer,
    /// Any `RichTextState` with the input handler (diagnosis).
    AnyEditor,
}

impl Mode {
    /// The mode [`VAR`] names; `None` when it switches the reader off.
    pub fn from_env() -> Option<Mode> {
        Self::from_value(std::env::var(VAR).ok().as_deref())
    }

    pub fn from_value(value: Option<&str>) -> Option<Mode> {
        match value.map(str::trim) {
            Some("off" | "0" | "false" | "no") => None,
            Some("any") => Some(Mode::AnyEditor),
            _ => Some(Mode::Composer),
        }
    }
}

/// What one fetch gives the counter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Draft {
    /// The editor's text now.
    Text(String),
    /// Nothing new this round (the editor is being updated, or its text did not check out):
    /// keep what is shown.
    Keep,
    /// No editor known: show nothing.
    Nothing,
}

/// The editor of the composer, once known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Editor {
    id: usize,
    map: usize,
}

/// The reader: [`DraftReader::prepare`] in the composer's render (where the view is valid),
/// [`DraftReader::fetch`] after frames. Both read memory only.
pub struct DraftReader {
    mode: Mode,
    image: Range<usize>,
    /// `RichTextState`'s type id, once a vtable's `type_id` loaded it with the name after it.
    rich: Option<[u8; 16]>,
    /// Vtables already judged: whether they are `RichTextState`'s.
    vtables: HashMap<usize, bool>,
    editor: Option<Editor>,
    /// An editor the handler holds that the composer has not been checked to reach yet.
    pending: Option<Editor>,
    /// What the walk from a composer view (the view, the editor's id) found: whether it reaches
    /// that editor. An editor any composer view reaches is the composer's.
    verdicts: HashMap<(usize, usize), bool>,
    /// Where the handler pair was found, read first on every round.
    home: Option<usize>,
    searched: Option<Instant>,
    /// The search under way.
    search: Option<Locate>,
    /// The composer view an editor was last found from, that editor and its [`entity_hops`].
    near: Option<(usize, usize, usize)>,
    /// The composer view drawn last, and when.
    shown: Option<(usize, Instant)>,
    /// The next round's search is done whole, at once.
    hurry: bool,
    tries: u32,
    logged: HashSet<String>,
    lines: HashMap<&'static str, u32>,
}

impl DraftReader {
    /// A reader for the running exe's image, as [`VAR`] asks; `None` when it is switched off or
    /// there is no image.
    pub fn from_env() -> Option<Self> {
        Some(Self::new(Mode::from_env()?, image_range()?))
    }

    pub fn new(mode: Mode, image: Range<usize>) -> Self {
        DraftReader {
            mode,
            image,
            rich: None,
            vtables: HashMap::new(),
            editor: None,
            pending: None,
            verdicts: HashMap::new(),
            home: None,
            searched: None,
            search: None,
            near: None,
            shown: None,
            hurry: false,
            tries: 0,
            logged: HashSet::new(),
            lines: HashMap::new(),
        }
    }

    /// For the log: the editor and where its handler was found.
    pub fn describe(&self) -> String {
        match (self.editor, self.pending) {
            (Some(e), _) => format!(
                "editor entity {:#x}, handler pair at {:#x}",
                e.id,
                self.home.unwrap_or(0)
            ),
            (None, Some(p)) => format!("editor entity {:#x}, not known as the composer's", p.id),
            (None, None) => format!("no editor yet, {} tries", self.tries),
        }
    }

    fn once(&mut self, log: &LogFn, line: String) {
        if self.logged.insert(line.clone()) {
            log(&format!("draft reader: {line}"));
        }
    }

    /// A line of a kind that repeats, at most [`LOG_LINES`] of it.
    fn some(&mut self, log: &LogFn, kind: &'static str, line: String) {
        let n = self.lines.entry(kind).or_insert(0);
        *n += 1;
        if *n <= LOG_LINES {
            log(&format!("draft reader: {line}"));
        }
    }

    /// Whether the state's vtable is `RichTextState`'s.
    fn is_rich(&mut self, mem: &dyn Memory, vtable: usize) -> bool {
        if let Some(known) = self.vtables.get(&vtable) {
            return *known;
        }
        let rich = match type_id_of(mem, &self.image, vtable) {
            Some((_, id)) if self.rich == Some(id) => true,
            Some((at, id)) if self.rich.is_none() && names_rich_text_state(mem, at) => {
                self.rich = Some(id);
                true
            }
            _ => false,
        };
        if self.vtables.len() < 4096 {
            self.vtables.insert(vtable, rich);
        }
        rich
    }

    /// The `RichTextState` entity the handler pair at `loc` edits, when every check passes: the
    /// pair is a `PlatformInputHandler` of this app, its data starts with an entity reference
    /// whose state is in the map now and whose vtable's type id is `RichTextState`'s and equals
    /// the reference's own.
    fn editor_at(&mut self, mem: &dyn Memory, app: usize, loc: usize) -> Option<Editor> {
        let cell = mem.word(loc.checked_sub(HANDLER_PAIR)?)?;
        let (data, vt) = (mem.word(loc)?, mem.word(loc + 8)?);
        if !is_app_cell(cell, app) || !pointer_like(data) || self.image.contains(&data) {
            return None;
        }
        if !self.image.contains(&vt) {
            return None;
        }
        let r = EntityRef::read(mem, data)?;
        if !pointer_like(r.map) {
            return None;
        }
        let Slot::Live { vtable, .. } = entity_slot(mem, app, r.id) else {
            return None;
        };
        (self.is_rich(mem, vtable) && self.rich == Some(r.ty)).then_some(Editor {
            id: r.id,
            map: r.map,
        })
    }

    /// Whether a composer view was seen to reach the editor `id`.
    fn composers(&self, id: usize) -> bool {
        self.verdicts.iter().any(|((_, i), yes)| *i == id && *yes)
    }

    /// Takes `found` as the editor, or holds it for the composer's check.
    fn consider(&mut self, found: Editor, log: &LogFn) {
        if self.editor == Some(found) {
            return;
        }
        if self.mode == Mode::AnyEditor || self.composers(found.id) {
            self.editor = Some(found);
            self.pending = None;
            self.tries = 0;
            self.once(log, format!("editor: entity {:#x}", found.id));
        } else {
            self.pending = Some(found);
        }
    }

    /// In the composer's render: checks whether this composer view reaches the editor the
    /// handler holds, by reading memory from the view (once for each view and editor). An editor
    /// known is kept when another composer view is drawn (a thread's composer beside the
    /// channel's): it is dropped only when its entity is gone, or replaced when the handler
    /// holds another editor a composer reaches.
    pub fn prepare(&mut self, mem: &dyn Memory, view: usize, app: usize, log: &LogFn) {
        if view == 0 {
            return;
        }
        // A composer that was not on the screen a moment ago (a channel opened, somebody back at
        // the keyboard): the handler is looked for at the full pace again.
        if !self
            .shown
            .is_some_and(|(v, t)| v == view && t.elapsed() < SHOWN_FOR)
        {
            self.tries = 0;
        }
        self.shown = Some((view, Instant::now()));
        self.check(mem, view, app, log);
    }

    /// The check of [`Self::prepare`], which must not wait for the composer's next draw: typing
    /// draws only the editor. `view` is a composer's state, alive now. Whether the composer's editor is known by it.
    pub fn check(&mut self, mem: &dyn Memory, view: usize, app: usize, log: &LogFn) -> bool {
        if view == 0 || app == 0 || self.mode == Mode::AnyEditor {
            return false;
        }
        let Some(p) = self.pending else {
            return false;
        };
        if self.verdicts.contains_key(&(view, p.id)) {
            return false;
        }
        if self.verdicts.len() >= 256 {
            self.verdicts.retain(|_, yes| *yes);
        }
        let mut reach = reaches(mem, &self.image, app, view, (p.id, p.map));
        // Far from the view, fields that are not the composer's are reached too (live on
        // 2.0.101989: the search of PhoeCord's Plugins page): one found nearer in this same view
        // stays while it lives.
        if let Reach::Found(path) = &reach {
            let hops = entity_hops(path);
            if let Some((v, id, near)) = self.near
                && v == view
                && id != p.id
                && near < hops
                && !matches!(entity_slot(mem, app, id), Slot::Gone)
            {
                reach = Reach::NotFound(0);
            } else {
                self.near = Some((view, p.id, hops));
            }
        }
        self.verdicts
            .insert((view, p.id), matches!(reach, Reach::Found(_)));
        match reach {
            Reach::Found(path) => {
                self.editor = Some(p);
                self.pending = None;
                self.tries = 0;
                self.once(
                    log,
                    format!(
                        "editor: entity {:#x}, reached from the composer at{path}",
                        p.id
                    ),
                );
                true
            }
            Reach::NotFound(reads) => {
                self.once(
                log,
                format!(
                    "the handler's editor {:#x} is not reached from composer view {view:#x} ({reads} blocks read)",
                    p.id
                ),
            );
                false
            }
        }
    }

    /// Has the next [`Self::fetch`] look for the handler anew and to the end: a click waits for the
    /// draft, and frames, which carry the search on, are few while nobody types.
    pub fn hurry(&mut self) {
        self.hurry = true;
        self.search = None;
        self.searched = None;
    }

    /// After a frame: the editor's text, read by its id; the handler looked at for a new editor.
    pub fn fetch(&mut self, mem: &dyn Memory, app: usize, window: usize, log: &LogFn) -> Draft {
        if app == 0 {
            return Draft::Keep;
        }
        // The handler's slot, found before: who has the input handler now.
        if let Some(home) = self.home
            && let Some(found) = self.editor_at(mem, app, home)
        {
            self.consider(found, log);
        }
        if self.editor.is_none() {
            self.search(mem, app, window, log);
        } else {
            self.search = None;
        }
        let Some(editor) = self.editor else {
            return Draft::Nothing;
        };
        match entity_slot(mem, app, editor.id) {
            Slot::Live { state, vtable } => {
                if !self.is_rich(mem, vtable) {
                    self.once(
                        log,
                        format!(
                            "editor {:#x}: its state is not a RichTextState now",
                            editor.id
                        ),
                    );
                    self.editor = None;
                    return Draft::Nothing;
                }
                match rich_text(mem, state) {
                    Ok(text) => Draft::Text(text),
                    Err(why) => {
                        self.some(
                            log,
                            "bad text",
                            format!("editor {:#x}: text not taken ({why:?})", editor.id),
                        );
                        Draft::Keep
                    }
                }
            }
            Slot::Busy => Draft::Keep,
            Slot::Gone => {
                self.once(
                    log,
                    format!("editor {:#x} is gone; waiting for the next one", editor.id),
                );
                self.editor = None;
                Draft::Nothing
            }
        }
    }

    /// Looks for the handler's slot from the window, a new search at most every [`SEARCH_EVERY`],
    /// each spread over rounds of [`SEARCH_BUDGET`].
    fn search(&mut self, mem: &dyn Memory, app: usize, window: usize, log: &LogFn) {
        if window == 0 {
            return;
        }
        let mut search = match self.search.take() {
            Some(search) if (search.window, search.app) == (window, app) => search,
            _ => {
                let shown = self.shown.is_some_and(|(_, t)| t.elapsed() < SHOWN_FOR);
                let every = match self.tries >= SLOW_AFTER {
                    true if shown => SHOWN_EVERY,
                    true => SLOW_EVERY,
                    false => SEARCH_EVERY,
                };
                if self.searched.is_some_and(|t| t.elapsed() < every) {
                    return;
                }
                self.tries = self.tries.saturating_add(1);
                Locate::new(window, app)
            }
        };
        let known = search.found.len();
        let budget = if std::mem::take(&mut self.hurry) {
            HURRY_BUDGET
        } else {
            SEARCH_BUDGET
        };
        let over = search.go_on(mem, &self.image, budget);
        // What a slice finds is used at once; the search goes on for the composer's own.
        let all = if over || search.found.len() > known {
            search.found.clone()
        } else {
            Vec::new()
        };
        if over {
            // Counted from its end: a long search is not followed by the next at once.
            self.searched = Some(Instant::now());
        } else {
            self.search = Some(search);
        }
        let mut best = None;
        for loc in all {
            if let Some(found) = self.editor_at(mem, app, loc) {
                self.some(
                    log,
                    "pair",
                    format!(
                        "handler pair at {loc:#x} edits RichTextState {:#x}",
                        found.id
                    ),
                );
                if best.is_none() || self.composers(found.id) {
                    best = Some((loc, found));
                }
            }
        }
        match best {
            Some((loc, found)) => {
                // Only the composer's own editor ends the tries (`consider`): one held for the
                // composer's check would have the search start over every second for ever.
                self.home = Some(loc);
                self.consider(found, log);
            }
            None if !over => {}
            None => {
                if self.tries == 1 || self.tries.is_power_of_two() {
                    self.once(
                        log,
                        format!("try {}: no editor with the input handler yet", self.tries),
                    );
                }
            }
        }
    }
}

/// The running exe's mapped image.
#[cfg(windows)]
pub fn image_range() -> Option<Range<usize>> {
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    // SAFETY: a null name is the host exe, mapped for the life of the process; its headers are in
    // the first page.
    unsafe {
        let base = GetModuleHandleW(std::ptr::null()) as usize;
        if base == 0 {
            return None;
        }
        let nt = base + std::ptr::read_unaligned((base + 0x3c) as *const u32) as usize;
        let size = std::ptr::read_unaligned((nt + 0x18 + 0x38) as *const u32) as usize;
        Some(base..base + size)
    }
}

#[cfg(not(windows))]
pub fn image_range() -> Option<Range<usize>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Memory made of the blocks a test registers: a read outside them fails, as an unmapped
    /// page would.
    #[derive(Default)]
    struct Blocks(Vec<Range<usize>>);

    impl Blocks {
        fn add<T: ?Sized>(&mut self, block: &T) -> usize {
            let at = (block as *const T).cast::<u8>() as usize;
            self.0.push(at..at + std::mem::size_of_val(block));
            at
        }
    }

    impl Memory for Blocks {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let end = addr.saturating_add(buf.len());
            if !self.0.iter().any(|r| r.start <= addr && end <= r.end) {
                return false;
            }
            // SAFETY: the range lies inside a block the test owns and keeps alive.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }

    fn put(words: &mut [u64], at: usize, value: usize) {
        words[at / 8] = value as u64;
    }

    fn put_bytes(words: &mut [u64], at: usize, bytes: &[u8]) {
        // SAFETY: `words` is a slice of plain words; the bytes stay inside it (checked).
        let all = unsafe {
            std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), words.len() * 8)
        };
        all[at..at + bytes.len()].copy_from_slice(bytes);
    }

    const RICH_ID: [u8; 16] = *b"\x6a\x37\xd9\xec\xee\xc2\x09\x3e\x7c\x44\x9b\x39\x8b\xa2\x84\x09";
    const OTHER_ID: [u8; 16] = [7; 16];

    /// A `type_id` function at `f` loading the 16 bytes at `x` (offsets in the image).
    fn type_id_fn(image: &mut [u64], f: usize, x: usize) {
        let disp = (x as i64 - (f + TYPE_ID_RIP) as i64) as i32;
        let mut code = vec![0x48, 0x89, 0xc8, 0x0f, 0x10, 0x05];
        code.extend(disp.to_le_bytes());
        code.extend([0x0f, 0x11, 0x01, 0xc3]);
        put_bytes(image, f, &code);
    }

    /// A client: an image with two `Any` vtables (a RichTextState and another type) and a
    /// handler vtable; an app whose entity map has the composer's editor (index 1), a context
    /// menu's editor (index 2) and the chat input view that holds the composer's editor
    /// (index 3); a composer view holding the chat input; a window whose state holds the input
    /// handler, editing the composer's editor.
    struct World {
        mem: Blocks,
        image: Box<[u64; 0x200]>,
        app_block: Box<[u64; 0x40]>,
        slots: Box<[u64; 3 * 4]>,
        editor: Box<[u64; 0x10]>,
        menu: Box<[u64; 0x10]>,
        chat_input: Box<[u64; 0x40]>,
        view: Box<[u64; 0x200]>,
        window: Box<[u64; 0x600]>,
        data: Box<[u64; 6]>,
        weak: Box<[u64; 4]>,
        texts: Vec<Box<[u8]>>,
    }

    const EDITOR: usize = (1 << 32) | 0x11;
    const MENU: usize = (2 << 32) | 0x21;
    const CHAT_INPUT: usize = (3 << 32) | 0x31;
    /// Where in the window the app's cell word is; the handler pair is 0x90 after it.
    const CELL_AT: usize = 0x100;

    impl World {
        fn new() -> World {
            let mut w = World {
                mem: Blocks::default(),
                image: Box::new([0; 0x200]),
                app_block: Box::new([0; 0x40]),
                slots: Box::new([0; 12]),
                editor: Box::new([0; 0x10]),
                menu: Box::new([0; 0x10]),
                chat_input: Box::new([0; 0x40]),
                view: Box::new([0; 0x200]),
                window: Box::new([0; 0x600]),
                data: Box::new([0; 6]),
                weak: Box::new([1, 1, 0, 0]),
                texts: Vec::new(),
            };
            let img = w.image.as_ptr() as usize;
            // Rich vtable at 0x100 (type_id at 0x400, id at 0x600, name after it); another at
            // 0x180 (type_id at 0x440, id at 0x700); the handler's at 0x200.
            for (vt, f, x, id, name) in [
                (0x100, 0x400, 0x600, RICH_ID, RICH_TEXT_STATE),
                (0x180, 0x440, 0x700, OTHER_ID, b"mana::Other".as_slice()),
            ] {
                put(&mut w.image[..], vt, img + 0x800);
                put(&mut w.image[..], vt + 8, 0x30);
                put(&mut w.image[..], vt + 16, 8);
                put(&mut w.image[..], vt + ANY_TYPE_ID, img + f);
                type_id_fn(&mut w.image[..], f, x);
                put_bytes(&mut w.image[..], x, &id);
                put_bytes(&mut w.image[..], x + 16, name);
            }
            put(&mut w.image[..], 0x200, img + 0x800);
            put(&mut w.image[..], 0x208, 0x30);
            put(&mut w.image[..], 0x210, 8);
            for i in 0..9 {
                put(&mut w.image[..], 0x218 + 8 * i, img + 0x800 + 0x10 * i);
            }
            w.set_text(true, "hello");
            w.set_text(false, "menu text");
            w.mem.add(&*w.image);
            w.mem.add(&*w.app_block);
            w.mem.add(&*w.slots);
            w.mem.add(&*w.editor);
            w.mem.add(&*w.menu);
            w.mem.add(&*w.chat_input);
            w.mem.add(&*w.view);
            w.mem.add(&*w.window);
            w.mem.add(&*w.data);
            w.mem.add(&*w.weak);
            // The map: slots and their count.
            let app = w.app();
            let slots = w.slots.as_ptr() as usize;
            put(&mut w.app_block[..], 0x80 + APP_ENTITIES + MAP_SLOTS, slots);
            put(&mut w.app_block[..], 0x80 + APP_ENTITIES + MAP_LEN, 4);
            let (editor, menu, chat) = (
                w.editor.as_ptr() as usize,
                w.menu.as_ptr() as usize,
                w.chat_input.as_ptr() as usize,
            );
            w.slot(EDITOR, editor, img + 0x100, false);
            w.slot(MENU, menu, img + 0x100, false);
            w.slot(CHAT_INPUT, chat, img + 0x180, false);
            // The view holds the chat input, which holds the composer's editor.
            let weak = w.weak.as_ptr() as usize;
            w.entity_ref_in_view(0x40, CHAT_INPUT, OTHER_ID);
            put(&mut w.chat_input[..], 0x48, EDITOR);
            put(&mut w.chat_input[..], 0x50, weak);
            put_bytes(&mut w.chat_input[..], 0x58, &RICH_ID);
            // The window state's handler: the app's cell, then the pair 0x90 on.
            let data = w.data.as_ptr() as usize;
            put(&mut w.window[..], CELL_AT, app - 0x80);
            put(&mut w.window[..], CELL_AT + HANDLER_PAIR, data);
            put(&mut w.window[..], CELL_AT + HANDLER_PAIR + 8, img + 0x200);
            w.handler_edits(EDITOR, RICH_ID);
            w
        }

        fn image(&self) -> Range<usize> {
            let at = self.image.as_ptr() as usize;
            at..at + 0x1000
        }

        fn app(&self) -> usize {
            self.app_block.as_ptr() as usize + 0x80
        }

        fn view(&self) -> usize {
            self.view.as_ptr() as usize
        }

        fn window(&self) -> usize {
            self.window.as_ptr() as usize
        }

        fn entity_ref_in_view(&mut self, at: usize, id: usize, ty: [u8; 16]) {
            let weak = self.weak.as_ptr() as usize;
            put(&mut self.view[..], at, id);
            put(&mut self.view[..], at + 8, weak);
            put_bytes(&mut self.view[..], at + 16, &ty);
        }

        fn slot(&mut self, id: usize, state: usize, vtable: usize, busy: bool) {
            let at = (id >> 32) * SLOT_SIZE;
            put_bytes(&mut self.slots[..], at, &[u8::from(busy), 0, 0, 0]);
            put_bytes(&mut self.slots[..], at + 4, &(id as u32).to_le_bytes());
            put(&mut self.slots[..], at + 8, state);
            put(&mut self.slots[..], at + 16, vtable);
        }

        fn handler_edits(&mut self, id: usize, ty: [u8; 16]) {
            let weak = self.weak.as_ptr() as usize;
            put(&mut self.data[..], 0, id);
            put(&mut self.data[..], 8, weak);
            put_bytes(&mut self.data[..], 16, &ty);
        }

        fn set_text(&mut self, composer: bool, text: &str) {
            let bytes: Box<[u8]> = text.as_bytes().into();
            let (ptr, len) = (bytes.as_ptr() as usize, bytes.len());
            if len > 0 {
                self.mem.add(&*bytes);
            }
            self.texts.push(bytes);
            let state = if composer {
                &mut self.editor[..]
            } else {
                &mut self.menu[..]
            };
            put(state, RICH_TEXT, ptr);
            put(state, RICH_LEN, len);
        }

        fn reader(&self, mode: Mode) -> DraftReader {
            DraftReader::new(mode, self.image())
        }
    }

    fn log() -> (LogFn, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        (
            Arc::new(move |line: &str| sink.lock().unwrap().push(line.into())),
            lines,
        )
    }

    #[test]
    fn the_entity_map_is_read_as_the_client_indexes_it() {
        let mut w = World::new();
        let (app, editor) = (w.app(), w.editor.as_ptr() as usize);
        let img = w.image().start;
        assert_eq!(
            entity_slot(&w.mem, app, EDITOR),
            Slot::Live {
                state: editor,
                vtable: img + 0x100
            }
        );
        // Another version in the slot, an index past the count, no id: no entity.
        assert_eq!(entity_slot(&w.mem, app, (1 << 32) | 0x12), Slot::Gone);
        assert_eq!(entity_slot(&w.mem, app, (9 << 32) | 0x11), Slot::Gone);
        assert_eq!(entity_slot(&w.mem, app, 0), Slot::Gone);
        // Leased: its slot keeps the version with tag 1.
        w.slot(EDITOR, editor, img + 0x100, true);
        assert_eq!(entity_slot(&w.mem, app, EDITOR), Slot::Busy);
        // An unreadable app.
        assert_eq!(entity_slot(&w.mem, 0x10_0000, EDITOR), Slot::Gone);
    }

    #[test]
    fn the_entities_of_a_type_are_those_whose_state_is_in_its_slot() {
        let mut w = World::new();
        let image = w.image.as_ptr() as usize..w.image.as_ptr() as usize + 0x1000;
        let of = |w: &World, kind| entities_of(&w.mem, &image, w.app(), kind);
        assert_eq!(of(&w, &RICH_ID), [EDITOR, MENU]);
        assert_eq!(of(&w, &OTHER_ID), [CHAT_INPUT]);
        assert_eq!(of(&w, &[9; 16]), [0usize; 0]);
        let (state, vtable) = (w.menu.as_ptr() as usize, image.start + 0x100);
        w.slot(MENU, state, vtable, true);
        assert_eq!(of(&w, &RICH_ID), [EDITOR], "one being updated");
        assert_eq!(entities_of(&w.mem, &image, 0x10, &RICH_ID), [0usize; 0]);
    }

    #[test]
    fn a_type_is_told_from_the_type_id_functions_bytes_and_the_name_after_the_id() {
        let mut w = World::new();
        let img = w.image();
        let (at, id) = type_id_of(&w.mem, &img, img.start + 0x100).unwrap();
        assert_eq!((at - img.start, id), (0x600, RICH_ID));
        assert!(names_rich_text_state(&w.mem, at));
        let (at, id) = type_id_of(&w.mem, &img, img.start + 0x180).unwrap();
        assert_eq!(id, OTHER_ID);
        assert!(!names_rich_text_state(&w.mem, at));
        // A vtable outside the image, and a function of another shape.
        assert_eq!(type_id_of(&w.mem, &img, w.view()), None);
        put_bytes(&mut w.image[..], 0x400, &[0x55]);
        assert_eq!(type_id_of(&w.mem, &img, img.start + 0x100), None);
    }

    #[test]
    fn a_text_is_taken_only_when_it_checks_out() {
        let mut w = World::new();
        let state = w.editor.as_ptr() as usize;
        assert_eq!(rich_text(&w.mem, state).as_deref(), Ok("hello"));
        w.set_text(true, "");
        assert_eq!(rich_text(&w.mem, state).as_deref(), Ok(""));
        put(&mut w.editor[..], RICH_LEN, DRAFT_MAX + 1);
        assert_eq!(
            rich_text(&w.mem, state),
            Err(BadText::TooLong(DRAFT_MAX + 1))
        );
        put(&mut w.editor[..], RICH_TEXT, 0x10);
        put(&mut w.editor[..], RICH_LEN, 3);
        assert_eq!(rich_text(&w.mem, state), Err(BadText::BadPointer(0x10)));
        // Bytes not readable, and bytes not UTF-8.
        put(&mut w.editor[..], RICH_TEXT, 0x7000_0000_0000);
        assert_eq!(rich_text(&w.mem, state), Err(BadText::Unreadable));
        let bad: Box<[u8]> = Box::new([0xff, 0xfe]);
        w.mem.add(&*bad);
        put(&mut w.editor[..], RICH_TEXT, bad.as_ptr() as usize);
        put(&mut w.editor[..], RICH_LEN, 2);
        assert_eq!(rich_text(&w.mem, state), Err(BadText::NotUtf8));
    }

    #[test]
    fn the_walk_from_the_composer_finds_its_editor_and_not_a_menus() {
        let w = World::new();
        let weak = w.weak.as_ptr() as usize;
        let found = reaches(&w.mem, &w.image(), w.app(), w.view(), (EDITOR, weak));
        assert_eq!(found, Reach::Found(" +0x40e +0x48".to_owned()));
        assert!(matches!(
            reaches(&w.mem, &w.image(), w.app(), w.view(), (MENU, weak)),
            Reach::NotFound(_)
        ));
    }

    #[test]
    fn the_handler_slot_is_found_from_the_window() {
        let w = World::new();
        let mut search = Locate::new(w.window(), w.app());
        assert!(search.go_on(&w.mem, &w.image(), Duration::from_secs(60)));
        assert_eq!(search.found, [w.window() + CELL_AT + HANDLER_PAIR]);
    }

    /// With no time at all a round still reads one block, and the rounds together find what one
    /// long search does.
    #[test]
    fn a_search_out_of_time_goes_on_where_it_stopped() {
        let mut w = World::new();
        // The handler two hops away: window -> state -> block.
        put(&mut w.window[..], CELL_AT, 0);
        let mut block: Box<[u64; BLOCK_SCAN / 8]> = Box::new([0; BLOCK_SCAN / 8]);
        put(&mut block[..], CELL_AT, w.app() - 0x80);
        for at in [HANDLER_PAIR, HANDLER_PAIR + 8] {
            block[(CELL_AT + at) / 8] = w.window[(CELL_AT + at) / 8];
        }
        let mut state: Box<[u64; STATE_SCAN / 8]> = Box::new([0; STATE_SCAN / 8]);
        put(&mut state[..], 0x40, block.as_ptr() as usize);
        put(&mut w.window[..], 0x20, state.as_ptr() as usize);
        w.mem.add(&*block);
        w.mem.add(&*state);
        let mut search = Locate::new(w.window(), w.app());
        let mut rounds = 1;
        while !search.go_on(&w.mem, &w.image(), Duration::ZERO) {
            rounds += 1;
        }
        assert!(rounds >= 3, "{rounds}");
        let at = block.as_ptr() as usize + CELL_AT + HANDLER_PAIR;
        assert_eq!(search.found, [at]);
    }

    /// An editor no composer reaches (a search field's) must not keep the search at its fast
    /// pace: the tries go on counting until the composer's own is known.
    #[test]
    fn an_editor_held_for_the_check_does_not_start_the_tries_over() {
        let w = World::new();
        let (log, _) = log();
        let (app, window, view) = (w.app(), w.window(), w.view());
        let mut r = w.reader(Mode::Composer);
        for n in 1..=3 {
            r.searched = None;
            assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Nothing);
            assert_eq!(r.tries, n);
        }
        r.prepare(&w.mem, view, app, &log);
        assert_eq!(r.tries, 0, "known: the next search is a fast one again");
    }

    #[test]
    fn the_composers_editor_is_learned_checked_and_read_by_its_id() {
        let mut w = World::new();
        let (log, lines) = log();
        let mut r = w.reader(Mode::Composer);
        let (app, window, view) = (w.app(), w.window(), w.view());
        // The handler's editor is held until the composer is seen to reach it.
        assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Nothing);
        r.prepare(&w.mem, view, app, &log);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello".into())
        );
        w.set_text(true, "hello world");
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello world".into())
        );
        // Being updated: keep what is shown.
        let (editor, img) = (w.editor.as_ptr() as usize, w.image().start);
        w.slot(EDITOR, editor, img + 0x100, true);
        assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Keep);
        w.slot(EDITOR, editor, img + 0x100, false);
        // A context menu's field takes the handler: the composer's editor is still read.
        w.handler_edits(MENU, RICH_ID);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello world".into())
        );
        r.prepare(&w.mem, view, app, &log);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello world".into())
        );
        // The editor dropped (its slot reused): nothing to show.
        w.slot((1 << 32) | 0x13, editor, img + 0x100, false);
        assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Nothing);
        let all = lines.lock().unwrap().join("\n");
        assert!(
            all.contains("reached from the composer at +0x40e +0x48"),
            "{all}"
        );
        assert!(all.contains("is not reached from composer view"), "{all}");
        assert!(all.contains("is gone"), "{all}");
    }

    #[test]
    fn a_field_further_from_the_same_composer_is_not_its_editor() {
        let mut w = World::new();
        let (log, _) = log();
        let mut r = w.reader(Mode::Composer);
        let (app, window, view) = (w.app(), w.window(), w.view());
        let weak = w.weak.as_ptr() as usize;
        // The editor in the view itself, a search field one entity away.
        put(&mut w.view[..], 0x200, EDITOR);
        put(&mut w.view[..], 0x208, weak);
        put(&mut w.chat_input[..], 0x100, MENU);
        put(&mut w.chat_input[..], 0x108, weak);
        let read = |r: &mut DraftReader, w: &World| {
            r.fetch(&w.mem, app, window, &log);
            r.prepare(&w.mem, view, app, &log);
            r.fetch(&w.mem, app, window, &log)
        };
        assert_eq!(read(&mut r, &w), Draft::Text("hello".into()));
        w.handler_edits(MENU, RICH_ID);
        assert_eq!(read(&mut r, &w), Draft::Text("hello".into()));
    }

    #[test]
    fn a_second_composer_view_keeps_the_editor_and_brings_its_own() {
        let mut w = World::new();
        let (log, _) = log();
        let mut r = w.reader(Mode::Composer);
        let (app, window, view) = (w.app(), w.window(), w.view());
        r.fetch(&w.mem, app, window, &log);
        r.prepare(&w.mem, view, app, &log);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello".into())
        );
        // A thread's composer is drawn too: the editor known stays.
        let mut thread: Box<[u64; 0x200]> = Box::new([0; 0x200]);
        let at = w.mem.add(&*thread);
        r.prepare(&w.mem, at, app, &log);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello".into())
        );
        // Its own editor takes the handler: not the first composer's, but the thread's.
        w.handler_edits(MENU, RICH_ID);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello".into())
        );
        r.prepare(&w.mem, view, app, &log);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("hello".into())
        );
        let weak = w.weak.as_ptr() as usize;
        put(&mut thread[..], 0x10, MENU);
        put(&mut thread[..], 0x18, weak);
        r.prepare(&w.mem, at, app, &log);
        assert_eq!(
            r.fetch(&w.mem, app, window, &log),
            Draft::Text("menu text".into())
        );
    }

    #[test]
    fn a_handler_whose_data_is_not_a_rich_text_state_teaches_nothing() {
        let mut w = World::new();
        let (log, _) = log();
        let (app, window, view) = (w.app(), w.window(), w.view());
        // The data claims another type than its state's.
        w.handler_edits(EDITOR, OTHER_ID);
        let mut r = w.reader(Mode::Composer);
        assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Nothing);
        r.prepare(&w.mem, view, app, &log);
        assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Nothing);
        // Data that points at the chat input (not a RichTextState).
        w.handler_edits(CHAT_INPUT, OTHER_ID);
        let mut r = w.reader(Mode::AnyEditor);
        assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Nothing);
        // A freed handler: its app cell word gone.
        w.handler_edits(EDITOR, RICH_ID);
        put(&mut w.window[..], CELL_AT, 0);
        let mut r = w.reader(Mode::AnyEditor);
        assert_eq!(r.fetch(&w.mem, app, window, &log), Draft::Nothing);
    }

    #[test]
    fn any_editor_mode_reads_whichever_editor_has_the_handler() {
        let mut w = World::new();
        let (log, _) = log();
        w.handler_edits(MENU, RICH_ID);
        let mut r = w.reader(Mode::AnyEditor);
        assert_eq!(
            r.fetch(&w.mem, w.app(), w.window(), &log),
            Draft::Text("menu text".into())
        );
    }

    #[test]
    fn the_kill_switch_and_modes() {
        assert_eq!(Mode::from_value(None), Some(Mode::Composer));
        assert_eq!(Mode::from_value(Some("")), Some(Mode::Composer));
        assert_eq!(Mode::from_value(Some("any")), Some(Mode::AnyEditor));
        assert_eq!(Mode::from_value(Some("off")), None);
        assert_eq!(Mode::from_value(Some(" off ")), None);
        assert_eq!(Mode::from_value(Some("0")), None);
    }
}
