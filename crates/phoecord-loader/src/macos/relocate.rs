//! Moving an arm64 function's opening into a trampoline (P.89).
//!
//! An entry hook on macOS writes [`PATCH`] bytes over the function's first four instructions:
//! `ldr x16, #8; br x16; .quad detour` ([`phoecord_sigs::arm64::absolute_jump`]). Those four
//! instructions run again, from the trampoline, when the detour calls the original. Most of them
//! are position-independent and are copied as they are; the ones that read the program counter
//! (branches, `adr`, `adrp`, literal loads) are rewritten into absolute forms that compute the
//! same result from their new address. The trampoline ends with a jump back to the fifth
//! instruction, through `x17`, or `x16` when the opening writes `x17`.
//!
//! Pure code over bytes, so it builds and is tested on every OS; the loader's `macos::detour`
//! places what it returns.

use std::fmt;

/// Bytes an entry hook writes over the target: four instructions.
pub const PATCH: usize = 16;

/// Instructions moved into the trampoline.
const MOVED: usize = PATCH / 4;

/// Why an opening cannot be moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelocateError {
    /// Fewer than [`PATCH`] bytes of code.
    Short,
    /// A branch among the moved instructions lands inside the moved range.
    InnerBranch(usize),
    /// The function ends (or leaves for good) inside the moved range, so the bytes after it are
    /// someone else's.
    EndsEarly(usize),
    /// Both scratch registers are written by the opening, leaving none for the jump back.
    NoScratch,
    /// An instruction form this relocator does not rewrite.
    Unsupported(usize, u32),
}

impl fmt::Display for RelocateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RelocateError::Short => write!(f, "fewer than {PATCH} bytes of code"),
            RelocateError::InnerBranch(at) => {
                write!(f, "the branch at {at:#x} lands inside the patched opening")
            }
            RelocateError::EndsEarly(at) => {
                write!(
                    f,
                    "the function leaves at {at:#x}, inside the patched opening"
                )
            }
            RelocateError::NoScratch => {
                f.write_str("the opening writes x16 and x17, leaving no register to jump back")
            }
            RelocateError::Unsupported(at, word) => {
                write!(f, "cannot move the instruction {word:#010x} at {at:#x}")
            }
        }
    }
}

impl std::error::Error for RelocateError {}

/// `br xN`.
const fn br(reg: u32) -> u32 {
    0xD61F_0000 | reg << 5
}

/// `blr xN`.
const fn blr(reg: u32) -> u32 {
    0xD63F_0000 | reg << 5
}

/// `ldr xN, #8`: the word after the next instruction.
const fn ldr_next_literal(reg: u32) -> u32 {
    0x5800_0040 | reg
}

/// `b #12`: over an eight-byte literal.
const SKIP_LITERAL: u32 = 0x1400_0003;

/// Sign-extends the low `bits` bits of `value`.
fn sext(value: u32, bits: u32) -> i64 {
    let shift = 64 - bits;
    (i64::from(value) << shift) >> shift
}

fn offset(pc: usize, delta: i64) -> usize {
    (pc as i64).wrapping_add(delta) as usize
}

/// What one instruction does to the program counter, decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Position-independent: copied as it is.
    Plain,
    /// `b target`.
    Branch(usize),
    /// `bl target`.
    Call(usize),
    /// A conditional branch: the word with its sense inverted and its offset cleared, and the
    /// target. `b.cond`, `cbz`/`cbnz`, `tbz`/`tbnz`.
    Conditional { inverted: u32, target: usize },
    /// `adr` / `adrp`: `rd` gets `value`.
    Address { rd: u32, value: usize },
    /// A literal load: `rt` (or the SIMD register) gets the data at `addr`; `load` is the
    /// register-based form with base register `{base}` to put in bits 5..10.
    Literal {
        addr: usize,
        load: u32,
        rt: u32,
        simd: bool,
    },
    /// A literal prefetch: dropped.
    Prefetch,
    /// `ret`, `br`, `b` to itself and friends: the function leaves.
    Leaves,
}

fn decode(word: u32, pc: usize) -> Form {
    // b / bl imm26
    if word & 0x7C00_0000 == 0x1400_0000 {
        let target = offset(pc, sext(word & 0x03FF_FFFF, 26) * 4);
        return if word & 0x8000_0000 == 0 {
            Form::Branch(target)
        } else {
            Form::Call(target)
        };
    }
    // b.cond imm19
    if word & 0xFF00_0010 == 0x5400_0000 {
        let cond = word & 0xF;
        let target = offset(pc, sext((word >> 5) & 0x7_FFFF, 19) * 4);
        if cond >= 0xE {
            return Form::Branch(target);
        }
        return Form::Conditional {
            inverted: 0x5400_0000 | (cond ^ 1),
            target,
        };
    }
    // cbz / cbnz imm19
    if word & 0x7E00_0000 == 0x3400_0000 {
        let target = offset(pc, sext((word >> 5) & 0x7_FFFF, 19) * 4);
        return Form::Conditional {
            inverted: (word ^ 0x0100_0000) & !(0x7_FFFF << 5),
            target,
        };
    }
    // tbz / tbnz imm14
    if word & 0x7E00_0000 == 0x3600_0000 {
        let target = offset(pc, sext((word >> 5) & 0x3FFF, 14) * 4);
        return Form::Conditional {
            inverted: (word ^ 0x0100_0000) & !(0x3FFF << 5),
            target,
        };
    }
    // adr / adrp
    if word & 0x1F00_0000 == 0x1000_0000 {
        let imm = sext(((word >> 5) & 0x7_FFFF) << 2 | (word >> 29) & 3, 21);
        let rd = word & 0x1F;
        let value = if word & 0x8000_0000 == 0 {
            offset(pc, imm)
        } else {
            offset(pc & !0xFFF, imm << 12)
        };
        return Form::Address { rd, value };
    }
    // ldr (literal): opc 31..30, V 26
    if word & 0x3B00_0000 == 0x1800_0000 {
        let addr = offset(pc, sext((word >> 5) & 0x7_FFFF, 19) * 4);
        let rt = word & 0x1F;
        let simd = word & 0x0400_0000 != 0;
        let load = match (word >> 30, simd) {
            (0, false) => 0xB940_0000, // ldr wt, [xn]
            (1, false) => 0xF940_0000, // ldr xt, [xn]
            (2, false) => 0xB980_0000, // ldrsw xt, [xn]
            (3, false) => return Form::Prefetch,
            (0, true) => 0xBD40_0000, // ldr st, [xn]
            (1, true) => 0xFD40_0000, // ldr dt, [xn]
            (2, true) => 0x3DC0_0000, // ldr qt, [xn]
            _ => {
                return Form::Literal {
                    addr,
                    load: 0,
                    rt,
                    simd,
                };
            }
        };
        return Form::Literal {
            addr,
            load,
            rt,
            simd,
        };
    }
    // br (opc 0000) and ret (opc 0010); not blr (0001)
    if word & 0xFF9F_FC1F == 0xD61F_0000 {
        return Form::Leaves;
    }
    Form::Plain
}

/// Whether `word` names `reg` in its destination field (bits 0..5). Conservative: a store's
/// source register is counted too.
fn may_write(word: u32, reg: u32) -> bool {
    word & 0x1F == reg
}

fn push(out: &mut Vec<u8>, word: u32) {
    out.extend_from_slice(&word.to_le_bytes());
}

/// `ldr x<reg>, #8; b #12; .quad value`: `reg` gets `value`.
fn load_absolute(out: &mut Vec<u8>, reg: u32, value: usize) {
    push(out, ldr_next_literal(reg));
    push(out, SKIP_LITERAL);
    out.extend_from_slice(&(value as u64).to_le_bytes());
}

/// `ldr x<reg>, #8; br x<reg>; .quad to`.
fn jump_absolute(out: &mut Vec<u8>, reg: u32, to: usize) {
    push(out, ldr_next_literal(reg));
    push(out, br(reg));
    out.extend_from_slice(&(to as u64).to_le_bytes());
}

/// The trampoline for the opening `code` of the function at `at`: its first four instructions
/// rewritten to run anywhere, then a jump to `at + PATCH`. Position-independent itself: it reads
/// no program-counter-relative data outside its own bytes.
pub fn trampoline(code: &[u8], at: usize) -> Result<Vec<u8>, RelocateError> {
    if code.len() < PATCH {
        return Err(RelocateError::Short);
    }
    let words: Vec<u32> = code[..PATCH]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect();
    let back = if !words.iter().any(|&w| may_write(w, 17)) {
        17
    } else if !words.iter().any(|&w| may_write(w, 16)) {
        16
    } else {
        return Err(RelocateError::NoScratch);
    };
    let inside = |target: usize| target > at && target < at + PATCH;
    let mut out = Vec::with_capacity(MOVED * 24 + 16);
    for (i, &word) in words.iter().enumerate() {
        let pc = at + i * 4;
        let last = i + 1 == MOVED;
        match decode(word, pc) {
            Form::Plain => push(&mut out, word),
            Form::Prefetch => push(&mut out, 0xD503_201F),
            Form::Leaves if last => push(&mut out, word),
            Form::Leaves => return Err(RelocateError::EndsEarly(pc)),
            Form::Branch(target) if inside(target) => {
                return Err(RelocateError::InnerBranch(pc));
            }
            Form::Branch(target) => {
                // The rest of the opening is unreachable from here; still refuse one that is
                // not the last, since the bytes after it may be another function.
                if !last {
                    return Err(RelocateError::EndsEarly(pc));
                }
                jump_absolute(&mut out, back, target);
            }
            Form::Call(target) => {
                load_absolute(&mut out, back, target);
                push(&mut out, blr(back));
            }
            Form::Conditional { target, .. } if inside(target) => {
                return Err(RelocateError::InnerBranch(pc));
            }
            Form::Conditional { inverted, target } => {
                // Not taken: skip the 16-byte jump below. The offset field sits at bit 5 in
                // every conditional form.
                push(&mut out, inverted | 5 << 5);
                jump_absolute(&mut out, back, target);
            }
            Form::Address { rd, value } => load_absolute(&mut out, rd, value),
            Form::Literal { load: 0, .. } => return Err(RelocateError::Unsupported(pc, word)),
            Form::Literal {
                addr,
                load,
                rt,
                simd,
            } => {
                let base = if simd { back } else { rt };
                load_absolute(&mut out, base, addr);
                push(&mut out, load | base << 5 | rt);
            }
        }
    }
    jump_absolute(&mut out, back, at + PATCH);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn words(code: &[u8]) -> Vec<u32> {
        code.as_chunks::<4>()
            .0
            .iter()
            .map(|w| u32::from_le_bytes(*w))
            .collect()
    }

    /// A typical opening: `stp x29, x30, [sp, #-16]!; mov x29, sp; sub sp, sp, #32; mov x19, x0`.
    const PLAIN: [u32; 4] = [0xA9BF_7BFD, 0x9100_03FD, 0xD100_83FF, 0xAA00_03F3];

    #[test]
    fn plain_opening_is_copied_and_jumps_back_through_x17() {
        let out = trampoline(&bytes(&PLAIN), 0x1000).unwrap();
        let w = words(&out);
        assert_eq!(&w[..4], &PLAIN);
        assert_eq!(w[4], ldr_next_literal(17));
        assert_eq!(w[5], br(17));
        assert_eq!(u64::from(w[6]) | u64::from(w[7]) << 32, 0x1010);
        assert_eq!(out.len(), 32);
    }

    #[test]
    fn an_opening_that_writes_x17_jumps_back_through_x16() {
        let mut code = PLAIN;
        code[3] = 0xAA00_03F1; // mov x17, x0
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[4], ldr_next_literal(16));
        assert_eq!(w[5], br(16));
    }

    #[test]
    fn writing_both_scratch_registers_is_refused() {
        let mut code = PLAIN;
        code[2] = 0xAA00_03F0; // mov x16, x0
        code[3] = 0xAA00_03F1; // mov x17, x0
        assert_eq!(
            trampoline(&bytes(&code), 0x1000),
            Err(RelocateError::NoScratch)
        );
    }

    #[test]
    fn adrp_becomes_an_absolute_load_of_its_page() {
        let mut code = PLAIN;
        // adrp x0, #0x2000 (two pages on, in immlo) at 0x1004
        code[1] = 0x9000_0000 | (2 << 29);
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[1], ldr_next_literal(0));
        assert_eq!(w[2], SKIP_LITERAL);
        assert_eq!(u64::from(w[3]) | u64::from(w[4]) << 32, 0x3000);
    }

    #[test]
    fn adr_keeps_its_byte_offset() {
        let mut code = PLAIN;
        // adr x1, #-4 at 0x1000: immlo = 0b00, immhi = all ones (−1 word)
        code[0] = 0x1000_0001 | (0x7_FFFF << 5);
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[0], ldr_next_literal(1));
        assert_eq!(u64::from(w[2]) | u64::from(w[3]) << 32, 0x1000 - 4);
    }

    #[test]
    fn bl_calls_through_the_scratch_register() {
        let mut code = PLAIN;
        // bl #0x100 at 0x1008
        code[2] = 0x9400_0040;
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[2], ldr_next_literal(17));
        assert_eq!(u64::from(w[4]) | u64::from(w[5]) << 32, 0x1108);
        assert_eq!(w[6], blr(17));
        assert_eq!(w[7], PLAIN[3]);
    }

    #[test]
    fn cbz_is_inverted_over_an_absolute_jump() {
        let mut code = PLAIN;
        // cbz x0, #0x40 at 0x1000
        code[0] = 0xB400_0000 | (0x10 << 5);
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        // cbnz x0, #20
        assert_eq!(w[0], 0xB500_0000 | (5 << 5));
        assert_eq!(w[1], ldr_next_literal(17));
        assert_eq!(w[2], br(17));
        assert_eq!(u64::from(w[3]) | u64::from(w[4]) << 32, 0x1040);
        assert_eq!(w[5], PLAIN[1]);
    }

    #[test]
    fn b_cond_is_inverted() {
        let mut code = PLAIN;
        // b.eq #-0x20 at 0x1004
        code[1] = 0x5400_0000 | ((0x7_FFF8) << 5);
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[1], 0x5400_0001 | (5 << 5)); // b.ne #20
        assert_eq!(u64::from(w[4]) | u64::from(w[5]) << 32, 0x1004 - 0x20);
    }

    #[test]
    fn tbnz_is_inverted() {
        let mut code = PLAIN;
        // tbnz w3, #2, #0x80 at 0x1000
        code[0] = 0x3700_0003 | (2 << 19) | (0x20 << 5);
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[0], 0x3600_0003 | (2 << 19) | (5 << 5));
        assert_eq!(u64::from(w[3]) | u64::from(w[4]) << 32, 0x1080);
    }

    #[test]
    fn literal_loads_read_through_their_own_register() {
        let mut code = PLAIN;
        // ldr x2, #0x100 at 0x1000
        code[0] = 0x5800_0002 | (0x40 << 5);
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[0], ldr_next_literal(2));
        assert_eq!(u64::from(w[2]) | u64::from(w[3]) << 32, 0x1100);
        assert_eq!(w[4], 0xF940_0000 | 2 << 5 | 2); // ldr x2, [x2]
    }

    #[test]
    fn simd_literal_loads_use_the_scratch_register() {
        let mut code = PLAIN;
        // ldr q1, #0x10 at 0x1000
        code[0] = 0x9C00_0001 | (4 << 5);
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[0], ldr_next_literal(17));
        assert_eq!(w[4], 0x3DC0_0000 | 17 << 5 | 1); // ldr q1, [x17]
    }

    #[test]
    fn a_branch_into_the_opening_is_refused() {
        let mut code = PLAIN;
        // cbz x0, #8 at 0x1000 → 0x1008, inside
        code[0] = 0xB400_0000 | (2 << 5);
        assert_eq!(
            trampoline(&bytes(&code), 0x1000),
            Err(RelocateError::InnerBranch(0x1000))
        );
    }

    #[test]
    fn a_function_shorter_than_the_patch_is_refused() {
        let mut code = PLAIN;
        code[1] = 0xD65F_03C0; // ret
        assert_eq!(
            trampoline(&bytes(&code), 0x1000),
            Err(RelocateError::EndsEarly(0x1004))
        );
        code[1] = 0xD61F_0200; // br x16
        assert_eq!(
            trampoline(&bytes(&code), 0x1000),
            Err(RelocateError::EndsEarly(0x1004))
        );
        code[1] = 0x1400_0010; // b #0x40
        assert_eq!(
            trampoline(&bytes(&code), 0x1000),
            Err(RelocateError::EndsEarly(0x1004))
        );
        assert_eq!(trampoline(&[0; 8], 0x1000), Err(RelocateError::Short));
    }

    #[test]
    fn a_tail_branch_in_the_last_slot_is_moved() {
        let mut code = PLAIN;
        code[3] = 0x1400_0010; // b #0x40 at 0x100c
        let w = words(&trampoline(&bytes(&code), 0x1000).unwrap());
        assert_eq!(w[3], ldr_next_literal(17));
        assert_eq!(u64::from(w[5]) | u64::from(w[6]) << 32, 0x104c);
    }
}
