//! Where the GIF picker's constructor builds a picker, for BetterGifPicker (P.27).
//!
//! Vencord's BetterGifPicker makes the picker open on the favourites view instead of trending and
//! categories (`resultType: null` becomes `"Favorites"`). Phoenix's `GifPicker` keeps its view as
//! one byte, 0 for the front page (trending and categories) and 4 for favourites mode, which the
//! tile pick sets and the render tests for ("No GIFs here yet. Use Add to Favorites…"). The
//! constructor, `GifPicker::new(out, ..) -> out`, never stores that byte: the front page is the
//! zero of the value it builds. A detour on it can set the byte to 4 on the way out (live on
//! Stable 2.0.101321, 2026-12-15: that one byte opens the picker on favourites, and Back goes to
//! the normal front page).
//!
//! The byte's offset and the favourites value come from the render, the one function of the
//! picker that compares it with a constant 4. The constructor is the one function of the picker's
//! source file called from a single place that copies a value a little longer than that offset to
//! its out pointer (`rep movsb` on Stable, a linked `memcpy` on Canary 2.0.101700).

use iced_x86::Mnemonic;

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op},
    locate::gif_picker,
};

/// The picker's source file, whose functions can panic there (the render, the constructor, and
/// the methods that index the category table).
const SOURCE: &str = "chat/gif_picker.rs";
/// Most the picker value may reach past its mode byte: a tag byte, flags and padding follow it
/// (2 bytes on Stable 2.0.101321, 9 on Canary 2.0.101700).
const TAIL: u64 = 0x20;
/// The steps after a size load that may hold the copy of that many bytes.
const COPY_REACH: usize = 8;

/// The constructor and the byte it should set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GifPickerStart {
    /// `fn(out: *mut GifPicker, ..) -> *mut GifPicker`, `GifPicker::new` (Rust's out pointer in
    /// the first argument register, returned in the first return register).
    pub new: usize,
    /// The offset in the picker of the mode byte, 0 on the front page.
    pub mode: usize,
    /// The mode byte's value in favourites mode.
    pub favorites: u8,
}

/// Locates [`GifPickerStart`].
pub fn gif_picker_start(ix: &Index<'_>) -> Found<GifPickerStart> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("only Windows x86-64 is supported".to_owned());
    }
    let render = ix
        .func(gif_picker::gif_picker(ix)?.render)
        .map_err(|e| format!("GIF picker render: {e}"))?;
    let (mode, favorites) = mode_byte(&render)?;
    let candidates = ix
        .source(SOURCE)
        .into_iter()
        .filter(|func| func.start != render.start)
        .filter(|func| ix.call_sites(func.start).len() == 1)
        .filter(|func| copies_value(ix, func, mode as u64))
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let new = crate::only(candidates, "GIF picker constructor")?;
    crate::locate::entry_hookable(ix, new)?;
    Ok(GifPickerStart {
        new,
        mode,
        favorites,
    })
}

/// The offset of the byte the render compares with the constant 4 (favourites mode), and 4.
fn mode_byte(render: &Func<'_>) -> Found<(usize, u8)> {
    const FAVORITES: u64 = 4;
    let steps = render.flat_steps();
    let mut offsets = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        match step.op {
            Op::CmpMem {
                offset,
                size: 1,
                value: FAVORITES,
                ..
            } if offset > 0 => offsets.push(offset),
            Op::Cmp {
                reg,
                value: FAVORITES,
            } => {
                // `mov al, [reg + offset]; cmp al, 4`, as the empty-favourites test is built.
                let loaded =
                    steps[at.saturating_sub(3)..at]
                        .iter()
                        .rev()
                        .find_map(|prev| match prev.op {
                            Op::Load {
                                reg: into,
                                offset,
                                size: 1,
                                ..
                            } if into == reg && offset > 0 => Some(offset),
                            _ => None,
                        });
                offsets.extend(loaded);
            }
            _ => {}
        }
    }
    let offset = crate::only(offsets, "GIF picker mode byte")?;
    let offset = usize::try_from(offset).map_err(|_| "GIF picker mode byte is negative")?;
    Ok((offset, 4))
}

/// Whether `func` loads a size a little past `mode` and copies that many bytes (a `rep movsb`, or
/// a call to a linked block copy) right after.
fn copies_value(ix: &Index<'_>, func: &Func<'_>, mode: u64) -> bool {
    let steps = func.flat_steps();
    steps.iter().enumerate().any(|(at, step)| {
        matches!(step.op, Op::Imm { value, .. } if (mode + 1..=mode + TAIL).contains(&value))
            && steps[at + 1..].iter().take(COPY_REACH).any(|next| {
                matches!(next.native, Native::X86(Mnemonic::Movsb))
                    || matches!(next.op, Op::Call(target) if ix.is_block_copy(target))
            })
    })
}
