//! The client's own "mute" and "deafen" of yourself, which InstantScreenshare calls while you
//! stream.
//!
//! Both are the functions behind the account panel's buttons, `toggle(out, &Arc<VoiceState>)`:
//! they turn the flag over, tell the audio engine and Discord, and write `Ok` (a `u32` of -1) or
//! an error of [`RESULT`] bytes to `out`. Each has a line of its own for the log when it refuses
//! (you may not speak; a moderator deafened you), and one function loads it.
//!
//! What they turn over is read with the connection getter Go Live uses
//! ([`super::go_live::GoLive::connection`]): your own mute at [`MUTE`] and deafen at [`DEAF`] of
//! what it writes. That is checked against how the deafen toggle reads the two, and the getter's
//! address is given back for the caller to compare.
//!
//! The setters were followed on 2.0.101989 through the engine's own setter: none reaches an
//! async runtime's "no reactor running" panic, so they may run on the UI thread.
//!
//! Windows x64 only: Stable 2.0.101989, Canary 2.0.102113.

use crate::{
    Found,
    index::{Index, Isa, Op, Step},
};

/// Whether you muted yourself, a byte of what the connection getter writes.
pub const MUTE: usize = 0x38;
/// Whether you deafened yourself.
pub const DEAF: usize = 0x39;
/// Bytes a toggle writes at most.
pub const RESULT: usize = 0x80;

/// The client's two toggles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SelfMute {
    /// `toggle_self_mute(out, &Arc<VoiceState>)`.
    pub mute: usize,
    /// `toggle_self_deafen(out, &Arc<VoiceState>)`.
    pub deafen: usize,
    /// The connection getter they read the flags with.
    pub connection: usize,
}

impl SelfMute {
    /// Every address through `rva`.
    #[must_use]
    pub fn map(self, rva: impl Fn(usize) -> usize) -> SelfMute {
        SelfMute {
            mute: rva(self.mute),
            deafen: rva(self.deafen),
            connection: rva(self.connection),
        }
    }
}

/// The client's two toggles, or the part that was not found.
pub fn self_mute(ix: &Index<'_>) -> Found<SelfMute> {
    if !matches!(ix.isa, Isa::X86_64 { win64: true }) {
        return Err("self mute: Windows x64 only".into());
    }
    let mute = ix
        .literal(b"voice: unmute refused")
        .one("self mute: the mute toggle")?;
    let deafen = ix
        .literal(b"voice: self deafen refused, server deafened")
        .one("self mute: the deafen toggle")?;
    let mut getters = deafen
        .calls()
        .into_iter()
        .filter_map(|callee| flags_getter(&ix.func(callee).ok()?.steps()))
        .collect::<Vec<_>>();
    getters.sort_unstable();
    getters.dedup();
    let [connection] = getters[..] else {
        return Err(format!(
            "self mute: {} getters of the two flags in the deafen toggle, not 1",
            getters.len()
        ));
    };
    if !mute.calls().contains(&connection) {
        return Err("self mute: the mute toggle reads the flags in a way not known".into());
    }
    Ok(SelfMute {
        mute: mute.start,
        deafen: deafen.start,
        connection,
    })
}

/// The first function called, when both flags are then read from what it wrote.
fn flags_getter(steps: &[Step]) -> Option<usize> {
    let win64 = Isa::X86_64 { win64: true };
    let at = steps.iter().position(|s| matches!(s.op, Op::Call(_)))?;
    let Op::Call(getter) = steps[at].op else {
        return None;
    };
    // `lea rcx, [frame + out]`, its first argument.
    let (frame, out) = steps[..at].iter().rev().find_map(|s| match s.op {
        Op::Offset { reg, base, offset } if Some(reg) == win64.arg(0) => Some((base, offset)),
        _ => None,
    })?;
    let reads = |field: usize| {
        steps[at + 1..]
            .iter()
            .take_while(|s| !matches!(s.op, Op::Call(_)))
            .any(|s| {
                matches!(s.op, Op::Load { base, offset, size: 1, .. }
                    if base == frame && offset == out + field.cast_signed())
            })
    };
    (reads(MUTE) && reads(DEAF)).then_some(getter)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };

    /// `lea rcx, [rbp+30h]`, a call to `BASE + 100h`, `movzx ebx, [rbp+mute]`,
    /// `movzx r12d, [rbp+deaf]`.
    fn getter(mute: u8, deaf: u8) -> Option<usize> {
        let mut code = vec![0x48, 0x8d, 0x4d, 0x30, 0xe8, 0xf7, 0, 0, 0];
        code.extend([0x0f, 0xb6, 0x5d, mute, 0x44, 0x0f, 0xb6, 0x65, deaf]);
        code.resize(0x200, 0xc3);
        let img = image(Format::Pe, code);
        let isa = Isa::X86_64 { win64: true };
        flags_getter(&op::decode(&img, isa, BASE, BASE + 18))
    }

    #[test]
    fn the_flags_are_read_where_they_are_known_to_be() {
        assert_eq!(getter(0x68, 0x69), Some(BASE + 0x100));
        assert_eq!(getter(0x68, 0x6a), None);
        assert_eq!(getter(0x60, 0x69), None);
    }
}
