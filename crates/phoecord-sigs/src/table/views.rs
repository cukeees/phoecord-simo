//! The struct layouts the view wraps read (`hooks::view_layout`, `hooks::image_zoom`), decoded
//! from the code that reads them (see [`super`]).
//!
//! On 0.1.0.2498 each decoded value equals the hand-written one (`LAYOUT_2498` of both modules).
//! Two are not decoded: `ProfileView`'s user id is read nowhere near its render (the render and the
//! functions two calls down never name `+0x10a0` on 0.1.0.2498, the offset found live), and the
//! member row's fields belong to `MemberRowView`, which the render copies whole; Discord 2.0.x has
//! no `MemberRowView` at all.

use iced_x86::{Decoder, DecoderOptions, Mnemonic, Register};

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op, Step, flow},
    locate, one,
};

/// `TypingIndicator`'s type name, whose render reads the leading fields.
const TYPING: &[u8] = b"discord_desktop_chat::chat::typing::TypingIndicator";
/// `MemberRowView`'s type name (0.1.0.2208 to 0.1.0.2498).
const MEMBER_ROW: &[u8] = b"discord_desktop_channel_members::member_row_view::MemberRowView";
/// Where 0.1.0.2208 keeps `TypingIndicator`'s server tag, which the render compares with 2 (no
/// typers at all) first (`hooks::typing::GUILD`).
const TYPING_GUILD: usize = 0x18;
/// The media viewer's animation ids, each loaded right before the field it animates is read.
const ZOOM_ID: &[u8] = b"mv-zoom";
const PAN_ID: &[u8] = b"mv-ox";
/// The media viewer's type name.
const VIEWER: &[u8] = b"discord_desktop_media_viewer::view::Viewer";
/// The anchored tooltip's type name: its code reads the window's mouse position.
const TOOLTIP: &[u8] = b"mana_gpui::components::anchored_tooltip::AutoShow";
/// A `Window` field: every other 8-byte vector load those functions make is below this.
const WINDOW_FIELD_MIN: u64 = 0x1000;

/// What `hooks::view_layout::ViewLayout` holds, each decoded on its own.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewLayoutFound {
    pub profile_user: Found<usize>,
    pub member_user: Found<usize>,
    pub member_element: Found<usize>,
    pub typing_shift: Found<usize>,
    /// The member the profile's roles section draws, in `ProfileView`
    /// ([`locate::profile_roles::roles_member`]).
    pub roles_member: Found<locate::profile_roles::RolesMember>,
}

/// What `hooks::image_zoom::ViewerLayout` holds that code tells (whether a written zoom is taken
/// is a live fact, not decoded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ViewerLayoutFound {
    /// `Viewer`'s zoom (`f32`).
    pub zoom: usize,
    /// Where the pan (two `f32`, x then y) is kept.
    pub pan: Pan,
    /// The mouse in `Window` (two `f32`).
    pub window_mouse: usize,
}

/// Where the media viewer keeps its pan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Pan {
    /// In `Viewer` itself, at this offset (0.1.0.2498 to Stable 2.0.101321).
    Field(usize),
    /// In an entity of its own (Canary 2.0.101584): `Viewer` holds the entity's id at `id` (the
    /// version, then the slot index, as `EntityMap::get` takes them), the entity's state is the
    /// type whose `TypeId` is `type_id`, and the pan sits at `offset` in that state.
    Entity {
        id: usize,
        type_id: [u8; 16],
        offset: usize,
    },
}

/// The view wraps' layout; never `Err` itself, each field says why it missed.
pub fn view_layout(ix: &Index<'_>) -> Found<ViewLayoutFound> {
    let member = if ix.text(MEMBER_ROW).is_empty() {
        "MemberRowView is not in this build (2.0.x: dom_list rows, drawn on through `member nodes`)"
    } else {
        "not decoded: MemberRowView's render copies the view whole"
    };
    Ok(ViewLayoutFound {
        profile_user: Err("not decoded: ProfileView's user id is read outside its render".into()),
        member_user: Err(member.to_owned()),
        member_element: Err(member.to_owned()),
        typing_shift: typing_shift(ix),
        roles_member: locate::profile_roles::roles_member(ix),
    })
}

/// How far `TypingIndicator`'s leading fields sit from 0.1.0.2208's: the render's first 8-byte
/// read of its view that it compares with 2 is the server tag.
fn typing_shift(ix: &Index<'_>) -> Found<usize> {
    const HEAD: usize = 40;
    let gpui = locate::gpui::gpui(ix)?;
    let render = locate::views::view_render(ix, TYPING, gpui.div_into_any)?;
    let view = ix.isa.arg(1).ok_or("no second argument register")?;
    match server_tag(ix, render, view, HEAD) {
        Ok(found) => Ok(found),
        // Canary 2.0.101329 moved the body into a callee the render hands its view to, still in
        // the second argument.
        Err(callee) => {
            let callee = callee.ok_or("TypingIndicator's render compares no view word with 2")?;
            server_tag(ix, callee, view, HEAD).map_err(|_| {
                "TypingIndicator's render and its body compare no view word with 2".to_owned()
            })
        }
    }
    .and_then(|offset| {
        offset
            .checked_sub(TYPING_GUILD)
            .ok_or_else(|| format!("TypingIndicator's server tag at {offset:#x}"))
    })
}

/// The offset of the first 8-byte word of the view (in `view` at `func`'s entry) that `func`
/// compares with 2 within `head` steps, or the first function it calls with the view still in
/// `view`.
fn server_tag(
    ix: &Index<'_>,
    func: usize,
    view: crate::index::Reg,
    head: usize,
) -> Result<usize, Option<usize>> {
    let steps = ix.func(func).map_err(|_| None)?.steps();
    let steps = &steps[..steps.len().min(head)];
    let mut holds: u32 = 1 << view;
    let mut passes = None;
    for (at, step) in steps.iter().enumerate() {
        if let Op::Call(callee) = step.op
            && passes.is_none()
            && holds & 1 << view != 0
        {
            passes = Some(callee);
        }
        if let Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } = step.op
            && holds & 1 << base != 0
            && steps[at + 1..]
                .iter()
                .take(2)
                .any(|next| next.op == Op::Cmp { reg, value: 2 })
        {
            return usize::try_from(offset).map_err(|_| None);
        }
        let moved = match step.op {
            Op::Move { dst, src } if holds & 1 << src != 0 => Some(dst),
            _ => None,
        };
        holds &= !step.writes;
        if let Some(dst) = moved {
            holds |= 1 << dst;
        }
    }
    Err(passes)
}

/// The media viewer's zoom and pan and the window's mouse.
pub fn viewer_layout(ix: &Index<'_>) -> Found<ViewerLayoutFound> {
    let render = one("media viewer zoom id loader", &loaders(ix, ZOOM_ID))?;
    let render = ix.func(render)?;
    let (zoom, pan) = match field_after(ix, &render, ZOOM_ID) {
        Ok(zoom) => {
            let pan = match field_after(ix, &render, PAN_ID) {
                Ok(offset) => Pan::Field(offset),
                // Canary 2.0.101584 animates the pan two calls down, from an entity of its own.
                Err(field) => {
                    pan_entity(ix, &render).map_err(|entity| format!("{field}; {entity}"))?
                }
            };
            (zoom, pan)
        }
        // Canary 2.0.101722 animates the zoom down there too.
        Err(field) => stage(ix).map_err(|stage| format!("{field}; {stage}"))?,
    };
    let window_mouse = window_mouse(ix)?;
    Ok(ViewerLayoutFound {
        zoom,
        pan,
        window_mouse,
    })
}

/// The functions that load `id`.
fn loaders(ix: &Index<'_>, id: &[u8]) -> Vec<usize> {
    dedup(
        ix.text(id)
            .into_iter()
            .flat_map(|hit| {
                ix.loaders(hit..hit + 1)
                    .iter()
                    .map(|f| f.start)
                    .collect::<Vec<_>>()
            })
            .collect(),
    )
}

/// The zoom and pan where one function animates both (Windows Canary 2.0.101722 to 2.0.101917):
/// `fn(out, state, zoom, x, y, ..)`, with the zoom in the third argument's float register and the
/// pan's `x` in the fourth's, which hands each on to its own animation. The viewer's render calls it
/// with the zoom read from the viewer and the pan from its entity, as [`pan_entity`] describes.
fn stage(ix: &Index<'_>) -> Found<(usize, Pan)> {
    if !matches!(ix.isa, crate::index::Isa::X86_64 { win64: true }) {
        return Err("the function animating zoom and pan is read on Windows only".to_owned());
    }
    let zooms = animators(ix, ZOOM_ID, 2);
    let pans = animators(ix, PAN_ID, 2);
    let both = zooms
        .iter()
        .copied()
        .filter(|start| pans.contains(start))
        .collect::<Vec<_>>();
    let stage = ix.func(one("the function animating zoom and pan", &both)?)?;
    let taken = |animators: &[usize]| float_handed(ix, &stage, animators);
    let floats = (taken(&zooms), taken(&pans));
    if floats != (Some(Register::XMM2), Some(Register::XMM3)) {
        return Err(format!("the zoom and pan are animated from {floats:?}"));
    }
    // Another view animates its picture with the same function, so the render is told by its type.
    let gpui = locate::gpui::gpui(ix)?;
    let render = ix.func(locate::views::view_render(ix, VIEWER, gpui.div_into_any)?)?;
    let window = before_call(&render, &[stage.start])?;
    let (viewer, zoom) =
        float_read(ix, &window, Register::XMM2).ok_or("no zoom read into the animation")?;
    let (state, x) =
        float_read(ix, &window, Register::XMM3).ok_or("no pan read into the animation")?;
    let reads_y = window.iter().any(|step| {
        x86(ix, step).is_some_and(|insn| {
            matches!(insn.mnemonic(), Mnemonic::Movss | Mnemonic::Movd)
                && insn.op0_register().is_xmm()
                && insn.memory_base() == state
                && insn.memory_displacement64() == x + 4
        })
    });
    if !reads_y {
        return Err(format!("the pan reads {state:?}+{x:#x} alone"));
    }
    let (owner, pan) = entity_pan(ix, &window, state, x)?;
    if gpr(viewer) != Some(owner) {
        return Err(format!(
            "the zoom is read from {viewer:?}, the pan's entity from register {owner}"
        ));
    }
    Ok((usize::try_from(zoom).map_err(|_| "the zoom's offset")?, pan))
}

/// Which of `func`'s own float arguments it hands to the first of `callees` it calls as that one's
/// third argument, followed through register moves.
fn float_handed(ix: &Index<'_>, func: &Func<'_>, callees: &[usize]) -> Option<Register> {
    let mut holds = std::collections::HashMap::from([
        (Register::XMM2, Register::XMM2),
        (Register::XMM3, Register::XMM3),
    ]);
    for step in func.steps() {
        if let Op::Call(callee) = step.op {
            if callees.contains(&callee) {
                return holds.get(&Register::XMM2).copied();
            }
            // Only `xmm6` and up live through a call.
            holds.retain(|&reg, _| reg as u32 >= Register::XMM6 as u32);
            continue;
        }
        let Some(insn) = x86(ix, &step) else {
            continue;
        };
        if !insn.op0_register().is_xmm() {
            continue;
        }
        let source = (insn.mnemonic() == Mnemonic::Movaps && insn.op1_register().is_xmm())
            .then(|| holds.get(&insn.op1_register()).copied())
            .flatten();
        match source {
            Some(arg) => holds.insert(insn.op0_register(), arg),
            None => holds.remove(&insn.op0_register()),
        };
    }
    None
}

/// The steps of `render` leading to its first call of one of `callees`.
fn before_call(render: &Func<'_>, callees: &[usize]) -> Found<Vec<crate::index::Step>> {
    const BACK: usize = 40;
    let steps = render.steps();
    let call = steps
        .iter()
        .position(|step| matches!(step.op, Op::Call(c) if callees.contains(&c)))
        .ok_or("the viewer render calls nothing that animates mv-ox")?;
    Ok(steps[call.saturating_sub(BACK)..call].to_vec())
}

/// The base and displacement of the last `movss` from memory into `xmm` in `window`.
fn float_read(
    ix: &Index<'_>,
    window: &[crate::index::Step],
    xmm: Register,
) -> Option<(Register, u64)> {
    window.iter().rev().find_map(|step| {
        let insn = x86(ix, step)?;
        (insn.mnemonic() == Mnemonic::Movss && insn.op0_register() == xmm)
            .then(|| (insn.memory_base(), insn.memory_displacement64()))
    })
}

fn dedup(mut v: Vec<usize>) -> Vec<usize> {
    v.sort_unstable();
    v.dedup();
    v
}

/// `(base, displacement)` of `step`'s memory operand, when `step` is an x86 `mnemonic` reading
/// memory through a general-purpose register other than the stack and frame pointers.
fn operand(ix: &Index<'_>, step: &crate::index::Step, mnemonics: &[Mnemonic]) -> Option<u64> {
    let Native::X86(mnemonic) = step.native else {
        return None;
    };
    if !mnemonics.contains(&mnemonic) {
        return None;
    }
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    let base = insn.memory_base();
    let vector = insn.op0_register().is_xmm();
    (vector
        && base.is_gpr64()
        && ![Register::RSP, Register::RBP, Register::RIP].contains(&base)
        && insn.memory_index() == Register::None)
        .then(|| insn.memory_displacement64())
}

/// The first `f32` the viewer render reads from a pointer right after it loads the animation id
/// `id` (`lea rdx, [id]`, a call, `movss xmm1, [viewer + field]`).
fn field_after(ix: &Index<'_>, render: &Func<'_>, id: &[u8]) -> Found<usize> {
    const REACH: usize = 12;
    let what = String::from_utf8_lossy(id);
    let hits = ix.text(id);
    let steps = render.steps();
    let load = steps
        .iter()
        .position(|step| matches!(step.op, Op::Addr { target, .. } if hits.contains(&target)))
        .ok_or_else(|| format!("the viewer render loads no {what}"))?;
    steps[load + 1..]
        .iter()
        .take(REACH)
        .find_map(|step| operand(ix, step, &[Mnemonic::Movss]))
        .and_then(|disp| usize::try_from(disp).ok())
        .ok_or_else(|| format!("no field read after {what}"))
}

/// The pan kept in an entity of its own (Canary 2.0.101584): the render looks the entity up by
/// the id in `Viewer` (`mov edx,[viewer+id]; mov r8d,[viewer+id+4]; call EntityMap::get`), checks
/// its type against a 16-byte `TypeId` (`pcmpeqb xmm0,[type id]`), reads the pan from it into the
/// second and third float arguments (`movss xmm1,[state+offset]; movss xmm2,[state+offset+4]`)
/// and calls the function that animates it under `mv-ox`, at most two calls above its loader.
fn pan_entity(ix: &Index<'_>, render: &Func<'_>) -> Found<Pan> {
    let window = before_call(render, &animators(ix, PAN_ID, 2))?;
    // The two floats, each the last load into its argument register before the call.
    let (Some((base, x)), Some((base_y, y))) = (
        float_read(ix, &window, Register::XMM1),
        float_read(ix, &window, Register::XMM2),
    ) else {
        return Err("no pan read into the animation's float arguments".into());
    };
    if base != base_y || y != x + 4 || !base.is_gpr64() {
        return Err(format!(
            "the pan reads {base:?}+{x:#x} and {base_y:?}+{y:#x}"
        ));
    }
    entity_pan(ix, &window, base, x).map(|(_, pan)| pan)
}

/// The entity whose state `base` points to at the end of `window`, with the pan at `x` in it, and
/// the register of the view that holds the entity's id.
fn entity_pan(
    ix: &Index<'_>,
    window: &[crate::index::Step],
    base: Register,
    x: u64,
) -> Found<(crate::index::Reg, Pan)> {
    // The entity lookup: the call whose result lands in the pan's base register.
    let base_reg = gpr(base).ok_or("the pan's base is no general-purpose register")?;
    let moved = window
        .iter()
        .rposition(|step| {
            step.op
                == Op::Move {
                    dst: base_reg,
                    src: 0,
                }
        })
        .ok_or("the pan's base is not the result of a call")?;
    let lookup = window[..moved]
        .iter()
        .rposition(|step| matches!(step.op, Op::Call(_)))
        .ok_or("no entity lookup before the pan")?;
    let id_reg = ix.isa.arg(1).ok_or("no second argument register")?;
    let (owner, id) = window[..lookup]
        .iter()
        .rev()
        .take(4)
        .find_map(|step| match step.op {
            Op::Load {
                reg,
                base,
                offset,
                size: 4,
            } if reg == id_reg => Some((base, usize::try_from(offset).ok()?)),
            _ => None,
        })
        .ok_or("the entity lookup takes no id from the viewer")?;
    // The type check between the lookup and the pan.
    let type_id = window[lookup..]
        .iter()
        .find_map(|step| {
            let insn = x86(ix, step)?;
            (insn.mnemonic() == Mnemonic::Pcmpeqb && insn.is_ip_rel_memory_operand())
                .then(|| insn.ip_rel_memory_address())
        })
        .and_then(|at| ix.image.read(usize::try_from(at).ok()?, 16))
        .and_then(|bytes| <[u8; 16]>::try_from(bytes).ok())
        .ok_or("no type check of the pan's entity")?;
    let offset = usize::try_from(x).map_err(|_| "the pan's offset")?;
    Ok((
        owner,
        Pan::Entity {
            id,
            type_id,
            offset,
        },
    ))
}

/// The functions that load `id`, and those up to `depth` calls above them.
fn animators(ix: &Index<'_>, id: &[u8], depth: usize) -> Vec<usize> {
    let mut found = loaders(ix, id);
    let mut layer = found.clone();
    for _ in 0..depth {
        let mut next = Vec::new();
        for &f in &layer {
            for site in ix.call_sites(f) {
                if let Some((start, _)) = ix.image.function_bounds(site)
                    && !found.contains(&start)
                {
                    next.push(start);
                }
            }
        }
        next = dedup(next);
        found.extend(&next);
        layer = next;
    }
    found
}

/// `step` decoded by iced, on an x86 build.
fn x86(ix: &Index<'_>, step: &crate::index::Step) -> Option<iced_x86::Instruction> {
    let Native::X86(_) = step.native else {
        return None;
    };
    let code = ix.image.read(step.at, usize::from(step.len))?;
    Some(Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode())
}

/// The index's number of a 64-bit general-purpose register.
fn gpr(reg: Register) -> Option<crate::index::Reg> {
    reg.is_gpr64()
        .then(|| crate::index::Reg::try_from(reg as u32 - Register::RAX as u32).ok())
        .flatten()
}

/// The one `Window` offset the anchored tooltip's functions read 8 bytes from into a vector
/// register: the mouse position, `x` then `y`.
fn window_mouse(ix: &Index<'_>) -> Found<usize> {
    let funcs = dedup(
        ix.text(TOOLTIP)
            .into_iter()
            .flat_map(|hit| {
                ix.loaders(hit..hit + 1)
                    .iter()
                    .map(|f| f.start)
                    .collect::<Vec<_>>()
            })
            .collect(),
    );
    let mut found = Vec::new();
    for start in funcs {
        let Ok(func) = ix.func(start) else {
            continue;
        };
        found.extend(
            func.steps()
                .iter()
                .filter_map(|step| operand(ix, step, &[Mnemonic::Movq, Mnemonic::Movsd]))
                .filter(|&disp| (WINDOW_FIELD_MIN..0x10_0000).contains(&disp))
                .filter_map(|disp| usize::try_from(disp).ok()),
        );
    }
    one("window mouse position", &dedup(found))
}

/// The voice user row's element id and the format of its trigger's id, both loaded by the builder
/// of a voice user's row under a voice channel.
const VOICE_ROW_ID: &[u8] = b"vu-row";
const VOICE_TRIGGER_ID: &[u8] = b"voice-user-trigger-";
/// Where `hooks::voice_user_card` reads the row's user id in the fifth argument's struct.
pub const VOICE_ROW_USER: usize = 0x48;

/// This area's table names with their RVAs (`rva` turns an address into one), or why each missed.
pub fn names(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Vec<(String, Found<usize>)> {
    // Both are entries the loader puts an inline hook on, so one that cannot be hooked misses.
    let hooked = |at: usize| locate::hookable(ix, at).map(|_| at);
    // The render without the wrapper says that the render returns the stack itself, so a wrapper
    // that is there but cannot be hooked takes the render with it.
    let panel = locate::user_panel::user_panels(ix).and_then(|p| {
        hooked(p.render)?;
        p.wrap.map(|wrap| hooked(wrap.wrapper)).transpose()?;
        Ok(p)
    });
    vec![
        ("voice_user_row".to_owned(), voice_user_row(ix).map(rva)),
        (
            "user_panel_render".to_owned(),
            panel.clone().map(|p| rva(p.render)),
        ),
        (
            "user_panel_wrap".to_owned(),
            panel.and_then(|p| match p.wrap {
                Some(wrap) => Ok(rva(wrap.wrapper)),
                None => Err(
                    "the render returns the stack itself: drawn on once the render is back"
                        .to_owned(),
                ),
            }),
        ),
    ]
}

/// The builder of a voice user's row (`voice_user_row`): the one function loading both `vu-row`
/// and `voice-user-trigger-{}-{}`, which reads the row's user id at [`VOICE_ROW_USER`] of its
/// fifth argument's struct first, as the hook does.
pub fn voice_user_row(ix: &Index<'_>) -> Found<usize> {
    let loaders = |needle: &[u8]| {
        dedup(
            ix.text(needle)
                .into_iter()
                .flat_map(|hit| {
                    ix.loaders(hit..hit + 1)
                        .iter()
                        .map(|f| f.start)
                        .collect::<Vec<_>>()
                })
                .collect(),
        )
    };
    let triggers = loaders(VOICE_TRIGGER_ID);
    let both = loaders(VOICE_ROW_ID)
        .into_iter()
        .filter(|start| triggers.contains(start))
        .collect::<Vec<_>>();
    let func = one("voice user row builder", &both)?;
    let user = fifth_arg_read(ix, func)?;
    if user != VOICE_ROW_USER {
        return Err(format!(
            "the voice user row reads its user at {user:#x} of the fifth argument, not {VOICE_ROW_USER:#x}"
        ));
    }
    Ok(func)
}

/// The offset of the first 8-byte read through the fifth argument (a stack argument, `[rsp + 0x28]`
/// at the entry), from a prologue of pushes, `sub rsp, n` and `lea rbp, [rsp + m]`.
///
/// The head reaches far enough for builds that spill the other arguments and load a later stack
/// argument first, leaving the fifth's load and its first read some 50 instructions in.
fn fifth_arg_read(ix: &Index<'_>, func: usize) -> Found<usize> {
    const HEAD: usize = 96;
    // System V passes the fifth argument in a register (`r8`; Linux 2.0.101989 copies it to `r12`).
    if let Some(arg) = ix.isa.arg(4) {
        return register_arg_read(ix.isa, &ix.func(func)?.head(HEAD), arg).ok_or_else(|| {
            "no read through the fifth argument's register in the voice user row's head".to_owned()
        });
    }
    let code = ix
        .image
        .read(func, 0x400)
        .ok_or("the voice user row is not readable")?;
    let head = Decoder::with_ip(64, code, func as u64, DecoderOptions::NONE)
        .into_iter()
        .take(HEAD)
        .collect::<Vec<_>>();
    let slot = super::voice::stack_slot(&head, super::voice::ARG5);
    let mut arg = None;
    for insn in head.iter().filter(|insn| insn.mnemonic() == Mnemonic::Mov) {
        if insn.memory_base() == Register::RBP
            && insn.op0_register().is_gpr64()
            && Some(insn.memory_displacement64() as i64) == slot
        {
            arg = Some(insn.op0_register());
        } else if arg.is_some_and(|reg| insn.memory_base() == reg) && insn.op0_register().is_gpr64()
        {
            return usize::try_from(insn.memory_displacement64())
                .map_err(|_| "a negative offset".to_owned());
        }
    }
    Err("no read through the fifth argument in the voice user row's head".to_owned())
}

/// The offset of the first 8-byte read in `steps` (a function's head) through a register holding
/// what `arg` held on entry, copies and spills followed.
fn register_arg_read(isa: Isa, steps: &[Step], arg: u8) -> Option<usize> {
    let mut read = None;
    flow::follow(isa, steps, arg, |step, holds| {
        if let Op::Load {
            base,
            offset,
            size: 8,
            ..
        } = step.op
            && read.is_none()
            && holds(base)
        {
            read = Some(offset);
        }
    });
    usize::try_from(read?).ok()
}

/// What PhoeCord's message header decorations need on a build whose headers are UI nodes
/// (Discord 2.0.x, the reference mod `headers`): the `call rel32`s adding the author's name to a header
/// row (`child_node(row, name) -> row`), the node functions that add text after it
/// ([`locate::header::node_text`]), and the name producers taking the name's colour
/// ([`locate::header::name_color`]). All RVAs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeaderNodes {
    /// The `call rel32`s of `child_node` adding the name to a header row, one per display mode.
    pub sites: Vec<usize>,
    /// `child_node(node, child) -> node`.
    pub child_node: usize,
    /// `node_new`, `text_color` and `push_text`; `None` where [`locate::header::node_text`]
    /// missed (only the name's colour is then changed).
    pub text: Option<HeaderText>,
    /// The producers whose fourth argument is the name's colour, an `Option<Hsla>` passed by
    /// pointer; empty where [`locate::header::name_color`] missed.
    pub name_color: Vec<usize>,
}

/// [`locate::header::NodeText`] as RVAs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HeaderText {
    /// `node_new() -> node`.
    pub node_new: usize,
    /// `text_color(node, rgba) -> node`.
    pub text_color: usize,
    /// `push_text(node, &SmolStr) -> node`.
    pub push_text: usize,
}

/// [`HeaderNodes`] where message headers are UI nodes; `rva` turns an address into an RVA.
/// 0.1.0.2498's headers are GPUI elements and miss here.
pub fn header_nodes(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<HeaderNodes> {
    let header = locate::header::message_header(ix)?;
    let text = locate::header::node_text(ix, &header)
        .ok()
        .map(|text| HeaderText {
            node_new: rva(text.new),
            text_color: rva(text.color),
            push_text: rva(text.push),
        });
    let name_color: Vec<usize> = locate::header::name_color(ix, &header)
        .map(|found| found.producers.into_iter().map(rva).collect())
        .unwrap_or_default();
    if text.is_none() && name_color.is_empty() {
        return Err(
            "neither the header's text functions nor its name colour were found".to_owned(),
        );
    }
    Ok(HeaderNodes {
        sites: header.sites.iter().map(|site| rva(site.site)).collect(),
        child_node: rva(header.child_node),
        text,
        name_color,
    })
}

/// What the member list's decorations need on a build whose rows are UI nodes (Discord 2.0.x):
/// the member name builder, the calls of it and the calls adding its node to the row
/// ([`locate::rows::member_row`]'s `MemberName::Builder`), and the node functions the message
/// header uses to add text ([`locate::header::node_text`]). All RVAs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MemberNodes {
    /// `builder(user_id, ..) -> node`, reading `stack_args` words from the stack.
    pub builder: usize,
    pub stack_args: usize,
    /// The `call rel32`s of the builder in the row renderers.
    pub sites: Vec<usize>,
    /// The `call rel32`s adding the built name to its row, `add(row, &parts) -> row`.
    pub adds: Vec<usize>,
    /// `child_node(node, child) -> node`.
    pub child_node: usize,
    /// `node_new() -> node`.
    pub node_new: usize,
    /// `text_color(node, rgba) -> node`.
    pub text_color: usize,
    /// `push_text(node, &SmolStr) -> node`.
    pub push_text: usize,
    /// The message header's node SVG leaf (`new` and `push` as RVAs): the client's bundled
    /// icons as nodes. `None` leaves the platform marks as text glyphs.
    pub svg: Option<locate::header::NodeSvg>,
}

/// [`MemberNodes`] where the member row builds its name with a node builder; `rva` turns an
/// address into an RVA. 0.1.0.2498's rows are GPUI views and miss here.
pub fn member_nodes(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<MemberNodes> {
    let row = locate::rows::member_row(ix)?;
    let locate::rows::MemberName::Builder {
        sites,
        stack_args,
        adds,
    } = row.name
    else {
        return Err("the member row adds its name as a GPUI element (no node builder)".to_owned());
    };
    let header = locate::header::message_header(ix)?;
    let text = locate::header::node_text(ix, &header)?;
    Ok(MemberNodes {
        builder: rva(row.func),
        stack_args,
        sites: sites.into_iter().map(rva).collect(),
        adds: adds.into_iter().map(rva).collect(),
        child_node: rva(header.child_node),
        node_new: rva(text.new),
        text_color: rva(text.color),
        push_text: rva(text.push),
        svg: header.svg.ok().map(|svg| locate::header::NodeSvg {
            new: rva(svg.new),
            push: rva(svg.push),
            ..svg
        }),
    })
}

/// The DM list's row on Discord 2.0.x as `hooks::dm_name` hooks it (Windows x86-64): the call
/// adding the box around the recipient's name to the row, `Div::child(sret, div, &name)`
/// ([`locate::rows::dm_row`], the reference mod DM member decoration), the island that hands the detour
/// the row's frame as a fourth argument, and where in that frame the recipient's
/// `Option<UserId>` lies (unset for a group DM). The site is an RVA.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DmName {
    pub site: usize,
    /// `mov r9, <frame register>`, run in front of the detour.
    pub island: Vec<u8>,
    /// The frame offset of the `Option`'s tag (0: none).
    pub some: usize,
    /// The frame offset of the user id.
    pub user: usize,
    /// Where a `Div` keeps its children on this build (`hooks::element::CHILDREN` must agree).
    pub children: usize,
}

/// [`DmName`] where the DM row hands its frame to an island (Win64): the row's `Div::child` call
/// takes three arguments, so the fourth register is free for the frame. Other builds miss.
pub fn dm_name(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Found<DmName> {
    if ix.isa != (crate::index::Isa::X86_64 { win64: true }) {
        return Err("the DM name hook is Windows x86-64 only".to_owned());
    }
    let row = locate::rows::dm_row(ix)?;
    let locate::rows::Recipient::Frame(frame) = row.recipient else {
        return Err("the DM row's recipient is not in its frame".to_owned());
    };
    let children = locate::gpui::gpui(ix)
        .and_then(|gpui| locate::gpui_layout::gpui_layouts(ix, &gpui))?
        .div
        .children;
    Ok(DmName {
        site: rva(row.site),
        island: frame.island(Register::R9),
        some: row.some,
        user: row.user,
        children,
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

    /// The fifth argument's first read in the System V function `code`.
    fn sysv_read(code: &[u8]) -> Option<usize> {
        let isa = Isa::X86_64 { win64: false };
        let img = image(Format::Elf, code.to_vec());
        let steps = op::decode(&img, isa, BASE, BASE + code.len());
        register_arg_read(isa, &steps, isa.arg(4)?)
    }

    #[test]
    fn a_system_v_voice_row_reads_its_user_through_a_copy_of_r8() {
        // mov r12, r8; call +0; mov r8, [rax + 0x30]; mov rcx, [r8 + 0x10]; mov rax, [r12 + 0x48]
        let row = [
            0x4d, 0x89, 0xc4, 0xe8, 0, 0, 0, 0, 0x4c, 0x8b, 0x40, 0x30, 0x49, 0x8b, 0x48, 0x10,
            0x49, 0x8b, 0x44, 0x24, 0x48,
        ];
        assert_eq!(sysv_read(&row), Some(0x48));
        // Without the copy the call loses the argument, and `r8` is another value by its read.
        assert_eq!(sysv_read(&row[3..16]), None);
    }
}
