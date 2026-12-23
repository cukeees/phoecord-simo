//! The author's name in a message's header (P.10, UserMessagesPronouns): where it is in the
//! element `RowView`'s render left, so something can be drawn right after it.
//!
//! The header is not a view of its own, and nothing in `RowView` says which element holds the
//! name. A read-only live probe on 0.1.0.2208 (`phoecord-recon` #8, runs of 2026-12-02 and
//! 2026-12-03) walked the row's element tree and found the author's name as a small text
//! element of its own, a leaf, its `SharedString` at `+0x10`, held inline in its parent's
//! children (`@0xe0`, the second of a `SmallVec` of two). Other copies of the name sit in large
//! elements far into their data (`+0x350`, `+0x438`) or in elements that hold children.
//!
//! So [`find`] walks the tree the same way (children inline in an element's data, in a `Vec` it
//! points at, or one pointer away) and takes the first **leaf** whose `SharedString` near its
//! start ([`NAME_WITHIN`]) is exactly one of the names the author may be shown under, reached
//! inline or through a `Vec` (a slot the parent owns). Nothing build-specific is used: no
//! vtable, no offset. [`place`] then moves that element into a row `div` followed by PhoeCord's
//! children, written back into the same slot, so the header's own layout keeps its place.
//!
//! Not run on Phoenix (2.5.1). The first placement and the first miss are logged with the
//! element's depth and offsets (never its text).

use super::abi::Memory;
use super::element::{ANY_ELEMENT_WORDS, Block, Builders, Child, ElementError};
use super::style::{Align, Direction, Hsla, Length, Style};
use std::collections::HashSet;

/// The most elements looked at in one row.
pub const MAX_NODES: usize = 600;
/// The deepest element looked at.
pub const MAX_DEPTH: usize = 24;
/// The bytes of an element's data read.
pub(crate) const SCAN: usize = 0x400;
/// The name's string must start this near the element's start (`+0x10` on 0.1.0.2208).
pub const NAME_WITHIN: usize = 0x40;
/// The longest name compared (Discord's names are at most 32 characters).
const MAX_NAME: usize = 256;
/// The most elements one `Vec` of children is read for.
const MAX_LIST: usize = 256;
/// Pixels between the name and what follows it.
const GAP: f32 = 4.0;

/// The client's image: every element's vtable is in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    pub base: usize,
    pub len: usize,
}

impl Image {
    fn contains(self, p: usize) -> bool {
        p >= self.base && p - self.base < self.len
    }
}

/// Where the name's element was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// The address of the four words of its `AnyElement`, in its parent's children.
    pub slot: usize,
    /// How deep, the row's element being 0.
    pub depth: usize,
    /// The parent's vtable, from the image's base.
    pub parent_rva: usize,
    /// The slot's offset in the parent's data, or in the `Vec` it points at.
    pub offset: usize,
    /// The string's offset in the element's data.
    pub at: usize,
}

/// A pointer that may point at data.
fn pointer(p: usize) -> bool {
    (0x10000..0x8000_0000_0000).contains(&p)
}

/// An element in the tree: its data, its vtable and the size the vtable gives.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    pub data: usize,
    pub vtable: usize,
    pub size: usize,
}

/// The four words at `addr` as an `AnyElement` (arena, data, vtable, 0) whose vtable is in the
/// image and gives a sane size and alignment.
pub(crate) fn element_at(mem: &dyn Memory, image: Image, addr: usize) -> Option<Node> {
    let arena = mem.word(addr)?;
    let data = mem.word(addr + 8)?;
    let vtable = mem.word(addr + 16)?;
    if arena == 0 || mem.word(addr + 24)? != 0 || !pointer(data) || !image.contains(vtable) {
        return None;
    }
    let size = mem.word(vtable + 8)?;
    let align = mem.word(vtable + 16)?;
    if !(1..=0x4000).contains(&size) || !align.is_power_of_two() || align > 64 {
        return None;
    }
    mem.word(data)?;
    Some(Node { data, vtable, size })
}

pub(crate) fn word_in(buf: &[u8], o: usize) -> Option<usize> {
    let b = buf.get(o..o + 8)?;
    Some(u64::from_le_bytes(b.try_into().ok()?) as usize)
}

/// The `gpui::SharedString` at `o` of `buf` (24 bytes: a length of up to 23 then the bytes
/// inline; tag `0x18` and a `&'static str`; tag `0x19` and an `Arc<str>`), if it is one of
/// `names`, none of which is read past `max` bytes.
fn name_at(mem: &dyn Memory, buf: &[u8], o: usize, names: &[&str], max: usize) -> bool {
    let Some(head) = buf.get(o..o + 24) else {
        return false;
    };
    let matches = |bytes: &[u8]| names.iter().any(|n| n.as_bytes() == bytes);
    match head[0] {
        n @ 1..=23 => matches(&head[1..1 + n as usize]),
        tag @ (0x18 | 0x19) => {
            let (Some(p), Some(len)) = (word_in(head, 8), word_in(head, 16)) else {
                return false;
            };
            if len == 0 || len > max || !names.iter().any(|n| n.len() == len) {
                return false;
            }
            let at = if tag == 0x18 { p } else { p.wrapping_add(0x10) };
            if !pointer(at) {
                return false;
            }
            let mut bytes = vec![0u8; len];
            mem.read(at, &mut bytes) && matches(&bytes)
        }
        _ => false,
    }
}

/// The children of `node`, whose first bytes are `buf`: (slot, whether its parent owns the
/// slot, the offset in the parent or in its `Vec`). Children are `AnyElement`s inline in the
/// parent's data, in a `Vec` it points at (owned), or one pointer away (not owned).
pub(crate) fn children(
    mem: &dyn Memory,
    image: Image,
    node: Node,
    buf: &[u8],
) -> Vec<(usize, Node, bool, usize)> {
    let mut out = Vec::new();
    let mut o = 0;
    while o + 8 <= buf.len() {
        if o + 32 <= buf.len()
            && let Some(child) = element_at(mem, image, node.data + o)
        {
            out.push((node.data + o, child, true, o));
        }
        // A `Vec` as (cap, ptr, len) or (ptr, cap, len).
        if let (Some(a), Some(b), Some(len)) =
            (word_in(buf, o), word_in(buf, o + 8), word_in(buf, o + 16))
        {
            for (cap, ptr) in [(a, b), (b, a)] {
                if len == 0 || len > MAX_LIST || cap < len || cap > 1 << 20 || !pointer(ptr) {
                    continue;
                }
                for i in 0..len {
                    let slot = ptr + 32 * i;
                    let Some(child) = element_at(mem, image, slot) else {
                        break;
                    };
                    out.push((slot, child, true, 32 * i));
                }
            }
        }
        if let Some(p) = word_in(buf, o)
            && pointer(p)
            && p != node.data
            && let Some(child) = element_at(mem, image, p)
        {
            out.push((p, child, false, o));
        }
        o += 8;
    }
    out
}

/// How a child was reached.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// Inline in the parent's data, or in a `Vec` it points at: a slot the parent owns.
    Owned,
    /// Through a pointer in the parent's data.
    Pointer,
}

struct Walker<'a> {
    mem: &'a dyn Memory,
    image: Image,
    names: &'a [&'a str],
    /// The longest string read.
    max: usize,
    seen: HashSet<usize>,
    nodes: usize,
    /// The slots from the root down to the element being looked in, each with whether its
    /// parent owns it.
    trail: Vec<(Found, bool)>,
}

impl Walker<'_> {
    /// The children of `node`: (slot, how reached, offset in the parent or its `Vec`).
    fn children(&self, node: Node, buf: &[u8]) -> Vec<(usize, Node, Step, usize)> {
        children(self.mem, self.image, node, buf)
            .into_iter()
            .map(|(slot, child, owned, offset)| {
                let step = if owned { Step::Owned } else { Step::Pointer };
                (slot, child, step, offset)
            })
            .collect()
    }

    fn visit(&mut self, node: Node, depth: usize) -> Option<Found> {
        if self.nodes >= MAX_NODES || depth > MAX_DEPTH || !self.seen.insert(node.data) {
            return None;
        }
        self.nodes += 1;
        let mut buf = vec![0u8; node.size.min(SCAN)];
        if !self.mem.read(node.data, &mut buf) {
            return None;
        }
        let rva = node.vtable - self.image.base;
        for (slot, child, step, offset) in self.children(node, &buf) {
            if self.seen.contains(&child.data) {
                continue;
            }
            if step == Step::Owned
                && let Some(at) = self.leaf_name(child)
            {
                return Some(Found {
                    slot,
                    depth: depth + 1,
                    parent_rva: rva,
                    offset,
                    at,
                });
            }
            let here = Found {
                slot,
                depth: depth + 1,
                parent_rva: rva,
                offset,
                at: 0,
            };
            self.trail.push((here, step == Step::Owned));
            if let Some(found) = self.visit(child, depth + 1) {
                return Some(found);
            }
            self.trail.pop();
        }
        None
    }

    /// Where `node` holds one of the names, when it is a leaf that does near its start.
    fn leaf_name(&self, node: Node) -> Option<usize> {
        let mut buf = vec![0u8; node.size.min(SCAN)];
        if !self.mem.read(node.data, &mut buf) {
            return None;
        }
        let at = (0..NAME_WITHIN.min(buf.len()))
            .step_by(8)
            .find(|&o| name_at(self.mem, &buf, o, self.names, self.max))?;
        self.children(node, &buf).is_empty().then_some(at)
    }
}

/// The name's element in the element at `out` (a render's output): the first leaf, depth
/// first, holding one of `names` near its start in a slot its parent owns.
pub fn find(mem: &dyn Memory, image: Image, out: usize, names: &[&str]) -> Option<Found> {
    find_text(mem, image, out, names, MAX_NAME)
}

/// As [`find`], for any text up to `max` bytes: the first leaf holding one of `texts` near its
/// start (P.9: a code block's code).
pub fn find_text(
    mem: &dyn Memory,
    image: Image,
    out: usize,
    texts: &[&str],
    max: usize,
) -> Option<Found> {
    if texts.is_empty() {
        return None;
    }
    find_text_trail(mem, image, out, texts, max).map(|(found, _)| found)
}

/// [`find_text`], with the slots of the elements above the found one, the root's child first,
/// each with whether its parent owns it.
pub fn find_text_trail(
    mem: &dyn Memory,
    image: Image,
    out: usize,
    texts: &[&str],
    max: usize,
) -> Option<(Found, Vec<(Found, bool)>)> {
    if texts.is_empty() {
        return None;
    }
    let root = element_at(mem, image, out)?;
    let mut walker = Walker {
        mem,
        image,
        names: texts,
        max,
        seen: HashSet::new(),
        nodes: 0,
        trail: Vec::new(),
    };
    let found = walker.visit(root, 0)?;
    Some((found, walker.trail))
}

/// The name's element in the element at `out` (as [`find`]) and the slot of the element holding
/// it, when its parent owns that slot: the header's row the name is drawn in.
pub fn find_name_holder(
    mem: &dyn Memory,
    image: Image,
    out: usize,
    names: &[&str],
) -> Option<Found> {
    let (_, trail) = find_text_trail(mem, image, out, names, MAX_NAME)?;
    trail
        .last()
        .filter(|(_, owned)| *owned)
        .map(|(found, _)| *found)
}

/// Moves the element in `found`'s slot into a column `div` over `after`, and writes that `div`
/// into the slot (MessageLogger's earlier versions under the header's row): as [`place`]
/// otherwise.
///
/// # Safety
/// As [`place`]; each [`Child::Ready`] in `after` is used here and nowhere else.
pub unsafe fn place_below(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    after: &[Child],
) -> Result<bool, ElementError> {
    // SAFETY: forwarded.
    unsafe { wrap(builders, mem, found, &[], after, above_style()) }
}

/// [`place_above`] when `above` (MessageLogger's earlier versions over the message's content,
/// `editStyle = "above"`), else [`place_below`]: the element in `found`'s slot and `edits` in a
/// column `div`, `edits` first or last.
///
/// # Safety
/// As [`place`]; each [`Child::Ready`] in `edits` is used here and nowhere else.
pub unsafe fn place_beside(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    edits: &[Child],
    above: bool,
) -> Result<bool, ElementError> {
    // SAFETY: forwarded.
    unsafe {
        if above {
            place_above(builders, mem, found, edits)
        } else {
            place_below(builders, mem, found, edits)
        }
    }
}

/// Moves the element in `found`'s slot into a column `div` between `before` and `after`, and
/// writes that `div` into the slot: as [`place`] otherwise.
///
/// # Safety
/// As [`place`]; each [`Child::Ready`] in `before` and `after` is used here and nowhere else.
pub unsafe fn place_around(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    before: &[Child],
    after: &[Child],
) -> Result<bool, ElementError> {
    // SAFETY: forwarded.
    unsafe { wrap(builders, mem, found, before, after, above_style()) }
}

/// The row `div` the name is moved into.
pub fn beside_style() -> Style {
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        gap: Some(GAP),
        ..Style::default()
    }
}

/// Moves the element in `found`'s slot into a row `div` followed by `after`, and writes that
/// `div` into the slot: `Ok(true)` once written. `Ok(false)`, with the slot as it was, without
/// the style functions (an unstyled `div` would put the two one under the other). On an error no
/// client function has been called.
///
/// # Safety
/// As [`Builders::mark`]: the builders are the client's own, the call is made on its UI thread
/// during the draw that made the element, and `found` was found in that element just now. Each
/// [`Child::Ready`] in `after` is used here and nowhere else.
pub unsafe fn place(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    after: &[Child],
) -> Result<bool, ElementError> {
    // SAFETY: forwarded.
    unsafe { wrap(builders, mem, found, &[], after, beside_style()) }
}

/// [`place`], with the row `div`'s text in `color` when it is given (IrcColors, P.35): the
/// name's text inherits it from the nearest `div` that sets one, which is then this one.
///
/// # Safety
/// As [`place`].
pub unsafe fn place_tinted(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    after: &[Child],
    color: Option<Hsla>,
) -> Result<bool, ElementError> {
    let style = Style {
        text_color: color,
        ..beside_style()
    };
    // SAFETY: forwarded.
    unsafe { wrap(builders, mem, found, &[], after, style) }
}

/// The column `div` [`place_above`] moves the element into.
pub fn above_style() -> Style {
    Style {
        flex: Some(Direction::Column),
        gap: Some(GAP),
        // The column takes the width of the slot it replaces, so a card under the body
        // (Translate, P.96) wraps to it instead of growing past the row.
        width: Some(Length::Fraction(1.0)),
        min_width: Some(Length::Px(0.0)),
        align: Some(Align::Stretch),
        ..Style::default()
    }
}

/// Moves the element in `found`'s slot into a column `div` under `before`, and writes that `div`
/// into the slot (MessageLogger's earlier versions above the message's text, as Vencord puts
/// them): as [`place`] otherwise.
///
/// # Safety
/// As [`place`]; each [`Child::Ready`] in `before` is used here and nowhere else.
pub unsafe fn place_above(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    before: &[Child],
) -> Result<bool, ElementError> {
    // SAFETY: forwarded.
    unsafe { wrap(builders, mem, found, before, &[], above_style()) }
}

/// [`place`] and [`place_above`]: the slot's element between `before` and `after` in a `div`
/// styled `style`.
///
/// # Safety
/// As [`place`].
unsafe fn wrap(
    builders: &Builders,
    mem: &dyn Memory,
    found: Found,
    before: &[Child],
    after: &[Child],
    style: Style,
) -> Result<bool, ElementError> {
    if builders.styling.is_none() {
        return Ok(false);
    }
    let mut original = [0usize; ANY_ELEMENT_WORDS];
    for (i, word) in original.iter_mut().enumerate() {
        *word = mem
            .word(found.slot + 8 * i)
            .ok_or(ElementError::Unreadable)?;
    }
    let [arena, data, vtable, zero] = original;
    if arena == 0 || data == 0 || vtable == 0 || zero != 0 {
        return Err(ElementError::NotAnElement);
    }
    let mut children = Vec::with_capacity(before.len() + 1 + after.len());
    children.extend_from_slice(before);
    children.push(Child::Ready(original));
    children.extend_from_slice(after);
    let block = Block {
        style,
        children: &children,
        ..Block::default()
    };
    // SAFETY: forwarded from the caller's contract; the client's element is moved into the
    // block once.
    let built = unsafe { builders.block(&block)? };
    let Child::Ready(words) = built.element else {
        return Err(ElementError::NotAnElement);
    };
    // SAFETY: the slot holds an `AnyElement` (checked above) in the element the render just
    // made; the element that was there now lives in the block, so it is written over without
    // being dropped.
    unsafe { (found.slot as *mut [usize; ANY_ELEMENT_WORDS]).write(words) };
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    const IMAGE: Image = Image {
        base: 0x1_4000_0000,
        len: 0x1000_0000,
    };
    /// Element vtables in the image: a parent `div`, the name's leaf, a big element.
    const DIV: usize = 0x1_4100_0000;
    const LEAF: usize = 0x1_4100_1000;
    const BIG: usize = 0x1_4100_2000;

    #[derive(Default)]
    struct Fake(RefCell<HashMap<usize, u8>>);

    impl Fake {
        fn put(&self, at: usize, bytes: &[u8]) {
            let mut m = self.0.borrow_mut();
            for (i, b) in bytes.iter().enumerate() {
                m.insert(at + i, *b);
            }
        }
        fn word(&self, at: usize, w: usize) {
            self.put(at, &(w as u64).to_le_bytes());
        }
        fn vtable(&self, at: usize, size: usize) {
            self.word(at, 0x1_4000_1000);
            self.word(at + 8, size);
            self.word(at + 16, 8);
        }
        /// An `AnyElement` at `slot` for the data at `data`.
        fn element(&self, slot: usize, data: usize, vtable: usize) {
            self.word(slot, 0x5000_0000);
            self.word(slot + 8, data);
            self.word(slot + 16, vtable);
            self.word(slot + 24, 0);
        }
        fn inline_string(&self, at: usize, text: &str) {
            let mut s = [0u8; 24];
            s[0] = text.len() as u8;
            s[1..1 + text.len()].copy_from_slice(text.as_bytes());
            self.put(at, &s);
        }
        fn zeros(&self, at: usize, len: usize) {
            self.put(at, &vec![0; len]);
        }
    }

    impl Memory for Fake {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let m = self.0.borrow();
            for (i, b) in buf.iter_mut().enumerate() {
                match m.get(&(addr + i)) {
                    Some(v) => *b = *v,
                    None => return false,
                }
            }
            true
        }
    }

    /// A row as 0.1.0.2208 had it: the root `div` holds a big element with the name far in,
    /// then a `div` whose second inline child is the name's leaf.
    fn row(fake: &Fake, name: &str) -> usize {
        fake.vtable(DIV, 0x108);
        fake.vtable(LEAF, 0x40);
        fake.vtable(BIG, 0x500);
        let (out, root, big, header, leaf, other) = (
            0x2000_0000,
            0x2100_0000,
            0x2200_0000,
            0x2300_0000,
            0x2400_0000,
            0x2500_0000,
        );
        fake.element(out, root, DIV);
        fake.zeros(root, 0x108);
        fake.element(root + 0xc0, big, BIG);
        fake.element(root + 0xe0, header, DIV);
        fake.zeros(big, 0x500);
        fake.inline_string(big + 0x438, name);
        fake.zeros(header, 0x108);
        fake.element(header + 0xc0, other, LEAF);
        fake.element(header + 0xe0, leaf, LEAF);
        fake.zeros(other, 0x40);
        fake.inline_string(other + 0x10, "12:30");
        fake.zeros(leaf, 0x40);
        fake.inline_string(leaf + 0x10, name);
        out
    }

    #[test]
    fn the_names_leaf_is_found_in_its_parents_slot() {
        let fake = Fake::default();
        let out = row(&fake, "Bobby");
        let found = find(&fake, IMAGE, out, &["Bob", "Bobby"]).unwrap();
        assert_eq!(found.slot, 0x2300_0000 + 0xe0);
        assert_eq!((found.depth, found.offset, found.at), (2, 0xe0, 0x10));
        assert_eq!(found.parent_rva, DIV - IMAGE.base);
    }

    /// The header's row holding the name: the name's parent, in the root's slot `+0xe0`.
    #[test]
    fn the_names_row_is_its_parents_slot() {
        let fake = Fake::default();
        let out = row(&fake, "Bobby");
        let holder = find_name_holder(&fake, IMAGE, out, &["Bobby"]).unwrap();
        assert_eq!(holder.slot, 0x2100_0000 + 0xe0);
        assert_eq!((holder.depth, holder.offset), (1, 0xe0));
        assert_eq!(find_name_holder(&fake, IMAGE, out, &["Alice"]), None);
    }

    #[test]
    fn no_leaf_no_name_or_a_name_far_in_is_not_taken() {
        let fake = Fake::default();
        let out = row(&fake, "Bobby");
        assert_eq!(find(&fake, IMAGE, out, &["Alice"]), None);
        assert_eq!(find(&fake, IMAGE, out, &[]), None);
        // A prefix is not the name.
        assert_eq!(find(&fake, IMAGE, out, &["Bob"]), None);
        // Not an element at all.
        assert_eq!(find(&fake, IMAGE, 0x2600_0000, &["Bobby"]), None);
    }

    #[test]
    fn a_static_or_shared_name_counts_too() {
        let fake = Fake::default();
        let out = row(&fake, "x");
        let text = 0x2700_0000;
        fake.put(text, b"Bobby");
        let mut s = [0u8; 24];
        s[0] = 0x18;
        s[8..16].copy_from_slice(&(text as u64).to_le_bytes());
        s[16..24].copy_from_slice(&5u64.to_le_bytes());
        fake.put(0x2400_0000 + 0x10, &s);
        assert!(find(&fake, IMAGE, out, &["Bobby"]).is_some());
        // The `Arc<str>` form: the text after the two counts.
        let arc = 0x2800_0000;
        fake.put(arc + 0x10, b"Bobby");
        s[0] = 0x19;
        s[8..16].copy_from_slice(&(arc as u64).to_le_bytes());
        fake.put(0x2400_0000 + 0x10, &s);
        assert!(find(&fake, IMAGE, out, &["Bobby"]).is_some());
    }

    #[test]
    fn an_element_holding_children_is_not_the_name() {
        let fake = Fake::default();
        let out = row(&fake, "Bobby");
        // The leaf now holds a child: it is a container, not the name's text.
        let (leaf, inner) = (0x2400_0000, 0x2900_0000);
        fake.zeros(inner, 0x40);
        fake.zeros(leaf, 0x40);
        fake.inline_string(leaf, "Bobby");
        fake.element(leaf + 0x20, inner, LEAF);
        assert_eq!(find(&fake, IMAGE, out, &["Bobby"]), None);
        // Without the child it is.
        fake.zeros(leaf + 0x20, 0x20);
        assert_eq!(find(&fake, IMAGE, out, &["Bobby"]).map(|f| f.at), Some(0));
        fake.element(leaf + 0x20, inner, LEAF);
        assert_eq!(find(&fake, IMAGE, out, &["Bobby"]), None);
    }
    /// MessageLogger's earlier versions with the body (`editStyle`): `above` puts them first
    /// in the column, before the body's element; else after it, as since 1.0.4.
    #[test]
    fn the_earlier_versions_go_before_or_after_the_body_in_its_column() {
        use crate::hooks::element::stand_in::{self, Call};
        for above in [false, true] {
            let fake = Fake::default();
            let data = 0x2a00_0000;
            fake.zeros(data, 0x40);
            // The body's slot: real memory, which the column is written into.
            let body = [0x5000_0000u64, data as u64, LEAF as u64, 0];
            let mut slot = body;
            let at = (&raw mut slot) as usize;
            fake.element(at, data, LEAF);
            let found = Found {
                slot: at,
                depth: 1,
                parent_rva: 0,
                offset: 0,
                at: 0,
            };
            stand_in::take();
            // SAFETY: the stand-in builders over this test's slot.
            let placed = unsafe {
                place_beside(
                    &stand_in::BUILDERS,
                    &fake,
                    found,
                    &[Child::Text("helo (edited)")],
                    above,
                )
            };
            assert!(matches!(placed, Ok(true)), "{placed:?}");
            assert_ne!(slot, body, "the column is in the slot");
            let pushed: Vec<[u64; 4]> = stand_in::take()
                .into_iter()
                .filter_map(|c| match c {
                    Call::Push { child, .. } => Some(child),
                    _ => None,
                })
                .collect();
            let of_body = pushed.iter().position(|c| *c == body).unwrap();
            let of_edits = pushed.iter().position(|c| c[0] == 0x7E).unwrap();
            assert_eq!(of_edits < of_body, above, "above: {above}, {pushed:x?}");
        }
    }
}
