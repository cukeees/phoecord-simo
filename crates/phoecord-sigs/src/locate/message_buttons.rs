//! What decides that a message's hover bar shows its extra buttons (copy link, mark unread, pin,
//! thread, ...), which ShowAllMessageButtons makes true with no key held.
//!
//! The client keeps "Shift is held" per window from the window's own "modifiers changed" events
//! (`mana-foundation`'s `window_state.rs`); the chat reads it when it renders and marks the rows
//! it applies to. For the row under the pointer one small function packs what its bar depends on
//! into one word: bit 0 "extra buttons" is the row's Shift mark (`+0x41` of the row's state on
//! 2.0.101989) unless something of the row is open (`+0x3c`), and developer mode and three more
//! flags follow a byte apart. The bar's button list is made from that word alone.
//!
//! The patch drops the Shift mark from bit 0: `and r15b, [rcx + 0x41]` becomes a `nop`, so the
//! bit is "nothing of the row is open". Nothing else sees a held Shift: a click still reads the
//! real one (Shift+click on "Delete" is what skips its question).
//!
//! Located by that shape: a function of a few calls that opens on "load a flag of the first
//! argument, flip it, `and` another flag of the same argument" and packs flags at bits 8, 16, 24
//! and 32. One match on Stable 2.0.101989.

use crate::{
    Found,
    index::{Index, Isa, Op},
    locate::CodePatch,
    one,
};

/// The most bytes the function takes (0x95 on Stable 2.0.101989).
const MOST: usize = 0x100;
/// How many instructions the flag's load is within: after the pushes and the frame.
const HEAD: usize = 16;
/// The bits the other flags are packed at, as `shl`'s operand.
const PACKED_AT: [u8; 4] = [8, 16, 24, 32];

/// The patch that shows every button of a message's hover bar without Shift.
pub fn expanded_patch(ix: &Index<'_>) -> Found<CodePatch> {
    if ix.isa != (Isa::X86_64 { win64: true }) {
        return Err("the hover bar's extra buttons are only located on Windows x86-64".into());
    }
    let state = ix.isa.arg(0).ok_or("no first argument register")?;
    let sites: Vec<usize> = ix
        .heads(HEAD, |head| {
            head.iter()
                .any(|step| matches!(step.op, Op::Load { base, size: 1, .. } if base == state))
        })
        .iter()
        .filter(|func| func.size() <= MOST)
        .filter_map(|func| {
            let code = ix.image.read(func.start, func.size())?;
            packs_flags(code)
                .then(|| shift_mark(code))
                .flatten()
                .map(|at| func.start + at)
        })
        .collect();
    let site = one("the hover bar's flags", &sites)?;
    let code = ix
        .image
        .read(site, 4)
        .ok_or_else(|| format!("{site:#x} is unmapped"))?;
    CodePatch::at(ix, site, &skipped(code))
}

/// The `and` at the start of `code` as a `nop` of its length: four bytes with a REX prefix, three
/// without, and then the unchanged byte after it, since Windows writes a patch of 1, 2 or 4 bytes.
fn skipped(code: &[u8]) -> [u8; 4] {
    if is_rex(code[0]) {
        [0x0F, 0x1F, 0x40, 0x00]
    } else {
        [0x0F, 0x1F, 0x00, code[3]]
    }
}

fn is_rex(byte: u8) -> bool {
    byte & 0xF0 == 0x40
}

/// Where `code` has the `and r8, [rcx + mark]` of `mov r8, [rcx + open]; xor r8, 1; and r8, [rcx +
/// mark]`, all of one register.
fn shift_mark(code: &[u8]) -> Option<usize> {
    // `[rcx + disp8]` with the register of `modrm`.
    let field = |modrm: u8| modrm & 0xC7 == 0x41;
    (0..code.len()).find_map(|start| {
        let rest = &code[start..];
        // `44` for r8b to r15b as the register of a load or an `and`, `41` as `xor`'s operand.
        let (load, flip, and) = match rest {
            [
                0x44,
                0x8A,
                load,
                _,
                0x41,
                0x80,
                flip,
                1,
                0x44,
                0x22,
                and,
                _,
                ..,
            ] => (load, flip, and),
            [0x8A, load, _, 0x80, flip, 1, 0x22, and, _, _, ..] => (load, flip, and),
            _ => return None,
        };
        let same = load == and && field(*load) && *flip == 0xF0 | (load >> 3 & 7);
        same.then_some(start + if rest[0] == 0x44 { 8 } else { 6 })
    })
}

/// Whether `code` shifts something left by each of [`PACKED_AT`]: `shl r, imm8`.
fn packs_flags(code: &[u8]) -> bool {
    PACKED_AT.iter().all(|&bits| {
        code.windows(3)
            .any(|w| w[0] == 0xC1 && w[1] & 0xF8 == 0xE0 && w[2] == bits)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stable 2.0.101989's function, 149 bytes at `0xa2d6160`.
    const FLAGS: &str = "415741565657555348 83ec284c89c74889d6448a793c4180f70144227941498d88f8670000\
                         e891caa80589c34c8bb6e80100004889f94c89f2e882ab9a0289c54889f94c89f2e86580\
                         9a024531f64885c0410f95c64889f94889f2e8c09ba8020fb6c048c1e02041c1e6184909\
                         c6400fb6c5c1e0104c09f00fb6cbc1e1084809c1410fb6c74809c84883c4285b5d5f5e41\
                         5e415fc3";

    fn bytes(hex: &str) -> Vec<u8> {
        let hex: String = hex.split_whitespace().collect();
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn the_shift_mark_is_found_and_only_it_is_dropped() {
        let code = bytes(FLAGS);
        assert_eq!(code.len(), 0x95);
        assert!(packs_flags(&code));
        let at = shift_mark(&code).unwrap();
        assert_eq!(at, 0x1A);
        assert_eq!(code[at..at + 4], [0x44, 0x22, 0x79, 0x41]);
        assert_eq!(skipped(&code[at..]), [0x0F, 0x1F, 0x40, 0x00]);
    }

    #[test]
    fn a_low_register_keeps_the_byte_after_the_and() {
        // `mov bl, [rcx + 0x3c]; xor bl, 1; and bl, [rcx + 0x41]; push rsi`.
        let code = [0x8A, 0x59, 0x3C, 0x80, 0xF3, 1, 0x22, 0x59, 0x41, 0x56];
        assert_eq!(shift_mark(&code), Some(6));
        assert_eq!(skipped(&code[6..]), [0x0F, 0x1F, 0x00, 0x56]);
    }

    #[test]
    fn another_register_base_or_packing_is_not_it() {
        let code = bytes(FLAGS);
        let at = shift_mark(&code).unwrap();
        // Another register is flipped; the `and` reads through `rdx`.
        for (byte, value) in [(at - 2, 0xF6), (at + 2, 0x7A)] {
            let mut other = code.clone();
            other[byte] = value;
            assert_eq!(shift_mark(&other), None);
        }
        assert_eq!(shift_mark(&code[..at + 2]), None);
        assert!(!packs_flags(&code[..0x60]));
    }
}
