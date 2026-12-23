//! Signature-table names of the instructions that load a slider's or clamp's ceiling: the 200 %
//! volume ceiling (VolumeBooster, 2.3.16) and the avatar crop slider's maximum zoom
//! (UnlockedAvatarZoom, P.56), found structurally (see [`super`]).
//!
//! Each name's value is the instruction itself (the AOB table's names point a fixed offset before
//! it, or at a call into it). Every site loads a `f32` constant through `[rip + disp32]`: the ones
//! holding `200.0` (or `2.0`), told apart by the instructions around the load. Register choices
//! and frame offsets are not compared, so a build that only renames registers or moves a field
//! still matches. On 0.1.0.2498 each value is the instruction the AOB table's match plus the
//! loader's offset gives.
//!
//! One exception: since Canary 2.0.101584 the avatar crop slider's range is one 64-bit
//! immediate, `mov r64, 0x40000000_3F800000` (the minimum `1.0` and the maximum `2.0`), and
//! that instruction is the value ([`packed_avatar_zoom`]).

use crate::{Found, index::Index};
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use std::collections::HashMap;

/// Every name of this area with the RVA of its instruction (`rva` turns an address into one), or
/// why it missed.
pub fn names(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Vec<(String, Found<usize>)> {
    let ceiling = Loads::of(ix, 200.0);
    let clamps = ceiling.matching(clamp);
    let pick = |found: &Found<Vec<usize>>, at: usize, what: &str| -> Found<usize> {
        match found {
            Ok(sites) if sites.len() == 2 => Ok(sites[at]),
            Ok(sites) => Err(format!("{what} matched {} times, not 2", sites.len())),
            Err(e) => Err(e.clone()),
        }
    };
    let one = |sites: Vec<usize>, what: &str| crate::one(what, &sites);
    let found = [
        // The user's clamp comes before the stream's in the voice store's code.
        (
            "volume_user_ceiling",
            pick(&Ok(clamps.clone()), 0, "volume clamp"),
        ),
        (
            "volume_stream_ceiling",
            pick(&Ok(clamps), 1, "volume clamp"),
        ),
        (
            "volume_engine_ceiling",
            one(ceiling.matching(engine_clamp), "volume engine clamp"),
        ),
        (
            "volume_menu_slider_call",
            one(ceiling.matching(menu_slider), "volume menu slider"),
        ),
        (
            "volume_stream_slider_drag",
            one(ceiling.matching(stream_drag), "stream slider drag"),
        ),
        (
            "volume_stream_slider_fill",
            one(ceiling.matching(stream_fill), "stream slider fill"),
        ),
        (
            "volume_stream_slider_keys",
            one(ceiling.matching(stream_keys), "stream slider keys"),
        ),
        (
            "avatar_crop_zoom_slider_call",
            one(
                Loads::of(ix, 2.0).matching(avatar_zoom),
                "avatar crop slider",
            )
            .or_else(|loaded| {
                packed_avatar_zoom(ix).map_err(|packed| format!("{loaded}; {packed}"))
            }),
        ),
    ];
    found
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.map(rva)))
        .collect()
}

/// The decoded instructions of the functions that load one `f32` constant, and where in them.
struct Loads {
    /// Each load: the function's instructions and the load's index among them.
    sites: Vec<(std::rc::Rc<Vec<Instruction>>, usize)>,
}

impl Loads {
    /// Every `[rip + disp32]` load of a 4-aligned read-only `f32` equal to `value`.
    fn of(ix: &Index<'_>, value: f32) -> Loads {
        let mut functions = HashMap::<usize, std::rc::Rc<Vec<Instruction>>>::new();
        let mut sites = Vec::new();
        for segment in &ix.image.segments {
            if segment.executable || segment.writable {
                continue;
            }
            let bytes = &segment.bytes;
            let mut at = 0;
            while at + 4 <= bytes.len() {
                let word = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
                if f32::from_le_bytes(word).to_bits() == value.to_bits() {
                    let constant = segment.addr + at;
                    for (site, _) in ix.loads_of(constant..constant + 1) {
                        let Some(func) = ix.function(site) else {
                            continue;
                        };
                        let code = functions
                            .entry(func.start)
                            .or_insert_with(|| std::rc::Rc::new(decode(ix, func.start, func.end)))
                            .clone();
                        if let Some(index) = code.iter().position(|insn| insn.ip() as usize == site)
                            && reads(&code[index], constant)
                        {
                            sites.push((code, index));
                        }
                    }
                }
                at += 4;
            }
        }
        Loads { sites }
    }

    /// The addresses of the loads `shape` accepts (it is handed the function's instructions and
    /// the load's index), in address order.
    fn matching(&self, shape: fn(&[Instruction], usize) -> bool) -> Vec<usize> {
        let mut found = self
            .sites
            .iter()
            .filter(|(code, at)| shape(code, *at))
            .map(|(code, at)| code[*at].ip() as usize)
            .collect::<Vec<_>>();
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// The instructions of the function `start..end`, decoded straight through.
fn decode(ix: &Index<'_>, start: usize, end: usize) -> Vec<Instruction> {
    let Some(code) = ix.image.read(start, end.saturating_sub(start)) else {
        return Vec::new();
    };
    let mut decoder = Decoder::with_ip(64, code, start as u64, DecoderOptions::NONE);
    let mut out = Vec::new();
    while decoder.can_decode() {
        out.push(decoder.decode());
    }
    out
}

/// Whether `insn` reads `constant` through `[rip + disp32]`.
fn reads(insn: &Instruction, constant: usize) -> bool {
    (0..insn.op_count()).any(|op| insn.op_kind(op) == OpKind::Memory)
        && insn.is_ip_rel_memory_operand()
        && insn.ip_rel_memory_address() as usize == constant
}

/// The instruction `delta` places from `at`, if any.
fn near(code: &[Instruction], at: usize, delta: isize) -> Option<&Instruction> {
    at.checked_add_signed(delta).and_then(|at| code.get(at))
}

fn is(code: &[Instruction], at: usize, delta: isize, mnemonic: Mnemonic) -> bool {
    near(code, at, delta).is_some_and(|insn| insn.mnemonic() == mnemonic)
}

/// `xmm = xmm` registers of a two-register instruction.
fn regs(insn: &Instruction) -> Option<(Register, Register)> {
    (insn.op_count() == 2
        && insn.op0_kind() == OpKind::Register
        && insn.op1_kind() == OpKind::Register)
        .then(|| (insn.op0_register(), insn.op1_register()))
}

/// The user's and the stream's clamp: `test r8, r8; jne; xorps a, a; xorps b, b; maxss b, v;
/// movss c, [200]; minss c, b; xorps; ucomiss`. Linux builds compare two pointers instead
/// (`cmp r15, rbx; je`) and take `v` straight from the stack (`maxss b, [rsp+4]`).
fn clamp(code: &[Instruction], at: usize) -> bool {
    let load = &code[at];
    let Some(floor) = near(code, at, -1)
        .filter(|insn| insn.op_count() == 2 && insn.op0_kind() == OpKind::Register)
        .map(|insn| insn.op0_register())
    else {
        return false;
    };
    load.code() == Code::Movss_xmm_xmmm32
        && is(code, at, -1, Mnemonic::Maxss)
        && is(code, at, -2, Mnemonic::Xorps)
        && is(code, at, -3, Mnemonic::Xorps)
        && (is(code, at, -4, Mnemonic::Jne) || is(code, at, -4, Mnemonic::Je))
        && (is(code, at, -5, Mnemonic::Test) || is(code, at, -5, Mnemonic::Cmp))
        && near(code, at, 1).and_then(regs) == Some((load.op0_register(), floor))
        && is(code, at, 1, Mnemonic::Minss)
        && is(code, at, 2, Mnemonic::Xorps)
        && is(code, at, 3, Mnemonic::Ucomiss)
}

/// The voice driver's clamp: `movss c, [rip]; jmp; xorps a, a; maxss a, v; movss c, [200];
/// minss c, a`, right after a check of the volume's bits.
fn engine_clamp(code: &[Instruction], at: usize) -> bool {
    let load = &code[at];
    load.code() == Code::Movss_xmm_xmmm32
        && is(code, at, -1, Mnemonic::Maxss)
        && is(code, at, -2, Mnemonic::Xorps)
        && is(code, at, -3, Mnemonic::Jmp)
        && near(code, at, -4).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.is_ip_rel_memory_operand()
                && insn.op0_register() == load.op0_register()
        })
        && is(code, at, 1, Mnemonic::Minss)
        && near(code, at, 1).is_some_and(|insn| insn.op0_register() == load.op0_register())
}

/// The volume slider of the menus: `movss xmm3, [rbx]; movss xmm2, [200]; xorps xmm1, xmm1;
/// call`, the slider's value, maximum and minimum. The System V call of Linux builds puts them
/// one register lower: `movss xmm2, [r12]; movss xmm1, [200]; xorps xmm0, xmm0; call`.
fn menu_slider(code: &[Instruction], at: usize) -> bool {
    let (value, max) = match code[at].op0_register() {
        Register::XMM1 => (Register::XMM2, Register::XMM1),
        _ => (Register::XMM3, Register::XMM2),
    };
    slider_args(code, at, max)
        && near(code, at, -1).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == value
                && insn.op1_kind() == OpKind::Memory
                && !insn.is_ip_rel_memory_operand()
        })
        && is(code, at, 1, Mnemonic::Xorps)
        && is(code, at, 2, Mnemonic::Call)
}

/// Whether the load at `at` is `movss reg, [rip + ...]`.
fn slider_args(code: &[Instruction], at: usize, reg: Register) -> bool {
    code[at].code() == Code::Movss_xmm_xmmm32 && code[at].op0_register() == reg
}

/// The stream volume slider's drag: `call; mov r, rax; mov r, rdx; mulss v, [200];
/// movaps xmm0, v; call`. Linux builds read the value into `xmm0` first and multiply it there:
/// `call; mov r, rax; mov r, rdx; movss xmm0, [rsp+..]; mulss xmm0, [200]; call`.
fn stream_drag(code: &[Instruction], at: usize) -> bool {
    let load = &code[at];
    if load.mnemonic() != Mnemonic::Mulss {
        return false;
    }
    let windows = is(code, at, -1, Mnemonic::Mov)
        && is(code, at, -2, Mnemonic::Mov)
        && is(code, at, -3, Mnemonic::Call)
        && near(code, at, 1)
            .and_then(regs)
            .is_some_and(|(dst, src)| dst == Register::XMM0 && src == load.op0_register())
        && is(code, at, 2, Mnemonic::Call);
    let linux = load.op0_register() == Register::XMM0
        && near(code, at, -1).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == Register::XMM0
                && insn.op1_kind() == OpKind::Memory
                && !insn.is_ip_rel_memory_operand()
        })
        && is(code, at, -2, Mnemonic::Mov)
        && is(code, at, -3, Mnemonic::Mov)
        && is(code, at, -4, Mnemonic::Call)
        && is(code, at, 1, Mnemonic::Call);
    windows || linux
}

/// The stream volume slider's fill: `ucomiss; ... cmovb; ... divss xmm0, [200]; movaps v, xmm0`.
/// Linux builds keep the result on the stack instead: `movss [rsp+..], xmm0`.
fn stream_fill(code: &[Instruction], at: usize) -> bool {
    code[at].mnemonic() == Mnemonic::Divss
        && code[at].op0_register() == Register::XMM0
        && (1..=3).any(|back| is(code, at, -back, Mnemonic::Cmovb))
        && (2..=5).any(|back| is(code, at, -back, Mnemonic::Ucomiss))
        && (is(code, at, 1, Mnemonic::Movaps) || is(code, at, 1, Mnemonic::Movss))
}

/// The stream volume slider's step up: `test r8, r8; je; addss v, [rip]; minss v, [200]; jmp`.
/// The direction is a flag, or an enum the build compares (`cmp r, 2; jne`), the step's branch
/// then being the other way round.
fn stream_keys(code: &[Instruction], at: usize) -> bool {
    code[at].mnemonic() == Mnemonic::Minss
        && near(code, at, -1).is_some_and(|insn| {
            insn.mnemonic() == Mnemonic::Addss
                && insn.op0_register() == code[at].op0_register()
                && insn.is_ip_rel_memory_operand()
        })
        && (is(code, at, -2, Mnemonic::Je) || is(code, at, -2, Mnemonic::Jne))
        && (is(code, at, -3, Mnemonic::Test) || is(code, at, -3, Mnemonic::Cmp))
        && is(code, at, 1, Mnemonic::Jmp)
}

/// The avatar crop slider: `movss xmm3, [rbx]; movss xmm1, [1.0]; movss xmm2, [2.0]; call`, the
/// value, minimum and maximum; the load of the maximum.
fn avatar_zoom(code: &[Instruction], at: usize) -> bool {
    slider_args(code, at, Register::XMM2)
        && near(code, at, -1).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == Register::XMM1
                && insn.is_ip_rel_memory_operand()
        })
        && near(code, at, -2).is_some_and(|insn| {
            insn.code() == Code::Movss_xmm_xmmm32
                && insn.op0_register() == Register::XMM3
                && !insn.is_ip_rel_memory_operand()
        })
        && is(code, at, 1, Mnemonic::Call)
}

/// The avatar crop slider's minimum and maximum as one immediate, `1.0` in the low half and
/// `2.0` in the high half, as the slider's state stores them side by side.
pub const PACKED_AVATAR_ZOOM: u64 = (2.0f32.to_bits() as u64) << 32 | 1.0f32.to_bits() as u64;
/// The label the crop slider's state is built with, next to its range.
const AVATAR_ZOOM_LABEL: &[u8] = b"IMAGE_UPLOAD_SCALE_A11Y_LABEL";
/// The slider's step, `0.05`, stored as an immediate in the same function.
const AVATAR_ZOOM_STEP: u64 = 0x3CCC_CCCD;

/// Since Canary 2.0.101584 the crop slider's state is built in a function of its own: it
/// stores the value, then `mov r64, PACKED_AVATAR_ZOOM` into the range's two fields, then the
/// step `0.05`, and loads [`AVATAR_ZOOM_LABEL`]. The `mov` is the one instruction of that
/// function with that immediate.
fn packed_avatar_zoom(ix: &Index<'_>) -> Found<usize> {
    let mut found = Vec::new();
    for func in ix.literal(AVATAR_ZOOM_LABEL).iter() {
        let code = decode(ix, func.start, func.end);
        let step = code.iter().any(|insn| {
            (0..insn.op_count()).any(|op| {
                matches!(
                    insn.op_kind(op),
                    OpKind::Immediate32 | OpKind::Immediate32to64
                ) && insn.immediate(op) == AVATAR_ZOOM_STEP
            })
        });
        if step {
            found.extend(
                code.iter()
                    .filter(|insn| packs_zoom(insn))
                    .map(|insn| insn.ip() as usize),
            );
        }
    }
    found.sort_unstable();
    found.dedup();
    crate::one("packed avatar crop range", &found)
}

/// Whether `insn` is `mov r64, PACKED_AVATAR_ZOOM`.
fn packs_zoom(insn: &Instruction) -> bool {
    insn.code() == Code::Mov_r64_imm64 && insn.immediate64() == PACKED_AVATAR_ZOOM
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packed_range_is_one_then_two() {
        assert_eq!(PACKED_AVATAR_ZOOM, 0x4000_0000_3F80_0000);
        // `mov rax, 0x400000003F800000`, as on Canary 2.0.101917 (0x14e596b36).
        let code = [0x48, 0xB8, 0x00, 0x00, 0x80, 0x3F, 0x00, 0x00, 0x00, 0x40];
        let insn = Decoder::with_ip(64, &code, 0x1000, DecoderOptions::NONE).decode();
        assert!(packs_zoom(&insn));
        let mut other = code;
        other[9] = 0x41;
        let insn = Decoder::with_ip(64, &other, 0x1000, DecoderOptions::NONE).decode();
        assert!(!packs_zoom(&insn));
    }
}
