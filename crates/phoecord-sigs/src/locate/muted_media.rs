//! Where a muted server loses its activity badge on the server list, which
//! MutedServersActivityBadge takes away.
//!
//! The client sums up what goes on in a server (voice, streams, a stage, activities) in one
//! function, the source of the badge on its server list icon. It asks whether the server is muted
//! and, if it is, answers with nothing: the counterpart of the `isMuted` call Vencord's
//! MutedServersActivityBadge turns into `false` in `GuildMediaStateStore`.
//!
//! The mute check is found from the server tooltip, which asks the same question before it writes
//! "Muted": it is the tooltip's one callee that looks up a server's settings (kind 1) and tail-jumps
//! into the mute test. Of that check's callers, the summary is the one that tells a stage channel
//! (type 13) apart. The patch turns the `test al, al` behind the call into `xor al, al`, so the
//! branch that leaves a muted server is never taken. Seen on Stable 2.0.101989.

use crate::{
    Found,
    index::{Func, Index, Isa},
    locate::{CodePatch, rail},
    one,
};

/// The server tooltip's line for a join request, which only its builder names.
const TOOLTIP: &[u8] = b"GUILD_JOIN_REQUEST_STATUS_TOOLTIP_STARTED";
/// The most bytes the mute check itself takes (77 on Stable 2.0.101989).
const CHECK_MOST: usize = 0x80;
/// `mov edx, 1`: the settings are a server's.
const GUILD_KIND: [u8; 5] = [0xBA, 1, 0, 0, 0];
/// `ChannelType::GuildStageVoice`.
const STAGE: u8 = 13;
/// How far behind the call its `test al, al; jne` may be: the registers of the empty answer are
/// set in between.
const BRANCH_WITHIN: usize = 0x40;
/// `test al, al; jne rel32`.
const BRANCH: [u8; 4] = [0x84, 0xC0, 0x0F, 0x85];
/// `xor al, al`, which leaves `al` zero and `ZF` set.
const NEVER: [u8; 2] = [0x30, 0xC0];

/// The patch that makes a muted server's activity count like any other's.
pub fn muted_patch(ix: &Index<'_>) -> Found<CodePatch> {
    if ix.isa != (Isa::X86_64 { win64: true }) {
        return Err("the muted activity badge is only located on Windows x86-64".into());
    }
    let tooltip = ix.func(rail::loader(ix, TOOLTIP)?)?;
    let code = |func: &Func<'_>| ix.image.read(func.start, func.size());

    let mut checks: Vec<usize> = tooltip
        .calls()
        .into_iter()
        .filter(|&callee| {
            ix.func(callee)
                .ok()
                .is_some_and(|f| f.size() <= CHECK_MOST && code(&f).is_some_and(is_mute_check))
        })
        .collect();
    checks.sort_unstable();
    checks.dedup();
    let check = ix.func(one("the server mute check", &checks)?)?;

    let mut summaries: Vec<usize> = check
        .callers()
        .iter()
        .filter(|f| code(f).is_some_and(compares_a_stage))
        .map(|f| f.start)
        .collect();
    summaries.sort_unstable();
    summaries.dedup();
    let summary = ix.func(one("the server activity summary", &summaries)?)?;

    let sites: Vec<usize> = summary
        .calls_at()
        .into_iter()
        .filter(|&(_, callee)| callee == check.start)
        .filter_map(|(site, _)| {
            // `call rel32` is five bytes.
            let after = site + 5;
            let tail = ix
                .image
                .read(after, BRANCH_WITHIN.min(summary.end - after))?;
            branch(tail).map(|at| after + at)
        })
        .collect();
    let site = one("the muted server branch", &sites)?;
    CodePatch::at(ix, site, &NEVER)
}

/// Whether `code` is the check: a server's settings looked up and, where there are any, a jump
/// into the mute test.
fn is_mute_check(code: &[u8]) -> bool {
    memchr::memmem::find(code, &GUILD_KIND).is_some()
        && code
            .windows(4)
            .any(|w| w[..3] == [0x48, 0x85, 0xC0] && w[3] == 0x74)
        && code.contains(&0xE9)
}

/// Whether `code` compares a 16-bit field with a stage channel's type: `cmp word ptr
/// [reg + disp32], 13`.
fn compares_a_stage(code: &[u8]) -> bool {
    code.windows(8).any(|w| {
        w[0] == 0x66 && w[1] == 0x83 && w[2] & 0xF8 == 0xB8 && w[2] != 0xBC && w[7] == STAGE
    })
}

/// Where the first `test al, al; jne rel32` of `tail` starts.
fn branch(tail: &[u8]) -> Option<usize> {
    memchr::memmem::find(tail, &BRANCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stable 2.0.101989's check, 77 bytes at `0xcd9a350`.
    const CHECK: &str = "5657534883ec204889d74889cbe8deb508034889c64881c3b8c00000ba01000000\
                         4889d94989f8e881c5f3024885c074124889c14889f24883c4205b5f5ee9b774f302\
                         31c04883c4205b5f5ec3";

    fn bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn the_mute_check_is_told_by_its_shape() {
        let code = bytes(CHECK);
        assert!(is_mute_check(&code));
        let mut other_kind = code;
        let at = memchr::memmem::find(&other_kind, &GUILD_KIND).unwrap();
        other_kind[at + 1] = 0;
        assert!(!is_mute_check(&other_kind));
        assert!(!is_mute_check(&[0xC3]));
    }

    #[test]
    fn a_stage_compare_is_told_from_other_compares() {
        // `cmp word ptr [rax + 0xbc], 0xd`.
        assert!(compares_a_stage(&[0x66, 0x83, 0xB8, 0xBC, 0, 0, 0, 0x0D]));
        assert!(!compares_a_stage(&[0x66, 0x83, 0xB8, 0xBC, 0, 0, 0, 0x02]));
        assert!(!compares_a_stage(&[0x83, 0xB8, 0xBC, 0, 0, 0, 0x0D, 0x90]));
    }

    #[test]
    fn the_branch_behind_the_check_is_found_past_the_empty_answer() {
        // `mov bl, 1; xor r13d, r13d; test al, al; jne`.
        let tail = [
            0xB3, 1, 0x45, 0x31, 0xED, 0x84, 0xC0, 0x0F, 0x85, 0, 1, 0, 0,
        ];
        assert_eq!(branch(&tail), Some(5));
        assert_eq!(branch(&[0x84, 0xC0, 0x74, 0x10]), None);
    }
}
