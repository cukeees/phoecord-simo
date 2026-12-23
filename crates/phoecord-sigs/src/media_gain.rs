//! VolumeBooster's sites in Phoenix's media engine, `discord_media_core.dll` (2.0.x).
//!
//! On 2.0.x the audio side of a call is no longer in `Discord.exe`: the client hands a user's or
//! a stream's volume (percent, the slider's value) to the engine library as `SetUserVolume`, and
//! the engine turns it into the gain the participant's audio is played at. It caps that gain
//! twice, so a volume above 200 % plays as 200 % even when the client's own clamps are raised:
//!
//! * the conversion `NaN → 1.0, else clamp(volume, 0, 200) / 100` ([`GainSites::conversion`],
//!   the load of `200.0`);
//! * `clamp(gain, 0, 2)` where `SetUserVolume` stores the participant's gain and hands it to the
//!   audio sink ([`GainSites::set_gain`]), where an existing sink is given the stored gain again
//!   ([`GainSites::rebind`]), and where a participant's sink is created from it
//!   ([`GainSites::create`]), each the load of `2.0`.
//!
//! A stream is a connection of its own with the streamer as its participant, so the same four
//! places cap a stream's volume. Read from 2.0.101321 and 2.0.101652, which ship the same DLL.
//!
//! The locator reads raw sections (the loader's own view of the mapped DLL, at the moment it is
//! loaded), not an [`crate::index::Index`]: it runs while the DLL loads, and a full index of an
//! 80 MB library would hold that up for seconds. Registers and frame offsets are not compared.

use crate::Found;
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use std::collections::HashSet;

/// The engine library's file name.
pub const MODULE: &str = "discord_media_core.dll";
/// The volume the conversion caps at, in percent.
pub const VOLUME_CEILING: f32 = 200.0;
/// The gain the engine caps at.
pub const GAIN_CEILING: f32 = 2.0;

/// One section of the module: its address, bytes and whether it is code.
#[derive(Clone, Copy)]
pub struct Span<'a> {
    pub addr: usize,
    pub bytes: &'a [u8],
    pub executable: bool,
}

/// The four loads VolumeBooster points at higher values, by address. Each is an 8-byte
/// `movss xmm, [rip + disp32]` with no prefix but `F3`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GainSites {
    /// The `200.0` of the volume-to-gain conversion.
    pub conversion: usize,
    /// The `2.0` of `SetUserVolume`'s clamp, before the gain is stored and handed to the sink.
    pub set_gain: usize,
    /// The `2.0` of the clamp of the stored gain handed to an existing sink again.
    pub rebind: usize,
    /// The `2.0` of the clamp of the stored gain a participant's new sink starts with.
    pub create: usize,
}

impl GainSites {
    /// Every site with the value it must load now.
    pub fn loads(&self) -> [(usize, f32); 4] {
        [
            (self.conversion, VOLUME_CEILING),
            (self.set_gain, GAIN_CEILING),
            (self.rebind, GAIN_CEILING),
            (self.create, GAIN_CEILING),
        ]
    }
}

/// Finds the four sites in the module's sections, or says which one missed.
pub fn gain_sites(spans: &[Span<'_>]) -> Found<GainSites> {
    let image = Image { spans };
    let conversions: Vec<usize> = image
        .loads(VOLUME_CEILING)
        .into_iter()
        .filter(|&at| image.is_conversion(at))
        .collect();
    let conversion = crate::one("volume-to-gain conversion", &conversions)?;
    let clamps: Vec<Clamp> = image
        .loads(GAIN_CEILING)
        .into_iter()
        .filter_map(|at| image.clamp(at))
        .collect();
    // The two clamps whose result goes to the sink's gain setter.
    let to_sink: Vec<&Clamp> = clamps.iter().filter(|c| image.feeds_setter(c)).collect();
    let stored: Vec<(usize, i64)> = to_sink
        .iter()
        .filter_map(|c| c.stored.map(|disp| (c.at, disp)))
        .collect();
    let (set_gain, field) = crate::one("gain clamp of SetUserVolume", &stored)?;
    let rebinds: Vec<usize> = to_sink
        .iter()
        .filter(|c| c.stored.is_none())
        .map(|c| c.at)
        .collect();
    let rebind = crate::one("gain clamp of a sink's rebind", &rebinds)?;
    // The clamp of the stored gain, read from the same field.
    let creates: Vec<usize> = clamps
        .iter()
        .filter(|c| c.at != set_gain && c.at != rebind && c.reads == Some(field))
        .map(|c| c.at)
        .collect();
    let create = crate::one("gain clamp of a new sink", &creates)?;
    Ok(GainSites {
        conversion,
        set_gain,
        rebind,
        create,
    })
}

/// A `clamp(x, 0, 2)`: `maxss a, x; ... movss r, [2.0]; minss r, a`.
struct Clamp {
    /// The load of `2.0`.
    at: usize,
    /// The register holding the result.
    result: Register,
    /// The memory displacement `x` is read from, when it is memory.
    reads: Option<i64>,
    /// The memory displacement the result is stored to right after the clamp, if it is.
    stored: Option<i64>,
}

struct Image<'s, 'a> {
    spans: &'s [Span<'a>],
}

impl Image<'_, '_> {
    fn span(&self, addr: usize) -> Option<&Span<'_>> {
        self.spans
            .iter()
            .find(|s| addr >= s.addr && addr - s.addr < s.bytes.len())
    }

    fn f32_at(&self, addr: usize) -> Option<f32> {
        let span = self.span(addr)?;
        let at = addr - span.addr;
        let word = span.bytes.get(at..at + 4)?;
        Some(f32::from_le_bytes([word[0], word[1], word[2], word[3]]))
    }

    /// The instruction at `addr`, if it decodes in a code section.
    fn insn(&self, addr: usize) -> Option<Instruction> {
        let span = self.span(addr).filter(|s| s.executable)?;
        let at = addr - span.addr;
        let end = (at + 15).min(span.bytes.len());
        let mut decoder =
            Decoder::with_ip(64, &span.bytes[at..end], addr as u64, DecoderOptions::NONE);
        let insn = decoder.decode();
        (insn.code() != Code::INVALID).then_some(insn)
    }

    /// The nearest instruction `pred` accepts that starts at most 24 bytes before `addr` and from
    /// whose end at most `steps` more instructions decode straight up to `addr`.
    fn back(
        &self,
        addr: usize,
        steps: usize,
        pred: impl Fn(&Instruction) -> bool,
    ) -> Option<Instruction> {
        (1..=24).find_map(|len| {
            let insn = self.insn(addr.checked_sub(len)?).filter(&pred)?;
            let mut at = insn.next_ip() as usize;
            for _ in 0..steps {
                if at >= addr {
                    break;
                }
                at = self.insn(at)?.next_ip() as usize;
            }
            (at == addr).then_some(insn)
        })
    }

    /// `count` instructions from `addr` on, decoded straight through.
    fn after(&self, addr: usize, count: usize) -> Vec<Instruction> {
        let mut out = Vec::with_capacity(count);
        let mut at = addr;
        while out.len() < count {
            let Some(insn) = self.insn(at) else { break };
            at = insn.next_ip() as usize;
            out.push(insn);
        }
        out
    }

    /// Every `movss xmm, [rip + disp32]` (8 bytes, no REX) that loads a 4-aligned read-only
    /// `value`, in address order.
    fn loads(&self, value: f32) -> Vec<usize> {
        let mut constants = HashSet::new();
        for span in self.spans.iter().filter(|s| !s.executable) {
            for (i, word) in span.bytes.as_chunks::<4>().0.iter().enumerate() {
                if f32::from_le_bytes(*word).to_bits() == value.to_bits() {
                    constants.insert(span.addr + i * 4);
                }
            }
        }
        let mut found = Vec::new();
        for span in self.spans.iter().filter(|s| s.executable) {
            for at in memchr::memmem::find_iter(span.bytes, b"\xF3\x0F\x10") {
                let Some(&[modrm, d0, d1, d2, d3]) = span.bytes.get(at + 3..at + 8) else {
                    continue;
                };
                if modrm & 0xC7 != 0x05 {
                    continue;
                }
                let next = span.addr + at + 8;
                let disp = i32::from_le_bytes([d0, d1, d2, d3]) as isize;
                if next
                    .checked_add_signed(disp)
                    .is_some_and(|target| constants.contains(&target))
                {
                    found.push(span.addr + at);
                }
            }
        }
        found
    }

    /// `xorps s, s; maxss s, v; movss r, [200]; minss r, s; divss r, [100.0]`.
    fn is_conversion(&self, at: usize) -> bool {
        let Some(load) = self.insn(at).filter(is_load) else {
            return false;
        };
        let next = self.after(at, 3);
        let Some((_, s)) = next.get(1).and_then(|insn| reg_reg(insn, Mnemonic::Minss)) else {
            return false;
        };
        let Some(max) = self.back(at, 0, |insn| {
            reg_reg(insn, Mnemonic::Maxss).is_some_and(|(m, _)| m == s)
        }) else {
            return false;
        };
        let Some(_zero) = self.back(max.ip() as usize, 0, |insn| {
            matches!(insn.mnemonic(), Mnemonic::Xorps | Mnemonic::Pxor)
                && insn.op_count() == 2
                && insn.op0_kind() == OpKind::Register
                && insn.op1_kind() == OpKind::Register
                && insn.op0_register() == s
                && insn.op1_register() == s
        }) else {
            return false;
        };
        next.len() == 3
            && next[1].op0_register() == load.op0_register()
            && next[2].mnemonic() == Mnemonic::Divss
            && next[2].op0_register() == load.op0_register()
            && next[2].is_ip_rel_memory_operand()
            && self.f32_at(next[2].ip_rel_memory_address() as usize) == Some(100.0)
    }

    /// The clamp the load at `at` is part of: `minss r, a` right after it, `maxss a, x` within
    /// the three instructions before it.
    fn clamp(&self, at: usize) -> Option<Clamp> {
        let load = self.insn(at).filter(is_load)?;
        let next = self.after(at, 3);
        let (result, a) = reg_reg(next.get(1)?, Mnemonic::Minss)?;
        if result != load.op0_register() {
            return None;
        }
        let max = self.back(at, 2, |insn| {
            insn.mnemonic() == Mnemonic::Maxss && insn.op0_register() == a
        })?;
        let reads = (max.op1_kind() == OpKind::Memory && !max.is_ip_rel_memory_operand())
            .then(|| max.memory_displacement64() as i64);
        let stored = next.get(2).and_then(|insn| {
            (insn.code() == Code::Movss_xmmm32_xmm
                && insn.op0_kind() == OpKind::Memory
                && insn.op1_register() == result
                && !insn.is_ip_rel_memory_operand())
            .then(|| insn.memory_displacement64() as i64)
        });
        Some(Clamp {
            at,
            result,
            reads,
            stored,
        })
    }

    /// Whether the clamp's result is the gain (`xmm1`) of a call to the sink's gain setter
    /// ([`Image::is_setter`]) within the next 24 instructions.
    fn feeds_setter(&self, clamp: &Clamp) -> bool {
        let mut gain = clamp.result == Register::XMM1;
        for insn in self.after(clamp.at, 26).iter().skip(2) {
            match insn.mnemonic() {
                Mnemonic::Ret | Mnemonic::Jmp | Mnemonic::Int3 | Mnemonic::Ud2 => return false,
                Mnemonic::Call => {
                    if gain
                        && insn.op0_kind() == OpKind::NearBranch64
                        && self.is_setter(insn.near_branch_target() as usize)
                    {
                        return true;
                    }
                    // A call may change `xmm1`.
                    gain = false;
                }
                _ if insn.op_count() >= 1
                    && insn.op0_kind() == OpKind::Register
                    && insn.op0_register() == Register::XMM1 =>
                {
                    gain = matches!(insn.mnemonic(), Mnemonic::Movaps | Mnemonic::Movss)
                        && insn.op1_kind() == OpKind::Register
                        && insn.op1_register() == clamp.result;
                }
                _ => {}
            }
        }
        false
    }

    /// The sink's gain setter: `xorps z, z; maxss xmm1, z; movss [rcx+a], xmm1;
    /// mulss xmm1, [rcx+b]; movss [rcx+c], xmm1; ret`.
    fn is_setter(&self, addr: usize) -> bool {
        let code = self.after(addr, 6);
        let shape = [
            Mnemonic::Xorps,
            Mnemonic::Maxss,
            Mnemonic::Movss,
            Mnemonic::Mulss,
            Mnemonic::Movss,
            Mnemonic::Ret,
        ];
        code.len() == shape.len()
            && code.iter().zip(shape).all(|(insn, m)| insn.mnemonic() == m)
            && code[1].op0_register() == Register::XMM1
            && code[2].op0_kind() == OpKind::Memory
            && code[2].memory_base() == Register::RCX
            && code[3].op0_register() == Register::XMM1
    }
}

/// `movss xmm, [rip + disp32]`, 8 bytes.
fn is_load(insn: &Instruction) -> bool {
    insn.code() == Code::Movss_xmm_xmmm32 && insn.is_ip_rel_memory_operand() && insn.len() == 8
}

/// The registers of `mnemonic dst, src` with two registers.
fn reg_reg(insn: &Instruction, mnemonic: Mnemonic) -> Option<(Register, Register)> {
    (insn.mnemonic() == mnemonic
        && insn.op_count() == 2
        && insn.op0_kind() == OpKind::Register
        && insn.op1_kind() == OpKind::Register)
        .then(|| (insn.op0_register(), insn.op1_register()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: usize = 0x1_8000_1000;
    const DATA: usize = 0x1_8010_0000;

    /// A mock engine: code pieces at fixed places, the constants in a read-only section.
    struct Mock {
        text: Vec<u8>,
        data: Vec<u8>,
    }

    impl Mock {
        fn new() -> Mock {
            // 1.0, 2.0, 100.0, 200.0 at DATA + 0, 4, 8, 12.
            let data = [1.0f32, 2.0, 100.0, 200.0]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            Mock {
                text: vec![0xCC; 0x400],
                data,
            }
        }

        /// Writes `code` at `at` (an offset into the text), patching every `rip` placeholder
        /// `(offset in code, constant index)`, `call` placeholder `(offset of E8, target)`.
        fn put(
            &mut self,
            at: usize,
            code: &[u8],
            rips: &[(usize, usize)],
            calls: &[(usize, usize)],
        ) {
            let mut code = code.to_vec();
            for &(disp_at, index) in rips {
                // The disp32 is the last field of these loads: the instruction ends after it.
                let next = TEXT + at + disp_at + 4;
                let disp = (DATA + index * 4) as i64 - next as i64;
                code[disp_at..disp_at + 4].copy_from_slice(&(disp as i32).to_le_bytes());
            }
            for &(call_at, target) in calls {
                let next = TEXT + at + call_at + 5;
                let disp = (TEXT + target) as i64 - next as i64;
                code[call_at + 1..call_at + 5].copy_from_slice(&(disp as i32).to_le_bytes());
            }
            self.text[at..at + code.len()].copy_from_slice(&code);
        }

        fn spans(&self) -> [Span<'_>; 2] {
            [
                Span {
                    addr: TEXT,
                    bytes: &self.text,
                    executable: true,
                },
                Span {
                    addr: DATA,
                    bytes: &self.data,
                    executable: false,
                },
            ]
        }
    }

    const SETTER: usize = 0x300;

    /// The engine's four places, laid out as on 2.0.101321.
    fn engine() -> Mock {
        let mut m = Mock::new();
        #[rustfmt::skip]
        let conversion = [
            0x0F, 0x57, 0xC9,                         // xorps xmm1, xmm1
            0xF3, 0x0F, 0x5F, 0xC8,                   // maxss xmm1, xmm0
            0xF3, 0x0F, 0x10, 0x05, 0, 0, 0, 0,       // movss xmm0, [200.0]
            0xF3, 0x0F, 0x5D, 0xC1,                   // minss xmm0, xmm1
            0xF3, 0x0F, 0x5E, 0x05, 0, 0, 0, 0,       // divss xmm0, [100.0]
            0xC3,
        ];
        m.put(0x10, &conversion, &[(11, 3), (23, 2)], &[]);
        #[rustfmt::skip]
        let set_gain = [
            0x66, 0x0F, 0xEF, 0xC0,                   // pxor xmm0, xmm0
            0xF3, 0x0F, 0x5F, 0xC6,                   // maxss xmm0, xmm6
            0xF3, 0x0F, 0x10, 0x35, 0, 0, 0, 0,       // movss xmm6, [2.0]
            0xF3, 0x0F, 0x5D, 0xF0,                   // minss xmm6, xmm0
            0xF3, 0x0F, 0x11, 0xB6, 0x3C, 0xFE, 0xFF, 0xFF, // movss [rsi-1C4h], xmm6
            0x0F, 0x28, 0xCE,                         // movaps xmm1, xmm6
            0xE8, 0, 0, 0, 0,                         // call setter
            0xC3,
        ];
        m.put(0x80, &set_gain, &[(12, 1)], &[(31, SETTER)]);
        #[rustfmt::skip]
        let rebind = [
            0xF3, 0x0F, 0x5F, 0x85, 0x24, 0x07, 0, 0, // maxss xmm0, [rbp+724h]
            0x48, 0x8B, 0x0F,                         // mov rcx, [rdi]
            0xF3, 0x0F, 0x10, 0x0D, 0, 0, 0, 0,       // movss xmm1, [2.0]
            0xF3, 0x0F, 0x5D, 0xC8,                   // minss xmm1, xmm0
            0x48, 0x83, 0xC1, 0x40,                   // add rcx, 40h
            0xE8, 0, 0, 0, 0,                         // call setter
            0xC3,
        ];
        m.put(0x100, &rebind, &[(15, 1)], &[(27, SETTER)]);
        #[rustfmt::skip]
        let create = [
            0xF3, 0x0F, 0x5F, 0x89, 0x3C, 0xFE, 0xFF, 0xFF, // maxss xmm1, [rcx-1C4h]
            0xF3, 0x0F, 0x10, 0x05, 0, 0, 0, 0,       // movss xmm0, [2.0]
            0xF3, 0x0F, 0x5D, 0xC1,                   // minss xmm0, xmm1
            0xC3,
        ];
        m.put(0x180, &create, &[(12, 1)], &[]);
        #[rustfmt::skip]
        let setter = [
            0x0F, 0x57, 0xC0,                         // xorps xmm0, xmm0
            0xF3, 0x0F, 0x5F, 0xC8,                   // maxss xmm1, xmm0
            0xF3, 0x0F, 0x11, 0x89, 0xA0, 0x02, 0, 0, // movss [rcx+2A0h], xmm1
            0xF3, 0x0F, 0x59, 0x89, 0xA4, 0x02, 0, 0, // mulss xmm1, [rcx+2A4h]
            0xF3, 0x0F, 0x11, 0x89, 0x98, 0x02, 0, 0, // movss [rcx+298h], xmm1
            0xC3,
        ];
        m.put(SETTER, &setter, &[], &[]);
        m
    }

    #[test]
    fn the_four_places_are_found() {
        let m = engine();
        let found = gain_sites(&m.spans()).unwrap();
        assert_eq!(
            found,
            GainSites {
                conversion: TEXT + 0x10 + 7,
                set_gain: TEXT + 0x80 + 8,
                rebind: TEXT + 0x100 + 11,
                create: TEXT + 0x180 + 8,
            }
        );
        assert_eq!(found.loads()[0].1, 200.0);
    }

    #[test]
    fn another_clamp_of_two_is_not_taken() {
        let mut m = engine();
        // A clamp to 2.0 whose result goes nowhere near the setter, from another field.
        #[rustfmt::skip]
        let other = [
            0xF3, 0x0F, 0x5F, 0x89, 0x10, 0x00, 0x00, 0x00, // maxss xmm1, [rcx+10h]
            0xF3, 0x0F, 0x10, 0x05, 0, 0, 0, 0,       // movss xmm0, [2.0]
            0xF3, 0x0F, 0x5D, 0xC1,                   // minss xmm0, xmm1
            0xC3,
        ];
        m.put(0x200, &other, &[(12, 1)], &[]);
        assert!(gain_sites(&m.spans()).is_ok());
    }

    #[test]
    fn a_missing_place_is_named() {
        let mut m = engine();
        // The setter no longer has its shape: no clamp feeds it.
        m.text[SETTER] = 0x90;
        let err = gain_sites(&m.spans()).unwrap_err();
        assert!(err.contains("SetUserVolume"), "{err}");
        let mut m = engine();
        // The conversion divides by something else.
        m.data[8..12].copy_from_slice(&50.0f32.to_le_bytes());
        let err = gain_sites(&m.spans()).unwrap_err();
        assert!(err.contains("conversion"), "{err}");
    }
}
