//! The client's text field on PhoeCord's pages (task 2.3.24): the state of a field, Mana's
//! `FieldState` (built on the client's rich-text state), drawn by the hosted search bar, from the
//! static pass on Phoenix `0.1.0.2208` and the first live runs (private recon note
//! `gpui-primitives-2.3.24-2026-12-01.md`). On `0.1.0.2208` it is the search bar, magnifier and
//! all; on `0.1.0.2498` it is Mana's plain `TextInput`. Both read their entity as a
//! `FieldState`; handing them anything else is the panic of the first three runs
//! ("cannot read mana_gpui::field_state::FieldState while it is already being updated" also means
//! "is another type").
//!
//! The state lives between draws, so the page keeps [`Fields`] and draws each field by a key.
//! [`Inputs::draw`]:
//!
//! 1. makes the state the first time with the client's own `cx.new` of an empty field;
//! 2. reads the text (`Entity::read`, then `FieldState::value`, the text it last committed) and,
//!    when it is not what the last draw saw, calls `on_change`. A keystroke redraws the window,
//!    so this is the change event;
//! 3. builds a new element over the state and turns it into an `AnyElement`.
//!
//! **The value:** on `0.1.0.2498` a new state is given it through `FieldState`'s
//! `pending_value`, which `TextInput` applies when it draws (`phoecord-sigs`' `text_fields`),
//! and the placeholder is the element's own. Until the state has been read with some text, an
//! empty read is not a change: the value may not be applied yet. On `0.1.0.2208` a new field is
//! empty. A value the caller changes on its own (a reset, an import) makes a new state. Old states are never released (releasing an entity is not located), which is why
//! [`Fields`] makes at most [`STATES`] of them.
//!
//! **Not run on Phoenix with a `FieldState`.** Not confirmed: that the state can be made during
//! a draw, that the text follows each keystroke, and that the field takes the focus.
//!
//! Locators: [`crate::found::ElementInput`].

use crate::hooks::abi::Memory;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering, fence};

/// The most bytes of element any checked build's constructor writes: the buffer's size
/// (`TextInput` on 2.0.101321 and 2.0.101329).
const BAR_MAX: usize = 0x310;
/// `TextInput`'s size (0.1.0.2498). Its constructor takes the same two arguments as the search
/// bar's, and it has no id to set.
const TEXT_INPUT_LEN: usize = 0x2f8;
/// In a `TextInput`: its placeholder, an `Option<SharedString>` (0.1.0.2498).
const PLACEHOLDER: usize = 0x1e0;
/// In a `FieldState`: `pending_value`, an `Option<SharedString>` (0.1.0.2498).
const PENDING_VALUE: usize = 0x40;
/// The search bar's size on 0.1.0.2208, the one build whose field is not a `TextInput`.
const SEARCH_BAR_LEN: usize = 0xe8;

/// Size of the search bar the client's constructor writes, per build: its last store is at
/// `+0xe0` (a byte) on 0.1.0.2208, whose `into_any` copies `0xe8` bytes of it, and at `+0xe8` on
/// 0.1.0.2498, whose `into_any` copies `0xf0` (2.4.21, read from both). `BAR_ID` and the other
/// words PhoeCord reads sit at the same offsets on both. Any other build: the `TextInput` size
/// decoded from its code ([`structural_text_field`]; 0x310 on 2.0.101321 and 2.0.101329), else
/// `None`.
pub fn bar_len_for_build(file_version: Option<&str>) -> Option<usize> {
    match file_version? {
        "0.1.0.2208" => Some(SEARCH_BAR_LEN),
        "0.1.0.2498" => Some(TEXT_INPUT_LEN),
        _ => structural_text_field().map(|field| field.bar_len),
    }
}

/// The text field decoded from the running build's code (2.0.x Stable and Canary), when it fits
/// the buffer and its placeholder fits in it.
fn structural_text_field() -> Option<phoecord_sigs::table::TextField> {
    let field = *crate::structural::layouts()?.text_field.as_ref().ok()?;
    (field.bar_len <= BAR_MAX
        && field.placeholder + 24 <= field.bar_len
        && field.pending_value < 0x100)
        .then_some(field)
}

/// `(placeholder, pending_value)` of a `TextInput` of `bar_len` bytes: 0.1.0.2498's, or the ones
/// decoded for the running build when its size is that. `None` for the search bar.
fn text_input_offsets(bar_len: usize) -> Option<(usize, usize)> {
    if bar_len == TEXT_INPUT_LEN {
        return Some((PLACEHOLDER, PENDING_VALUE));
    }
    structural_text_field()
        .filter(|field| field.bar_len == bar_len)
        .map(|field| (field.placeholder, field.pending_value))
}
/// In the bar: its `Option<ElementId>`, `0xff` for `None`. The client names the bar of its own
/// settings search; the name is `ElementId::Name`, tag 2, with its `SharedString` at 8.
const BAR_ID: usize = 0x28;
const NAME: u8 = 2;
/// The most input states one [`Fields`] makes; none is ever released.
pub const STATES: usize = 1024;
/// The longest text a field is given or read, in bytes.
pub const TEXT_LIMIT: usize = 16 * 1024;

/// The forms of a `SharedString`, by its first byte: up to [`INLINE`] it is the length of the
/// text that follows, then these two.
const INLINE: u8 = 0x17;
const STATIC: u8 = 0x18;
const HEAP: u8 = 0x19;
/// Before the text of a heap string: the two counts of its `Arc`.
const COUNTS: usize = 16;

/// `(out_entity, app, window)`.
pub type NewFn = unsafe extern "C-unwind" fn(usize, usize, usize);
/// `(out, entity)`, and `(out, bar)` for the element.
pub type Two = unsafe extern "C-unwind" fn(usize, usize);
/// `(entity, app)`, the state.
pub type ReadFn = unsafe extern "C-unwind" fn(usize, usize) -> usize;
/// The client's `__rust_dealloc(ptr, size, align)`.
pub type Dealloc = unsafe extern "C-unwind" fn(usize, usize, usize);

/// An `Entity`: its id, its map and its type id.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Entity([usize; 4]);

#[repr(C, align(16))]
struct Bar([u8; BAR_MAX]);

#[repr(C, align(16))]
struct Any([usize; 4]);

#[repr(C, align(8))]
struct Shared([u8; 24]);

fn address<T>(slot: &mut T) -> usize {
    (&raw mut *slot) as usize
}

/// The client's functions a text field is built and read with.
#[derive(Clone, Copy)]
pub struct Inputs {
    /// Makes an input state holding a value.
    pub new: NewFn,
    /// A search bar over a state.
    pub bar: Two,
    /// Turns the bar into an `AnyElement`.
    pub into_any: Two,
    /// The state behind an entity.
    pub read: ReadFn,
    /// A state's text, as a `SharedString`.
    pub value: Two,
    /// Frees a long text's `Arc`.
    pub dealloc: Dealloc,
    /// How many bytes `bar` writes on this build ([`bar_len_for_build`]), at most [`BAR_MAX`].
    pub bar_len: usize,
}

/// The draw a field is part of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draw {
    /// `&mut App`: the first word of a render's `&mut Context`.
    pub app: usize,
    /// `&mut Window`.
    pub window: usize,
}

struct Field {
    entity: Entity,
    window: usize,
    /// The text the last draw read.
    text: String,
    /// The value the last draw was given.
    given: String,
    /// The state was given a value and has not been read with any text since.
    awaiting: bool,
    /// The opening it was last drawn for ([`Fields::opened`]).
    opening: u64,
}

/// The states of a page's fields, by the page's own keys. Used on the client's UI thread only.
#[derive(Default)]
pub struct Fields {
    fields: HashMap<usize, Field>,
    made: usize,
    /// The opening each key is drawn for now ([`Fields::opened`]); 0 for a key never told.
    openings: HashMap<usize, u64>,
}

impl Fields {
    /// Before a draw of the field `key`: it is part of the window's opening number `opening`.
    /// When that changed, the key's state is another field's: it is used again only when it
    /// holds exactly the value it is drawn with (the user typed nothing into it), and what it
    /// holds is not reported as typed.
    pub fn opened(&mut self, key: usize, opening: u64) {
        self.openings.insert(key, opening);
    }
}

impl Inputs {
    /// The functions at these addresses.
    ///
    /// # Safety
    /// Each address must be the entry of that client function in this process, as
    /// [`crate::found::ElementInput`] located it.
    #[cfg(target_pointer_width = "64")]
    pub unsafe fn at(
        new: usize,
        bar: usize,
        into_any: usize,
        read: usize,
        value: usize,
        dealloc: usize,
        bar_len: usize,
    ) -> Inputs {
        // SAFETY: forwarded from the caller's contract; a function pointer is one address.
        let two = |at: usize| unsafe { std::mem::transmute::<usize, Two>(at) };
        // SAFETY: as above.
        unsafe {
            Inputs {
                new: std::mem::transmute::<usize, NewFn>(new),
                bar: two(bar),
                into_any: two(into_any),
                read: std::mem::transmute::<usize, ReadFn>(read),
                value: two(value),
                dealloc: std::mem::transmute::<usize, Dealloc>(dealloc),
                bar_len,
            }
        }
    }

    /// Whether a new field holds the value it is given (and takes a placeholder).
    pub fn holds_value(&self) -> bool {
        text_input_offsets(self.bar_len).is_some()
    }

    /// The field `key` as an `AnyElement`, holding `value` when it is new and
    /// [`Inputs::holds_value`], with `placeholder` shown while it is empty. `on_change` is told
    /// the text when it is not what the last draw saw. `value` is what the caller keeps: give back
    /// what `on_change` said, as it said it, or the unchanged old value to refuse it. Any other
    /// value replaces the field's text (and its cursor).
    ///
    /// `None`, with nothing drawn, when the value or the text is over [`TEXT_LIMIT`], the text
    /// does not read as a string, or [`STATES`] states have been made.
    ///
    /// # Safety
    /// The functions are the client's own; `at` is of the draw now running on the client's UI
    /// thread, and `fields` has been used with this client only. The element is used once, in
    /// this draw.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &self,
        mem: &dyn Memory,
        fields: &mut Fields,
        at: Draw,
        key: usize,
        value: &str,
        placeholder: &str,
        on_change: impl FnOnce(&str),
    ) -> Option<[usize; 4]> {
        if value.len() > TEXT_LIMIT || at.app == 0 || at.window == 0 || self.bar_len > BAR_MAX {
            return None;
        }
        let opening = fields.openings.get(&key).copied().unwrap_or(0);
        // The state of an earlier opening: only what it really holds now counts, read here.
        let kept = fields
            .fields
            .get(&key)
            .filter(|f| f.opening != opening && f.window == at.window && !f.awaiting)
            .map(|f| f.entity)
            // SAFETY: the caller's contract; the field's entity is held for good.
            .is_some_and(|entity| {
                unsafe { self.text(mem, &entity, at.app) }.is_some_and(|text| text == value)
            });
        if kept && let Some(field) = fields.fields.get_mut(&key) {
            value.clone_into(&mut field.text);
            value.clone_into(&mut field.given);
            field.opening = opening;
        }
        let stale = fields.fields.get(&key).is_none_or(|field| {
            field.window != at.window
                || field.opening != opening
                || (value != field.given && value != field.text)
        });
        if stale {
            if fields.made >= STATES {
                return None;
            }
            let mut entity = Entity([0; 4]);
            // SAFETY: the caller's contract.
            unsafe { (self.new)(address(&mut entity), at.app, at.window) };
            fields.made += 1;
            // SAFETY: as above; the entity has just been made.
            let mut text = unsafe { self.text(mem, &entity, at.app) }?;
            let awaiting = self.holds_value() && !value.is_empty();
            if awaiting {
                // SAFETY: as above; the new state has no pending value to drop.
                unsafe { self.set_value(&entity, at.app, value) }?;
                value.clone_into(&mut text);
            }
            fields.fields.insert(
                key,
                Field {
                    entity,
                    window: at.window,
                    // What a new field holds is no change by the user.
                    text,
                    given: value.to_string(),
                    awaiting,
                    opening,
                },
            );
        }
        let field = fields.fields.get_mut(&key)?;
        if !stale {
            // SAFETY: as above; the field's entity is held for good.
            let text = unsafe { self.text(mem, &field.entity, at.app) }?;
            value.clone_into(&mut field.given);
            // An empty read before the value is applied is not the user clearing it.
            if !(field.awaiting && text.is_empty()) {
                field.awaiting = false;
            }
            if !field.awaiting && text != field.text {
                field.text = text;
                on_change(&field.text);
            }
        }
        let id = crate::hooks::element::intern(&format!("phoecord-input-{key}"))?;
        let mut bar = Bar([0; BAR_MAX]);
        let mut element = Any([0; 4]);
        // SAFETY: the caller's contract. The bar takes its own handle of the entity, and is
        // consumed once. Its id is unset (`0xff`) and owns nothing, so it may be written over
        // with a name that is `'static`.
        unsafe {
            (self.bar)(address(&mut bar), address(&mut { field.entity }));
            // The search bar is named, as the client names its own; `TextInput` is not.
            let offsets = text_input_offsets(self.bar_len);
            if offsets.is_none() {
                if bar.0[BAR_ID] != 0xff {
                    return None;
                }
                bar.0[BAR_ID] = NAME;
                bar.0
                    .as_mut_ptr()
                    .add(BAR_ID + 8)
                    .cast::<crate::hooks::element::SharedString>()
                    .write(crate::hooks::element::SharedString::of(id));
            }
            if let Some((at, _)) = offsets
                && !placeholder.is_empty()
                && bar.0[at] == 0xff
                && let Some(text) = crate::hooks::element::intern(placeholder)
            {
                bar.0
                    .as_mut_ptr()
                    .add(at)
                    .cast::<crate::hooks::element::SharedString>()
                    .write_unaligned(crate::hooks::element::SharedString::of(text));
            }
            (self.into_any)(address(&mut element), address(&mut bar));
        }
        Some(element.0)
    }

    /// Gives the new state `entity` the text `value`, which `TextInput` applies when it draws.
    ///
    /// # Safety
    /// As [`Inputs::draw`], on a build where [`Inputs::holds_value`]; `entity` was just made.
    unsafe fn set_value(&self, entity: &Entity, app: usize, value: &str) -> Option<()> {
        let (_, pending) = text_input_offsets(self.bar_len)?;
        let mut entity = *entity;
        // SAFETY: the caller's contract.
        let state = unsafe { (self.read)(address(&mut entity), app) };
        if state == 0 {
            return None;
        }
        // The client keeps the pointer, so the text is never freed; [`STATES`] bounds how many.
        let text: &'static str = Box::leak(Box::from(value));
        // SAFETY: the state is a live `FieldState` whose `pending_value` is `None` while new,
        // which owns nothing.
        unsafe {
            ((state + pending) as *mut crate::hooks::element::SharedString)
                .write_unaligned(crate::hooks::element::SharedString::of(text));
        }
        Some(())
    }

    /// The text of the state `entity`.
    ///
    /// # Safety
    /// As [`Inputs::draw`]; `entity` is one the constructor wrote and nothing released.
    unsafe fn text(&self, mem: &dyn Memory, entity: &Entity, app: usize) -> Option<String> {
        let mut entity = *entity;
        let mut shared = Shared([0; 24]);
        // SAFETY: the caller's contract; the string is written into 24 bytes.
        unsafe {
            let state = (self.read)(address(&mut entity), app);
            if state == 0 {
                return None;
            }
            (self.value)(address(&mut shared), state);
        }
        let word =
            |at: usize| usize::from_le_bytes(shared.0[at..at + 8].try_into().unwrap_or_default());
        let form = shared.0[0];
        let bytes = match form {
            0..=INLINE => shared.0[1..1 + usize::from(form)].to_vec(),
            STATIC | HEAP => {
                let (mut from, len) = (word(8), word(16));
                if len > TEXT_LIMIT {
                    return None;
                }
                if form == HEAP {
                    from = from.checked_add(COUNTS)?;
                }
                let mut bytes = vec![0; len];
                if len > 0 && !mem.read(from, &mut bytes) {
                    return None;
                }
                bytes
            }
            _ => return None,
        };
        if form == HEAP {
            // SAFETY: the string is ours to drop: a heap form holds one count of its `Arc`,
            // and its text has just been read.
            unsafe { self.release(word(8), word(16)) };
        }
        String::from_utf8(bytes).ok()
    }

    /// Drops one `Arc<str>`.
    ///
    /// # Safety
    /// `arc` is the allocation of an `Arc<str>` of `len` bytes from the client's allocator, and
    /// the caller owns one of its counts.
    unsafe fn release(&self, arc: usize, len: usize) {
        // SAFETY: the caller's contract; an `Arc`'s two counts are its first two words.
        unsafe {
            let strong = &*(arc as *const AtomicUsize);
            if strong.fetch_sub(1, Ordering::Release) != 1 {
                return;
            }
            fence(Ordering::Acquire);
            let weak = &*((arc + 8) as *const AtomicUsize);
            if weak.fetch_sub(1, Ordering::Release) == 1 {
                fence(Ordering::Acquire);
                (self.dealloc)(arc, (COUNTS + len).next_multiple_of(8), 8);
            }
        }
    }
}

/// How far into `ComposerView` the composer's text field is looked for.
const COMPOSER_SCAN: usize = 0x1000;
/// How far into each entity reached from the view a text field is looked for.
const CHILD_SCAN: usize = 0x800;
/// How many entities deep from the view the search goes.
const DEPTH: usize = 3;
/// The most entities one search looks into.
const NODES: usize = 48;
/// How many renders in a row may find no text field before the reader gives up.
const MISSES: u32 = 5;
/// `App`'s entity map, the first argument of the client's `EntityMap::get` (read from the same
/// instructions of [`Inputs::read`] that pass it).
const APP_ENTITIES: usize = 0x28;

/// In a `FieldState`: its `Entity<RichTextState>` (the id, then the words every entity of that
/// type shares), read by the client's `text_get` as `mov eax,[field+0xb0]; mov r8d,[field+0xb4]`
/// (2.0.101321).
const FIELD_RICH: usize = 0xb0;
/// In a `RichTextState`: its text's bytes, a pointer then a length, the two words `text_get`
/// copies the string from (`mov rbx,[state+0x38]; mov rdi,[state+0x40]`, then a copy of `rdi` bytes).
const RICH_TEXT: usize = 0x38;
const RICH_LEN: usize = 0x40;
/// In a `RichTextState`: a pointer to the block that holds the live draft while the composer is
/// typed in (live probe, 2026-12-12: the marker's bytes were at `state+0xb8 -> +0x198 -> +0x0`),
/// where `+0x190`, `+0x198` and `+0x1a0` read as a `String`'s capacity, pointer and length. The
/// `state+0x38` string of a field stays empty for the composer. Not read from the client's code:
/// the triple is trusted only when it reads as a string (see [`ComposerField::rope_text`]).
const RICH_ROPE: usize = 0xb8;
const ROPE_CAP: usize = 0x190;

/// The client's `EntityMap::get(map, id_low, id_high)`: the state behind an entity id, or 0 when
/// there is none. It does not look at the type, which is why it can walk entities of any type.
pub type EntityGet = unsafe extern "C-unwind" fn(usize, u32, u32) -> usize;

/// The instructions at the top of [`Inputs::read`] (2.0.101321) that call the entity map's `get`:
/// `lea rax,[rdx+0x28]; mov edx,[rcx]; mov r8d,[rcx+4]; mov rcx,rax; call rel32`.
const GET_CALL: [u8; 14] = [
    0x48, 0x8D, 0x42, 0x28, 0x8B, 0x11, 0x44, 0x8B, 0x41, 0x04, 0x48, 0x89, 0xC1, 0xE8,
];

/// The entity map's `get`, called by the first instructions of the client's `Entity::read` for a
/// text field (`read`): found by those instructions, `None` on a build where they differ.
pub fn entity_get_called_by(mem: &dyn Memory, read: usize) -> Option<EntityGet> {
    let mut code = [0u8; 0x30];
    if !mem.read(read, &mut code) {
        return None;
    }
    let at = code.windows(GET_CALL.len()).position(|w| w == GET_CALL)? + GET_CALL.len();
    let rel = i32::from_le_bytes(code.get(at..at + 4)?.try_into().ok()?);
    let target = (read + at + 4).checked_add_signed(rel as isize)?;
    mem.word(target)?;
    // SAFETY: the target of the call that passes `App`'s entity map and an entity id, in the
    // client's own `Entity::read`: the function `EntityGet` describes.
    Some(unsafe { std::mem::transmute::<usize, EntityGet>(target) })
}

/// The composer's own text field (P.29, CharacterCounter): its entity found from `ComposerView`
/// by what every `FieldState` entity shares, and its text read as [`Inputs::draw`] reads its own.
///
/// An `Entity` is four words: an id, and what all entities of one type in one app share (the
/// entity map and the type id). The first read makes one reference field with the client's own
/// constructor. A word group that agrees with it in three (the map and the type) and differs in
/// the id is a `FieldState` entity of the same app, whatever else is stored there.
///
/// The composer view's first [`COMPOSER_SCAN`] bytes are searched first. On 2.0.101321 the view
/// does not hold the field itself (live, 2026-12-11), so where the entity map's `get` is known
/// ([`entity_get_called_by`]) the search goes on through the entities the view holds: a group
/// that shares only the reference's map word and whose id is live in the map is an entity of
/// another type, and its state is searched the same way ([`CHILD_SCAN`] bytes, [`DEPTH`] deep,
/// [`NODES`] entities at most). The shallowest match is used; it must be one entity. The path
/// (the offset in each state) is kept and followed on every later read. Reading an entity of
/// another type would abort the client, so only a group that agrees with the reference is ever
/// read as a field; none or several turn the reader off with a reason.
#[derive(Default)]
pub struct ComposerField {
    reference: Option<Entity>,
    /// The offsets from the view to the entity, once found: one for each state on the way.
    path: Option<Vec<usize>>,
    /// The path leads to a `RichTextState` entity (read as its text), not a `FieldState`.
    rich_path: bool,
    /// An entity of the type a `FieldState` holds its text in, once known.
    rich: Option<Entity>,
    get: Option<Option<EntityGet>>,
    misses: u32,
    /// The pointer and length last read from a rich text state, for the log.
    words: Option<(usize, usize)>,
    /// What the rope block held when it was not read as text, for the log.
    diag: String,
    /// The ids of the entities the last [`ComposerField::reached`] found (the view not among them).
    ids: Vec<usize>,
}

/// One entity group seen on the way: where, and what it is.
struct Seen {
    path: Vec<usize>,
    /// The two words that are neither the id nor the shared map word: the type.
    kind: [usize; 2],
}

impl ComposerField {
    /// The first offset of the path found, in the view; `None` before it is.
    pub fn offset(&self) -> Option<usize> {
        self.path.as_ref().and_then(|p| p.first().copied())
    }

    /// How many renders in a row found no field yet.
    pub fn misses(&self) -> u32 {
        self.misses
    }

    /// What the last read of a rich text state saw: its text pointer and length.
    pub fn words(&self) -> Option<(usize, usize)> {
        self.words
    }

    /// The state of the `RichTextState` entity the path leads to, once [`ComposerField::read`]
    /// has found it: the pointer the client's entity map holds for it. `None` for a path to a
    /// `FieldState`, or when the entity is gone.
    ///
    /// # Safety
    /// As [`ComposerField::read`].
    pub unsafe fn rich_state(&self, mem: &dyn Memory, view: usize, app: usize) -> Option<usize> {
        let (path, Some(Some(get)), true) = (self.path.as_ref()?, self.get, self.rich_path) else {
            return None;
        };
        let mut base = view;
        for (n, at) in path.iter().enumerate() {
            let words = Self::quad(mem, base, *at)?;
            // SAFETY: the caller's contract; the words are an entity found by its type.
            let state =
                unsafe { get(app + APP_ENTITIES, words[0] as u32, (words[0] >> 32) as u32) };
            if state == 0 {
                return None;
            }
            if n + 1 == path.len() {
                return Some(state);
            }
            base = state;
        }
        None
    }

    /// What the rope block held on the last read of an empty `state+0x38` string.
    pub fn rope(&self) -> &str {
        &self.diag
    }

    /// The path found, `+0x18` or `+0x18 -> +0x40`; `None` before it is.
    pub fn describe(&self) -> Option<String> {
        let path = self.path.as_ref()?;
        let path = path
            .iter()
            .map(|at| format!("+{at:#x}"))
            .collect::<Vec<_>>()
            .join(" -> ");
        Some(if self.rich_path {
            format!("{path}, rich text state")
        } else {
            path
        })
    }

    /// The same four words read from `base + at`.
    fn quad(mem: &dyn Memory, base: usize, at: usize) -> Option<[usize; 4]> {
        Some([
            mem.word(base + at)?,
            mem.word(base + at + 8)?,
            mem.word(base + at + 16)?,
            mem.word(base + at + 24)?,
        ])
    }

    /// Whether `words` is a `FieldState` entity like `with`: three words equal, one id differing.
    fn agrees(words: &[usize; 4], with: &Entity) -> bool {
        let same = words.iter().zip(with.0).filter(|(a, b)| **a == *b).count();
        same == 3 && words.iter().zip(with.0).any(|(a, b)| *a != b && *a != 0)
    }

    /// The type of an entity of another type in the same app: it shares one nonzero word
    /// (the entity map) with `with`, has an id, and differs in the rest.
    fn other_kind(words: &[usize; 4], with: &Entity) -> Option<[usize; 2]> {
        let shared: Vec<usize> = (1..4)
            .filter(|&i| words[i] == with.0[i] && words[i] > 0xffff)
            .collect();
        let [map] = shared[..] else {
            return None;
        };
        (words[0] != 0 && words[0] != with.0[0]).then(|| {
            let mut rest = (1..4).filter(|&i| i != map).map(|i| words[i]);
            [rest.next().unwrap_or(0), rest.next().unwrap_or(0)]
        })
    }

    /// Looks for the field in the state `view`: the shallowest entity that agrees with
    /// `reference`, or why none was found.
    ///
    /// # Safety
    /// As [`ComposerField::read`]; `get` is the client's `EntityMap::get`.
    unsafe fn search(
        mem: &dyn Memory,
        get: Option<EntityGet>,
        view: usize,
        app: usize,
        reference: &Entity,
        rich: Option<&Entity>,
    ) -> Result<(Vec<usize>, bool), String> {
        let mut level: Vec<(usize, Vec<usize>)> = vec![(view, Vec::new())];
        let mut ids: Vec<usize> = Vec::new();
        let mut seen: Vec<Seen> = Vec::new();
        let mut looked = 0usize;
        for depth in 0..=DEPTH {
            let scan = if depth == 0 {
                COMPOSER_SCAN
            } else {
                CHILD_SCAN
            };
            let mut found: Vec<(usize, Vec<usize>, bool)> = Vec::new();
            let mut next = Vec::new();
            for (base, path) in &level {
                looked += 1;
                for at in (0..scan).step_by(8) {
                    let Some(words) = Self::quad(mem, *base, at) else {
                        continue;
                    };
                    let mut here = path.clone();
                    here.push(at);
                    let is_rich = rich.is_some_and(|r| Self::agrees(&words, r));
                    if is_rich || Self::agrees(&words, reference) {
                        if !found.iter().any(|(id, _, _)| *id == words[0]) {
                            found.push((words[0], here, is_rich));
                        }
                    } else if let (Some(get), Some(kind)) =
                        (get, Self::other_kind(&words, reference))
                        && depth < DEPTH
                        && !ids.contains(&words[0])
                        && looked + next.len() < NODES
                    {
                        // SAFETY: the caller's contract; `app` is the render's own.
                        let state = unsafe {
                            get(app + APP_ENTITIES, words[0] as u32, (words[0] >> 32) as u32)
                        };
                        if state != 0 {
                            ids.push(words[0]);
                            seen.push(Seen {
                                path: here.clone(),
                                kind,
                            });
                            next.push((state, here));
                        }
                    }
                }
            }
            match &found[..] {
                [] => {}
                [(_, path, is_rich)] => return Ok((path.clone(), *is_rich)),
                several => {
                    return Err(format!(
                        "several text field entities in the composer view, at {:x?}",
                        several.iter().map(|(_, p, _)| p).collect::<Vec<_>>()
                    ));
                }
            }
            level = next;
        }
        let mut kinds: Vec<([usize; 2], usize, &Vec<usize>)> = Vec::new();
        for s in &seen {
            match kinds.iter_mut().find(|k| k.0 == s.kind) {
                Some(k) => k.1 += 1,
                None => kinds.push((s.kind, 1, &s.path)),
            }
        }
        let mut why = if get.is_some() {
            format!(
                "no text field entity in the composer view or the {} entities it reaches",
                seen.len()
            )
        } else {
            format!(
                "no text field entity in the first {COMPOSER_SCAN:#x} bytes of the composer view"
            )
        };
        if !kinds.is_empty() {
            why += "; reached types (a, b, count, first path): ";
            let list: Vec<String> = kinds
                .iter()
                .take(12)
                .map(|(k, n, p)| format!("{:x}/{:x} x{n} {p:x?}", k[0], k[1]))
                .collect();
            why += &list.join(", ");
        }
        Err(why)
    }

    /// Every entity state reached from `view` through entities of other types (depth at most
    /// `depth`, at most `nodes` states), the view first, each with a label naming the offsets and
    /// type words on the way: what the composer probe searches for the draft.
    ///
    /// # Safety
    /// As [`ComposerField::read`].
    pub unsafe fn reached(
        &mut self,
        inputs: &Inputs,
        mem: &dyn Memory,
        view: usize,
        app: usize,
        window: usize,
        (depth, nodes, scan): (usize, usize, usize),
    ) -> Result<Vec<(String, usize)>, String> {
        if app == 0 || window == 0 {
            return Err("no app or window in the render".to_owned());
        }
        let reference = match self.reference {
            Some(r) => r,
            None => {
                let mut entity = Entity([0; 4]);
                // SAFETY: the caller's contract.
                unsafe { (inputs.new)(address(&mut entity), app, window) };
                self.reference = Some(entity);
                entity
            }
        };
        let get = *self
            .get
            .get_or_insert_with(|| entity_get_called_by(mem, inputs.read as usize));
        let get = get.ok_or("the entity map's get is not known in this client")?;
        let mut out = vec![("view".to_owned(), view)];
        let mut ids: Vec<usize> = Vec::new();
        let mut from = 0;
        for _ in 0..depth {
            let upto = out.len();
            for index in from..upto {
                let (label, base) = out[index].clone();
                for at in (0..scan).step_by(8) {
                    let Some(words) = Self::quad(mem, base, at) else {
                        continue;
                    };
                    let Some(kind) = Self::other_kind(&words, &reference) else {
                        continue;
                    };
                    if ids.contains(&words[0]) || out.len() >= nodes {
                        continue;
                    }
                    // SAFETY: the caller's contract; `app` is the render's own.
                    let state = unsafe {
                        get(app + APP_ENTITIES, words[0] as u32, (words[0] >> 32) as u32)
                    };
                    if state != 0 {
                        ids.push(words[0]);
                        out.push((
                            format!("{label} +{at:#x} => ent {:x}/{:x}", kind[0], kind[1]),
                            state,
                        ));
                    }
                }
            }
            from = upto;
        }
        // The entities found are kept across calls: a call made while the editor is being updated
        // does not reach it (its slot in the entity map is empty then), and its id must not be
        // forgotten for that.
        for id in ids {
            if !self.ids.contains(&id) && self.ids.len() < 256 {
                self.ids.push(id);
            }
        }
        Ok(out)
    }

    /// The entity a `FieldState` keeps its text in (a `RichTextState`), as a pattern for
    /// [`ComposerField::agrees`]: the words at [`FIELD_RICH`] of the state of the reference field,
    /// when they are an entity of another type in the same app.
    ///
    /// # Safety
    /// As [`ComposerField::read`]; `reference` was made by the client's constructor.
    unsafe fn rich_type(
        inputs: &Inputs,
        mem: &dyn Memory,
        reference: &Entity,
        app: usize,
    ) -> Option<Entity> {
        let mut entity = *reference;
        // SAFETY: the caller's contract.
        let state = unsafe { (inputs.read)(address(&mut entity), app) };
        if state == 0 {
            return None;
        }
        let words = Self::quad(mem, state, FIELD_RICH)?;
        Self::other_kind(&words, reference)?;
        Some(Entity(words))
    }

    /// The draft held behind `state + RICH_ROPE`: a block whose [`ROPE_CAP`] words read as a
    /// `String` (capacity, pointer, length). `None`, with the words in `diag`, unless they do:
    /// the length at most the capacity and [`TEXT_LIMIT`], and that many readable bytes of UTF-8.
    fn rope_text(mem: &dyn Memory, state: usize, diag: &mut String) -> Option<String> {
        let block = mem.word(state + RICH_ROPE)?;
        if block <= 0xffff {
            return None;
        }
        let word = |at: usize| mem.word(block + at);
        let (cap, ptr, len) = (word(ROPE_CAP)?, word(ROPE_CAP + 8)?, word(ROPE_CAP + 16)?);
        *diag = format!("rope block {block:#x}: cap {cap:#x}, pointer {ptr:#x}, length {len:#x}");
        if len > cap || len > TEXT_LIMIT {
            return None;
        }
        let mut text = vec![0; len];
        if len > 0 && !mem.read(ptr, &mut text) {
            return None;
        }
        String::from_utf8(text).ok()
    }

    /// The text of the `RichTextState` entity `id`: `state + RICH_TEXT` points at its bytes, and
    /// `state + RICH_LEN` is their count, as the client's own `text_get` reads them. `None` when
    /// the entity is gone or the bytes are not readable text.
    ///
    /// # Safety
    /// As [`ComposerField::read`]; the entity of `id` is a `RichTextState` (checked by its type
    /// words by the caller).
    unsafe fn rich_text(
        mem: &dyn Memory,
        get: EntityGet,
        app: usize,
        id: usize,
        words: &mut Option<(usize, usize)>,
        diag: &mut String,
    ) -> Option<String> {
        // SAFETY: the caller's contract.
        let state = unsafe { get(app + APP_ENTITIES, id as u32, (id >> 32) as u32) };
        if state == 0 {
            return None;
        }
        let (bytes, len) = (mem.word(state + RICH_TEXT)?, mem.word(state + RICH_LEN)?);
        *words = Some((bytes, len));
        if len == 0 {
            return Self::rope_text(mem, state, diag);
        }
        if len > TEXT_LIMIT {
            return None;
        }
        let mut text = vec![0; len];
        if len > 0 && !mem.read(bytes, &mut text) {
            return None;
        }
        String::from_utf8(text).ok()
    }

    /// The draft in the composer whose view is at `view`, during that view's render.
    /// `Ok(None)` when nothing can be read this time (the entity is gone, or not found yet).
    ///
    /// # Safety
    /// As [`Inputs::draw`]; `view` is the render's `&mut self`, and `app` and `window` are the
    /// render's own.
    pub unsafe fn read(
        &mut self,
        inputs: &Inputs,
        mem: &dyn Memory,
        view: usize,
        app: usize,
        window: usize,
    ) -> Result<Option<String>, String> {
        if app == 0 || window == 0 {
            return Err("no app or window in the render".to_owned());
        }
        let reference = match self.reference {
            Some(r) => r,
            None => {
                let mut entity = Entity([0; 4]);
                // SAFETY: the caller's contract.
                unsafe { (inputs.new)(address(&mut entity), app, window) };
                self.reference = Some(entity);
                entity
            }
        };
        let get = *self
            .get
            .get_or_insert_with(|| entity_get_called_by(mem, inputs.read as usize));
        if self.rich.is_none() && get.is_some() {
            // SAFETY: the caller's contract; the reference was made by the client's constructor.
            self.rich = unsafe { Self::rich_type(inputs, mem, &reference, app) };
        }
        if self.path.is_none() {
            // SAFETY: the caller's contract.
            match unsafe { Self::search(mem, get, view, app, &reference, self.rich.as_ref()) } {
                Ok((path, rich)) => {
                    self.path = Some(path);
                    self.rich_path = rich;
                    self.misses = 0;
                }
                // A composer may be drawn before its field exists: the first renders may find none.
                Err(why) if why.starts_with("no text field") => {
                    self.misses += 1;
                    return if self.misses >= MISSES {
                        Err(why)
                    } else {
                        Ok(None)
                    };
                }
                Err(why) => return Err(why),
            }
        }
        // Follows the path found; a break in it (the entity is gone) is nothing to read now.
        let Some(path) = self.path.clone() else {
            return Ok(None);
        };
        let mut base = view;
        for (n, at) in path.iter().enumerate() {
            let Some(words) = Self::quad(mem, base, *at) else {
                return Ok(None);
            };
            if n + 1 == path.len() {
                if self.rich_path {
                    let (Some(rich), Some(get)) = (self.rich.as_ref(), get) else {
                        return Ok(None);
                    };
                    if !Self::agrees(&words, rich) {
                        return Ok(None);
                    }
                    // SAFETY: the caller's contract; the entity agrees with the type a field of
                    // this client holds its text in.
                    return Ok(unsafe {
                        Self::rich_text(mem, get, app, words[0], &mut self.words, &mut self.diag)
                    });
                }
                if !Self::agrees(&words, &reference) {
                    return Ok(None);
                }
                // SAFETY: the caller's contract; the entity agrees with a field this client made.
                return Ok(unsafe { inputs.text(mem, &Entity(words), app) });
            }
            let Some(get) = get else {
                return Ok(None);
            };
            // SAFETY: the caller's contract.
            let state =
                unsafe { get(app + APP_ENTITIES, words[0] as u32, (words[0] >> 32) as u32) };
            if state == 0 {
                return Ok(None);
            }
            base = state;
        }
        Ok(None)
    }
}

#[cfg(test)]
pub(crate) mod stand_in {
    //! A client with input states: [`type_into`] is the user.

    use super::*;
    use std::cell::{Cell, RefCell};

    thread_local! {
        /// The text of each state made, by its id less one.
        pub static STATES_MADE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        /// The size of each heap string freed.
        pub static FREED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
        /// Makes `value` hand out a string form PhoeCord does not know.
        pub static OTHER_STRING: Cell<bool> = const { Cell::new(false) };
    }

    pub fn type_into(state: usize, text: &str) {
        STATES_MADE.with(|s| s.borrow_mut()[state] = text.to_string());
    }

    pub fn made() -> Vec<String> {
        STATES_MADE.with(|s| s.borrow().clone())
    }

    unsafe extern "C-unwind" fn new(out: usize, app: usize, window: usize) {
        assert_eq!(app, 0xA99);
        let id = STATES_MADE.with(|s| {
            s.borrow_mut().push(String::new());
            s.borrow().len()
        });
        // SAFETY: the code under test passes four words for the entity.
        unsafe { (out as *mut [usize; 4]).write([id, window, 0x1D, 0x2D]) };
    }

    unsafe extern "C-unwind" fn read(entity: usize, app: usize) -> usize {
        assert_eq!(app, 0xA99);
        // SAFETY: an entity `new` wrote.
        unsafe { (entity as *const usize).read() }
    }

    unsafe extern "C-unwind" fn value(out: usize, state: usize) {
        let text = STATES_MADE.with(|s| s.borrow()[state - 1].clone());
        let mut bytes = [0u8; 24];
        if OTHER_STRING.get() {
            bytes[0] = 0x1a;
        } else if text.len() <= usize::from(INLINE) {
            bytes[0] = text.len() as u8;
            bytes[1..1 + text.len()].copy_from_slice(text.as_bytes());
        } else {
            // An `Arc<str>`: strong 1, weak 1, the text. Never really freed.
            let mut arc = vec![0u64; (COUNTS + text.len()).div_ceil(8)];
            (arc[0], arc[1]) = (1, 1);
            // SAFETY: the vector has room for the text behind the counts.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    text.as_ptr(),
                    arc.as_mut_ptr().cast::<u8>().add(COUNTS),
                    text.len(),
                );
            }
            let arc = Box::leak(arc.into_boxed_slice()).as_ptr() as usize;
            bytes[0] = HEAP;
            bytes[8..16].copy_from_slice(&arc.to_le_bytes());
            bytes[16..24].copy_from_slice(&text.len().to_le_bytes());
        }
        // SAFETY: the code under test passes 24 bytes.
        unsafe { (out as *mut [u8; 24]).write(bytes) };
    }

    unsafe extern "C-unwind" fn bar(out: usize, entity: usize) {
        // SAFETY: an entity `new` wrote, and a slot of `BAR_MAX` bytes.
        unsafe {
            (out as *mut u8).write_bytes(0, BAR_MAX);
            (out as *mut usize).write((entity as *const usize).read());
            (out as *mut u8).add(BAR_ID).write(0xff);
        }
    }

    unsafe extern "C-unwind" fn into_any(out: usize, bar: usize) {
        // SAFETY: a bar `bar` wrote, and four words.
        unsafe {
            let state = (bar as *const usize).read();
            assert_eq!(*(bar as *const u8).add(BAR_ID), NAME, "the bar is named");
            let text = *((bar + BAR_ID + 16) as *const usize);
            let len = *((bar + BAR_ID + 24) as *const usize);
            let id = std::slice::from_raw_parts(text as *const u8, len);
            assert_eq!(id, b"phoecord-input-1");
            (out as *mut [usize; 4]).write([0x1B, state, 0x3B, 0]);
        }
    }

    unsafe extern "C-unwind" fn dealloc(_: usize, size: usize, align: usize) {
        assert_eq!(align, 8);
        FREED.with(|f| f.borrow_mut().push(size));
    }

    pub const INPUTS: Inputs = Inputs {
        new,
        bar,
        into_any,
        read,
        value,
        dealloc,
        bar_len: 0xe8,
    };

    /// Reads any address: the stand-ins' strings.
    pub struct All;

    impl Memory for All {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            // SAFETY: the tests read only the leaked strings of `value`.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::stand_in::{All, FREED, INPUTS, OTHER_STRING, made, type_into};
    use super::*;

    const AT: Draw = Draw {
        app: 0xA99,
        window: 0x11,
    };

    /// One draw of field 1: the element's state number and what `on_change` was told.
    fn draw(fields: &mut Fields, at: Draw, value: &str) -> (Option<usize>, Option<String>) {
        let mut told = None;
        // SAFETY: the functions are the stand-ins.
        let element = unsafe {
            INPUTS.draw(&All, fields, at, 1, value, "", |text| {
                told = Some(text.to_string());
            })
        };
        (element.map(|e| e[1]), told)
    }

    #[test]
    fn a_field_is_made_once_with_its_value_and_reports_what_is_typed() {
        let mut fields = Fields::default();
        assert_eq!(draw(&mut fields, AT, "abc"), (Some(1), None));
        assert_eq!(draw(&mut fields, AT, "abc"), (Some(1), None));
        type_into(0, "abcd");
        assert_eq!(
            draw(&mut fields, AT, "abc"),
            (Some(1), Some("abcd".to_string()))
        );
        // The caller took it, or refused it: neither is a new field or a new change.
        assert_eq!(draw(&mut fields, AT, "abcd"), (Some(1), None));
        type_into(0, "abcdx");
        assert_eq!(draw(&mut fields, AT, "abcd").1.as_deref(), Some("abcdx"));
        assert_eq!(draw(&mut fields, AT, "abcd"), (Some(1), None));
        assert_eq!(made(), ["abcdx"]);
        assert_eq!(draw(&mut fields, AT, "abcdx"), (Some(1), None));
    }

    #[test]
    fn a_value_the_caller_changes_or_another_window_makes_a_new_state() {
        let mut fields = Fields::default();
        draw(&mut fields, AT, "one");
        assert_eq!(draw(&mut fields, AT, "reset"), (Some(2), None));
        let other = Draw { window: 0x22, ..AT };
        assert_eq!(draw(&mut fields, other, "reset"), (Some(3), None));
        assert_eq!(made(), ["", "", ""], "a new field is empty");
    }

    #[test]
    fn a_window_opened_again_reuses_a_blank_state_and_never_shows_what_was_typed_before() {
        let mut fields = Fields::default();
        for opening in 1..500 {
            fields.opened(1, opening);
            assert_eq!(draw(&mut fields, AT, ""), (Some(1), None), "{opening}");
        }
        // Typed and never drawn since: the window went with the next click.
        type_into(0, "secret");
        fields.opened(1, 500);
        assert_eq!(
            draw(&mut fields, AT, ""),
            (Some(2), None),
            "a new, blank one"
        );
        // Typed and drawn, then the window is opened again.
        type_into(1, "abc");
        assert_eq!(draw(&mut fields, AT, "").1.as_deref(), Some("abc"));
        fields.opened(1, 501);
        assert_eq!(draw(&mut fields, AT, ""), (Some(3), None));
        type_into(2, "x");
        assert_eq!(draw(&mut fields, AT, "").1.as_deref(), Some("x"));
    }

    #[test]
    fn a_long_text_is_read_from_its_arc_which_is_then_freed() {
        let mut fields = Fields::default();
        let long = "ф".repeat(20);
        draw(&mut fields, AT, "");
        type_into(0, &long);
        assert_eq!(draw(&mut fields, AT, "").1, Some(long));
        // Two counts and 40 bytes; the inline reads free nothing.
        assert_eq!(FREED.with(|f| f.borrow().clone()), [56]);
    }

    #[test]
    fn an_unknown_string_a_text_too_long_or_too_many_states_draw_nothing() {
        let mut fields = Fields::default();
        OTHER_STRING.set(true);
        assert_eq!(draw(&mut fields, AT, "a"), (None, None));
        OTHER_STRING.set(false);
        let too_long = "a".repeat(TEXT_LIMIT + 1);
        assert_eq!(draw(&mut fields, AT, &too_long), (None, None));
        assert_eq!(draw(&mut fields, Draw { app: 0, ..AT }, "a"), (None, None));
        for i in fields.made..STATES {
            assert!(draw(&mut fields, AT, &i.to_string()).0.is_some(), "{i}");
        }
        assert_eq!(draw(&mut fields, AT, "one more"), (None, None));
    }

    #[test]
    fn the_search_bar_is_sized_per_build_and_never_over_the_buffer() {
        assert_eq!(bar_len_for_build(Some("0.1.0.2208")), Some(0xe8));
        assert_eq!(bar_len_for_build(Some("0.1.0.2498")), Some(0x2f8));
        assert_eq!(bar_len_for_build(Some("0.1.0.9999")), None);
        assert_eq!(bar_len_for_build(None), None);
        const { assert!(TEXT_INPUT_LEN <= BAR_MAX) };
        // A build whose bar is larger than the buffer draws nothing rather than overflow it.
        let mut fields = Fields::default();
        let too_big = Inputs {
            bar_len: BAR_MAX + 8,
            ..INPUTS
        };
        // SAFETY: the stand-ins are the "client"; a draw with this build's `AT`.
        let drawn = unsafe { too_big.draw(&All, &mut fields, AT, 1, "", "", |_| ()) };
        assert!(drawn.is_none());
    }

    mod text_input {
        use super::*;
        use std::cell::RefCell;

        thread_local! {
            /// Each state: room for a `FieldState` up to past `pending_value`.
            static STATES_2498: RefCell<Vec<&'static mut [u64; 16]>> = RefCell::default();
            static COMMITTED: RefCell<String> = RefCell::default();
            static SHOWN: RefCell<String> = RefCell::default();
        }

        unsafe extern "C-unwind" fn read(_: usize, _: usize) -> usize {
            let state: &'static mut [u64; 16] = Box::leak(Box::new([u64::MAX; 16]));
            STATES_2498.with(|s| {
                let mut s = s.borrow_mut();
                if s.is_empty() {
                    s.push(state);
                }
                s[0].as_ptr() as usize
            })
        }

        unsafe extern "C-unwind" fn value(out: usize, _: usize) {
            let text = COMMITTED.with(|c| c.borrow().clone());
            let mut bytes = [0u8; 24];
            bytes[0] = text.len() as u8;
            bytes[1..1 + text.len()].copy_from_slice(text.as_bytes());
            // SAFETY: the code under test passes 24 bytes.
            unsafe { (out as *mut [u8; 24]).write(bytes) };
        }

        unsafe extern "C-unwind" fn bar(out: usize, _: usize) {
            // SAFETY: a slot of `BAR_MAX` bytes.
            unsafe { (out as *mut u8).write_bytes(0xff, BAR_MAX) };
        }

        unsafe extern "C-unwind" fn into_any(out: usize, bar: usize) {
            // SAFETY: a bar `bar` wrote, four words, and a `'static` placeholder if set.
            unsafe {
                if *((bar + PLACEHOLDER) as *const u8) == 0x18 {
                    let text = ((bar + PLACEHOLDER + 8) as *const usize).read_unaligned();
                    let len = ((bar + PLACEHOLDER + 16) as *const usize).read_unaligned();
                    let text = std::slice::from_raw_parts(text as *const u8, len);
                    SHOWN.with(|s| *s.borrow_mut() = String::from_utf8_lossy(text).into_owned());
                }
                (out as *mut [usize; 4]).write([0x1B, 1, 0x3B, 0]);
            }
        }

        fn pending() -> String {
            STATES_2498.with(|s| {
                let at = s.borrow()[0].as_ptr() as usize + PENDING_VALUE;
                // SAFETY: the string `set_value` wrote.
                unsafe {
                    let text = ((at + 8) as *const usize).read();
                    let len = ((at + 16) as *const usize).read();
                    let text = std::slice::from_raw_parts(text as *const u8, len);
                    String::from_utf8_lossy(text).into_owned()
                }
            })
        }

        #[test]
        fn a_new_field_is_given_its_value_and_an_early_empty_read_changes_nothing() {
            let inputs = Inputs {
                read,
                value,
                bar,
                into_any,
                bar_len: TEXT_INPUT_LEN,
                ..INPUTS
            };
            let mut fields = Fields::default();
            let mut draw = |value: &str, placeholder: &str| {
                let mut told = None;
                // SAFETY: the stand-ins.
                let drawn = unsafe {
                    inputs.draw(&All, &mut fields, AT, 1, value, placeholder, |text| {
                        told = Some(text.to_string());
                    })
                };
                assert!(drawn.is_some());
                told
            };
            assert_eq!(draw("abc", "(empty)"), None);
            assert_eq!(pending(), "abc");
            assert_eq!(SHOWN.with(|s| s.borrow().clone()), "(empty)");
            assert_eq!(draw("abc", ""), None, "not applied yet: not cleared");
            COMMITTED.with(|c| *c.borrow_mut() = "abc".into());
            assert_eq!(draw("abc", ""), None);
            COMMITTED.with(|c| c.borrow_mut().clear());
            assert_eq!(draw("abc", ""), Some(String::new()), "the user cleared it");
        }
    }
}

#[cfg(test)]
mod composer_walk_tests {
    //! `ComposerField` reaching a text field through another entity.

    use super::stand_in::{INPUTS, type_into};
    use super::*;

    /// Reads only the ranges it is given, as unmapped pages would refuse the rest.
    struct Ranges(Vec<std::ops::Range<usize>>);

    impl Ranges {
        fn one(range: std::ops::Range<usize>) -> Self {
            Ranges(std::iter::once(range).collect())
        }
    }

    impl Memory for Ranges {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            self.0
                .iter()
                .any(|r| addr >= r.start && addr + buf.len() <= r.end)
                && super::stand_in::All.read(addr, buf)
        }
    }

    thread_local! {
        static CHILD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static RICH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static FIELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The stand-in entity map: id (low 7, high 5) is the child state; any other id is gone.
    unsafe extern "C-unwind" fn get(map: usize, low: u32, high: u32) -> usize {
        assert_eq!(map, 0xA99 + APP_ENTITIES);
        if (low, high) == (7, 5) {
            CHILD.get()
        } else if (low, high) == (9, 0) {
            RICH.get()
        } else {
            0
        }
    }

    const MAP: usize = 0x11_0000;

    /// A view holding an entity of another type at 0x10, whose state holds the field at 0x20;
    /// both are as large as the search reads, so neither is read into the other.
    fn world() -> (Vec<usize>, Vec<usize>, Ranges) {
        let mut first = [0usize; 4];
        // SAFETY: the stand-in constructor writes four words.
        unsafe { (INPUTS.new)((&raw mut first) as usize, 0xA99, MAP) };
        let mut child = vec![0usize; 0x200];
        child[4..8].copy_from_slice(&first);
        CHILD.set(child.as_ptr() as usize);
        let mut view = vec![0usize; 0x200];
        view[..8].copy_from_slice(&[1, 2, 0x5_0000_0007, MAP, 0xAA, 0xBB, 0, 0]);
        let (v, c) = (view.as_ptr() as usize, child.as_ptr() as usize);
        (view, child, Ranges(vec![v..v + 0x1000, c..c + 0x1000]))
    }

    #[test]
    fn a_field_inside_another_entity_is_found_by_its_path_and_read() {
        let (view, _child, mem) = world();
        type_into(0, "deep");
        let mut field = ComposerField {
            get: Some(Some(get)),
            ..ComposerField::default()
        };
        let v = view.as_ptr() as usize;
        // SAFETY: stand-ins.
        let text = unsafe { field.read(&INPUTS, &mem, v, 0xA99, MAP) };
        assert_eq!(text, Ok(Some("deep".to_owned())));
        assert_eq!(field.describe().as_deref(), Some("+0x10 -> +0x20"));
        type_into(0, "deeper");
        // SAFETY: stand-ins.
        let text = unsafe { field.read(&INPUTS, &mem, v, 0xA99, MAP) };
        assert_eq!(text, Ok(Some("deeper".to_owned())));
    }

    #[test]
    fn no_field_anywhere_gives_up_after_a_few_renders_naming_what_it_reached() {
        let (view, mut child, mem) = world();
        child[4] = 0;
        let mut field = ComposerField {
            get: Some(Some(get)),
            ..ComposerField::default()
        };
        let v = view.as_ptr() as usize;
        for _ in 1..MISSES {
            // SAFETY: stand-ins.
            let text = unsafe { field.read(&INPUTS, &mem, v, 0xA99, MAP) };
            assert_eq!(text, Ok(None));
        }
        // SAFETY: stand-ins.
        let why = unsafe { field.read(&INPUTS, &mem, v, 0xA99, MAP) }.unwrap_err();
        assert!(
            why.starts_with("no text field entity in the composer view or the 1 entities"),
            "{why}"
        );
        assert!(why.contains("aa/bb x1 [10]"), "{why}");
    }

    #[test]
    fn reached_lists_the_view_and_each_entity_of_another_type_with_its_path() {
        let (view, child, mem) = world();
        let mut field = ComposerField {
            get: Some(Some(get)),
            ..ComposerField::default()
        };
        // SAFETY: stand-ins.
        let nodes = unsafe {
            field.reached(
                &INPUTS,
                &mem,
                view.as_ptr() as usize,
                0xA99,
                MAP,
                (3, 10, 0x400),
            )
        }
        .unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].0, "view");
        assert_eq!(nodes[1].0, "view +0x10 => ent aa/bb");
        assert_eq!(nodes[1].1, child.as_ptr() as usize);
    }

    /// The stand-in `FieldState` read: a state holding its rich text entity at `FIELD_RICH`.
    unsafe extern "C-unwind" fn field_read(_: usize, _: usize) -> usize {
        FIELD.get()
    }

    #[test]
    fn a_rich_text_state_is_found_by_the_type_a_field_holds_and_read_from_its_bytes() {
        let (view, mut child, mem) = world();
        child[4..8].copy_from_slice(&[9, MAP, 0xCC, 0xDD]);
        // A field's state, whose rich text entity is another type of the same app.
        let mut field = vec![0usize; 0x200];
        field[FIELD_RICH / 8..FIELD_RICH / 8 + 4].copy_from_slice(&[4, MAP, 0xCC, 0xDD]);
        FIELD.set(field.as_ptr() as usize);
        // The rich text state: its bytes and their count.
        let text = "draft".to_owned();
        let mut state = vec![0usize; 0x200];
        state[RICH_TEXT / 8] = text.as_ptr() as usize;
        state[RICH_LEN / 8] = text.len();
        RICH.set(state.as_ptr() as usize);
        let ranges = {
            let Ranges(mut r) = mem;
            let (f, s, t) = (
                field.as_ptr() as usize,
                state.as_ptr() as usize,
                text.as_ptr() as usize,
            );
            r.extend([f..f + 0x1000, s..s + 0x1000, t..t + text.len()]);
            Ranges(r)
        };
        let inputs = Inputs {
            read: field_read,
            ..INPUTS
        };
        let mut found = ComposerField {
            get: Some(Some(get)),
            ..ComposerField::default()
        };
        let v = view.as_ptr() as usize;
        // SAFETY: stand-ins.
        let got = unsafe { found.read(&inputs, &ranges, v, 0xA99, MAP) };
        assert_eq!(got, Ok(Some("draft".to_owned())));
        assert_eq!(
            found.describe().as_deref(),
            Some("+0x10 -> +0x20, rich text state")
        );
    }

    #[test]
    fn an_empty_state_string_falls_back_to_the_string_in_the_rope_block() {
        let text = "typed".to_owned();
        let mut block = vec![0usize; 0x100];
        block[ROPE_CAP / 8..ROPE_CAP / 8 + 3].copy_from_slice(&[8, text.as_ptr() as usize, 5]);
        let mut state = vec![0usize; 0x200];
        state[RICH_ROPE / 8] = block.as_ptr() as usize;
        let (s, b, t) = (
            state.as_ptr() as usize,
            block.as_ptr() as usize,
            text.as_ptr() as usize,
        );
        let mem = Ranges(vec![s..s + 0x1000, b..b + 0x800, t..t + 5]);
        let mut diag = String::new();
        assert_eq!(
            ComposerField::rope_text(&mem, s, &mut diag).as_deref(),
            Some("typed")
        );
        // A length over the capacity is no string.
        block[ROPE_CAP / 8 + 2] = 9;
        assert_eq!(ComposerField::rope_text(&mem, s, &mut diag), None);
        assert!(diag.contains("length 0x9"), "{diag}");
    }

    #[test]
    fn the_entity_maps_get_is_read_from_the_calls_of_the_clients_read() {
        // `lea rax,[rdx+0x28]; mov edx,[rcx]; mov r8d,[rcx+4]; mov rcx,rax; call +0x20` at 4.
        let mut code = vec![0x56, 0x57, 0x48, 0x83];
        code.extend(GET_CALL);
        code.extend(0x20i32.to_le_bytes());
        code.resize(0x100, 0);
        let at = code.as_ptr() as usize;
        let mem = Ranges::one(at..at + 0x100);
        let got = entity_get_called_by(&mem, at).map(|f| f as usize);
        assert_eq!(got, Some(at + 4 + GET_CALL.len() + 4 + 0x20));
        code[6] = 0;
        let mem = Ranges::one(at..at + 0x100);
        assert!(entity_get_called_by(&mem, at).is_none());
    }
}
