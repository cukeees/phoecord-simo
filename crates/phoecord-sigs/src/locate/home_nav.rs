//! The rows above the DM list (Friends, Nitro Home, Shop, Quests, "In case you missed it"):
//! static `HomeNavSlot`s that HideNitroClutter takes out of the list.
//!
//! Each row is a `0x30`-byte static the client registers once at start and copies into its list:
//!
//! | Offset | Field |
//! |:---|:---|
//! | `+0x00` | `selected(route) -> bool` |
//! | `+0x08` | `render` |
//! | `+0x10` | `Option<visible(workspace, cx) -> bool>`: when it answers false the row is left out of the list, its room too |
//! | `+0x18`, `+0x20` | two more optional functions |
//! | `+0x28` | the row's height, an `f32` |
//! | `+0x2c` | its order, a `u8` (the rest is padding) |
//!
//! A row is found from a string or source file that only its `render` uses: the one static that
//! holds a pointer to that render at `+0x08` and has the shape above is the row's slot. Exactly one
//! match or a miss, per row.

use crate::{Found, index::Index, only};

/// Where the row's optional `visible` function sits in its slot.
pub const SLOT_VISIBLE: usize = 0x10;
/// Where the row's `render` sits in its slot.
pub const SLOT_RENDER: usize = 0x8;
/// The slot's size.
pub const SLOT_SIZE: usize = 0x30;
const SLOT_HEIGHT: usize = 0x28;
const SLOT_ORDER: usize = 0x2c;

/// One row's slot: its address and the `visible` function it holds, `0` for none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NavSlot {
    pub slot: usize,
    pub visible: usize,
}

/// A row HideNitroClutter can hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Nitro,
    Shop,
    Quests,
    Icymi,
}

/// What only one row's render uses.
enum Mark {
    /// A string the render loads.
    Text(&'static [u8]),
    /// A source file the render's panics name.
    Source(&'static str),
}

impl Row {
    pub const ALL: [Row; 4] = [Row::Nitro, Row::Shop, Row::Quests, Row::Icymi];

    pub fn name(self) -> &'static str {
        match self {
            Row::Nitro => "nitro row",
            Row::Shop => "shop row",
            Row::Quests => "quests row",
            Row::Icymi => "icymi row",
        }
    }

    fn mark(self) -> Mark {
        match self {
            Row::Nitro => Mark::Text(b"dm-nitro-row-anchor"),
            Row::Shop => Mark::Text(b"dm-shop-row-anchor"),
            Row::Quests => Mark::Source("src/nav/quests_entrypoint.rs"),
            Row::Icymi => Mark::Text(b"PrivateChannels.ICYMIButton"),
        }
    }
}

/// The slot of `row`, with addresses as the image has them.
pub fn nav_slot(ix: &Index<'_>, row: Row) -> Found<NavSlot> {
    let renders: Vec<usize> = match row.mark() {
        Mark::Text(text) => ix
            .text(text)
            .into_iter()
            .flat_map(|at| ix.loads_of(at..at + 1))
            .filter_map(|(site, _)| ix.function(site).map(|f| f.start))
            .collect(),
        Mark::Source(file) => ix.source(file).iter().map(|f| f.start).collect(),
    };
    if renders.is_empty() {
        return Err(format!("{}: its render was not found", row.name()));
    }
    let image = ix.image;
    let in_data = |at: usize| {
        image
            .segments
            .iter()
            .any(|s| s.contains(at) && !s.executable)
    };
    // A leaf function has no unwind entry on Windows: the Nitro row's `selected` (`cmp dword ptr
    // [rcx], 1; ja ...`, Stable 2.0.101652 and 2.0.101989) is one. On a PE image any address in
    // `.text` is code; ELF builds keep `.rodata` in the executable segment, so there only the
    // unwind table counts.
    let function = |f: usize| image.is_function(f) || (image.pdata.is_some() && image.is_code(f));
    let mut renders = renders;
    renders.sort_unstable();
    renders.dedup();
    let slots: Vec<usize> = renders
        .into_iter()
        .flat_map(|render| image.pointers_to(render))
        .filter(|&at| in_data(at))
        .filter_map(|at| at.checked_sub(SLOT_RENDER))
        .filter(|&slot| {
            let word = |off: usize| image.read_usize(slot + off);
            let words = [0, SLOT_RENDER, SLOT_VISIBLE, 0x18, 0x20].map(word);
            let tail = (
                image.read_u32(slot + SLOT_HEIGHT),
                image.read_u32(slot + SLOT_ORDER),
            );
            match (words, tail) {
                ([Some(a), Some(b), Some(c), Some(d), Some(e)], (Some(h), Some(o))) => {
                    is_slot([a, b, c, d, e], h, o, function)
                }
                _ => false,
            }
        })
        .collect();
    let slot = only(slots, row.name())?;
    let visible = image
        .read_usize(slot + SLOT_VISIBLE)
        .ok_or_else(|| format!("{}: its slot cannot be read", row.name()))?;
    Ok(NavSlot { slot, visible })
}

/// Whether five words, a height and an order read at one address are a `HomeNavSlot`:
/// `selected` and `render` are functions, the three optional ones functions or null, the height a
/// row's (20 to 80 px) and the order a small byte with zero padding.
fn is_slot(words: [usize; 5], height: u32, order: u32, function: impl Fn(usize) -> bool) -> bool {
    let [selected, render, visible, d, e] = words;
    let optional = |w: usize| w == 0 || function(w);
    function(selected)
        && function(render)
        && optional(visible)
        && optional(d)
        && optional(e)
        && (20.0..=80.0).contains(&f32::from_bits(height))
        && order < 32
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORTY: u32 = 0x4220_0000;

    fn function(w: usize) -> bool {
        (0x1000..0x2000).contains(&w)
    }

    #[test]
    fn a_slot_has_two_functions_three_optional_ones_a_height_and_an_order() {
        assert!(is_slot([0x1100, 0x1200, 0, 0, 0], FORTY, 5, function));
        assert!(is_slot(
            [0x1100, 0x1200, 0x1300, 0x1400, 0],
            FORTY,
            4,
            function
        ));
    }

    #[test]
    fn anything_else_is_not_a_slot() {
        // No `selected`.
        assert!(!is_slot([0, 0x1200, 0, 0, 0], FORTY, 5, function));
        // An optional word that is no function.
        assert!(!is_slot([0x1100, 0x1200, 0x9999, 0, 0], FORTY, 5, function));
        // No row's height.
        assert!(!is_slot([0x1100, 0x1200, 0, 0, 0], 0, 5, function));
        assert!(!is_slot(
            [0x1100, 0x1200, 0, 0, 0],
            500f32.to_bits(),
            5,
            function
        ));
        // Padding that is not zero.
        assert!(!is_slot(
            [0x1100, 0x1200, 0, 0, 0],
            FORTY,
            0x0100_0005,
            function
        ));
    }
}
