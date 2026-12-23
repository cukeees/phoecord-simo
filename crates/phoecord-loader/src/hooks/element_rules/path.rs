//! An element's path: the names on the window's ID stack, with a level for each container being
//! laid out that has no name of its own.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.

use crate::theme::elements::selector::{Level, NameSet};
use phoecord_sigs::locate::elements::IdStack;
use std::cell::RefCell;
use std::ops::Range;
use std::slice;

/// The longest name read.
const LONGEST: usize = 512;
/// `gpui::SharedString`: a smaller tag is an inline length, `STATIC` a `&'static str` and `ARC`
/// an `Arc<str>` whose bytes follow its two counts.
const STATIC: u8 = 0x18;
const ARC: u8 = 0x19;
const SHARED_STRING: usize = 24;

/// Where an `ElementId` holds a name, and where a static name can be.
#[derive(Clone, Debug)]
pub struct Names {
    /// The variants that start with a name: `ElementLayout::names`.
    variants: [(u8, usize); 2],
    /// Discord's image, where a `&'static str` lies.
    image: Range<usize>,
}

impl Names {
    pub fn new(variants: [(u8, usize); 2], image: Range<usize>) -> Self {
        Self { variants, image }
    }

    fn in_image(&self, ptr: usize, len: usize) -> bool {
        ptr.checked_add(len)
            .is_some_and(|end| self.image.contains(&ptr) && end <= self.image.end)
    }
}

/// The text of the `SharedString` at `at`, read without touching it: inline after its tag, a
/// static's own, or an `Arc<str>`'s after its two counts.
///
/// # Safety
/// `at` is readable for 24 bytes.
pub unsafe fn shared_text(at: *const u8) -> Option<(u8, usize, usize)> {
    // SAFETY: the caller's 24 readable bytes.
    let (tag, ptr, len) = unsafe {
        (
            at.read(),
            at.add(8).cast::<usize>().read_unaligned(),
            at.add(16).cast::<usize>().read_unaligned(),
        )
    };
    match tag {
        len @ 0..STATIC => Some((tag, at as usize + 1, usize::from(len))),
        STATIC if ptr != 0 => Some((tag, ptr, len)),
        ARC if ptr != 0 && ptr.is_multiple_of(8) => Some((tag, ptr + 16, len)),
        _ => None,
    }
}

/// The window's ID stack, its entries' bytes.
#[derive(Clone, Copy)]
pub struct Stack<'a> {
    bytes: &'a [u8],
    entry: usize,
    names: &'a Names,
}

impl<'a> Stack<'a> {
    /// The ID stack of `window`, laid out as `at` says.
    ///
    /// # Safety
    /// `window` is the live `Window` Discord is laying out or painting in.
    pub unsafe fn of(window: *const u8, at: &IdStack, names: &'a Names) -> Option<Self> {
        if at.entry == 0 {
            return None;
        }
        // SAFETY: the caller's live window, `at` decoded from the code that pushes and pops
        // this stack: its capacity word, then the inline entries or the heap pointer and length.
        unsafe {
            let capacity = window.add(at.capacity).cast::<usize>().read_unaligned();
            let (data, len) = if capacity > at.inline {
                let heap = window.add(at.data).cast::<[usize; 2]>().read_unaligned();
                (heap[0] as *const u8, heap[1])
            } else {
                (window.add(at.data), capacity)
            };
            (!data.is_null() && len <= 256).then(|| Self {
                bytes: slice::from_raw_parts(data, len * at.entry),
                entry: at.entry,
                names,
            })
        }
    }

    pub const fn len(&self) -> usize {
        self.bytes.len() / self.entry
    }

    /// The name of entry `index`, if it has one: a `SharedString` whose tag, length and place
    /// make sense, else none.
    pub fn name(&self, index: usize) -> Option<&'a [u8]> {
        let entry = self
            .bytes
            .get(index * self.entry..(index + 1) * self.entry)?;
        let (_, at) = self
            .names
            .variants
            .into_iter()
            .find(|&(tag, at)| entry[0] == tag && at + SHARED_STRING <= entry.len())?;
        // SAFETY: 24 bytes of the entry, checked above.
        let (tag, ptr, len) = unsafe { shared_text(entry[at..].as_ptr()) }?;
        let fits = tag != STATIC
            || self.names.in_image(ptr, len)
            || crate::hooks::element::interned_at(ptr, len);
        // SAFETY: the `SharedString`'s own bytes while its entry is on the stack, the window's ID
        // stack holding the ID that owns them: a static name's inside Discord's image (or one of
        // PhoeCord's own interned strings), checked above, an `Arc`'s after the counts its
        // non-null, aligned pointer leads to, an inline one's in the entry.
        (fits && (1..=LONGEST).contains(&len))
            .then(|| unsafe { slice::from_raw_parts(ptr as *const u8, len) })
    }

    pub fn names(&self, from: usize) -> impl Iterator<Item = &'a [u8]> + '_ {
        (from..self.len()).filter_map(|index| self.name(index))
    }
}

/// One container whose layout is under way on this thread.
#[derive(Clone, Copy, Default)]
pub struct Frame {
    /// The stack's length with this container's own entries on it.
    pub id_len: usize,
    /// Its own ID has a name, the last entry.
    pub named: bool,
    /// Its place among its parent's children, and their number.
    pub place: Option<(u32, u32)>,
    /// The `Div`, whose children are read for their places.
    pub div: usize,
    /// Every name on its path.
    pub names: NameSet,
    /// Whether a `::before` and an `::after` were added to its children.
    pub added: [bool; 2],
}

/// The deepest path read.
pub const DEEPEST: usize = 128;

thread_local! {
    /// The containers being laid out, outermost first: the chain of ancestors back to where this
    /// layout pass began.
    pub static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

/// The path of the container whose frame is the last of `frames`: the names each frame's entries
/// cover, a level for a frame without one, each at the frame's place. `None` if it is deeper than
/// [`DEEPEST`].
pub fn read<'a>(
    frames: &[Frame],
    stack: Stack<'a>,
    levels: &mut [Level<'a>; DEEPEST],
) -> Option<usize> {
    #[cfg(test)]
    tests::READS.set(tests::READS.get() + 1);
    let (mut count, mut start) = (0, 0);
    for frame in frames {
        let end = frame.id_len.clamp(start, stack.len());
        let own = frame.named.then(|| end.checked_sub(1)).flatten();
        let named = (start..end).filter_map(|index| Some((stack.name(index)?, Some(index) == own)));
        let unnamed = (!frame.named && frame.id_len != 0).then_some((&[][..], true));
        for (name, container) in named.chain(unnamed) {
            *levels.get_mut(count)? = Level {
                name,
                place: frame.place,
                container,
                ..Level::EMPTY
            };
            count += 1;
        }
        start = end;
    }
    Some(count)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        /// Counts the paths read.
        pub static READS: Cell<usize> = const { Cell::new(0) };
    }

    pub const ENTRY: usize = 40;

    pub static NAMES: Names = Names {
        variants: [(2, 8), (5, 16)],
        image: 0..usize::MAX,
    };

    impl<'a> Stack<'a> {
        pub const fn new(bytes: &'a [u8]) -> Self {
            Self {
                bytes,
                entry: ENTRY,
                names: &NAMES,
            }
        }
    }

    /// An ID stack of these entries, `None` for an ID without a name.
    pub fn stack(names: &[Option<&'static str>]) -> Vec<u8> {
        let mut bytes = vec![0u8; names.len() * ENTRY];
        for (entry, name) in bytes.chunks_mut(ENTRY).zip(names) {
            let Some(name) = name else {
                entry[0] = 1;
                continue;
            };
            entry[0] = 2;
            entry[8] = STATIC;
            entry[16..24].copy_from_slice(&(name.as_ptr() as usize).to_ne_bytes());
            entry[24..32].copy_from_slice(&name.len().to_ne_bytes());
        }
        bytes
    }

    #[test]
    fn a_path_has_the_names_and_a_level_for_each_unnamed_container() {
        let bytes = stack(&[Some("app"), Some("mana::Avatar"), Some("face"), None]);
        let stack = Stack::new(&bytes);
        let frames = [
            Frame {
                id_len: 1,
                named: true,
                ..Frame::default()
            },
            Frame {
                id_len: 1,
                place: Some((2, 3)),
                ..Frame::default()
            },
            Frame {
                id_len: 3,
                named: true,
                place: Some((1, 1)),
                ..Frame::default()
            },
        ];
        let mut levels = [Level::EMPTY; DEEPEST];
        let count = read(&frames, stack, &mut levels).expect("path");
        let names = levels[..count]
            .iter()
            .map(|level| {
                (
                    String::from_utf8_lossy(level.name).into_owned(),
                    level.container,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                ("app".to_owned(), true),
                (String::new(), true),
                ("mana::Avatar".to_owned(), false),
                ("face".to_owned(), true),
            ]
        );
        assert_eq!(levels[1].place, Some((2, 3)));
        assert_eq!(stack.name(3), None, "an ID without a name");
    }

    #[test]
    fn a_static_name_outside_discords_image_is_not_read() {
        let names = Names::new([(2, 8), (5, 16)], 0..1);
        let bytes = stack(&[Some("a-name")]);
        let stack = Stack {
            bytes: &bytes,
            entry: ENTRY,
            names: &names,
        };
        assert_eq!(stack.name(0), None);
    }
}
