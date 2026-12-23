//! The profile popout's role list, which the `expand-profile-roles` tweak
//! draws whole.

use std::collections::HashMap;

use crate::arm64::Insn;
use iced_x86::Mnemonic;

use crate::{
    Found,
    index::{Index, Isa, Native, Op, Reg, Step, Value, flow},
    locate::{CodePatch, arm64_b, one_decoded},
};

/// PermissionsViewer's button beside the client's own role pills (P.1): the builder of the
/// profile's roles section, the one function loading "Collapse Roles" (`profile_roles_render`).
///
/// It takes `(out, &ProfileView, profile, cx)` and a fifth argument on the stack, and writes the
/// section's `AnyElement` (three words) and a flag byte at `+0x18` to `out` (0.1.0.2498
/// 0x14215c8f2, 0.1.0.2208 0x14b7ff2da). A build whose toggle is split off
/// ([`expand_roles`]) gets it by the second route ([`split_builder`]).
///
/// The loader wraps it with the view-render detour, which takes and passes on
/// [`VIEW_WRAP_ARGS`] integer arguments. Stable 2.0.101321's split builder reads 13, its window
/// and context the last two; when the detour passed on only 11 it got words of the detour's own
/// frame there and handed GPUI a window that was none: Discord died with 0xc000041d in
/// `Window::current_view` as soon as a profile opened (1.0.5). A builder that reads more than the
/// detour passes on is refused here, so the wrap stays off.
pub fn roles_section(ix: &Index<'_>) -> Found<usize> {
    let func = ix.literal(b"Collapse Roles").one("profile roles")?;
    // macOS arm64 2.0.101321 splits the toggle off too: its 0x298-byte toggle is no builder, the
    // same route as on x86-64 finds the one that is.
    let start = if func.size() < SPLIT_TOGGLE {
        split_builder(ix, &func)?
    } else {
        func.start
    };
    let builder = ix.func(start)?;
    match crate::locate::stack_arity(ix, &builder) {
        Some(args) if args > VIEW_WRAP_ARGS => Err(format!(
            "the roles builder at {start:#x} takes {args} arguments, more than the {VIEW_WRAP_ARGS} \
             the view wrap passes on"
        )),
        _ => Ok(start),
    }
}

/// Where the `ProfileView` the roles section's builder is given keeps the member it draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RolesMember {
    /// The server, an `Option<u64>`: its tag (a `u32`, 1 for a server) here, the id in the next
    /// word. A profile opened outside a server has none.
    pub guild: usize,
    /// The viewed user's id.
    pub user: usize,
}

/// The member of the profile's roles section, read from its builder ([`roles_section`]).
///
/// With a server (`cmp dword [view + guild], 1`) the builder asks whether the member's roles may
/// be changed: `(store, guild, user, roles, ..)`, the server and the user read straight from the
/// view and the roles collected from the profile. It reads both once more for the clicks on the
/// pills. Stable 2.0.101989: the server at `+0x0`, the user at `+0x2660`, the word the view's
/// constructor fills with the same argument as the copy at `+0x800`, which read as the viewed
/// user in every profile probed live. Read on 2.0.x only, where the toggle is split off: on
/// 0.1.0.x the member comes from the offsets read live there.
pub fn roles_member(ix: &Index<'_>) -> Found<RolesMember> {
    let toggle = ix.literal(b"Collapse Roles").one("profile roles")?;
    if toggle.size() >= SPLIT_TOGGLE {
        return Err("the roles builder still holds its toggle (0.1.0.x), not read there".into());
    }
    member_read(ix.isa, &ix.func(roles_section(ix)?)?.steps())
}

/// [`roles_member`] in the `steps` of the builder.
fn member_read(isa: Isa, steps: &[Step]) -> Found<RolesMember> {
    let args = [1, 2].map(|arg| isa.arg(arg));
    let [Some(view), Some(third)] = args else {
        return Err("no argument registers".into());
    };
    // The view's field each register was loaded from, the last server tag compared with 1, and
    // how often each field is read.
    let mut fields = [None::<isize>; 32];
    let mut tag = None::<isize>;
    let mut reads = HashMap::<isize, usize>::new();
    let mut found = Vec::new();
    flow::follow(isa, steps, view, |step, holds| {
        let field = match step.op {
            Op::Load {
                reg,
                base,
                offset,
                size: 8,
            } if holds(base) => {
                *reads.entry(offset).or_default() += 1;
                Some((reg, offset))
            }
            Op::Move { dst, src } => fields[usize::from(src)].map(|offset| (dst, offset)),
            _ => None,
        };
        match step.op {
            Op::CmpMem {
                base,
                offset,
                size: 4,
                value: 1,
            } if holds(base) => tag = Some(offset),
            Op::Jump(_) | Op::Ret => tag = None,
            _ => {}
        }
        let call = flow::calls(step);
        if let (true, Some(tag), Some(guild), Some(user)) = (
            call,
            tag,
            fields[usize::from(view)],
            fields[usize::from(third)],
        ) && guild == tag + 8
            && user != guild
        {
            found.push((tag, user));
        }
        for (reg, field) in fields.iter_mut().enumerate() {
            if step.writes & 1 << reg != 0 || call && isa.caller_saved() & 1 << reg != 0 {
                *field = None;
            }
        }
        if let Some((reg, offset)) = field {
            fields[usize::from(reg)] = Some(offset);
        }
    });
    found.sort_unstable();
    found.dedup();
    let [(guild, user)] = found[..] else {
        return Err(format!(
            "the roles builder passes {} pairs of a server and a user of its view",
            found.len()
        ));
    };
    if reads.get(&user).is_none_or(|&times| times < 2) {
        return Err(format!(
            "the roles builder reads its view's user at {user:#x} once"
        ));
    }
    let at = |offset: isize| usize::try_from(offset).map_err(|_| "a field before the view");
    Ok(RolesMember {
        guild: at(guild)?,
        user: at(user)?,
    })
}

/// How many integer arguments the loader's view-render detour (`hooks::view_wrap::Render`)
/// takes and passes on; a wrapped function must read no more. The loader asserts it at compile
/// time (`hooks::view_wrap::WORDS`).
pub const VIEW_WRAP_ARGS: usize = 16;

/// The second route (P.58), for a build whose toggle is split off its builder (Stable 2.0.101321):
/// the toggle's one caller builds the toggle from a props struct, and that caller's one caller is
/// the roles section's builder. It has the old builder's shape: `(out, &ProfileView, ..)` and a
/// fifth argument on the stack (the section's kind, 4 in the popout and 5 in the full profile),
/// and its callers copy the four words it writes to `out` (the section's `AnyElement` and a flag).
/// Read live on 2.0.101321: the viewed user's id sits at `ProfileView + 0x718` in both callers.
///
/// Since Canary 2.0.101828 another view draws the section too, through a small builder of its
/// own that takes no `ProfileView`. The profile's is the one whose popout keeps the expanded
/// byte ([`popout_roles`]).
fn split_builder(ix: &Index<'_>, toggle: &crate::index::Func<'_>) -> Found<usize> {
    let section = toggle.callers().one("profile roles section")?;
    let bodies = section.callers();
    if bodies.iter().count() == 1 {
        return Ok(bodies.one("profile roles body")?.start);
    }
    one_decoded("profile roles body", bodies.iter(), |body| {
        popout_roles(ix, body).map(|_| body.start)
    })
}

/// The most steps between a value and its use here. The button's branch is 3
/// steps before the second read on Windows, 1 on Linux x86-64 and 4 on macOS,
/// and Linux arm64 moves the offset 4 steps before its read.
const NEAR: usize = 6;
/// Two patches that draw every role and leave out the toggle under them.
///
/// The builder reads the popout's expanded byte twice. The first read flips
/// it into a collapsed flag, which the first patch holds at the byte itself,
/// 0 while no toggle can set it. The second read sits past a branch that
/// skips the "View All Roles" button when every role fits, which the second
/// patch always takes.
pub fn expand_roles(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
    let func = ix.literal(b"Collapse Roles").one("profile roles")?;
    if matches!(ix.isa, Isa::X86_64 { .. }) && func.size() < SPLIT_TOGGLE {
        return split_roles(ix, &func);
    }
    if ix.isa == Isa::Aarch64 && func.size() < SPLIT_TOGGLE {
        return split_roles_arm64(ix, &func);
    }
    // macOS 2.0.100825 saves registers and probes the stack through outlined
    // stubs, which a plain call would clobber the first argument across.
    let steps = func.flat_steps();
    let bases = arg_bases(ix, &steps);
    let reads = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| {
            byte_read(ix, &steps, at, step, bases[at]).map(|offset| (at, offset))
        })
        .collect::<Vec<_>>();
    let mut twice = reads
        .iter()
        .map(|&(_, offset)| offset)
        .filter(|&offset| reads.iter().filter(|&&(_, other)| other == offset).count() == 2)
        .collect::<Vec<_>>();
    twice.sort_unstable();
    twice.dedup();
    // Windows since 2.0.3 reads other popout bytes twice too, so the
    // expanded byte is the one both patches decode at.
    one_decoded("profile roles expanded byte", twice, |expanded| {
        patches(ix, &steps, &reads, expanded)
    })
}

/// Windows and Linux 2.0.x build the "View All Roles"/"Collapse Roles" toggle in a small function
/// of its own, which 2498 inlined into the roles builder.
const SPLIT_TOGGLE: usize = 0x800;

/// [`expand_roles`] on Windows and Linux 2.0.x. The toggle builder is called by the roles section, which
/// the profile's body builder calls, which the popout calls. The popout reads its expanded byte twice: the
/// first read goes into the layout that picks the roles shown, the second into a `cmov` that
/// picks the toggle's state, 2 (no toggle) when no role is hidden. The first patch turns the
/// first read into `mov r8, 1; jmp` past the rest of the load, the second makes the `cmov` a
/// `nop`, so the toggle is always left out.
fn split_roles(ix: &Index<'_>, toggle: &crate::index::Func<'_>) -> Found<[CodePatch; 2]> {
    let section = toggle.callers().one("profile roles section")?;
    one_decoded("profile roles body", section.callers().iter(), |body| {
        popout_roles(ix, body)
    })
}

/// [`split_roles`]' patches in the popout that calls the section's builder `body`.
fn popout_roles(ix: &Index<'_>, body: &crate::index::Func<'_>) -> Found<[CodePatch; 2]> {
    let win64 = ix.isa == (Isa::X86_64 { win64: true });
    let mut candidates = Vec::new();
    for popout in body.callers().iter() {
        let steps = popout.flat_steps();
        let mut reads = HashMap::<(Reg, isize), Vec<usize>>::new();
        for (at, step) in steps.iter().enumerate() {
            if let Op::Load {
                base,
                offset,
                size: 1,
                ..
            } = step.op
                && offset >= 0x100
                && base != ix.isa.sp()
                // `rbp` is Windows' frame pointer; Linux keeps no frame and uses it freely.
                && (base != 5 || ix.isa != (Isa::X86_64 { win64: true }))
            {
                // Linux reloads the popout's pointer into another register for the second read.
                let base = if win64 { base } else { 0 };
                reads.entry((base, offset)).or_default().push(at);
            }
        }
        candidates.extend(
            reads
                .into_values()
                .filter_map(|ats| <[usize; 2]>::try_from(ats).ok())
                .map(|pair| (popout.start, pair, steps.clone())),
        );
    }
    one_decoded(
        "profile roles expanded byte",
        candidates,
        |(_, [first, second], steps)| {
            let cmov = steps[second + 1..steps.len().min(second + 1 + NEAR)]
                .iter()
                .find(|step| reads_into_cmov(ix, &steps[second], step))
                .ok_or_else(|| format!("no cmov takes the read at {:#x}", steps[second].at))?;
            Ok([expanded_on(ix, &steps[first])?, nop_cmov(ix, cmov)?])
        },
    )
}

/// [`split_roles`] on arm64 (macOS 2.0.101321, P.89), where the toggle is split off as on
/// Windows and Linux 2.0.x. The popout keeps a pointer to its expanded byte (`self + 0x26cf`) in
/// its frame and reads the byte twice through it: `ldrb w3, [x8]` into the layout that picks the
/// roles shown, then `ldrb w8, [x8]` into `csel w20, w9, w8, eq` with `w9 = 2`, the toggle's
/// state, 2 (no toggle) when no role is hidden. The first read becomes `mov w3, #1` and the
/// `csel` a `mov w20, w9`, so every role is drawn and the toggle is always left out.
fn split_roles_arm64(ix: &Index<'_>, toggle: &crate::index::Func<'_>) -> Found<[CodePatch; 2]> {
    let section = toggle.callers().one("profile roles section")?;
    let body = section.callers().one("profile roles body")?;
    let mut candidates = Vec::new();
    for popout in body.callers().iter() {
        let steps = popout.flat_steps();
        let bases = arg_bases(ix, &steps);
        let mut reads = HashMap::<isize, Vec<usize>>::new();
        for (at, step) in steps.iter().enumerate() {
            if let (
                Op::Load {
                    offset, size: 1, ..
                },
                Some(base),
            ) = (step.op, bases[at])
                && base + offset >= 0x100
            {
                reads.entry(base + offset).or_default().push(at);
            }
        }
        candidates.extend(
            reads
                .into_values()
                .filter_map(|ats| <[usize; 2]>::try_from(ats).ok())
                .map(|pair| (pair, steps.clone())),
        );
    }
    one_decoded(
        "profile roles expanded byte",
        candidates,
        |([first, second], steps)| {
            let on = byte_load_on(ix, &steps[first])?;
            let state = csel_to_no_toggle(ix, &steps, second)?;
            Ok([on, state])
        },
    )
}

/// `mov wt, #1` over the `ldrb wt, [xn, #imm]` at `read`.
fn byte_load_on(ix: &Index<'_>, read: &Step) -> Found<CodePatch> {
    let Native::Arm64(Insn::Load { rt, size: 1, .. }) = read.native else {
        return Err(format!("the expanded read at {:#x} is no ldrb", read.at));
    };
    CodePatch::at(ix, read.at, &(0x5280_0020 | u32::from(rt)).to_le_bytes())
}

/// `mov wd, wn` over the `csel wd, wn, wm, cond` within [`NEAR`] steps after the read at `read`
/// that takes the read's register as `wm` and has `wn` set to 2 (no toggle) just before.
fn csel_to_no_toggle(ix: &Index<'_>, steps: &[Step], read: usize) -> Found<CodePatch> {
    let Native::Arm64(Insn::Load { rt, size: 1, .. }) = steps[read].native else {
        return Err(format!(
            "the toggle's read at {:#x} is no ldrb",
            steps[read].at
        ));
    };
    let field = |word: u32, shift: u32| (word >> shift & 0x1F) as Reg;
    let (at, word) = steps[read + 1..steps.len().min(read + 1 + NEAR)]
        .iter()
        .enumerate()
        .find_map(|(i, step)| match step.native {
            // `csel` of 32-bit registers.
            Native::Arm64(Insn::Other(word))
                if word & 0xFFE0_0C00 == 0x1A80_0000 && field(word, 16) == rt =>
            {
                Some((read + 1 + i, word))
            }
            _ => None,
        })
        .ok_or_else(|| format!("no csel takes the read at {:#x}", steps[read].at))?;
    let (rd, rn) = (field(word, 0), field(word, 5));
    let two =
        last_write(steps, at, rn).is_some_and(|step| step.op == Op::Imm { reg: rn, value: 2 });
    if !two {
        return Err(format!(
            "the csel at {:#x} does not pick 2 against the read",
            steps[at].at
        ));
    }
    let mov = 0x2A00_03E0 | u32::from(rn) << 16 | u32::from(rd);
    CodePatch::at(ix, steps[at].at, &mov.to_le_bytes())
}

/// The register an x86 instruction at `step` writes first, with its decoding.
fn decoded(ix: &Index<'_>, step: &Step) -> Option<iced_x86::Instruction> {
    let code = ix.image.read(step.at, usize::from(step.len))?;
    Some(iced_x86::Decoder::with_ip(64, code, step.at as u64, 0).decode())
}

/// Whether `step` is a `cmovcc` taking the register `read` loaded.
fn reads_into_cmov(ix: &Index<'_>, read: &Step, step: &Step) -> bool {
    let (Some(read), Some(cmov)) = (decoded(ix, read), decoded(ix, step)) else {
        return false;
    };
    format!("{:?}", cmov.mnemonic()).starts_with("Cmov")
        && cmov.op1_kind() == iced_x86::OpKind::Register
        && cmov.op1_register().full_register() == read.op0_register().full_register()
}

/// `mov r8, 1; jmp` past the rest of the byte load at `read`, four bytes for a load into `al`,
/// `cl`, `dl` or `bl` of 4 to 131 bytes. Linux zero-extends the byte into a 32-bit register
/// (`movzx r8d, byte [rcx + disp]`, 8 bytes on 2.0.101321): that load becomes `mov r32, 1` and
/// `nop`s to its length ([`movzx_on`]), written with the other threads held (3.4.4).
fn expanded_on(ix: &Index<'_>, read: &Step) -> Found<CodePatch> {
    let load = decoded(ix, read).ok_or_else(|| format!("{:#x} is unmapped", read.at))?;
    if load.mnemonic() == Mnemonic::Movzx {
        let bytes = movzx_on(load.op0_register(), usize::from(read.len)).ok_or_else(|| {
            format!(
                "the expanded read at {:#x} is a {}-byte movzx into {:?}, which no patch of 8 \
                 bytes or fewer can replace",
                read.at,
                read.len,
                load.op0_register()
            )
        })?;
        return CodePatch::at(ix, read.at, &bytes);
    }
    let reg = match load.op0_register() {
        iced_x86::Register::AL => 0,
        iced_x86::Register::CL => 1,
        iced_x86::Register::DL => 2,
        iced_x86::Register::BL => 3,
        other => {
            return Err(format!(
                "the expanded read at {:#x} loads {other:?}, not a low byte register",
                read.at
            ));
        }
    };
    let rest = usize::from(read.len)
        .checked_sub(4)
        .and_then(|rest| u8::try_from(rest).ok())
        .filter(|&rest| rest <= 0x7F)
        .ok_or_else(|| format!("the expanded read at {:#x} is too short", read.at))?;
    CodePatch::at(ix, read.at, &[0xB0 + reg, 1, 0xEB, rest])
}

/// `mov r32, 1` for the 32-bit register `reg`, then `nop`s up to `len` bytes (at most 8).
fn movzx_on(reg: iced_x86::Register, len: usize) -> Option<Vec<u8>> {
    use iced_x86::Register;
    let n = (reg as u32).checked_sub(Register::EAX as u32)?;
    if n >= 16 || len > 8 {
        return None;
    }
    let n = n as u8;
    let mut b = Vec::new();
    if n >= 8 {
        b.push(0x41);
    }
    b.push(0xB8 + (n & 7));
    b.extend(1u32.to_le_bytes());
    match len.checked_sub(b.len())? {
        0 => {}
        1 => b.push(0x90),
        2 => b.extend([0x66, 0x90]),
        3 => b.extend([0x0F, 0x1F, 0x00]),
        _ => return None,
    }
    Some(b)
}

/// A `nop` of the `cmov`'s length (3 or 4 bytes).
fn nop_cmov(ix: &Index<'_>, cmov: &Step) -> Found<CodePatch> {
    match cmov.len {
        3 => CodePatch::at(ix, cmov.at, &[0x0F, 0x1F, 0x00]),
        4 => CodePatch::at(ix, cmov.at, &[0x0F, 0x1F, 0x40, 0x00]),
        len => Err(format!("the cmov at {:#x} is {len} bytes", cmov.at)),
    }
}

/// Both patches for the byte at `expanded`, read at the two `reads`.
fn patches(
    ix: &Index<'_>,
    steps: &[Step],
    reads: &[(usize, isize)],
    expanded: isize,
) -> Found<[CodePatch; 2]> {
    let [first, second] = reads
        .iter()
        .filter(|&&(_, offset)| offset == expanded)
        .map(|&(at, _)| at)
        .collect::<Vec<_>>()[..]
    else {
        return Err("profile roles expanded byte is not read twice".into());
    };
    let read_at = steps[second].at;
    let guard = steps[second.saturating_sub(NEAR)..second]
        .iter()
        .rfind(|step| matches!(step.op, Op::Branch(target) if target > read_at))
        .ok_or_else(|| format!("no branch skips the roles button before {read_at:#x}"))?;
    Ok([collapsed_off(ix, steps, first)?, always_skip(ix, guard)?])
}

/// The offset of the byte `step` reads off a non-stack base, `base` past the
/// first argument where that is known, or on arm64 the offset the step before
/// moved into the index register.
fn byte_read(
    ix: &Index<'_>,
    steps: &[Step],
    at: usize,
    step: &Step,
    base: Option<isize>,
) -> Option<isize> {
    match (ix.isa, step.op, step.native) {
        (
            _,
            Op::Load {
                offset, size: 1, ..
            },
            _,
        ) if base.is_some_and(|base| base + offset > 0) => base.map(|base| base + offset),
        (
            _,
            Op::Load {
                base,
                offset,
                size: 1,
                ..
            },
            _,
        ) if base != ix.isa.sp() && offset > 0 => Some(offset),
        (_, _, Native::Arm64(Insn::LoadReg { rm, size: 1, .. })) => {
            match last_write(steps, at, rm)?.op {
                Op::Imm { value, .. } => isize::try_from(value).ok(),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Patches the `xor r8, 1` after the first read at `read` to `xor r8, 0`, the
/// `mov w, #1` that arm64's `bic` after it takes to `mov w, #0`, or arm64's
/// `eor w, w, #1` to `mov w, w`.
fn collapsed_off(ix: &Index<'_>, steps: &[Step], read: usize) -> Found<CodePatch> {
    let mut after = read + 1..steps.len().min(read + 1 + NEAR);
    let at = if ix.isa == Isa::Aarch64 {
        after.find(|&at| {
            matches!(steps[at].native, Native::Arm64(Insn::Bic { .. }))
                || flips_one(steps[at].native).is_some()
        })
    } else {
        after.next()
    }
    .ok_or_else(|| format!("no flip follows the expanded read at {:#x}", steps[read].at))?;
    let flip = &steps[at];
    match flip.native {
        Native::X86(Mnemonic::Xor) => {
            let last = flip.at + usize::from(flip.len) - 1;
            if ix.image.read(last, 1) != Some(&[1][..]) {
                return Err(format!(
                    "the collapsed flip at {:#x} is no xor with 1",
                    flip.at
                ));
            }
            CodePatch::at(ix, last, &[0])
        }
        Native::Arm64(insn) if flips_one(Native::Arm64(insn)).is_some() => {
            let Some((rd, rn)) = flips_one(Native::Arm64(insn)) else {
                return Err("the collapsed flip changed while it was read".to_owned());
            };
            let orr = 0x2A00_03E0 | u32::from(rn) << 16 | u32::from(rd);
            CodePatch::at(ix, flip.at, &orr.to_le_bytes())
        }
        Native::Arm64(Insn::Bic { rn: one, .. }) => {
            let mov = last_write(steps, at, one)
                .filter(|step| {
                    matches!(
                        (step.native, step.op),
                        (Native::Arm64(Insn::MovZ { .. }), Op::Imm { value: 1, .. })
                    )
                })
                .ok_or_else(|| format!("the bic at {:#x} takes no 1", flip.at))?;
            let word = ix
                .image
                .read(mov.at, 4)
                .and_then(|bytes| bytes.try_into().ok())
                .map(u32::from_le_bytes)
                .ok_or_else(|| format!("{:#x} is unmapped", mov.at))?;
            CodePatch::at(ix, mov.at, &(word & !(0xFFFF << 5)).to_le_bytes())
        }
        _ => Err(format!(
            "the collapsed flip at {:#x} is no xor or bic",
            flip.at
        )),
    }
}

/// `(rd, rn)` of an arm64 `eor wd, wn, #1`.
const fn flips_one(native: Native) -> Option<(Reg, Reg)> {
    match native {
        Native::Arm64(Insn::Other(word)) if word & 0xFFFF_FC00 == 0x5200_0000 => {
            Some(((word & 0x1F) as Reg, (word >> 5 & 0x1F) as Reg))
        }
        _ => None,
    }
}

/// What [`arg_bases`] knows before a step: each register as an offset past
/// the builder's first argument or as an immediate, and the frame slots
/// holding such offsets.
#[derive(Clone, Default)]
struct Known {
    offsets: [Option<isize>; 32],
    imms: [Option<u64>; 32],
    slots: HashMap<(Reg, isize), isize>,
}

impl Known {
    /// Keeps what `other`, reaching the same step on another path, agrees on.
    fn meet(&mut self, other: &Self) {
        for (mine, theirs) in self.offsets.iter_mut().zip(other.offsets) {
            *mine = mine.filter(|&at| Some(at) == theirs);
        }
        for (mine, theirs) in self.imms.iter_mut().zip(other.imms) {
            *mine = mine.filter(|&value| Some(value) == theirs);
        }
        self.slots
            .retain(|slot, at| other.slots.get(slot) == Some(at));
    }

    fn forget(&mut self, reg: Reg) {
        self.offsets[usize::from(reg)] = None;
        self.imms[usize::from(reg)] = None;
        self.slots.retain(|&(base, _), _| base != reg);
    }
}

/// Each step's base register as an offset past the builder's first argument,
/// where known. arm64 adds a large offset to it in a register, spills the sum
/// to the frame and reloads it before each read, and steps through it with
/// pre-indexed loads. Code after a return starts from what its branches knew,
/// since an early return restores the frame base.
fn arg_bases(ix: &Index<'_>, steps: &[Step]) -> Vec<Option<isize>> {
    let mut known = Known::default();
    if let Some(arg) = ix.isa.arg(0) {
        known.offsets[usize::from(arg)] = Some(0);
    }
    let mut incoming = HashMap::<usize, Known>::new();
    let mut ended = false;
    let mut bases = Vec::with_capacity(steps.len());
    for (index, step) in steps.iter().enumerate() {
        if let Some(joined) = incoming.remove(&step.at) {
            if ended {
                known = joined;
            } else {
                known.meet(&joined);
            }
        }
        ended = false;
        bases.push(match step.op {
            Op::Load { base, .. } => known.offsets[usize::from(base)],
            _ => None,
        });

        let before = known.clone();
        let offset_of = |reg: Reg| before.offsets[usize::from(reg)];
        for reg in 0..32_u8 {
            let call = matches!(step.op, Op::Call(_)) && !flow::probes_stack(ix.isa, steps, index);
            if step.writes & 1 << reg != 0 || call && ix.isa.caller_saved() & 1 << reg != 0 {
                known.forget(reg);
            }
        }
        match (step.op, step.native) {
            (_, Native::Arm64(Insn::Other(word))) if word & 0xFFE0_FC00 == 0x8B00_0000 => {
                let [rd, rn, rm] = [0, 5, 16].map(|shift| (word >> shift & 0x1F) as Reg);
                let sum = |base: Reg, by: Reg| {
                    Some(offset_of(base)? + isize::try_from(before.imms[usize::from(by)]?).ok()?)
                };
                known.offsets[usize::from(rd)] = sum(rn, rm).or_else(|| sum(rm, rn));
            }
            (Op::Imm { reg, value }, _) => known.imms[usize::from(reg)] = Some(value),
            (Op::Move { dst, src }, _) => {
                known.offsets[usize::from(dst)] = offset_of(src);
                known.imms[usize::from(dst)] = before.imms[usize::from(src)];
            }
            (Op::Offset { reg, base, offset }, _) => {
                known.offsets[usize::from(reg)] = offset_of(base).map(|at| at + offset);
            }
            (
                Op::Store {
                    value: Value::Reg(value),
                    base,
                    offset,
                    size: 8,
                },
                _,
            ) => {
                match offset_of(value) {
                    Some(at) => known.slots.insert((base, offset), at),
                    None => known.slots.remove(&(base, offset)),
                };
            }
            (
                Op::Load {
                    reg,
                    base,
                    offset,
                    size: 8,
                },
                _,
            ) => known.offsets[usize::from(reg)] = before.slots.get(&(base, offset)).copied(),
            (Op::Branch(target) | Op::Jump(target), _) => {
                incoming
                    .entry(target)
                    .and_modify(|joined| joined.meet(&before))
                    .or_insert_with(|| before.clone());
                ended = matches!(step.op, Op::Jump(_));
            }
            (Op::Ret, _) => ended = true,
            _ => {}
        }
        if let Native::Arm64(Insn::Writeback { rn, imm, .. }) = step.native {
            known.offsets[usize::from(rn)] = offset_of(rn).map(|at| at + imm);
        }
    }
    bases
}

/// The last of the [`NEAR`] steps before `at` that writes `reg`.
fn last_write(steps: &[Step], at: usize, reg: u8) -> Option<&Step> {
    steps[at.saturating_sub(NEAR)..at]
        .iter()
        .rfind(|step| step.writes & 1 << reg != 0)
}

/// Turns the `je` or `b.eq` that skips the button when every role fits into a
/// jump.
fn always_skip(ix: &Index<'_>, guard: &Step) -> Found<CodePatch> {
    let site = guard.at;
    if let Native::Arm64(insn) = guard.native {
        return match insn {
            Insn::BCond { cond: 0, target } => {
                CodePatch::at(ix, site, &arm64_b(site, target)?.to_le_bytes())
            }
            _ => Err(format!("the roles button branch at {site:#x} is no b.eq")),
        };
    }
    // A `je rel32` patch writes two bytes, so they must share an aligned word
    // for a thread to run the old or the new jump whole.
    match ix.image.read(site, 2) {
        Some([0x74, _]) => CodePatch::at(ix, site, &[0xEB]),
        Some([0x0F, 0x84]) if site % 8 != 7 => CodePatch::at(ix, site, &[0x90, 0xE9]),
        _ => Err(format!(
            "the roles button branch at {site:#x} is no patchable je"
        )),
    }
}

#[cfg(test)]
mod member_tests {
    use super::{RolesMember, member_read};
    use crate::{
        Found,
        image::Format,
        index::{Isa, op, test_image},
    };

    /// `mov rdi, rdx`: the view, kept across calls.
    const VIEW: &[u8] = &[0x48, 0x89, 0xD7];
    /// `cmp dword ptr [rdi], 1; jne +4; mov rsi, [rdi + 8]`: the server, when there is one.
    const SERVER: &[u8] = &[0x83, 0x3F, 0x01, 0x75, 0x04, 0x48, 0x8B, 0x77, 0x08];
    const CALL: &[u8] = &[0xE8, 0, 1, 0, 0];
    /// `mov r8, [rdi + 0x2660]`, the user.
    const USER: &[u8] = &[0x4C, 0x8B, 0x87, 0x60, 0x26, 0, 0];
    /// `mov r8, [rdi + 0x800]`, another word.
    const OTHER: &[u8] = &[0x4C, 0x8B, 0x87, 0x00, 0x08, 0, 0];
    /// `mov rdx, rsi`: the server as the second argument.
    const PASS: &[u8] = &[0x48, 0x89, 0xF2];

    fn read(code: &[&[u8]]) -> Found<RolesMember> {
        let isa = Isa::X86_64 { win64: true };
        let bytes = code.concat();
        let end = test_image::BASE + bytes.len();
        let image = test_image::image(Format::Pe, bytes);
        member_read(isa, &op::decode(&image, isa, test_image::BASE, end))
    }

    #[test]
    fn the_member_is_the_server_and_user_the_builder_passes_together() {
        // As on Stable 2.0.101989: a call between, then the pair, then the clicks' own read.
        assert_eq!(
            read(&[VIEW, SERVER, CALL, USER, PASS, CALL, USER]),
            Ok(RolesMember {
                guild: 0,
                user: 0x2660
            })
        );
    }

    #[test]
    fn a_builder_that_does_not_name_one_member_gives_none() {
        // The user is not read again for the clicks.
        assert!(read(&[VIEW, SERVER, CALL, USER, PASS, CALL]).is_err());
        // No server tested, or one lost over a call the register does not live through.
        assert!(read(&[VIEW, USER, PASS, CALL, USER]).is_err());
        assert!(read(&[VIEW, SERVER, PASS, USER, CALL, CALL, USER]).is_ok());
        assert!(read(&[VIEW, SERVER, USER, CALL, PASS, CALL, USER]).is_err());
        // Two words passed as the user.
        let both = [
            VIEW, SERVER, USER, PASS, CALL, OTHER, PASS, CALL, USER, OTHER,
        ];
        assert!(read(&both).is_err());
    }
}

#[cfg(test)]
mod movzx_tests {
    use super::movzx_on;
    use iced_x86::Register;

    #[test]
    fn a_zero_extended_read_becomes_a_move_of_one_of_its_own_length() {
        // Linux 2.0.101321: `movzx r8d, byte [rcx + 0x26cf]`, 8 bytes.
        assert_eq!(
            movzx_on(Register::R8D, 8),
            Some(vec![0x41, 0xB8, 1, 0, 0, 0, 0x66, 0x90])
        );
        assert_eq!(
            movzx_on(Register::EAX, 7),
            Some(vec![0xB8, 1, 0, 0, 0, 0x66, 0x90])
        );
        // Too short for the move, too long for one patch, or not a 32-bit register.
        assert_eq!(movzx_on(Register::R8D, 4), None);
        assert_eq!(movzx_on(Register::R8D, 10), None);
        assert_eq!(movzx_on(Register::R8, 8), None);
    }
}
