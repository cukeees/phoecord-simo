//! The settings layer's open and close animation BetterSettings turns off (`disableFade`, P.76).
//!
//! `discord_desktop_workspace::nav::layer_host` draws Phoenix's full-window layers (the user,
//! server and channel settings among them) and animates each: a spring fades and scales the layer
//! in as it opens (`layer-appear`) and out as it closes, and a second one fades in a settings
//! view's sidebar (`standard-sidebar-view-fade`). The render reads a "no motion" byte of the
//! layer's state: when it is set the layer shows at once at full opacity and scale, and is taken
//! away at once when it closes. Three branch rewrites make the render act as if that byte were
//! set, and skip the sidebar fade, for every layer the host draws, as Vencord's patches do on the
//! web's `Layer` and `standardSidebarView`:
//!
//! - **open**: the `je` taken when the byte is clear, into the appear spring, gets a zero
//!   displacement, so it falls through to the "already shown" value either way;
//! - **close**: the `jne` taken when the byte is set, into the at-once removal, becomes a `jmp`;
//!   Stable 2.0.101652 has it the other way round, a `je` past the removal that follows it, which
//!   gets a zero displacement;
//! - **sidebar**: the `je` taken when a layer has no sidebar fade becomes a `jmp`.
//!
//! The render is the one function loading the `standard-sidebar-view-fade` id; the byte is the
//! one compared with zero right before the call that opens the layer through the function loading
//! `layer-appear`. On arm64 (macOS) the same three branches are `tbz`/`tbnz`/`cbz` on a stack
//! byte: the open one becomes a `nop`, the other two a `b`.

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Reg, Step, Value},
    locate::CodePatch,
    one,
};

/// The sidebar fade's animation id.
const SIDEBAR_FADE: &[u8] = b"standard-sidebar-view-fade";
/// The layer appear spring's animation id.
const LAYER_APPEAR: &[u8] = b"layer-appear";
/// How many steps before the sidebar fade id its gate's branch may come.
const GATE: usize = 4;
/// How many steps before the id its gate may come where the fade's key is hashed inline in between
/// (Stable 2.0.101652: 26; Stable 2.0.101989 places an unrelated block of the render between
/// them too, 44).
const FAR_GATE: usize = 64;
/// How many steps the block such a gate skips to takes to jump past the fade.
const SKIP: usize = 2;
/// What the render writes to the layer's state to take it away at once.
const REMOVED: u64 = 2;
/// How many bytes past the open branch's target the call into the appear spring may come
/// (`lea`, `mov dl, 1`, two `mov`s on 2.0.101321).
const OPEN_BLOCK: usize = 0x20;

/// The three branch sites, as addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsFade {
    /// The layer host's render.
    pub render: usize,
    /// The `je` into the appear spring when a layer opens.
    pub open: usize,
    /// The `jne` into the at-once removal when a layer closes.
    pub close: usize,
    /// The `je` past the sidebar fade.
    pub sidebar: usize,
}

pub fn settings_fade(ix: &Index<'_>) -> Found<SettingsFade> {
    if !matches!(ix.isa, Isa::X86_64 { .. } | Isa::Aarch64) {
        return Err("x86-64 and arm64 only".to_owned());
    }
    let ids = loads(ix, SIDEBAR_FADE);
    let id = one("standard-sidebar-view-fade id", &ids)?;
    let render = ix
        .function(id)
        .ok_or("the layer host render has no function bounds")?;
    let steps = render.steps();
    let sidebar = sidebar_gate(&steps, id)?;
    let appear = appear(ix, &render)?;
    let (open, close) = if ix.isa == Isa::Aarch64 {
        arm64_branches(&steps, &render, appear)?
    } else {
        let opening = ix.isa.arg(1).ok_or("no second argument register")?;
        let (flag, open) = open_branch(&steps, appear, opening)?;
        (open, close_branch(&steps, flag, open, appear)?)
    };
    Ok(SettingsFade {
        render: render.start,
        open,
        close,
        sidebar,
    })
}

/// The patches that turn the animations off, in the order to write them: open, close, sidebar.
pub fn fade_patches(ix: &Index<'_>) -> Found<[CodePatch; 3]> {
    let found = settings_fade(ix)?;
    if ix.isa == Isa::Aarch64 {
        return arm64_patches(ix, &found);
    }
    let read = |site: usize| {
        ix.image
            .read(site, 2)
            .ok_or_else(|| format!("{site:#x} is unmapped"))
    };
    let open = match read(found.open)? {
        // `je rel32`: its displacement made zero.
        [0x0F, 0x84] => CodePatch::at(ix, found.open + 2, &[0; 4])?,
        // `je rel8`.
        [0x74, _] => CodePatch::at(ix, found.open + 1, &[0])?,
        other => return Err(format!("the open branch {other:02x?} is no je")),
    };
    let close = match read(found.close)? {
        // `jne rel32` made `nop; jmp rel32`, the same displacement.
        [0x0F, 0x85] => CodePatch::at(ix, found.close, &[0x90, 0xE9])?,
        [0x75, _] => CodePatch::at(ix, found.close, &[0xEB])?,
        // `je` past the removal: its displacement made zero, where the removal does follow.
        [0x0F, 0x84] if removes_past(&ix.func(found.render)?.steps(), found.close) => {
            CodePatch::at(ix, found.close + 2, &[0; 4])?
        }
        [0x74, _] if removes_past(&ix.func(found.render)?.steps(), found.close) => {
            CodePatch::at(ix, found.close + 1, &[0])?
        }
        other => return Err(format!("the close branch {other:02x?} does not fit")),
    };
    let sidebar = match read(found.sidebar)? {
        [0x0F, 0x84] => CodePatch::at(ix, found.sidebar, &[0x90, 0xE9])?,
        [0x74, _] => CodePatch::at(ix, found.sidebar, &[0xEB])?,
        other => return Err(format!("the sidebar branch {other:02x?} is no je")),
    };
    for patch in [&open, &close, &sidebar] {
        // The writer takes a patch inside one cache line.
        if patch.site / 64 != (patch.site + patch.len - 1) / 64 {
            return Err(format!(
                "the patch at {:#x} crosses a cache line",
                patch.site
            ));
        }
    }
    Ok([open, close, sidebar])
}

/// `nop`.
const NOP_ARM64: [u8; 4] = 0xD503_201F_u32.to_le_bytes();

/// The "no motion" byte's two tests on arm64: `ldrb w, [sp, #flag]; tbz w, #0, open` (the layer
/// opens through the appear spring when the byte is clear) and `ldrb w, [sp, #flag]; tbnz w, #0,
/// removal` (the layer is taken away at once when it is set). Returns (open, close).
fn arm64_branches(steps: &[Step], render: &Func<'_>, appear: usize) -> Found<(usize, usize)> {
    // The spring is reached through a one-instruction thunk, so ask for the calls that end there.
    let calls = render
        .calls_at()
        .into_iter()
        .filter(|&(_, target)| target == appear)
        .map(|(site, _)| site)
        .collect::<Vec<_>>();
    // Every byte load followed at once by a branch, with the byte's place.
    let tests = steps
        .windows(2)
        .filter_map(|pair| match (pair[0].op, pair[1].op) {
            (
                Op::Load {
                    base,
                    offset,
                    size: 1,
                    ..
                },
                Op::Branch(target),
            ) => Some(((base, offset), pair[1].at, target)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let opens = tests
        .iter()
        .filter(|&&(_, _, target)| {
            // The spring's call follows the branch's target within three instructions.
            steps
                .iter()
                .position(|step| step.at == target)
                .is_some_and(|at| {
                    steps[at..steps.len().min(at + 6)]
                        .iter()
                        .any(|step| calls.contains(&step.at))
                })
        })
        .collect::<Vec<_>>();
    let &&(flag, open, _) = one_of(&opens, "layer open branch")?;
    let closes = tests
        .iter()
        .filter(|&&(place, at, target)| {
            // The removal is the branch's target (taken when the byte is set), or on
            // 2.0.101652 its fall-through, past a `tbz` taken when the byte is clear.
            place == flag && at != open && (removes_at(steps, target) || removes_at(steps, at + 4))
        })
        .collect::<Vec<_>>();
    let &&(_, close, _) = one_of(&closes, "layer close branch")?;
    Ok((open, close))
}

fn one_of<'a, T>(all: &'a [T], what: &str) -> Found<&'a T> {
    match all {
        [one] => Ok(one),
        [] => Err(format!("{what} matched 0 times")),
        _ => Err(format!("{what} matched {} times", all.len())),
    }
}

/// Whether the block at `target` marks the layer as taken away: `mov w, #2; strb w, [..]`.
fn removes_at(steps: &[Step], target: usize) -> bool {
    let Some(at) = steps.iter().position(|step| step.at == target) else {
        return false;
    };
    match steps.get(at..at + 2) {
        Some([a, b]) => match (a.op, b.op) {
            (
                Op::Imm {
                    reg,
                    value: REMOVED,
                },
                Op::Store {
                    value: Value::Reg(stored),
                    size: 1,
                    ..
                },
            ) => reg == stored,
            _ => false,
        },
        _ => false,
    }
}

/// An unconditional `b` from `site` to `target`.
fn jump_arm64(site: usize, target: usize) -> Found<[u8; 4]> {
    let words = (target as isize - site as isize) / 4;
    if !(-(1 << 25)..(1 << 25)).contains(&words) {
        return Err(format!("{target:#x} is out of reach of a b at {site:#x}"));
    }
    Ok((0x1400_0000_u32 | (words as u32 & 0x03FF_FFFF)).to_le_bytes())
}

/// The three patches on arm64: the open branch (taken when the byte is clear) becomes a `nop`, so
/// the layer falls through to its shown values; the close branch (taken when it is set) and the
/// sidebar's (taken when the layer has no fade) become `b`.
fn arm64_patches(ix: &Index<'_>, found: &SettingsFade) -> Found<[CodePatch; 3]> {
    let word = |site: usize| {
        ix.image
            .read(site, 4)
            .map(|bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            .ok_or_else(|| format!("{site:#x} is unmapped"))
    };
    // `cbz`/`cbnz` (0x34, 0x35; 0xB4, 0xB5) and `tbz`/`tbnz` (0x36, 0x37; 0xB6, 0xB7): bit 24
    // tells the "not" form, and `b.eq` is 0x54 with condition 0.
    let kind = |word: u32| match word >> 24 & 0x7F {
        0x34 | 0x36 => Some(false),
        0x35 | 0x37 => Some(true),
        _ if word & 0xFF00_001F == 0x5400_0000 => Some(false),
        _ => None,
    };
    let steps = ix.func(found.render)?.steps();
    let target_of = |site: usize| {
        steps
            .iter()
            .find_map(|step| match step.op {
                Op::Branch(target) if step.at == site => Some(target),
                _ => None,
            })
            .ok_or_else(|| format!("no branch at {site:#x}"))
    };
    if kind(word(found.open)?) != Some(false) {
        return Err("the open branch is not taken when the byte is clear".to_owned());
    }
    // Taken when the byte is set, the close branch becomes a `b`; when it is the removal's
    // fall-through that the byte being set reaches, the branch is made a `nop`.
    let close_falls = kind(word(found.close)?) == Some(false)
        && steps
            .iter()
            .any(|step| step.at == found.close + 4 && removes_at(&steps, step.at));
    if kind(word(found.close)?) != Some(true) && !close_falls {
        return Err("the close branch is not taken when the byte is set".to_owned());
    }
    if kind(word(found.sidebar)?) != Some(false) {
        return Err("the sidebar branch is not taken on a zero".to_owned());
    }
    let open = CodePatch::at(ix, found.open, &NOP_ARM64)?;
    let close = if close_falls {
        CodePatch::at(ix, found.close, &NOP_ARM64)?
    } else {
        CodePatch::at(
            ix,
            found.close,
            &jump_arm64(found.close, target_of(found.close)?)?,
        )?
    };
    let sidebar = CodePatch::at(
        ix,
        found.sidebar,
        &jump_arm64(found.sidebar, target_of(found.sidebar)?)?,
    )?;
    Ok([open, close, sidebar])
}

/// The code sites loading `text`, whether or not the pool ends it with a NUL.
fn loads(ix: &Index<'_>, text: &[u8]) -> Vec<usize> {
    let mut sites = ix
        .text(text)
        .into_iter()
        .flat_map(|hit| ix.loads_of(hit..hit + 1))
        .map(|(site, _)| site)
        .collect::<Vec<_>>();
    sites.sort_unstable();
    sites.dedup();
    sites
}

/// Whether the code `branch` falls through to takes the layer away: right after it
/// ([`removes_after`]), or, on Stable 2.0.101989, a few steps on, past the jump to the code
/// shared with the animated close (the "already done" value is made, then the removal follows
/// when that value says the spring is done): a byte store of [`REMOVED`] outside the frame
/// within [`REACH`] steps, with no call before it.
fn removes_past(steps: &[Step], branch: usize) -> bool {
    if removes_after(steps, branch) {
        return true;
    }
    let index = |at: usize| steps.iter().position(|step| step.at == at);
    let Some(from) = index(branch) else {
        return false;
    };
    // Both ways of each branch on the way (Linux 2.0.101989 tests the "already done" value it
    // made and jumps to the removal), each path at most `REACH` steps long.
    let mut paths = vec![(from + 1, 0)];
    let mut seen = std::collections::HashSet::new();
    while let Some((at, walked)) = paths.pop() {
        if walked >= REACH || !seen.insert(at) {
            continue;
        }
        let Some(step) = steps.get(at) else {
            continue;
        };
        match step.op {
            Op::Jump(target) => paths.extend(index(target).map(|to| (to, walked + 1))),
            Op::Branch(target) => {
                paths.extend(index(target).map(|to| (to, walked + 1)));
                paths.push((at + 1, walked + 1));
            }
            Op::Call(_) | Op::Ret => {}
            Op::Store {
                value: Value::Imm(REMOVED),
                size: 1,
                base,
                ..
            } if base != FRAME && base != STACK => return true,
            _ => paths.push((at + 1, walked + 1)),
        }
    }
    false
}

/// Steps walked from the close branch to the removal.
const REACH: usize = 16;

/// x86-64's frame and stack registers, whose byte stores are the render's own locals.
const FRAME: Reg = 5;
const STACK: Reg = 4;

/// Whether the step after `branch` marks the layer as taken away.
fn removes_after(steps: &[Step], branch: usize) -> bool {
    steps
        .iter()
        .position(|step| step.at == branch)
        .and_then(|at| steps.get(at + 1))
        .is_some_and(|step| {
            matches!(
                step.op,
                Op::Store {
                    value: Value::Imm(REMOVED),
                    size: 1,
                    ..
                }
            )
        })
}

/// The branch before the sidebar fade id that skips its block, after the gate's call.
fn sidebar_gate(steps: &[Step], id: usize) -> Found<usize> {
    let at = steps
        .iter()
        .position(|step| step.at == id)
        .ok_or("the sidebar fade id is not decoded")?;
    let window = &steps[at.saturating_sub(GATE)..at];
    let Some(branch) = window
        .iter()
        .rposition(|step| matches!(step.op, Op::Branch(target) if target > id))
    else {
        return far_gate(steps, at);
    };
    if !window[..branch]
        .iter()
        .any(|step| matches!(step.op, Op::Call(_)))
    {
        return Err("the sidebar fade's branch follows no gate call".to_owned());
    }
    Ok(window[branch].at)
}

/// The gate where the fade's key is hashed between it and the id (`at` in `steps`): the one branch
/// right after a call into a block, itself before the id, that at once jumps past the id. Linux
/// Stable 2.0.101989 lays the hashing out far from the gate (about 0x400 bytes before the id,
/// the hashed key reaching the id by a jump): when the steps right before the id hold no such
/// branch, the whole render is searched, the block's jump then landing at most [`PAST_REACH`]
/// bytes past the id.
fn far_gate(steps: &[Step], at: usize) -> Found<usize> {
    let id = steps[at].at;
    let skips = |n: usize, near: bool| {
        let Op::Branch(target) = steps[n].op else {
            return false;
        };
        let leaves = steps
            .iter()
            .position(|step| step.at == target)
            .is_some_and(|block| {
                steps[block..].iter().take(SKIP).any(|step| {
                    matches!(step.op, Op::Jump(past) if past > id && (near || past - id <= PAST_REACH))
                })
            });
        target < id
            && leaves
            && steps[n.saturating_sub(GATE - 1)..n]
                .iter()
                .any(|step| matches!(step.op, Op::Call(_)))
    };
    let mut found = (at.saturating_sub(FAR_GATE)..at)
        .filter(|&n| skips(n, true))
        .map(|n| steps[n].at)
        .collect::<Vec<_>>();
    if found.is_empty() {
        found = (0..steps.len())
            .filter(|&n| skips(n, false))
            .map(|n| steps[n].at)
            .collect();
    }
    if found.is_empty() {
        // macOS arm64 2.0.101652 branches forward over the fade (`cbz w0, past`) right after
        // the gate's call, to a block that falls through instead of jumping: the one such
        // branch whose target is just past the id.
        found = (at.saturating_sub(FAR_GATE + 24)..at)
            .filter(|&n| {
                matches!(steps[n].op, Op::Branch(target) if target > id && target - id < 0x100)
            })
            .filter(|&n| {
                steps[n.saturating_sub(GATE - 1)..n]
                    .iter()
                    .any(|step| matches!(step.op, Op::Call(_)))
            })
            .map(|n| steps[n].at)
            .collect();
    }
    match found[..] {
        [gate] => Ok(gate),
        [] => Err("no branch skips the sidebar fade".to_owned()),
        _ => Err(format!("{} branches skip the sidebar fade", found.len())),
    }
}

/// How far past the id the jump of a gate found anywhere in the render may land (Linux 2.0.101989:
/// `0x7c`, the fade's value stored).
const PAST_REACH: usize = 0x100;

/// The render's callee that loads the `layer-appear` id, called twice (open and close).
fn appear(ix: &Index<'_>, render: &Func<'_>) -> Found<usize> {
    let loaders = loads(ix, LAYER_APPEAR)
        .into_iter()
        .filter_map(|site| ix.function(site).map(|func| func.start))
        .collect::<Vec<_>>();
    let mut called = render
        .calls()
        .into_iter()
        .filter(|target| loaders.contains(target))
        .collect::<Vec<_>>();
    called.sort_unstable();
    called.dedup();
    let appear = one("layer appear spring", &called)?;
    let sites = render
        .calls_at()
        .into_iter()
        .filter(|&(_, target)| target == appear)
        .count();
    if sites != 2 {
        return Err(format!("the layer appear spring is called {sites} times"));
    }
    Ok(appear)
}

/// The "no motion" byte (`base`, `offset`) and the `je` on it that goes into the appear spring's
/// opening call. Where two such branches go into the spring's calls (Stable 2.0.101989 tests
/// another byte before the closing call too), the one whose block passes `true` as the call's
/// second argument (`opening`, `mov dl, 1`) is the open one.
fn open_branch(steps: &[Step], appear: usize, opening: Reg) -> Found<((u8, isize), usize)> {
    let calls = steps
        .iter()
        .filter(|step| step.op == Op::Call(appear))
        .map(|step| step.at)
        .collect::<Vec<_>>();
    let mut found = Vec::new();
    for (at, pair) in steps.windows(2).enumerate() {
        let Op::CmpMem {
            base,
            offset,
            size: 1,
            value: 0,
        } = pair[0].op
        else {
            continue;
        };
        let Op::Branch(target) = pair[1].op else {
            continue;
        };
        if let Some(&call) = calls
            .iter()
            .find(|&&call| (target..target + OPEN_BLOCK).contains(&call))
        {
            found.push(((base, offset), steps[at + 1].at, (target, call)));
        }
    }
    if found.len() > 1 {
        found.retain(|&(_, _, (target, call))| {
            steps
                .iter()
                .filter(|step| (target..call).contains(&step.at))
                .any(|step| {
                    step.op
                        == Op::Imm {
                            reg: opening,
                            value: 1,
                        }
                })
        });
    }
    let found = found
        .into_iter()
        .map(|(flag, branch, _)| (flag, branch))
        .collect::<Vec<_>>();
    one("layer open branch", &found)
}

/// The other `cmp byte [flag], 0` followed by a branch: the close test. Stable 2.0.101989 tests
/// the byte once more, earlier, where a closing layer starts (a `je` around a block of its own):
/// there the close test is the one nearest before the closing call into the spring.
fn close_branch(steps: &[Step], flag: (u8, isize), open: usize, appear: usize) -> Found<usize> {
    let found = steps
        .windows(2)
        .filter_map(|pair| match (pair[0].op, pair[1].op) {
            (
                Op::CmpMem {
                    base,
                    offset,
                    size: 1,
                    value: 0,
                },
                Op::Branch(_),
            ) if (base, offset) == flag && pair[1].at != open => Some(pair[1].at),
            _ => None,
        })
        .collect::<Vec<_>>();
    if found.len() > 1
        && let [closing] = steps
            .iter()
            .filter(|step| step.op == Op::Call(appear) && !opens_at(steps, step.at, open))
            .map(|step| step.at)
            .collect::<Vec<_>>()[..]
        && let Some(&nearest) = found.iter().filter(|&&at| at < closing).max()
    {
        return Ok(nearest);
    }
    one("layer close branch", &found)
}

/// Whether the spring call at `call` is the one the open branch at `open` goes into.
fn opens_at(steps: &[Step], call: usize, open: usize) -> bool {
    steps.iter().any(|step| {
        step.at == open
            && matches!(step.op, Op::Branch(target) if (target..target + OPEN_BLOCK).contains(&call))
    })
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

    fn steps(code: &[u8]) -> Vec<Step> {
        let end = BASE + code.len();
        let img = image(Format::Pe, code.to_vec());
        op::decode(&img, Isa::X86_64 { win64: true }, BASE, end)
    }

    /// `call; nop; test al, al; je skip; nop; jmp on; skip: movaps xmm0, xmm1; jmp past; on: lea
    /// rcx, [id]; nop x8; past: ret`, the shape of Stable 2.0.101652.
    const FAR: &[u8] = &[
        0xE8, 0x15, 0, 0, 0, 0x90, 0x84, 0xC0, 0x74, 0x03, 0x90, 0xEB, 0x05, 0x0F, 0x28, 0xC1,
        0xEB, 0x08, 0x48, 0x8D, 0x0D, 0, 0, 0, 0, 0x90, 0xC3,
    ];
    /// Where `FAR`'s `je` and `lea` are.
    const FAR_JE: usize = 8;
    const FAR_ID: usize = 18;

    #[test]
    fn a_gate_before_the_hashed_key_is_found_by_where_it_skips_to() {
        let gate = sidebar_gate(&steps(FAR), BASE + FAR_ID);
        assert_eq!(gate, Ok(BASE + FAR_JE));
    }

    #[test]
    fn a_branch_that_stays_before_the_id_is_no_gate() {
        let mut code = FAR.to_vec();
        // The skipped-to block now goes on to the id.
        code[17] = 0;
        assert!(sidebar_gate(&steps(&code), BASE + FAR_ID).is_err());
        // No call decides it.
        let mut code = FAR.to_vec();
        code[..5].fill(0x90);
        assert!(sidebar_gate(&steps(&code), BASE + FAR_ID).is_err());
    }

    #[test]
    fn only_a_branch_before_the_removal_is_one() {
        // `je +0x10; mov byte ptr [r8+61h], 2`, then the same with 1.
        let removal = [0x74, 0x10, 0x41, 0xC6, 0x40, 0x61, 0x02];
        assert!(removes_after(&steps(&removal), BASE));
        let other = [0x74, 0x10, 0x41, 0xC6, 0x40, 0x61, 0x01];
        assert!(!removes_after(&steps(&other), BASE));
    }

    #[test]
    fn a_removal_past_the_shared_done_test_is_found() {
        // Linux 2.0.101989's shape: `je skip; xor eax, eax; jmp done; skip: ret x3; done: mov
        // byte ptr [rsp+20h], 2; test rax, r12; je remove; ret; remove: mov byte ptr
        // [r13+61h], 2; ret`.
        let mut code = vec![
            0x74, 0x05, 0x31, 0xC0, 0xEB, 0x03, 0xC3, 0xC3, 0xC3, 0xC6, 0x44, 0x24, 0x20, 0x02,
            0x4C, 0x85, 0xE0, 0x74, 0x01, 0xC3, 0x41, 0xC6, 0x45, 0x61, 0x02, 0xC3,
        ];
        assert!(!removes_after(&steps(&code), BASE));
        assert!(removes_past(&steps(&code), BASE));
        // Only the frame's own byte is set to 2: no removal.
        code[24] = 0x01;
        assert!(!removes_past(&steps(&code), BASE));
    }
}
