//! The client's own "open a user's profile popout at a point", which needs no view of the
//! caller: it takes the window, the app and a block of arguments, and defers the open to the
//! workspace.
//!
//! The chain is walked from the popout's element id. Functions loading `"profile-"` build the
//! popout; their callers put it on the workspace; the callers of those are the closures a
//! deferred update runs, and each sits behind three hops of boxed closures (a vtable slot, then
//! the function loading that vtable). The point form keeps a 0x40-byte argument block in a
//! 0x68-byte box, which tells it from the form anchored to an element's bounds (0x70).
//!
//! Builds with a wider argument block (2.0.101321: 0x78 bytes in a 0xa0-byte box) are not
//! matched: their arguments are laid out differently, so they must not be called as these.

use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{Func, Index, Isa, Op},
};

/// The popout's element id prefix.
const ID_PREFIX: &[u8] = b"profile-";
/// Where a Rust `dyn FnOnce` vtable keeps its call, after drop, size and align and sometimes
/// `call_mut`.
const CALL_SLOTS: [usize; 3] = [0x18, 0x20, 0x28];
/// How many boxed closures lie between the workspace closure and the opener.
const HOPS: usize = 3;
/// The opener's box: the arguments and the window's handle.
const BOXED_ARGS: u64 = 0x68;

/// The opener, and what a caller of it must know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfilePopout {
    /// `fn(&mut Window, &mut App, *const Args)`.
    pub open: usize,
    /// The 16 bytes of the workspace's `TypeId`, as the client's downcast compares them.
    pub workspace_type: usize,
}

pub fn profile_popout(ix: &Index<'_>) -> Found<ProfilePopout> {
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return Err("the profile popout is located on x86-64 only".into());
    }
    let ids: Vec<usize> = ix
        .strs()
        .iter()
        .filter(|s| s.len == ID_PREFIX.len() && ix.image.read(s.ptr, s.len) == Some(ID_PREFIX))
        .map(|s| s.slot)
        .collect();
    let mut builders = Vec::new();
    for slot in ids {
        builders.extend(ix.loaders(slot..slot + 1).iter().map(|f| f.start));
    }
    let closures = ix.funcs(builders).callers().callers();

    let thunks = jump_thunks(ix);
    let mut found = Vec::new();
    for closure in closures.iter() {
        let Some(workspace_type) = downcast_type(ix, closure) else {
            continue;
        };
        let mut level = vec![closure.start];
        for _ in 0..HOPS {
            level = hop(ix, &thunks, &level);
        }
        for start in level {
            let boxes_args = ix.func(start).is_ok_and(|func| {
                func.steps()
                    .iter()
                    .any(|step| matches!(step.op, Op::Imm { value, .. } if value == BOXED_ARGS))
            });
            if boxes_args {
                found.push(ProfilePopout {
                    open: start,
                    workspace_type,
                });
            }
        }
    }
    found.sort_unstable_by_key(|p| (p.open, p.workspace_type));
    found.dedup();
    let opens: Vec<usize> = found.iter().map(|p| p.open).collect();
    crate::one("profile popout opener", &opens)?;
    Ok(found[0])
}

/// The functions loading a vtable whose call slot holds one of `targets`, their callers, or a
/// jump to them.
fn hop(ix: &Index<'_>, thunks: &[(usize, usize)], targets: &[usize]) -> Vec<usize> {
    let mut entries = Vec::new();
    for &target in targets {
        entries.push(target);
        entries.extend(
            ix.call_sites(target)
                .into_iter()
                .filter_map(|site| ix.function(site).map(|f| f.start)),
        );
        entries.extend(
            thunks
                .iter()
                .filter(|&&(_, to)| to == target)
                .map(|&(at, _)| at),
        );
    }
    let mut next: Vec<usize> = entries
        .into_iter()
        .flat_map(|entry| ix.image.pointers_to(entry))
        .flat_map(|slot| CALL_SLOTS.map(|at| slot.wrapping_sub(at)))
        .flat_map(|vtable| {
            ix.loaders(vtable..vtable + 1)
                .iter()
                .map(|f| f.start)
                .collect::<Vec<_>>()
        })
        .collect();
    next.sort_unstable();
    next.dedup();
    next
}

/// Every lone `jmp rel32` on a 16-byte boundary between functions, `(at, to)`: a thunk that
/// only a vtable names has no unwind data and no caller, so the index does not list it.
fn jump_thunks(ix: &Index<'_>) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    for segment in ix.image.segments.iter().filter(|s| s.executable) {
        let skip = segment.addr.wrapping_neg() % 16;
        for at in (skip..segment.bytes.len().saturating_sub(5)).step_by(16) {
            if segment.bytes[at] != 0xE9 || segment.bytes[at + 5] != 0xCC {
                continue;
            }
            let mut rel = [0; 4];
            rel.copy_from_slice(&segment.bytes[at + 1..at + 5]);
            let from = segment.addr + at;
            if let Some(to) = (from + 5).checked_add_signed(i32::from_le_bytes(rel) as isize) {
                found.push((from, to));
            }
        }
    }
    found
}

/// The constant `func` compares a `TypeId` with: its `pcmpeqb xmm, [rip + _]`, if it makes
/// exactly one.
fn downcast_type(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
    let mut targets = func.steps().into_iter().filter_map(|step| {
        let bytes = ix.image.read(step.at, 8)?;
        let insn = Decoder::with_ip(64, bytes, step.at as u64, DecoderOptions::NONE).decode();
        (insn.mnemonic() == Mnemonic::Pcmpeqb
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_base() == Register::RIP)
            .then(|| insn.memory_displacement64() as usize)
    });
    let first = targets.next()?;
    targets.next().is_none().then_some(first)
}
