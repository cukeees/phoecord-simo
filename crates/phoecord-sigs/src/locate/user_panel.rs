//! The user area's panel stack, where `phoenix.ui.addUserPanel` draws.
//!
//! `discord-desktop/src/ui/user_panel.rs` renders the stack that holds the
//! voice, activity and account panels above the channel list's foot, a div it
//! names `user-panels` (labelled "User status and settings"). The runtime marks
//! that render and catches the name through its `Div::id` detour, which puts
//! the plugin panels first among the stack's children. The stack's background
//! is a later child that would paint over them, so the runtime also takes the
//! render's last call, which wraps the finished stack into the element it
//! returns, and moves them to just before the account row there.
//!
//! Canary 2.0.101917 (Windows) returns the stack `Div` itself: the render's
//! last call is `Div::child`, straight into the return slot. There is nothing
//! to wrap, and the stack is reached in the slot once the render is back.

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Reg, Step, Value, flow},
};

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct UserPanel {
    /// The render, which takes five arguments and returns its element through
    /// the return slot.
    pub render: usize,
    /// The call that wraps the finished stack, or `None` when the render
    /// returns the stack `Div` as it is.
    pub wrap: Option<Wrap>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Wrap {
    /// The render's call that wraps the finished stack `Div` into the returned
    /// element, which x86 builds redirect.
    pub call: usize,
    /// What that call reaches, which arm64 builds hook and tell this call from
    /// the others by its return address.
    pub wrapper: usize,
}

/// The user panel render: the one function naming the `user-panels` stack
/// with one caller (the user panel view), so a shared helper is never taken,
/// and the wrap call below. Stable 2.0.101321 also sets the `user-panels` id
/// and label in two small builder helpers the render reaches, which make no
/// such call.
pub fn user_panels(ix: &Index<'_>) -> Found<UserPanel> {
    let loaders = ix.literal(b"user-panels");
    if loaders.is_empty() {
        return Err("user panel render matched 0 times".to_owned());
    }
    let mut found = Vec::new();
    let mut why = Vec::new();
    for render in loaders.iter() {
        match render_parts(ix, render) {
            Ok(panel) => found.push(panel),
            Err(err) => why.push(err),
        }
    }
    match found[..] {
        [panel] => Ok(panel),
        [] => Err(why.join("; ")),
        _ => Err(format!("user panel render matched {} times", found.len())),
    }
}

/// The render's wrap call and what it reaches, if `render` is the render.
fn render_parts(ix: &Index<'_>, render: &Func<'_>) -> Found<UserPanel> {
    let count = render.callers().iter().count();
    if count != 1 {
        return Err(format!(
            "user panel render {render:?} has {count} callers, not 1"
        ));
    }
    let steps = render.flat_steps();
    let last = last_call(ix.isa, &steps, DivFrom::Setup)
        .map(|found| (found, false))
        .or_else(|err| {
            last_call(ix.isa, &steps, DivFrom::Earlier)
                .map(|found| (found, true))
                .map_err(|_| err)
        });
    let ((call, target), returned) =
        last.map_err(|err| format!("user panel render {render:?}: {err}"))?;
    let wrapper = render
        .through_outlined(target)
        .ok_or_else(|| format!("the wrap call at {call:#x} reaches no function"))?;
    // Only a call known to leave a `Div` in the slot lets the runtime write there.
    if returned && !is_child(ix.isa, &ix.func(wrapper)?.steps()) {
        return Err(format!(
            "user panel render {render:?}: the last call at {call:#x} is not Div::child"
        ));
    }
    Ok(UserPanel {
        render: render.start,
        wrap: (!returned).then_some(Wrap { call, wrapper }),
    })
}

/// Where a `Div` keeps its children.
const CHILDREN: isize = 0x40;

/// Whether `steps` are `Div::child(self, element) -> Div`, which pushes onto
/// the children of the `Div` it was handed before anything else.
fn is_child(isa: Isa, steps: &[Step]) -> bool {
    let (Some(div), Some(first)) = (isa.slot_arg(0), isa.arg(0)) else {
        return false;
    };
    let Some(call) = steps.iter().position(|step| matches!(step.op, Op::Call(_))) else {
        return false;
    };
    let mut children = false;
    flow::follow(isa, &steps[..call], div, |step, holds| {
        if let Op::Offset { reg, base, offset } = step.op
            && reg == first
        {
            children = offset == CHILDREN && holds(base);
        } else if step.writes & 1 << first != 0 {
            children = false;
        }
    });
    children
}

/// Where the last call's `Div` argument gets its address.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DivFrom {
    /// Among the steps that set the call up.
    Setup,
    /// Earlier in the render, kept in a callee-saved register since: Windows
    /// Canary 2.0.101917.
    Earlier,
}

/// The frame pointer Windows builds address the render's locals from, where
/// ELF builds use the stack pointer.
const RBP: Reg = 5;
/// How many steps into the render the prologue saves the return slot. Newer
/// macOS builds save it 252 steps in, counting the stubs they outline.
const PROLOGUE: usize = 320;
/// A `call rel32` or `call [rip + slot]`, the calls `hook_call` redirects.
const CALL_LENS: [u8; 2] = [5, 6];
/// How many steps before the wrap call set up its arguments.
const SETUP: usize = 8;

/// The one call that takes the render's return slot (reloaded from where the
/// prologue saved it) and two of the render's locals, the stack `Div` and the
/// `Rc`, as its arguments, set up by the steps just before it.
fn last_call(isa: Isa, steps: &[Step], div: DivFrom) -> Result<(usize, usize), String> {
    let (Some(slot_reg), Some(div_reg), Some(rc_reg)) =
        (isa.slot(), isa.slot_arg(0), isa.slot_arg(1))
    else {
        return Err("no argument registers".to_owned());
    };
    // The prologue keeps the slot in the frame, on arm64 by way of a
    // callee-saved register. Windows arm64 frames over a page address their
    // locals from a copy of `sp` taken after `__chkstk`.
    let prologue = &steps[..steps.len().min(PROLOGUE)];
    let sp_copy = prologue.iter().find_map(|step| match step.op {
        Op::Move { dst, src } if src == isa.sp() && isa == Isa::Aarch64 => Some(dst),
        _ => None,
    });
    let mut saves = Vec::new();
    flow::follow(isa, prologue, slot_reg, |step, holds| {
        if let Op::Store {
            value: Value::Reg(reg),
            base,
            offset,
            size: 8,
        } = step.op
            && holds(reg)
            && (base == isa.sp()
                || Some(base) == sp_copy
                || isa == (Isa::X86_64 { win64: true }) && base == RBP)
        {
            saves.push((base, offset));
        }
    });
    let [(frame, slot)] = saves[..] else {
        return Err(format!("{} saves of the return slot, not 1", saves.len()));
    };
    // The steps setting up the call at `at`: those after the previous call.
    let setup = |at: usize| {
        let from = at.saturating_sub(SETUP);
        let after = steps[from..at]
            .iter()
            .rposition(|step| matches!(step.op, Op::Call(_)))
            .map_or(from, |call| from + call + 1);
        &steps[after..at]
    };
    // What last wrote `reg` among `steps`.
    let last_write = |steps: &[Step], reg: Reg| {
        steps
            .iter()
            .rposition(|step| step.writes & 1 << reg != 0)
            .map(|at| (at, steps[at].op))
    };
    // Whether `reg` holds the address of one of the frame's locals, which
    // arm64 forms in two adds past 4 KB.
    let local = |steps: &[Step], reg: Reg| {
        let mut steps = steps;
        loop {
            match last_write(steps, reg) {
                Some((_, Op::Offset { base, .. })) if base == frame => return true,
                Some((at, Op::Offset { base, .. })) if base == reg => steps = &steps[..at],
                _ => return false,
            }
        }
    };
    // Whether the setup leaves `reg` reloaded from the saved slot, directly or
    // through a callee-saved register reloaded earlier: Windows arm64, and
    // x86 Stable 2.0.101321 (`rsi`, some 300 instructions before the call).
    let reloads = |before: &[Step], setup: &[Step], reg: Reg| {
        let reload = |reg| Op::Load {
            reg,
            base: frame,
            offset: slot,
            size: 8,
        };
        match last_write(setup, reg).map(|(_, op)| op) {
            Some(op) if op == reload(reg) => true,
            Some(Op::Move { src, .. }) => {
                last_write(before, src).map(|(_, op)| op) == Some(reload(src))
            }
            _ => false,
        }
    };
    let div_local = |before: &[Step], setup: &[Step]| match div {
        DivFrom::Setup => local(setup, div_reg),
        DivFrom::Earlier => match last_write(setup, div_reg) {
            Some((_, Op::Move { src, .. })) => local(before, src),
            _ => false,
        },
    };
    let sites = steps
        .iter()
        .enumerate()
        .filter(|&(at, call)| {
            let setup = setup(at);
            matches!(call.op, Op::Call(_))
                && (isa == Isa::Aarch64 || CALL_LENS.contains(&call.len))
                && reloads(&steps[..at], setup, slot_reg)
                && div_local(&steps[..at], setup)
                && local(setup, rc_reg)
        })
        .filter_map(|(_, call)| match call.op {
            Op::Call(target) => Some((call.at, target)),
            _ => None,
        })
        .collect::<Vec<_>>();
    match sites[..] {
        [site] => Ok(site),
        _ => Err(format!("{} wrap calls, not 1", sites.len())),
    }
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

    const WIN64: Isa = Isa::X86_64 { win64: true };

    fn steps(code: &[u8]) -> Vec<Step> {
        // Room after the code, so a `call +0` ending it still lands in the image.
        let mut bytes = code.to_vec();
        bytes.resize(code.len() + 0x10, 0x90);
        let img = image(Format::Pe, bytes);
        op::decode(&img, WIN64, BASE, BASE + code.len())
    }

    /// A render as Canary 2.0.101917 ends it: the slot saved by the prologue, the `Div`'s
    /// address taken into `rsi` before another call, then the last call.
    fn render(div_from_rsi: &[u8]) -> Vec<u8> {
        let mut code = vec![0x48, 0x89, 0x8D, 0x80, 0, 0, 0]; // mov [rbp+80h], rcx
        code.extend(div_from_rsi);
        code.extend([0xE8, 0, 0, 0, 0]); // call, the one before
        code.extend([0x4C, 0x8D, 0x85, 0, 1, 0, 0]); // lea r8, [rbp+100h]
        code.extend([0x48, 0x8B, 0x8D, 0x80, 0, 0, 0]); // mov rcx, [rbp+80h]
        code.extend([0x48, 0x89, 0xF2]); // mov rdx, rsi
        code.extend([0xE8, 0, 0, 0, 0]);
        code
    }

    #[test]
    fn the_last_call_is_found_when_its_div_waits_in_a_saved_register() {
        let code = render(&[0x48, 0x8D, 0xB5, 0, 2, 0, 0]); // lea rsi, [rbp+200h]
        let steps = steps(&code);
        let last = BASE + code.len() - 5;
        assert!(last_call(WIN64, &steps, DivFrom::Setup).is_err());
        assert_eq!(
            last_call(WIN64, &steps, DivFrom::Earlier),
            Ok((last, BASE + code.len()))
        );
    }

    #[test]
    fn a_saved_register_holding_no_local_is_not_the_div() {
        let code = render(&[0x48, 0x89, 0xC6]); // mov rsi, rax
        assert!(last_call(WIN64, &steps(&code), DivFrom::Earlier).is_err());
    }

    #[test]
    fn only_a_push_onto_the_divs_own_children_is_div_child() {
        // mov [rbp-8], rdx; lea rcx, [rdx+40h]; mov rdx, r8; call
        let child = [
            0x48, 0x89, 0x55, 0xF8, 0x48, 0x8D, 0x4A, 0x40, 0x4C, 0x89, 0xC2, 0xE8, 0, 0, 0, 0,
        ];
        assert!(is_child(WIN64, &steps(&child)));
        let mut other_field = child;
        other_field[7] = 0x48;
        assert!(!is_child(WIN64, &steps(&other_field)));
        // The wrapper of the builds before: lea rcx, [rbp-28h]; call
        let wrapper = [0x48, 0x8D, 0x4D, 0xD8, 0xE8, 0, 0, 0, 0];
        assert!(!is_child(WIN64, &steps(&wrapper)));
    }
}
