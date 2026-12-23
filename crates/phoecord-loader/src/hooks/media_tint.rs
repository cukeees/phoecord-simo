//! MessageLogger's red over a deleted message's media (Vencord parity, asked for by Luna): what
//! is left of #814's media tint, read only.
//!
//! #814 wrapped each picture of a deleted message where it was: the picture's slot, found by
//! walking the row's (or the body's) element tree for elements whose vtable is the client's
//! image element ([`count`]'s walk), got a `div` holding the picture and a red layer. That
//! write is gone (2026-12-16): the only time it ran live (Stable 2.0.101321, loader 1.1.1, a
//! picture in a deleted row) the client panicked 0.28 s later in the message pane with GPUI's
//! `must call prepaint before paint` and closed. The walk finds "children" from the bytes of an
//! element (four words shaped as an `AnyElement`, inline in its data or in a `Vec` it points
//! at), so it cannot tell a slot its parent lays out, prepaints and paints like a `div`'s child
//! from bytes the client uses otherwise: the body's view element keeps its `Lowered` value
//! inline (`super::message_body`) and lays it out later through closures of its own, media
//! elements (GIFs, stickers, video posters) drive their own children, and an element's unused
//! bytes still hold the arena's words from the last frame. A wrap written into such a place
//! hands the client an element it never prepaints, or one it does not own.
//!
//! The red over a deleted message's pictures is now only the row's cover
//! ([`super::element::Composed::cover`]): one layer PhoeCord pushes into its own root `div`
//! when the row's render returns, before layout, over everything the row draws (the body's
//! pictures included). No client slot is written for media. What stays here reads only:
//! the image element's [`Shape`] (read from the client's code) and [`note_in`], which counts a
//! deleted message's pictures once per run for the log.

use super::abi::Memory;
use super::element::Builders;
use super::header_name::{self, Image};
use super::style;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// Vencord's red, `#F23F43`.
pub const RED: u32 = phoecord_plugins::message_logger::RED & 0x00FF_FFFF;

/// The client's image element on this build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    /// The vtable of its `Drawable`, which the element's `AnyElement` carries.
    pub vtable: usize,
    /// Where the element's `StyleRefinement` is in the `Drawable` (the element's data).
    pub style_at: usize,
}

/// From the first bytes of the image element's `into_any_element` at `ip`: the element copied
/// (`lea rcx, [rsp + a]; mov r8d, 0x320; call memcpy`) into a `Drawable` that is then handed on
/// (`lea rdx, [rsp + b]; mov rcx, ..; call move`). The element's offset in the `Drawable`
/// (`a - b`) and the address of the function it is handed to.
pub fn decode_copy(code: &[u8], ip: usize) -> Option<(usize, usize)> {
    let copy = (0..code.len().saturating_sub(11)).find(|&i| {
        code[i..i + 4] == [0x48, 0x8D, 0x4C, 0x24]
            && code[i + 5..i + 11] == [0x41, 0xB8, 0x20, 0x03, 0x00, 0x00]
    })?;
    let a = usize::from(code[copy + 4]);
    let hand = (copy + 11..code.len().saturating_sub(13)).find(|&i| {
        code[i..i + 4] == [0x48, 0x8D, 0x54, 0x24] && code[i + 5] == 0x48 && code[i + 8] == 0xE8
    })?;
    let b = usize::from(code[hand + 4]);
    let rel = i32::from_le_bytes(code.get(hand + 9..hand + 13)?.try_into().ok()?);
    let callee = (ip + hand + 13).checked_add_signed(rel as isize)?;
    Some((a.checked_sub(b)?, callee))
}

/// From the first bytes of the function at `ip` that moves the `Drawable` into the arena: the
/// vtable it writes as the `AnyElement`'s third word (`lea rax, [rip + vt]; mov [reg + 0x10],
/// rax`), when it writes exactly one.
pub fn decode_vtable(code: &[u8], ip: usize) -> Option<usize> {
    let mut found = None;
    for i in 0..code.len().saturating_sub(11) {
        if code[i..i + 3] == [0x48, 0x8D, 0x05]
            && code[i + 7..i + 9] == [0x48, 0x89]
            && matches!(code[i + 9], 0x40..=0x43 | 0x46 | 0x47)
            && code[i + 10] == 0x10
        {
            let rel = i32::from_le_bytes(code[i + 3..i + 7].try_into().ok()?);
            let vtable = (ip + i + 7).checked_add_signed(rel as isize)?;
            if found.replace(vtable).is_some() {
                return None;
            }
        }
    }
    found
}

/// The image element's [`Shape`], read from `into_any` (the image element's
/// `into_any_element`) in this process; `None` when the code is not of the shape above or the
/// vtable does not look like one of an element big enough to hold the style.
pub fn shape(mem: &dyn Memory, image: Image, into_any: usize) -> Option<Shape> {
    let mut code = [0u8; 0xA0];
    if !mem.read(into_any, &mut code) {
        return None;
    }
    let (style_at, callee) = decode_copy(&code, into_any)?;
    let mut code = vec![0u8; 0x200];
    if !mem.read(callee, &mut code) {
        return None;
    }
    let vtable = decode_vtable(&code, callee)?;
    if vtable < image.base || vtable - image.base >= image.len {
        return None;
    }
    let size = mem.word(vtable.checked_add(8)?)?;
    let align = mem.word(vtable.checked_add(16)?)?;
    (size >= style_at + style::REFINEMENT_LEN && size <= 0x4000 && align == 8)
        .then_some(Shape { vtable, style_at })
}

/// The pictures in the element at `out`: elements whose vtable is the image element's, reached
/// from `out` through slots their parents own (inline or in a `Vec` they point at). Read only:
/// nothing found here is written, moved or wrapped.
pub fn count(mem: &dyn Memory, image: Image, out: usize, shape: Shape) -> usize {
    let mut found = 0;
    let Some(root) = header_name::element_at(mem, image, out) else {
        return found;
    };
    let mut seen = HashSet::new();
    let mut stack = vec![(root, 0usize)];
    while let Some((node, depth)) = stack.pop() {
        if seen.len() >= header_name::MAX_NODES
            || depth > header_name::MAX_DEPTH
            || !seen.insert(node.data)
        {
            continue;
        }
        if node.vtable == shape.vtable {
            // A picture holds no element of its own to look into.
            if depth > 0 {
                found += 1;
            }
            continue;
        }
        let mut buf = vec![0u8; node.size.min(header_name::SCAN)];
        if !mem.read(node.data, &mut buf) {
            continue;
        }
        for (_, child, owned, _) in header_name::children(mem, image, node, &buf)
            .into_iter()
            .rev()
        {
            if owned {
                stack.push((child, depth + 1));
            }
        }
    }
    found
}

static SHAPE: OnceLock<Option<Shape>> = OnceLock::new();
static SAID_SHAPE: AtomicBool = AtomicBool::new(false);
static SAID_COVERED: AtomicBool = AtomicBool::new(false);

fn once(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::Relaxed)
}

/// Says once per run how many pictures the first deleted message with any has in the element at
/// `out` (`place` names it in the log), and that they are under the row's red cover, not wrapped.
/// Reads only, and stops reading once that line is written. The number counted (0 once said).
pub fn note_in(
    builders: &Builders,
    mem: &dyn Memory,
    image: Image,
    out: usize,
    place: &str,
    log: &dyn Fn(&str),
) -> usize {
    if SAID_COVERED.load(Ordering::Relaxed) {
        return 0;
    }
    let shape = *SHAPE.get_or_init(|| {
        let into_any = builders.images.map(|images| images.into_any as usize)?;
        shape(mem, image, into_any)
    });
    let Some(shape) = shape else {
        if once(&SAID_SHAPE) {
            log(
                "message logger: media: the client's image element was not read on this build; a deleted message's pictures are still under the row's red cover",
            );
        }
        return 0;
    };
    let found = count(mem, image, out, shape);
    if found > 0 && once(&SAID_COVERED) {
        log(&format!(
            "message logger: media: {found} picture(s) of a deleted message's {place} under the row's red cover, not wrapped in place (image element vt+{:#x}, style +{:#x})",
            shape.vtable.wrapping_sub(image.base),
            shape.style_at
        ));
    }
    found
}

/// Whether a message's text links media the client plays with a player of its own: a GIF from
/// the picker (Tenor, Giphy, which Discord shows as a looping video), or a link to an animated
/// picture or a video file. Case is ignored.
pub fn animated_link(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    ["tenor.com/", "giphy.com/", "klipy.com/"]
        .iter()
        .any(|host| lower.contains(host))
        || lower.split_whitespace().any(|word| {
            let path = word.split(['?', '#']).next().unwrap_or(word);
            (path.starts_with("http://") || path.starts_with("https://"))
                && [".gif", ".gifv", ".mp4", ".webm", ".mov"]
                    .iter()
                    .any(|ext| path.ends_with(ext))
        })
}

static SAID_ANIMATED: AtomicBool = AtomicBool::new(false);

/// Says once per run that a deleted message's GIF or video is not under the red: its player
/// draws it over the row's cover (seen live on Stable 2.0.101321, 2026-12-16: the row red, the
/// GIF in its own colours). No layer PhoeCord can make paints after that player on this build,
/// and wrapping the player's slot is what crashed the client (the module's doc). Whether it was
/// said now.
pub fn note_animated(content: &str, log: &dyn Fn(&str)) -> bool {
    if SAID_ANIMATED.load(Ordering::Relaxed) || !animated_link(content) {
        return false;
    }
    if !once(&SAID_ANIMATED) {
        return false;
    }
    log(
        "message logger: media: a deleted message's GIF or video is drawn by its own player over the row's red cover and keeps its colours (no later layer is known on this build; its slot is never wrapped)",
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first bytes of the image element's `into_any_element` on Stable 2.0.101321
    /// (`0x1499ccf20`).
    const STABLE_INTO_ANY: [u8; 0x8e] = [
        0x56, 0x48, 0x81, 0xec, 0xa0, 0x06, 0x00, 0x00, 0x48, 0x89, 0xce, 0x48, 0x8d, 0x4c, 0x24,
        0x30, 0x41, 0xb8, 0x20, 0x03, 0x00, 0x00, 0xe8, 0x15, 0x8e, 0x80, 0x07, 0xc7, 0x84, 0x24,
        0x80, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x48, 0xc7, 0x84, 0x24, 0x50, 0x03, 0x00,
        0x00, 0x02, 0x00, 0x00, 0x00, 0x0f, 0x57, 0xc0, 0x0f, 0x11, 0x84, 0x24, 0x88, 0x06, 0x00,
        0x00, 0x48, 0xc7, 0x44, 0x24, 0x20, 0x00, 0x00, 0x00, 0x00, 0xc6, 0x84, 0x24, 0x98, 0x06,
        0x00, 0x00, 0x00, 0x48, 0xc7, 0x84, 0x24, 0xd0, 0x05, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
        0x48, 0x8d, 0x05, 0xa9, 0x25, 0x8c, 0x0b, 0x48, 0x89, 0x84, 0x24, 0x70, 0x06, 0x00, 0x00,
        0x48, 0xc7, 0x84, 0x24, 0x78, 0x06, 0x00, 0x00, 0x2c, 0x00, 0x00, 0x00, 0x48, 0x8d, 0x54,
        0x24, 0x20, 0x48, 0x89, 0xf1, 0xe8, 0xee, 0x9a, 0xca, 0xff, 0x48, 0x89, 0xf0, 0x48, 0x81,
        0xc4, 0xa0, 0x06, 0x00, 0x00, 0x5e, 0xc3,
    ];

    /// The arena move's vtable store on Stable 2.0.101321 (`0x149676b91`), in its function.
    const STABLE_STORE: [u8; 0x24] = [
        0x80, 0x78, 0x10, 0x00, 0x0f, 0x84, 0xac, 0x00, 0x00, 0x00, 0x48, 0x89, 0x06, 0x48, 0x89,
        0x4e, 0x08, 0x48, 0x8d, 0x05, 0xef, 0x03, 0xc0, 0x0b, 0x48, 0x89, 0x46, 0x10, 0x48, 0xc7,
        0x46, 0x18, 0x00, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn gifs_and_videos_are_told_from_other_links() {
        assert!(animated_link("https://tenor.com/view/cat-dance-gif-123"));
        assert!(animated_link(
            "look https://media.giphy.com/media/x/giphy.GIF"
        ));
        assert!(animated_link(
            "https://cdn.discordapp.com/a/b/clip.mp4?ex=1&is=2"
        ));
        assert!(!animated_link("https://example.com/page"));
        assert!(!animated_link("a .gif in words"));
        assert!(!animated_link(""));
    }

    #[test]
    fn an_animated_deleted_message_is_said_once() {
        let said = std::cell::RefCell::new(Vec::new());
        let log = |line: &str| said.borrow_mut().push(line.to_owned());
        assert!(!note_animated("no link", &log));
        assert!(note_animated("https://tenor.com/view/x", &log));
        assert!(!note_animated("https://tenor.com/view/y", &log));
        assert_eq!(said.borrow().len(), 1);
        assert!(said.borrow()[0].contains("own player"));
    }

    #[test]
    fn stables_image_element_is_read_from_its_into_any() {
        let ip = 0x1_499c_cf20;
        assert_eq!(
            decode_copy(&STABLE_INTO_ANY, ip),
            Some((0x10, 0x1_4967_6a90))
        );
        assert_eq!(
            decode_vtable(&STABLE_STORE, 0x1_4967_6b91),
            Some(0x1_5527_6f98)
        );
        // Another size copied is not the image element's.
        let mut other = STABLE_INTO_ANY;
        other[18] = 0x21;
        assert_eq!(decode_copy(&other, ip), None);
        // Two vtable stores: which one is the element's is not known.
        let mut twice = STABLE_STORE.to_vec();
        twice.extend_from_slice(&STABLE_STORE);
        assert_eq!(decode_vtable(&twice, 0x1_4967_6b91), None);
    }

    /// Stand-in memory: bytes at addresses.
    #[derive(Default)]
    struct Bytes(std::cell::RefCell<std::collections::HashMap<usize, u8>>);

    impl Bytes {
        fn put(&self, at: usize, bytes: &[u8]) {
            let mut map = self.0.borrow_mut();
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
            let map = self.0.borrow();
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
    const BOX: usize = 0x1_4100_0000;
    const PIC: usize = 0x1_4100_1000;
    const SHAPE: Shape = Shape {
        vtable: PIC,
        style_at: 0x10,
    };

    fn vtable(mem: &Bytes, at: usize, size: usize) {
        mem.word(at, at + 0x800);
        mem.word(at + 8, size);
        mem.word(at + 16, 8);
    }

    /// A picture's data at `data`: an element of its own, nothing in it.
    fn picture(mem: &Bytes, data: usize) {
        mem.put(data, &[0u8; 0x10 + style::REFINEMENT_LEN]);
    }

    /// A row whose parent holds two pictures it owns (one inline, one in its `Vec`) and points
    /// at a third it does not: the owned two are counted, and not a byte of the tree changes.
    #[test]
    fn pictures_are_counted_and_never_written() {
        let mem = Bytes::default();
        vtable(&mem, BOX, 0x80);
        vtable(&mem, PIC, 0x400);
        let (inline, listed, stray) = (0x60_0000, 0x61_0000, 0x62_0000);
        for data in [inline, listed, stray] {
            picture(&mem, data);
        }
        let parent = 0x40_0000;
        let list = 0x41_0000;
        mem.put(parent, &[0u8; 0x80]);
        for (i, w) in [1, inline, PIC, 0].into_iter().enumerate() {
            mem.word(parent + 8 * i, w);
        }
        // A `Vec` (cap, ptr, len) of one picture.
        for (i, w) in [1, list, 1].into_iter().enumerate() {
            mem.word(parent + 0x20 + 8 * i, w);
        }
        for (i, w) in [1, listed, PIC, 0].into_iter().enumerate() {
            mem.word(list + 8 * i, w);
        }
        // A word pointing at a picture's slot elsewhere: not the parent's own.
        let elsewhere = 0x70_0000;
        for (i, w) in [1, stray, PIC, 0].into_iter().enumerate() {
            mem.word(elsewhere + 8 * i, w);
        }
        mem.word(parent + 0x50, elsewhere);
        let out = 0x50_0000;
        for (i, w) in [1, parent, BOX, 0].into_iter().enumerate() {
            mem.word(out + 8 * i, w);
        }
        let before = mem.0.borrow().clone();
        assert_eq!(count(&mem, IMAGE, out, SHAPE), 2);
        assert_eq!(*mem.0.borrow(), before, "the walk only reads");
        // The row's own element is never a picture of the row.
        let lone = 0x51_0000;
        for (i, w) in [1, inline, PIC, 0].into_iter().enumerate() {
            mem.word(lone + 8 * i, w);
        }
        assert_eq!(count(&mem, IMAGE, lone, SHAPE), 0);
    }
}
