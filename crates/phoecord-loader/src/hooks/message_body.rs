//! The message row's body on 2.0.x (`discord_desktop_message_row::chat::row_body::Lowered`):
//! MessageLogger's red text and earlier versions where the message's text really is.
//!
//! The reference mod `MessageRow::render`, which the row hooks wrap, does not draw the message's content:
//! it moves a `Lowered` value into a `gpui::view::ViewElement<Lowered>`, and the body's elements
//! (the markdown text among them) are made only when GPUI lays the row out, by one of the closures
//! `phoecord_sigs::table::body` finds ([`View::MessageBody`] and the two after it). So when the
//! row's render returns its element holds no text: `header_name::find_text` cannot find the
//! message's text there ("the message's text was not found in its row"), and a text colour on a
//! wrapper around the row loses to the colour the body's own `Div`s set (the red text stayed
//! white live on Stable 2.0.101321, 2026-12-13).
//!
//! So the row hook ([`super::row_ui`]) looks for the body's view element in the row's element (it
//! keeps the body's type name, `(pointer, length)`, right after the value), and asks ([`ask`]) for
//! what the body should get under the body's key: the bytes of its `Lowered`, which the closures
//! move unchanged. When a closure renders that body ([`BodyHook`]), the asked for is done to the
//! body's own element: the earlier versions above it, and for the red text the colour written into
//! every `Div` of the body ([`DivStyle`]), over the colour the client gave it, with a red wrapper
//! for whatever inherits. Without a body hook or a body in the row the row hook does as before.
//!
//! [`OUTLINE_VAR`] logs the element of one body, and of the first one asked for, as vtable RVAs,
//! for the next look. Live on Stable 2.0.101321 (2026-12-13): the body is found and coloured;
//! the asks are kept for every later draw of the body and the earlier versions go into the
//! text's column.

use super::abi::Memory;
use super::element::{self, Block, Builders, Child, Composed};
use super::guard::LogFn;
use super::header_name::{self, Image, Node};
use super::kit_draw::KitDraw;
use super::style::{self, Hsla, Style};
use super::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::found::View;
use crate::ui::kit::Node as KitNode;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// The views of the body's render closures, in `phoecord_sigs::table::body::RENDERS`' order.
pub const VIEWS: [View; 3] = [View::MessageBody, View::MessageBody2, View::MessageBody3];

/// Set (to anything but `0`) to log the element of the first body drawn and of the first body a
/// row asked something of: each element as its vtable's RVA and size, `div` for a `Div` (`div*`
/// when it sets a text colour of its own), and the elements found in it at their offsets.
pub const OUTLINE_VAR: &str = "PHOECORD_BODY_OUTLINE";

/// The most bodies waiting for their closure; the oldest is dropped past it.
const ASKS: usize = 256;
/// How deep and how many elements a row or a body is looked through.
const DEPTH: usize = header_name::MAX_DEPTH;
const NODES: usize = header_name::MAX_NODES;
/// How deep and how many elements an outline shows.
const OUTLINE_DEPTH: usize = 6;
const OUTLINE_NODES: usize = 96;

/// What the loader knows about the body on this build, as addresses of this process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The type name the view element keeps right after the value.
    pub name: usize,
    pub name_len: usize,
    /// The size of a `Lowered`.
    pub len: usize,
}

static LAYOUT: OnceLock<Layout> = OnceLock::new();
static ON: AtomicBool = AtomicBool::new(false);

/// Sets the layout (once).
pub fn configure(layout: Layout) {
    let _ = LAYOUT.set(layout);
}

/// The body's closures are wrapped: from now on the row hook hands the body what is its.
pub fn set_on() {
    ON.store(true, Ordering::Release);
}

/// The layout, while the body's closures are wrapped.
pub fn layout() -> Option<Layout> {
    ON.load(Ordering::Acquire).then(|| LAYOUT.get().copied())?
}

/// FNV-1a, 64 bits.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The key of the `Lowered` at `at`: a hash of its `len` bytes. `None` when unreadable or `None`
/// (its first byte `0xff`, the `Option`'s niche).
pub fn key(mem: &dyn Memory, at: usize, len: usize) -> Option<u64> {
    let mut bytes = vec![0u8; len];
    (mem.read(at, &mut bytes) && bytes.first() != Some(&0xff)).then(|| fnv(&bytes))
}

/// Where the body was found in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InRow {
    /// The address of its `Lowered`.
    pub lowered: usize,
    /// How deep its view element is, the row's element being 0.
    pub depth: usize,
}

/// Walks the element tree at `out` depth first: `visit(node, depth)` for each element reached,
/// until it returns `Some`. With `owned_only` only children the parent owns (inline, or in a
/// `Vec` it points at) are followed, not words that merely point at something element-shaped.
fn walk<T>(
    mem: &dyn Memory,
    image: Image,
    root: Node,
    owned_only: bool,
    mut visit: impl FnMut(Node, usize, &[u8]) -> Option<T>,
) -> Option<T> {
    let mut seen = HashSet::new();
    let mut stack = vec![(root, 0usize)];
    while let Some((node, depth)) = stack.pop() {
        if seen.len() >= NODES || depth > DEPTH || !seen.insert(node.data) {
            continue;
        }
        let mut buf = vec![0u8; node.size.min(header_name::SCAN)];
        if !mem.read(node.data, &mut buf) {
            continue;
        }
        if let Some(found) = visit(node, depth, &buf) {
            return Some(found);
        }
        let children = header_name::children(mem, image, node, &buf);
        // Reversed, so the first child is looked at first.
        for (_, child, owned, _) in children.into_iter().rev() {
            if owned_only && !owned {
                continue;
            }
            stack.push((child, depth + 1));
        }
    }
    None
}

/// The body in the row's element at `out`: the view element whose data keeps the body's type
/// name, `(pointer, length)`, the `Lowered` right before it.
pub fn find_in_row(mem: &dyn Memory, image: Image, out: usize, layout: Layout) -> Option<InRow> {
    let root = header_name::element_at(mem, image, out)?;
    walk(mem, image, root, false, |node, depth, buf| {
        (layout.len..buf.len().saturating_sub(15))
            .step_by(8)
            .find(|&o| {
                header_name::word_in(buf, o) == Some(layout.name)
                    && header_name::word_in(buf, o + 8) == Some(layout.name_len)
            })
            .map(|o| InRow {
                lowered: node.data + o - layout.len,
                depth,
            })
    })
}

/// The slot of the body's view element in the row's element at `out`, reached from the row's
/// element through slots their parents own only (inline, or in a `Vec` they point at): the place
/// MessageLogger's earlier versions go right under, in the element the list measures. Of several
/// bodies, the shallowest (the last of those): a reply's quoted preview is drawn before the
/// message's own content, deeper in the row. `None` when the body is reached only through a
/// pointer, or not at all (the row is then the place).
pub fn find_slot_in_row(
    mem: &dyn Memory,
    image: Image,
    out: usize,
    layout: Layout,
) -> Option<header_name::Found> {
    let root = header_name::element_at(mem, image, out)?;
    let mut seen = HashSet::new();
    let mut best: Option<header_name::Found> = None;
    // (element, its slot, depth, the parent's vtable RVA, the slot's offset)
    let mut stack = vec![(root, out, 0usize, 0usize, 0usize)];
    while let Some((node, slot, depth, parent_rva, offset)) = stack.pop() {
        if seen.len() >= NODES || depth > DEPTH || !seen.insert(node.data) {
            continue;
        }
        let mut buf = vec![0u8; node.size.min(header_name::SCAN)];
        if !mem.read(node.data, &mut buf) {
            continue;
        }
        let is_body = (layout.len..buf.len().saturating_sub(15))
            .step_by(8)
            .any(|o| {
                header_name::word_in(&buf, o) == Some(layout.name)
                    && header_name::word_in(&buf, o + 8) == Some(layout.name_len)
            });
        if is_body {
            // The body's own elements are not looked into: a body holds no other body.
            if depth > 0 && best.is_none_or(|b| depth <= b.depth) {
                best = Some(header_name::Found {
                    slot,
                    depth,
                    parent_rva,
                    offset,
                    at: 0,
                });
            }
            continue;
        }
        let rva = node.vtable.wrapping_sub(image.base);
        let children = header_name::children(mem, image, node, &buf);
        // Reversed, so the first child is looked at first and a later one of the same depth
        // wins.
        for (child_slot, child, owned, child_offset) in children.into_iter().rev() {
            if owned {
                stack.push((child, child_slot, depth + 1, rva, child_offset));
            }
        }
    }
    best
}

/// What a row asks of its body.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub message: u64,
    /// The text's colour (a deleted message's red).
    pub text: Option<Hsla>,
    /// MessageLogger's earlier versions: above the message's text when [`Ask::content`] is
    /// found in the body (under the header, as Vencord has them), else above the body.
    pub edits: Option<KitNode>,
    /// The message's current text, which the earlier versions go right above.
    pub content: Option<String>,
    /// Pixels the earlier versions are moved right, into the message text's column: the body's
    /// slot spans the whole row and the body keeps its text in that column itself, so a child
    /// put above it without this went under the avatar (live on 2.0.101321, 2026-12-13).
    pub indent: f32,
    /// A deleted message: its pictures are counted once for the log ([`super::media_tint`]); the
    /// red over them is the row's cover.
    pub media: bool,
}

struct Asked {
    ask: Ask,
    /// Times a closure has drawn it.
    drawn: usize,
}

/// The asks, kept until their message's row asks again (or asks nothing): a body's closures
/// draw it again on later frames without its row rendering again, and an ask answered only once
/// left the red text white from the second draw on (red for about a second, live on
/// 2.0.101321, 2026-12-13).
#[derive(Default)]
struct Asks {
    map: HashMap<u64, Asked>,
    /// The key each message's row asked under last.
    by_message: HashMap<u64, u64>,
    order: VecDeque<u64>,
    /// Asks dropped before their body was drawn.
    dropped: usize,
}

impl Asks {
    fn remove(&mut self, key: u64) {
        if let Some(old) = self.map.remove(&key) {
            if self.by_message.get(&old.ask.message) == Some(&key) {
                self.by_message.remove(&old.ask.message);
            }
            self.order.retain(|&k| k != key);
        }
    }
}

fn asks() -> std::sync::MutexGuard<'static, Asks> {
    static ASKED: OnceLock<Mutex<Asks>> = OnceLock::new();
    ASKED
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Asks `ask` of the body whose key is `key`, for each time a closure draws it, in place of what
/// the same message's row asked before. The number of asks dropped undrawn so far (the oldest
/// goes past [`ASKS`]).
pub fn ask(key: u64, ask: Ask) -> usize {
    let mut asks = asks();
    if let Some(&old) = asks.by_message.get(&ask.message)
        && old != key
    {
        asks.remove(old);
    }
    asks.by_message.insert(ask.message, key);
    match asks.map.get_mut(&key) {
        Some(asked) => asked.ask = ask,
        None => {
            asks.map.insert(key, Asked { ask, drawn: 0 });
            asks.order.push_back(key);
        }
    }
    while asks.order.len() > ASKS {
        let Some(old) = asks.order.pop_front() else {
            break;
        };
        if let Some(gone) = asks.map.remove(&old) {
            if asks.by_message.get(&gone.ask.message) == Some(&old) {
                asks.by_message.remove(&gone.ask.message);
            }
            if gone.drawn == 0 {
                asks.dropped += 1;
            }
        }
    }
    asks.dropped
}

/// The row of `message` asks nothing of its body any more (the mark is gone, or the body was not
/// found): what it asked before is dropped.
pub fn withdraw(message: u64) {
    let mut asks = asks();
    if asks.by_message.is_empty() {
        return;
    }
    if let Some(key) = asks.by_message.remove(&message) {
        asks.remove(key);
    }
}

/// What was asked of the body whose key is `key`, and how many times it was drawn before.
fn answer(key: u64) -> Option<(Ask, usize)> {
    let mut asks = asks();
    let asked = asks.map.get_mut(&key)?;
    asked.drawn += 1;
    Some((asked.ask.clone(), asked.drawn - 1))
}

thread_local! {
    /// What the bodies being drawn on this thread were asked, innermost last.
    static DRAWING: RefCell<Vec<Option<Ask>>> = const { RefCell::new(Vec::new()) };
}

/// How the client's `Styled::style` of a `Div` reaches its `StyleRefinement`, read from that
/// function's own code (Stable 2.0.101321, `0x149e02830`):
///
/// ```text
/// sub rsp, 0x28; mov rax, [rcx]; test rax, rax; je ok
/// cmp byte [rax + flag], 0; je panic          ; a taken Div
/// ok: mov rax, [rcx + boxed]; mov rax, [rax + style]; add rsp, 0x28; ret
/// ```
///
/// Read without calling it: a `Div` it would panic on is skipped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DivStyle {
    flag: usize,
    boxed: usize,
    style: usize,
}

impl DivStyle {
    /// The shape above in `code`, the accessor's first bytes: Windows x64's, or the same function
    /// on System V ([`DivStyle::decode_sysv`]).
    pub fn decode(code: &[u8]) -> Option<DivStyle> {
        Self::decode_win64(code).or_else(|| Self::decode_sysv(code))
    }

    /// The System V build of the same accessor (Linux Stable 2.0.101321, `0x141cca40`): the `Div`
    /// in `rdi`, no stack frame, the panic after the `ret`:
    ///
    /// ```text
    /// mov rax, [rdi]; test rax, rax; je ok
    /// cmp byte [rax + flag], 0; je panic          ; a taken Div
    /// ok: mov rax, [rdi + boxed]; mov rax, [rax + style]; ret
    /// ```
    pub fn decode_sysv(code: &[u8]) -> Option<DivStyle> {
        let head: &[u8] = &[0x48, 0x8B, 0x07, 0x48, 0x85, 0xC0, 0x74, 0x06, 0x80, 0x78];
        let rest = code.strip_prefix(head)?;
        let (
            &[
                flag,
                0x00,
                0x74,
                _,
                0x48,
                0x8B,
                0x47,
                boxed,
                0x48,
                0x8B,
                0x80,
            ],
            rest,
        ) = rest.split_first_chunk::<11>()?
        else {
            return None;
        };
        let style = u32::from_le_bytes(*rest.first_chunk::<4>()?) as usize;
        (rest.get(4) == Some(&0xC3)).then_some(DivStyle {
            flag: flag.into(),
            boxed: boxed.into(),
            style,
        })
    }

    fn decode_win64(code: &[u8]) -> Option<DivStyle> {
        let head: &[u8] = &[
            0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B, 0x01, 0x48, 0x85, 0xC0, 0x74, 0x06, 0x80, 0x78,
        ];
        let rest = code.strip_prefix(head)?;
        let (
            &[
                flag,
                0x00,
                0x74,
                _,
                0x48,
                0x8B,
                0x41,
                boxed,
                0x48,
                0x8B,
                0x80,
            ],
            rest,
        ) = rest.split_first_chunk::<11>()?
        else {
            return None;
        };
        let style = u32::from_le_bytes(*rest.first_chunk::<4>()?) as usize;
        let tail = rest.get(4..9)?;
        (tail == [0x48, 0x83, 0xC4, 0x28, 0xC3]).then_some(DivStyle {
            flag: flag.into(),
            boxed: boxed.into(),
            style,
        })
    }

    /// The `StyleRefinement` of the `Div` at `div`; `None` where the accessor would panic or a
    /// word is unreadable.
    pub fn of(self, mem: &dyn Memory, div: usize) -> Option<usize> {
        let head = mem.word(div)?;
        if head != 0 {
            let mut flag = [0u8];
            if !mem.read(head.checked_add(self.flag)?, &mut flag) || flag[0] == 0 {
                return None;
            }
        }
        let boxed = mem.word(div.checked_add(self.boxed)?)?;
        let style = mem.word(boxed.checked_add(self.style)?)?;
        (style >= 0x10000).then_some(style)
    }
}

/// Where an element vtable's `inner_element` (its fourth word) finds the element in its data:
/// `lea rax, [rcx + n]` (`n`), or `mov rax, rcx` (0).
pub fn inner_offset(mem: &dyn Memory, vtable: usize) -> Option<usize> {
    let inner = mem.word(vtable.checked_add(24)?)?;
    let mut code = [0u8; 7];
    if !mem.read(inner, &mut code) {
        return None;
    }
    match code {
        [0x48, 0x8D, 0x81, a, b, c, d] => Some(u32::from_le_bytes([a, b, c, d]) as usize),
        [0x48, 0x8D, 0x41, n, ..] => Some(n.into()),
        [0x48, 0x89, 0xC8, ..] => Some(0),
        _ => None,
    }
}

/// The text colour forced into the body's `Div`s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recoloured {
    /// `Div`s whose text colour was written.
    pub divs: usize,
    /// Of them, those that had a colour of their own.
    pub had_colour: usize,
    /// `Div`s left alone: their style was unreadable or did not read as a `StyleRefinement`.
    pub skipped: usize,
}

/// Writes `color` as the text colour of every `Div` (an element whose vtable is `div_vtable`) in
/// the tree at `root`.
///
/// # Safety
/// `root` is an element the client has just made and not yet laid out, on its UI thread, and
/// `how` decodes this build's `Styled::style`.
pub(crate) unsafe fn recolour(
    mem: &dyn Memory,
    image: Image,
    root: Node,
    div_vtable: usize,
    how: DivStyle,
    color: Hsla,
) -> Recoloured {
    let Some(inner) = inner_offset(mem, div_vtable) else {
        return Recoloured::default();
    };
    let mut done = Recoloured::default();
    // Only the body's own elements: a word that merely points at something element-shaped (a
    // stale arena slot from an earlier frame, now another view's memory, such as an open context
    // menu's) is not followed. Writing the red through such a word corrupted the client and
    // crashed it on a message's right-click (main ceed5aaf, 2026-12-13: an access violation
    // reading the "style" of such a `Div` in this function).
    walk::<()>(mem, image, root, true, |node, _, _| {
        if node.vtable != div_vtable {
            return None;
        }
        // A `Div` the accessor would panic on is passed by (`None` here just skips it).
        let style = node
            .data
            .checked_add(inner)
            .and_then(|div| how.of(mem, div))?;
        // Read through the guarded reader first: never dereferenced unless the whole
        // `StyleRefinement` is readable and reads as one.
        let mut bytes = vec![0u8; style::REFINEMENT_LEN];
        if !mem.read(style, &mut bytes) || !style::looks_like_refinement(&bytes) {
            done.skipped += 1;
            return None;
        }
        // SAFETY: `style` is this `Div`'s own `StyleRefinement`, as the client's accessor would
        // return it, readable and shaped as one (checked just above), in an element not yet
        // laid out and owned by the body's tree (the caller's contract); the colour is an
        // `Option<Hsla>`, written in place.
        unsafe {
            if style::has_text_color(style as *const u8) {
                done.had_colour += 1;
            }
            style::force_text_color(style as *mut u8, color);
        }
        done.divs += 1;
        None
    });
    done
}

/// The element tree at `root` as one line: each element's vtable RVA and size.
pub(crate) fn outline(
    mem: &dyn Memory,
    image: Image,
    root: Node,
    div: Option<(usize, DivStyle)>,
) -> String {
    fn one(
        mem: &dyn Memory,
        image: Image,
        node: Node,
        depth: usize,
        div: Option<(usize, DivStyle)>,
        seen: &mut HashSet<usize>,
        out: &mut String,
    ) {
        use std::fmt::Write;
        let _ = write!(
            out,
            "{:#x}/{:#x}",
            node.vtable.wrapping_sub(image.base),
            node.size
        );
        if let Some((vtable, how)) = div
            && vtable == node.vtable
        {
            let own = inner_offset(mem, vtable)
                .and_then(|inner| how.of(mem, node.data + inner))
                .is_some_and(|style| {
                    let mut bytes = vec![0u8; style::REFINEMENT_LEN];
                    mem.read(style, &mut bytes) && style::text_color_in(&bytes)
                });
            out.push_str(if own { " div*" } else { " div" });
        }
        if depth >= OUTLINE_DEPTH || seen.len() >= OUTLINE_NODES || !seen.insert(node.data) {
            return;
        }
        let mut buf = vec![0u8; node.size.min(header_name::SCAN)];
        if !mem.read(node.data, &mut buf) {
            return;
        }
        let children = header_name::children(mem, image, node, &buf);
        if children.is_empty() {
            return;
        }
        out.push_str(" {");
        for (i, (slot, child, owned, offset)) in children.into_iter().enumerate() {
            if seen.contains(&child.data) {
                continue;
            }
            let at = if owned && slot == node.data + offset {
                format!("+{offset:#x}")
            } else if owned {
                format!("[]+{offset:#x}")
            } else {
                format!("*+{offset:#x}")
            };
            let _ = write!(out, "{}{at}: ", if i == 0 { " " } else { ", " });
            one(mem, image, child, depth + 1, div, seen, out);
        }
        out.push_str(" }");
    }
    let mut out = String::new();
    one(mem, image, root, 0, div, &mut HashSet::new(), &mut out);
    out
}

/// The hook on one of the body's closures.
pub struct BodyHook<M> {
    memory: M,
    builders: Builders,
    image: Image,
    /// Where the `Option<Lowered>` is in what `env` points at.
    cell: usize,
    layout: Layout,
    /// How a `Div`'s style is reached; `None`: the red goes on a wrapper only.
    div_style: Option<DivStyle>,
    key_base: usize,
    outline: bool,
    log: LogFn,
}

/// What was logged, once each.
static SAID_OUTLINE_ANY: AtomicBool = AtomicBool::new(false);
static SAID_OUTLINE_ASKED: AtomicBool = AtomicBool::new(false);
static SAID_EDITS: AtomicBool = AtomicBool::new(false);
static SAID_EDITS_TEXT: AtomicBool = AtomicBool::new(false);
static SAID_NO_TEXT: AtomicBool = AtomicBool::new(false);
static SAID_RED: AtomicBool = AtomicBool::new(false);
static SAID_FAILED: AtomicBool = AtomicBool::new(false);
static SAID_AGAIN: AtomicBool = AtomicBool::new(false);
static SAID_SKIPPED: AtomicBool = AtomicBool::new(false);

fn once(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::Relaxed)
}

impl<M: Memory + Send + Sync + 'static> BodyHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (with the style functions), the hook may
    /// run only around the body's render closure whose cell is at `cell`, on the thread that
    /// draws it, and `layout` must be this build's.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        image: Image,
        cell: usize,
        layout: Layout,
        div_style: Option<DivStyle>,
        key_base: usize,
        log: LogFn,
    ) -> Self {
        BodyHook {
            memory,
            builders,
            image,
            cell,
            layout,
            div_style,
            key_base,
            outline: std::env::var(OUTLINE_VAR).is_ok_and(|v| !v.is_empty() && v != "0"),
            log,
        }
    }

    /// The key of the body this call renders.
    fn key_of(&self, call: &RenderCall) -> Option<u64> {
        let cell = self.memory.word(call.state)?.checked_add(self.cell)?;
        key(&self.memory, cell, self.layout.len)
    }

    fn outline_of(&self, root: Node, div: Option<usize>) -> String {
        outline(&self.memory, self.image, root, div.zip(self.div_style))
    }

    /// Puts `edits` right above the body's leaf holding `content` (the message's text, in a slot
    /// its parent owns); whether they went there.
    fn edits_over_text(
        &self,
        out: usize,
        kit: &KitDraw<'_>,
        edits: &KitNode,
        content: &str,
    ) -> bool {
        if content.trim().is_empty() {
            return false;
        }
        let texts = [content, content.trim()];
        let Some(found) =
            header_name::find_text(&self.memory, self.image, out, &texts, content.len().max(1))
        else {
            if once(&SAID_NO_TEXT) {
                (self.log)(
                    "message rows: edits: the message's text was not found in its body; the earlier versions go above the body",
                );
            }
            return false;
        };
        // SAFETY: the builders are the client's own and this runs right after the body's render
        // closure, on its thread (`new`'s contract); `found` is a slot its parent owns in the
        // element the closure has just made, and the drawn child is used once.
        let placed = unsafe {
            kit.draw(edits).map(|child| {
                header_name::place_above(&self.builders, &self.memory, found, &[child])
            })
        };
        match placed {
            Some(Ok(true)) => {
                if once(&SAID_EDITS_TEXT) {
                    (self.log)(&format!(
                        "message rows: edits: above the message's text in its body, under the header (depth {}, parent vt+{:#x} @{:#x})",
                        found.depth, found.parent_rva, found.offset
                    ));
                }
                true
            }
            Some(Err(e)) => {
                if once(&SAID_NO_TEXT) {
                    (self.log)(&format!(
                        "message rows: edits: not placed over the text ({e:?}); above the body"
                    ));
                }
                false
            }
            Some(Ok(false)) | None => false,
        }
    }

    /// Does `ask` to the body element at `out`.
    fn apply(&self, out: usize, ask: &Ask) {
        if ask.media {
            // Read only: the body's pictures are under the row's red cover, never wrapped in
            // their slots ([`super::media_tint`]: a wrap crashed the client on 2026-12-16). The
            // first deleted body with pictures is logged.
            super::media_tint::note_in(
                &self.builders,
                &self.memory,
                self.image,
                out,
                "body",
                &*self.log,
            );
        }
        let Some(root) = header_name::element_at(&self.memory, self.image, out) else {
            if once(&SAID_FAILED) {
                (self.log)("message rows: body: its element could not be read; left as drawn");
            }
            return;
        };
        let kit = KitDraw {
            builders: &self.builders,
            key_base: self.key_base,
        };
        // Under the header, right above the message's text, as Vencord has them: the body's
        // element holds the header too, so above the body they went over the name (live on
        // 2.0.101321, 2026-12-13).
        let over_text = ask
            .edits
            .as_ref()
            .zip(ask.content.as_deref())
            .is_some_and(|(node, content)| self.edits_over_text(out, &kit, node, content));
        // SAFETY: the builders are the client's own and this runs right after the body's render
        // closure, on its thread (`new`'s contract); the drawn child is used once.
        let mut edits: Vec<Child> = ask
            .edits
            .iter()
            .filter(|_| !over_text)
            .filter_map(|node| unsafe { kit.draw(node) })
            .collect();
        // Into the text's column: the body's own slot starts at the row's left edge.
        let mut indented = false;
        if ask.indent > 0.0 && !edits.is_empty() {
            let block = Block {
                style: element::indented(ask.indent),
                children: &edits,
                ..Block::default()
            };
            // SAFETY: as above; each drawn child is moved into the column once, and the column
            // replaces them.
            if let Ok(built) = unsafe { self.builders.block(&block) } {
                indented = built.styled;
                edits = vec![built.element];
            }
        }
        let composed = Composed {
            around: ask.text.map(|color| Style {
                text_color: Some(color),
                ..Style::default()
            }),
            above: &edits,
            ..Composed::default()
        };
        // SAFETY: as above; `out` holds the element the closure has just written.
        match unsafe { self.builders.compose(&self.memory, out, &composed) } {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                if once(&SAID_FAILED) {
                    (self.log)(&format!("message rows: body: not composed ({e:?})"));
                }
                return;
            }
        }
        // Our root is a `Div`: its vtable tells the client's `Div`s.
        let div = self.memory.word(out + 16);
        if !edits.is_empty() && once(&SAID_EDITS) {
            (self.log)(&format!(
                "message rows: edits: above the message's body (drawn by the body's render closure; {})",
                if indented {
                    format!("moved {}px right, into the text's column", ask.indent)
                } else if ask.indent > 0.0 {
                    "the text's column could not be styled: at the row's left edge".to_string()
                } else {
                    "no text column on this build".to_string()
                },
            ));
        }
        if let Some(color) = ask.text {
            let done = match (div, self.div_style) {
                // SAFETY: `root` is the body's element as the closure made it, not laid out yet,
                // on this thread; `how` was decoded from this build's accessor.
                (Some(div), Some(how)) => unsafe {
                    recolour(&self.memory, self.image, root, div, how, color)
                },
                _ => Recoloured::default(),
            };
            if done.skipped > 0 && once(&SAID_SKIPPED) {
                (self.log)(&format!(
                    "message rows: deleted text: {} div(s) of a body left alone (their style unreadable or not shaped as one; only the body's own elements are coloured)",
                    done.skipped
                ));
            }
            if once(&SAID_RED) {
                (self.log)(&format!(
                    "message rows: deleted text: red in the body ({} of its divs coloured, {} had a colour of their own, {} left alone{})",
                    done.divs,
                    done.had_colour,
                    done.skipped,
                    if self.div_style.is_some() {
                        ""
                    } else {
                        "; the div style accessor was not recognised, only a red wrapper"
                    },
                ));
            }
        }
        if self.outline && once(&SAID_OUTLINE_ASKED) {
            (self.log)(&format!(
                "message rows: body outline (asked: red {}, edits {}): {}",
                ask.text.is_some(),
                ask.edits.is_some(),
                self.outline_of(root, div)
            ));
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for BodyHook<M> {
    fn before(&self, call: &RenderCall) {
        let asked = self.key_of(call).and_then(answer).map(|(ask, before)| {
            if before > 0 && once(&SAID_AGAIN) {
                (self.log)(
                    "message rows: body: an asked body drawn again without its row (its ask is kept, so the red text and the earlier versions stay)",
                );
            }
            ask
        });
        DRAWING.with(|d| d.borrow_mut().push(asked));
    }

    fn after(&self, call: &RenderCall) {
        let asked = DRAWING.with(|d| d.borrow_mut().pop()).flatten();
        if self.outline
            && once(&SAID_OUTLINE_ANY)
            && let Some(root) = header_name::element_at(&self.memory, self.image, call.out)
        {
            (self.log)(&format!(
                "message rows: body outline (first body, {}): {}",
                call.view.signature(),
                self.outline_of(root, None)
            ));
        }
        if let Some(ask) = asked {
            self.apply(call.out, &ask);
        }
    }
}

/// Registers a [`BodyHook`] on each closure, `cells` in [`VIEWS`]' order.
///
/// # Safety
/// As [`BodyHook::new`], for each closure and its cell.
#[allow(clippy::too_many_arguments)]
pub unsafe fn add<M: Memory + Clone + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    image: Image,
    cells: &[usize],
    layout: Layout,
    div_style: Option<DivStyle>,
    key_base: usize,
    log: LogFn,
) {
    for (&view, &cell) in VIEWS.iter().zip(cells) {
        // SAFETY: forwarded from the caller's contract.
        let hook = unsafe {
            BodyHook::new(
                memory.clone(),
                builders,
                image,
                cell,
                layout,
                div_style,
                key_base,
                log.clone(),
            )
        };
        hooks.add(view, hook);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The asks are one store for the process: a test that fills it past [`ASKS`] drops another
    /// test's ask when they run at once. Every test that asks holds this first.
    static ASKS_LOCK: Mutex<()> = Mutex::new(());

    fn asks_lock() -> std::sync::MutexGuard<'static, ()> {
        ASKS_LOCK.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first bytes of `Styled::style` of a `Div` on Stable 2.0.101321 (`0x149e02830`).
    const STABLE_STYLE: [u8; 34] = [
        0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0x01, 0x48, 0x85, 0xc0, 0x74, 0x06, 0x80, 0x78, 0x10,
        0x00, 0x74, 0x10, 0x48, 0x8b, 0x41, 0x08, 0x48, 0x8b, 0x80, 0x10, 0x04, 0x00, 0x00, 0x48,
        0x83, 0xc4, 0x28, 0xc3,
    ];

    #[test]
    fn the_div_style_accessor_of_stable_is_read() {
        let how = DivStyle::decode(&STABLE_STYLE).unwrap();
        assert_eq!(
            how,
            DivStyle {
                flag: 0x10,
                boxed: 8,
                style: 0x410
            }
        );
        let mut other = STABLE_STYLE;
        other[3] = 0x38;
        assert_eq!(DivStyle::decode(&other), None);
        assert_eq!(DivStyle::decode(&STABLE_STYLE[..30]), None);
    }

    /// The same accessor on Linux Stable 2.0.101321 (System V, `0x141cca40`).
    const LINUX_STABLE_STYLE: [u8; 26] = [
        0x48, 0x8b, 0x07, 0x48, 0x85, 0xc0, 0x74, 0x06, 0x80, 0x78, 0x10, 0x00, 0x74, 0x0c, 0x48,
        0x8b, 0x47, 0x08, 0x48, 0x8b, 0x80, 0x10, 0x04, 0x00, 0x00, 0xc3,
    ];

    #[test]
    fn the_div_style_accessor_of_linux_stable_is_read() {
        let windows = DivStyle::decode(&STABLE_STYLE).unwrap();
        assert_eq!(DivStyle::decode(&LINUX_STABLE_STYLE), Some(windows));
        let mut other = LINUX_STABLE_STYLE;
        other[16] = 0x4f;
        assert_eq!(DivStyle::decode(&other), None);
        assert_eq!(DivStyle::decode(&LINUX_STABLE_STYLE[..25]), None);
    }

    /// Stand-in memory: bytes at addresses.
    #[derive(Default, Clone)]
    struct Bytes(std::sync::Arc<Mutex<HashMap<usize, u8>>>);

    impl Bytes {
        fn put(&self, at: usize, bytes: &[u8]) {
            let mut map = self.0.lock().unwrap();
            for (i, b) in bytes.iter().enumerate() {
                map.insert(at + i, *b);
            }
        }
        fn word(&self, at: usize, w: usize) {
            self.put(at, &(w as u64).to_le_bytes());
        }
    }

    impl Memory for Bytes {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let map = self.0.lock().unwrap();
            buf.iter_mut().enumerate().all(|(i, b)| {
                map.get(&(addr + i)).is_some_and(|v| {
                    *b = *v;
                    true
                })
            })
        }
    }

    const IMAGE: Image = Image {
        base: 0x1_4000_0000,
        len: 0x1000_0000,
    };
    /// A box element's vtable, the body view element's, a `Div`'s.
    const BOX: usize = 0x1_4100_0000;
    const VIEW: usize = 0x1_4100_1000;
    const DIV: usize = 0x1_4100_2000;
    const NAME: usize = 0x1_4200_0000;
    const LEN: usize = 0x48;

    fn vtable(mem: &Bytes, at: usize, size: usize, inner: &[u8]) {
        let code = at + 0x800;
        mem.word(at, code);
        mem.word(at + 8, size);
        mem.word(at + 16, 8);
        mem.word(at + 24, code);
        mem.put(code, inner);
    }

    /// Zeroed data of `len` bytes at `at`.
    fn zeros(mem: &Bytes, at: usize, len: usize) {
        mem.put(at, &vec![0u8; len]);
    }

    /// `[arena, data, vtable, 0]` at `slot`.
    fn element(mem: &Bytes, slot: usize, data: usize, vtable: usize) {
        mem.word(slot, 1);
        mem.word(slot + 8, data);
        mem.word(slot + 16, vtable);
        mem.word(slot + 24, 0);
    }

    /// A row: a box holding the body's view element at +0x20 of its data.
    fn row(mem: &Bytes) -> (usize, usize) {
        vtable(mem, BOX, 0x80, &[0x48, 0x89, 0xC8]);
        vtable(mem, VIEW, 0x420, &[0x48, 0x89, 0xC8]);
        let (out, boxed, view) = (0x10_0000, 0x20_0000, 0x30_0000);
        zeros(mem, boxed, 0x80);
        zeros(mem, view, 0x420);
        element(mem, out, boxed, BOX);
        element(mem, boxed + 0x20, view, VIEW);
        // The `Lowered` at +0x330, the name after it.
        let lowered = view + 0x330;
        mem.put(lowered, &[7; LEN]);
        mem.word(lowered + LEN, NAME);
        mem.word(lowered + LEN + 8, 0x34);
        (out, lowered)
    }

    #[test]
    fn the_body_is_found_in_its_row_by_the_name_beside_it() {
        let mem = Bytes::default();
        let (out, lowered) = row(&mem);
        let layout = Layout {
            name: NAME,
            name_len: 0x34,
            len: LEN,
        };
        assert_eq!(
            find_in_row(&mem, IMAGE, out, layout),
            Some(InRow { lowered, depth: 1 })
        );
        let other = Layout {
            name: NAME + 8,
            ..layout
        };
        assert_eq!(find_in_row(&mem, IMAGE, out, other), None);
        // The key is the value's: the same bytes moved elsewhere give the same key.
        let moved = 0x50_0000;
        mem.put(moved, &[7; LEN]);
        assert_eq!(key(&mem, lowered, LEN), key(&mem, moved, LEN));
        mem.put(moved, &[0xff]);
        assert_eq!(key(&mem, moved, LEN), None, "a taken Option");
    }

    #[test]
    fn the_bodys_slot_is_the_shallowest_owned_one_not_a_quoted_previews() {
        let mem = Bytes::default();
        let (out, _) = row(&mem);
        let layout = Layout {
            name: NAME,
            name_len: 0x34,
            len: LEN,
        };
        let boxed = 0x20_0000;
        let found = find_slot_in_row(&mem, IMAGE, out, layout).unwrap();
        assert_eq!((found.slot, found.depth), (boxed + 0x20, 1));
        // A quoted preview before it, one box deeper, holding a body of its own.
        let (inner, view2) = (0x40_0000, 0x41_0000);
        zeros(&mem, inner, 0x80);
        zeros(&mem, view2, 0x420);
        element(&mem, boxed, inner, BOX);
        element(&mem, inner, view2, VIEW);
        mem.put(view2 + 0x330, &[5; LEN]);
        mem.word(view2 + 0x330 + LEN, NAME);
        mem.word(view2 + 0x330 + LEN + 8, 0x34);
        let found = find_slot_in_row(&mem, IMAGE, out, layout).unwrap();
        assert_eq!(
            (found.slot, found.depth),
            (boxed + 0x20, 1),
            "not the preview's"
        );
        // Reached through a pointer only: no slot of the row's own.
        let (out2, ptr_box) = (0x50_0000, 0x51_0000);
        zeros(&mem, ptr_box, 0x80);
        element(&mem, out2, ptr_box, BOX);
        mem.word(ptr_box + 0x40, boxed + 0x20);
        assert_eq!(find_slot_in_row(&mem, IMAGE, out2, layout), None);
    }

    #[test]
    fn an_ask_stays_for_every_draw_until_its_row_asks_again_and_the_oldest_go_past_the_limit() {
        let _asks = asks_lock();
        let ask_of = |message: u64| Ask {
            message,
            text: Some(Hsla::rgb(0xF23F43, 1.0)),
            edits: None,
            content: None,
            indent: 0.0,
            media: false,
        };
        let base = 0xABC0_0000_0000;
        let message = 0xABC0_0000;
        ask(base, ask_of(message));
        // Every draw of the body gets it: a later frame keeps the red.
        assert_eq!(answer(base), Some((ask_of(message), 0)));
        assert_eq!(answer(base), Some((ask_of(message), 1)));
        // The row asks again under another key (a new body value): the old one goes.
        ask(base + 1, ask_of(message));
        assert_eq!(answer(base), None);
        assert!(answer(base + 1).is_some());
        // The row asks nothing any more.
        withdraw(message);
        assert_eq!(answer(base + 1), None);
        let before = asks().dropped;
        for i in 0..(ASKS as u64 + 2) {
            ask(base + 10 + i, ask_of(message + 10 + i));
        }
        assert!(asks().dropped >= before + 2);
        assert_eq!(answer(base + 10), None, "dropped");
        assert!(answer(base + 10 + ASKS as u64 + 1).is_some());
    }

    /// A `Div` element at `data` whose style pointer is `style`: its `Div` at +0x88 of its data,
    /// the `Div`'s first word 0, its box pointer at +8, the style pointer at +0x410 of the box.
    fn div_element(mem: &Bytes, data: usize, boxed: usize, style: usize) {
        zeros(mem, data, 0x110);
        mem.word(data + 0x88 + 8, boxed);
        zeros(mem, boxed, 0x420);
        mem.word(boxed + 0x410, style);
    }

    #[test]
    fn every_div_of_the_body_gets_the_colour() {
        let mem = Bytes::default();
        // The styles are real buffers, mirrored into the stand-in memory: `recolour` checks them
        // through it, then writes through raw pointers.
        vtable(&mem, DIV, 0x110, &[0x48, 0x8D, 0x81, 0x88, 0, 0, 0]);
        vtable(&mem, BOX, 0x80, &[0x48, 0x89, 0xC8]);
        let mut styles = [vec![0u8; 0x280], vec![0u8; 0x280]];
        // The second has a colour of its own.
        styles[1][0x88] = 1;
        let root_data = 0x60_0000;
        zeros(&mem, root_data, 0x80);
        for (i, style) in styles.iter_mut().enumerate() {
            let (data, boxed) = (0x61_0000 + i * 0x1_0000, 0x80_0000 + i * 0x1_0000);
            mem.put(style.as_ptr() as usize, style);
            div_element(&mem, data, boxed, style.as_mut_ptr() as usize);
            element(&mem, root_data + 0x20 * i, data, DIV);
        }
        let root = Node {
            data: root_data,
            vtable: BOX,
            size: 0x80,
        };
        let how = DivStyle::decode(&STABLE_STYLE).unwrap();
        let line = outline(&mem, IMAGE, root, Some((DIV, how)));
        assert!(line.starts_with("0x1000000/0x80 {"), "{line}");
        assert!(line.contains("0x1002000/0x110 div,"), "{line}");
        assert!(line.contains("0x1002000/0x110 div* }"), "{line}");
        let red = Hsla::rgb(0xF23F43, 1.0);
        // SAFETY: both `Div`s point at writable 0x280-byte buffers.
        let done = unsafe { recolour(&mem, IMAGE, root, DIV, how, red) };
        assert_eq!(
            done,
            Recoloured {
                divs: 2,
                had_colour: 1,
                skipped: 0
            }
        );
        for style in &styles {
            // SAFETY: a refinement of 0x280 bytes.
            assert!(unsafe { style::has_text_color(style.as_ptr()) });
        }
    }

    /// The crash on a message's right-click (main ceed5aaf): a `Div` reached through a stray
    /// word, or one whose style is unreadable or not a style, is never written.
    #[test]
    fn only_the_bodys_own_divs_with_real_styles_are_coloured() {
        let mem = Bytes::default();
        vtable(&mem, DIV, 0x110, &[0x48, 0x8D, 0x81, 0x88, 0, 0, 0]);
        vtable(&mem, BOX, 0x80, &[0x48, 0x89, 0xC8]);
        let root_data = 0x60_0000;
        zeros(&mem, root_data, 0x80);
        // Owned: a good style, one not readable through the reader, one that is text.
        let mut good = vec![0u8; 0x280];
        let mut unread = vec![0u8; 0x280];
        let mut text = vec![b'a'; 0x280];
        mem.put(good.as_ptr() as usize, &good);
        mem.put(text.as_ptr() as usize, &text);
        for (i, style) in [&mut good, &mut unread, &mut text].into_iter().enumerate() {
            let (data, boxed) = (0x61_0000 + i * 0x1_0000, 0x80_0000 + i * 0x1_0000);
            div_element(&mem, data, boxed, style.as_mut_ptr() as usize);
            element(&mem, root_data + 0x20 * i, data, DIV);
        }
        // Not owned: a word of the root pointing at an element-shaped slot elsewhere.
        let mut stray = vec![0u8; 0x280];
        mem.put(stray.as_ptr() as usize, &stray);
        let (slot, data, boxed) = (0x70_0000, 0x71_0000, 0x88_0000);
        div_element(&mem, data, boxed, stray.as_mut_ptr() as usize);
        element(&mem, slot, data, DIV);
        mem.word(root_data + 0x70, slot);
        let root = Node {
            data: root_data,
            vtable: BOX,
            size: 0x80,
        };
        let how = DivStyle::decode(&STABLE_STYLE).unwrap();
        let red = Hsla::rgb(0xF23F43, 1.0);
        // SAFETY: every style pointer is a writable 0x280-byte buffer.
        let done = unsafe { recolour(&mem, IMAGE, root, DIV, how, red) };
        assert_eq!(
            done,
            Recoloured {
                divs: 1,
                had_colour: 0,
                skipped: 2
            }
        );
        // SAFETY: refinements of 0x280 bytes.
        unsafe {
            assert!(style::has_text_color(good.as_ptr()));
            assert!(!style::has_text_color(unread.as_ptr()));
            assert!(!style::has_text_color(stray.as_ptr()));
        }
        assert!(text.iter().all(|b| *b == b'a'));
    }

    #[test]
    fn a_body_asked_for_gets_the_earlier_versions_above_it() {
        let _asks = asks_lock();
        use crate::hooks::element::stand_in;
        use crate::ui::kit::{Size, Tone};
        let mem = Bytes::default();
        vtable(&mem, BOX, 0x80, &[0x48, 0x89, 0xC8]);
        let layout = Layout {
            name: NAME,
            name_len: 0x34,
            len: LEN,
        };
        // The closure's env points at a pointer to the `Option<Lowered>` (a plain cell).
        let (state, cell, data) = (0xA0_0000, 0xA1_0000, 0xA2_0000);
        mem.word(state, cell);
        mem.put(cell, &[9; LEN]);
        zeros(&mem, data, 0x80);
        // What the closure left at `out`: an element the stand-in builders wrap in place.
        let mut out: [u64; 4] = [1, data as u64, BOX as u64, 0];
        let at = (&raw mut out) as usize;
        for (i, word) in out.into_iter().enumerate() {
            mem.word(at + 8 * i, word as usize);
        }
        let asked = Ask {
            message: 7,
            text: None,
            edits: Some(KitNode::text("helo (edited)", Tone::Muted, Size::Small)),
            content: None,
            indent: 0.0,
            media: false,
        };
        ask(key(&mem, cell, LEN).unwrap(), asked);
        stand_in::take();
        let said = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let log: LogFn = {
            let said = said.clone();
            std::sync::Arc::new(move |line: &str| said.lock().unwrap().push(line.to_owned()))
        };
        // SAFETY: the stand-in builders over this test's buffers.
        let hook = unsafe {
            BodyHook::new(
                mem.clone(),
                stand_in::BUILDERS,
                IMAGE,
                0,
                layout,
                None,
                0,
                log,
            )
        };
        let call = RenderCall {
            view: View::MessageBody,
            out: at,
            state,
            window: 0,
            cx: 0,
        };
        hook.before(&call);
        hook.after(&call);
        let texts: Vec<String> = stand_in::take()
            .into_iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["helo (edited)"]);
        assert_ne!(out, [1, data as u64, BOX as u64, 0], "the body is wrapped");
        // A later draw of the same body, without its row, gets them again.
        hook.before(&call);
        hook.after(&call);
        let again = stand_in::take()
            .into_iter()
            .filter(|c| matches!(c, stand_in::Call::Text { .. }))
            .count();
        assert_eq!(again, 1);
        // Its row asks nothing any more: left alone.
        withdraw(7);
        hook.before(&call);
        hook.after(&call);
        assert!(stand_in::take().is_empty());
        // With the text's column, the earlier versions go into one more `div` (the column).
        let divs = |calls: Vec<stand_in::Call>| {
            calls
                .into_iter()
                .filter(|c| matches!(c, stand_in::Call::Div { .. }))
                .count()
        };
        let mut counts = Vec::new();
        for indent in [0.0, 72.0] {
            ask(
                key(&mem, cell, LEN).unwrap(),
                Ask {
                    message: 7,
                    text: None,
                    edits: Some(KitNode::text("helo (edited)", Tone::Muted, Size::Small)),
                    content: None,
                    indent,
                    media: false,
                },
            );
            hook.before(&call);
            hook.after(&call);
            counts.push(divs(stand_in::take()));
        }
        withdraw(7);
        assert_eq!(counts[1], counts[0] + 1, "{counts:?}");
    }

    #[test]
    fn a_taken_div_is_skipped() {
        let mem = Bytes::default();
        let how = DivStyle::decode(&STABLE_STYLE).unwrap();
        let (div, head) = (0x90_0000, 0x91_0000);
        mem.word(div, head);
        zeros(&mem, head, 0x20);
        assert_eq!(how.of(&mem, div), None, "the accessor would panic");
        mem.put(head + 0x10, &[1]);
        mem.word(div + 8, 0x92_0000);
        mem.word(0x92_0000 + 0x410, 0x93_0000);
        assert_eq!(how.of(&mem, div), Some(0x93_0000));
    }
}
