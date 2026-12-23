//! The settings sidebar's names of `signatures/phoenix.toml` (PhoeCord's settings section, 2.3.24)
//! and the layout of a page row's click closure, found from the sidebar's render.
//!
//! The render builds one row per page in a loop: it clones the view's weak handle
//! (`settings_sidebar_clone_weak`), clones its context (`settings_sidebar_clone_context`) into a
//! closure on the stack, puts the weak handle and the page byte after it, and hands a pointer to
//! the closure to the page row builder (`settings_sidebar_row`), which copies the closure into a
//! box and stores the box and its vtable (`settings_sidebar_row_vtable`) at the row's click.
//! On 0.1.0.2498 each value equals the AOB table's.

use crate::{
    Found,
    index::{Func, Index, Op, Reg, Step, Value, flow::Val},
    locate::{self, regs_of, settings::SidebarRows},
};

/// The click closure of a page row (`hooks::settings_sidebar::CaptureLayout` in the loader).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Captures {
    /// The closure's size, which the row builder copies into its box.
    pub len: usize,
    /// Where the weak handle starts: the context's size.
    pub weak: usize,
    /// The page byte.
    pub page: usize,
    /// The context's counted pointers, the ones its clone increments.
    pub counted: Vec<usize>,
    /// Whether the render clones the context in its own loop body (2.0.101652), so that there is
    /// no `settings_sidebar_clone_context` to call: the loader then copies the context itself.
    #[serde(default)]
    pub inlined: bool,
    /// Whether `settings_sidebar_push` only grows the list's buffer (2.0.101652): the render then
    /// calls it on a full list alone, and copies the item and counts it in its own code.
    #[serde(default)]
    pub push_grows: bool,
}

/// The largest closure a page row builder copies.
const MAX_CLOSURE: usize = 0x100;
/// The largest page row builder.
const MAX_BUILDER: usize = 0x400;
/// The largest context clone.
const MAX_CLONE: usize = 0x100;
/// How many calls before the row builder's the clones are looked for.
const LOOP_CALLS: usize = 24;

/// What the render's page loop is made of.
struct PageLoop {
    row: usize,
    vtable: usize,
    closure_len: usize,
    /// The function that clones the context, or why there is none to call.
    clone_context: Found<usize>,
    /// What the clone writes, outlined or not ([`context_clone`], [`inlined_clone`]).
    context: Found<(usize, Vec<usize>)>,
    clone_weak: usize,
    weak: usize,
    page: usize,
    push_grows: bool,
}

/// `settings_sidebar_row`, `settings_sidebar_row_vtable`, `settings_sidebar_clone_context` and
/// `settings_sidebar_clone_weak`, with their RVAs (`rva` turns an address into one), or why each
/// missed. `settings_sidebar_list` is left out: 2.0.x inlines it into the render (see
/// [`list_inlined`]).
pub fn names(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Vec<(String, Found<usize>)> {
    let found = page_loop(ix);
    let pick = |f: fn(&PageLoop) -> usize| found.as_ref().map(f).map(rva).map_err(Clone::clone);
    vec![
        ("settings_sidebar_row".to_owned(), pick(|l| l.row)),
        ("settings_sidebar_row_vtable".to_owned(), pick(|l| l.vtable)),
        (
            "settings_sidebar_clone_context".to_owned(),
            found
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|l| l.clone_context.clone())
                .map(rva),
        ),
        (
            "settings_sidebar_clone_weak".to_owned(),
            pick(|l| l.clone_weak),
        ),
        ("settings_sidebar_list".to_owned(), list(ix).map(rva)),
    ]
}

/// The layout of a page row's click closure.
pub fn captures(ix: &Index<'_>) -> Found<Captures> {
    let found = page_loop(ix)?;
    let (size, counted) = found.context?;
    if size != found.weak {
        return Err(format!(
            "the context clone writes {size:#x} bytes, the weak handle is at +{:#x}",
            found.weak
        ));
    }
    if !(found.weak < found.page && found.page < found.closure_len) {
        return Err(format!(
            "page +{:#x} is not between the weak handle +{:#x} and the end {:#x}",
            found.page, found.weak, found.closure_len
        ));
    }
    Ok(Captures {
        len: found.closure_len,
        weak: found.weak,
        page: found.page,
        counted,
        inlined: found.clone_context.is_err(),
        push_grows: found.push_grows,
    })
}

fn rows(ix: &Index<'_>) -> Found<SidebarRows> {
    let section = locate::settings::settings_section(ix)?;
    locate::settings::settings_sidebar_rows(ix, section.page_offset)
}

/// `settings_sidebar_list`: the function the render hands its finished list to. 0.1.0.2498 calls
/// a small wrapper that makes the list's `dyn` call; 2.0.x inlines that wrapper, so there is no
/// function to hook ([`list_inlined`] tells which).
fn list(ix: &Index<'_>) -> Found<usize> {
    let rows = rows(ix)?;
    let render = ix.func(rows.sidebar)?;
    let calls = render.calls_at();
    let last_push = calls
        .iter()
        .rposition(|&(_, callee)| callee == rows.push)
        .ok_or("the render pushes no row")?;
    // The one direct call after Log Out's push that takes the `dyn` and passes the list on
    // through a vtable call of its own.
    let wrappers = |min_slot: isize| {
        let mut found = calls[last_push + 1..]
            .iter()
            .map(|&(_, callee)| callee)
            .filter(|&callee| {
                ix.func(callee)
                    .is_ok_and(|func| func.size() <= 0x200 && dyn_call(ix, &func, min_slot))
            })
            .collect::<Vec<_>>();
        found.sort_unstable();
        found.dedup();
        found
    };
    let mut found = wrappers(METHOD_SLOT);
    if found.is_empty() {
        // Canary 2.0.102037's trait has fewer methods before it: `mov rax, [rax + 0xc8]`.
        found = wrappers(NEAR_METHOD_SLOT);
    }
    match found[..] {
        [] => Err(list_inlined(ix, &render, calls[last_push].0)),
        _ => crate::one("the settings sidebar list", &found),
    }
}

/// The least vtable offset of the list's method: `0x168` on 0.1.0.2498, `0x118` on Stable
/// 2.0.101989.
const METHOD_SLOT: isize = 0x100;
/// [`METHOD_SLOT`] where nothing reaches it: `0xc8` on Canary 2.0.102037.
const NEAR_METHOD_SLOT: isize = 0x80;

/// Whether `func` is the list's wrapper: its head reads the `Option<Rc<dyn _>>` it is handed in
/// its second argument (the pointer at `+0`, the vtable at `+0x10`), and it calls a method of
/// that vtable far into it (from `min_slot` on: `mov rax, [rax + 0x168]` on 0.1.0.2498) through a
/// register.
fn dyn_call(ix: &Index<'_>, func: &Func<'_>, min_slot: isize) -> bool {
    const HEAD: usize = 24;
    let Some(arg) = ix.isa.arg(1) else {
        return false;
    };
    let steps = func.steps();
    let head = &steps[..steps.len().min(HEAD)];
    let reads = |at: isize| {
        head.iter().any(|step| {
            matches!(step.op, Op::Load { base, offset, size: 8, .. } if base == arg && offset == at)
        })
    };
    let method = steps.iter().any(|step| {
        matches!(step.op, Op::Load { reg, base, offset, size: 8 } if reg == base && offset >= min_slot)
    });
    reads(0) && reads(0x10) && method && !indirect_calls(ix, &steps).is_empty()
}

/// The `call [mem]` and `call reg` among `steps`, Control Flow Guard's dispatch included, or
/// arm64's `blr`.
fn indirect_calls(ix: &Index<'_>, steps: &[Step]) -> Vec<usize> {
    if ix.isa == crate::index::Isa::Aarch64 {
        return steps
            .iter()
            .filter(|step| {
                matches!(
                    step.native,
                    crate::index::Native::Arm64(crate::arm64::Insn::Blr { .. })
                )
            })
            .map(|step| step.at)
            .collect();
    }
    steps
        .iter()
        .filter(|step| {
            ix.image
                .read(step.at, usize::from(step.len))
                .is_some_and(|code| {
                    let insn = iced_x86::Decoder::with_ip(64, code, step.at as u64, 0).decode();
                    insn.mnemonic() == iced_x86::Mnemonic::Call
                        && insn.op0_kind() != iced_x86::OpKind::NearBranch64
                })
        })
        .map(|step| step.at)
        .collect()
}

/// Where 2.0.x makes the list's `dyn` call in the render itself, which [`list`] misses: the
/// indirect call (Control Flow Guard's dispatch, the method in `rax`) whose fifth argument (the
/// first on the stack) is a copy of the item list the render pushed its rows into. Its
/// arguments are those 0.1.0.2498's wrapper passes the method: `(out, data, vtable, &_, &items,
/// window, cx)`. A hook there replaces the call (`call [rip + slot]`, 6 bytes). On Linux
/// (System V, 3.4.4) the fifth argument is `r8` and the call is `call reg` (Linux 2.0.101321:
/// `call r10` at 0xac961d0, the method loaded from the vtable at 0xac96160).
pub fn list_call(ix: &Index<'_>) -> Found<usize> {
    let rows = rows(ix)?;
    let render = ix.func(rows.sidebar)?;
    let steps = render.flat_steps();
    let regs = regs_of(ix, &steps);
    let first = ix.isa.arg(0).ok_or("no first argument register")?;
    let pushes = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.op == Op::Call(rows.push))
        .map(|(at, _)| at)
        .collect::<Vec<_>>();
    let &last = pushes.last().ok_or("the render pushes no row")?;
    let Val::Stack(items) = regs[last][usize::from(first)] else {
        return Err("the last push takes no frame address".to_owned());
    };
    let copies = xmm_copies(ix, &steps, &regs, last + 1, steps.len());
    let copied = |frame: isize| {
        copies
            .iter()
            .any(|&(into, from)| into == frame && from == items)
    };
    let sp = ix.isa.sp();
    // System V: the fifth argument's register (Win64 has four). arm64 passes the output in `x8`,
    // so the list is the fourth register argument, `x3` (macOS 2.0.101321: `blr x9` at
    // 0x10033cfcc, the list copied to `sp + 0x10c0`).
    let fifth = ix.isa.slot_arg(3);
    let sites = indirect_calls(ix, &steps[last + 1..])
        .into_iter()
        .filter(|&site| {
            let Some(at) = steps.iter().position(|step| step.at == site) else {
                return false;
            };
            let from = steps[..at]
                .iter()
                .rposition(|step| matches!(step.op, Op::Call(_)) || indirect_calls(ix, std::slice::from_ref(step)).len() == 1)
                .map_or(0, |call| call + 1);
            // In the register, copied since the last call (a later call finds the register's
            // old value, which no longer holds anything).
            let in_register = fifth.is_some_and(|r| match regs[at][usize::from(r)] {
                Val::Stack(frame) => xmm_copies(ix, &steps, &regs, from, at)
                    .iter()
                    .any(|&(into, source)| into == frame && source == items),
                _ => false,
            });
            in_register || (from..at).any(|store| {
                matches!(
                    steps[store].op,
                    Op::Store { value: Value::Reg(value), base, offset: 0x20, size: 8 }
                        if base == sp
                            && matches!(regs[store][usize::from(value)], Val::Stack(frame) if copied(frame))
                )
            })
        })
        .collect::<Vec<_>>();
    if sites.is_empty()
        && let Ok(wrapper) = list(ix)
    {
        return wrapper_call(ix, wrapper);
    }
    crate::one("the settings sidebar list call", &sites).map_err(|e| {
        let at: Vec<String> = sites.iter().map(|s| format!("{s:#x}")).collect();
        format!("{e} ({})", at.join(", "))
    })
}

/// The list's `dyn` call inside the list function ([`list`]), where the render calls that
/// function again instead of making the call itself (Stable 2.0.101989, `0x14025642d` in
/// `0x140256368`): the function hands the method the same arguments, the list's copy first on the
/// stack, so the call is the same hook site. Its one indirect call.
fn wrapper_call(ix: &Index<'_>, wrapper: usize) -> Found<usize> {
    let steps = ix.func(wrapper)?.steps();
    let sites = indirect_calls(ix, &steps);
    crate::one("the settings sidebar list function's dyn call", &sites)
}

/// Why `settings_sidebar_list` is missed: the render makes the list's `dyn` call itself.
fn list_inlined(ix: &Index<'_>, render: &Func<'_>, after: usize) -> String {
    let steps = render.steps();
    let tail = &steps[steps.partition_point(|step| step.at <= after)..];
    let indirect = indirect_calls(ix, tail)
        .into_iter()
        .map(|at| format!("{at:#x}"))
        .collect::<Vec<_>>();
    format!(
        "no list function: the render {:#x} makes the list's dyn call itself (indirect calls \
         after the last push at {after:#x}: {})",
        render.start,
        indirect.join(", ")
    )
}

fn page_loop(ix: &Index<'_>) -> Found<PageLoop> {
    let rows = rows(ix)?;
    let render = ix.func(rows.sidebar)?;
    let mut callees = render
        .calls()
        .into_iter()
        .filter(|&callee| callee != rows.row && callee != rows.push)
        .collect::<Vec<_>>();
    callees.sort_unstable();
    callees.dedup();
    let builders = callees
        .into_iter()
        .filter_map(|callee| {
            let func = ix.func(callee).ok()?;
            (func.size() <= MAX_BUILDER).then_some(())?;
            row_builder(ix, &func, rows.click_offset).map(|(vtable, len)| (callee, vtable, len))
        })
        .collect::<Vec<_>>();
    let (row, vtable, closure_len) = crate::one("the page row builder", &builders)?;
    let steps = render.flat_steps();
    let regs = regs_of(ix, &steps);
    let sites = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| step.op == Op::Call(row))
        .map(|(at, _)| at)
        .collect::<Vec<_>>();
    let site = crate::one("the page row builder call", &sites)?;
    let closure = closure_arg(ix, &steps, &regs, site)?;
    // The closure's slot is reused: the last call that fills it is the context's clone only when
    // it counts what it stores. 2.0.101652 clones the context in the loop body, and the call
    // found there makes an element; the loader must never be given that one to call.
    let outlined = clone_into(ix, &steps, &regs, site, closure)
        .ok_or_else(|| format!("no call clones the context into the closure at {closure:#x}"))
        .and_then(|(callee, at)| Ok((callee, at, context_clone(ix, callee)?)));
    let (clone_context, context_at, context) = match outlined {
        Ok((callee, at, context)) => (Ok(callee), at, Ok(context)),
        Err(why) => {
            let from = steps[..site]
                .iter()
                .rposition(|step| matches!(step.op, Op::Call(_)))
                .ok_or("no call before the page row builder's")?;
            let context = inlined_clone(&steps, &regs, from, site, closure)
                .map_err(|inlined| format!("{why}; not inlined either: {inlined}"));
            let why = match context {
                Ok(_) => "the render clones the context itself: no function to call".to_owned(),
                Err(ref why) => why.clone(),
            };
            (Err(why), from, context)
        }
    };
    let (weak, source) = weak_copy(ix, &steps, &regs, context_at, site, closure)
        .ok_or("no weak handle is copied into the closure")?;
    let clone_weak = clone_into(ix, &steps, &regs, context_at, source)
        .map(|(callee, _)| callee)
        .ok_or_else(|| format!("no call clones the weak handle into {source:#x}"))?;
    let page = page_store(&steps, &regs, context_at, site, closure)
        .ok_or("no page byte is stored into the closure")?;
    Ok(PageLoop {
        row,
        vtable,
        closure_len,
        clone_context,
        context,
        clone_weak,
        weak: usize::try_from(weak).map_err(|_| "negative weak offset")?,
        page: usize::try_from(page).map_err(|_| "negative page offset")?,
        push_grows: !counts_item(ix, rows.push)?,
    })
}

/// Whether the list's push at `push` writes the list's new length itself, the third word of the
/// `Vec` header in its first argument; a function that only grows the buffer leaves it. Read on
/// x86-64 only: no arm64 build was seen to inline the push.
fn counts_item(ix: &Index<'_>, push: usize) -> Found<bool> {
    if !matches!(ix.isa, crate::index::Isa::X86_64 { .. }) {
        return Ok(true);
    }
    let list = ix.isa.arg(0).ok_or("no first argument register")?;
    let mut counts = false;
    crate::index::flow::follow(ix.isa, &ix.func(push)?.steps(), list, |step, holds| {
        counts |= matches!(step.op, Op::Store { base, offset: 0x10, size: 8, .. } if holds(base));
    });
    Ok(counts)
}

/// `(vtable, closure size)` of a page row builder: it copies a closure of a constant size and
/// stores a vtable's address at `click_offset` of the row it returns.
fn row_builder(ix: &Index<'_>, func: &Func<'_>, click_offset: usize) -> Option<(usize, usize)> {
    let out = ix.isa.slot()?;
    let steps = func.flat_steps();
    let mut addrs = [None::<usize>; 32];
    let mut stored = Vec::new();
    crate::index::flow::follow(ix.isa, &steps, out, |step, holds| {
        // arm64 stores the vtable with its neighbour in one `stp`.
        let pair = match step.op {
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 8,
            } => Some(([Some(value), None], base, offset)),
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size: 8,
            } => Some(([Some(first), Some(second)], base, offset)),
            _ => None,
        };
        if let Op::Addr { reg, target } = step.op {
            addrs[usize::from(reg)] = Some(target);
        }
        if let Some((values, base, offset)) = pair
            && holds(base)
        {
            for (at, value) in values.into_iter().enumerate() {
                let here = offset + 8 * at as isize;
                if let Some(value) = value
                    && usize::try_from(here).ok() == Some(click_offset)
                    && let Some(target) = addrs[usize::from(value)]
                {
                    stored.push(target);
                }
            }
        }
        for reg in 0..32_u8 {
            if step.writes & 1 << reg != 0
                && !matches!(step.op, Op::Addr { reg: r, .. } if r == reg)
            {
                addrs[usize::from(reg)] = None;
            }
        }
    });
    let [vtable] = stored[..] else {
        return None;
    };
    if ix.func(vtable).is_ok() || ix.image.is_function(vtable) {
        return None;
    }
    let regs = regs_of(ix, &steps);
    let mut lens = locate::copies(ix, &steps, &regs)
        .into_iter()
        .map(|copy| copy.len)
        .filter(|&len| (0x20..=MAX_CLOSURE).contains(&len))
        .collect::<Vec<_>>();
    // macOS arm64 2.0.101652 copies the closure with vector loads and stores into a box it
    // allocates first, `alloc(len, 8)`: the size of that box is the closure's.
    if lens.is_empty()
        && ix.isa == crate::index::Isa::Aarch64
        && let (Some(size), Some(align)) = (ix.isa.arg(0), ix.isa.arg(1))
    {
        lens = steps
            .iter()
            .enumerate()
            .filter(|(_, step)| matches!(step.op, Op::Call(_)))
            .filter_map(|(at, _)| {
                match (regs[at][usize::from(size)], regs[at][usize::from(align)]) {
                    (Val::Imm(len), Val::Imm(8)) => usize::try_from(len).ok(),
                    _ => None,
                }
            })
            .filter(|len| (0x20..=MAX_CLOSURE).contains(len))
            .collect();
    }
    lens.sort_unstable();
    lens.dedup();
    let [len] = lens[..] else {
        return None;
    };
    Some((vtable, len))
}

/// The frame slot the call at `site` gets the closure's address in, as a stack argument: the
/// last stack argument stored before it that holds a frame address.
fn closure_arg(
    ix: &Index<'_>,
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    site: usize,
) -> Found<isize> {
    // arm64 (macOS, P.89): the closure is the last argument register holding a frame address
    // (`x5`, the return slot being `x8`).
    if ix.isa == crate::index::Isa::Aarch64 {
        return (0..8)
            .filter_map(|index| ix.isa.arg(index))
            .filter_map(|reg| match regs[site][usize::from(reg)] {
                Val::Stack(frame) => Some(frame),
                _ => None,
            })
            .next_back()
            .ok_or_else(|| {
                format!(
                    "the row builder call at {:#x} takes no frame address",
                    steps[site].at
                )
            });
    }
    let sp = ix.isa.sp();
    let from = steps[..site]
        .iter()
        .rposition(|step| matches!(step.op, Op::Call(_)))
        .map_or(0, |at| at + 1);
    let mut frames = Vec::new();
    for at in from..site {
        if let Op::Store {
            value: Value::Reg(value),
            base,
            size: 8,
            ..
        } = steps[at].op
            && base == sp
            && let Val::Stack(frame) = regs[at][usize::from(value)]
        {
            frames.push(frame);
        }
        // System V passes the stack arguments with `push reg` (task 3.4.2).
        if let Some(frame) = pushed_frame(ix, &steps[at], &regs[at]) {
            frames.push(frame);
        }
    }
    // The closure is the last pointer argument (the builder's eighth on Win64, its seventh, the
    // first on the stack, on System V).
    frames.last().copied().ok_or_else(|| {
        format!(
            "the row builder call at {:#x} takes no frame address",
            steps[site].at
        )
    })
}

/// The frame address a System V `push reg` puts on the stack, when `reg` holds one.
fn pushed_frame(ix: &Index<'_>, step: &Step, regs: &crate::index::flow::Regs) -> Option<isize> {
    use iced_x86::{Mnemonic, OpKind, Register};
    if matches!(ix.isa, crate::index::Isa::X86_64 { win64: true }) {
        return None;
    }
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let insn = iced_x86::Decoder::with_ip(64, code, step.at as u64, 0).decode();
    if insn.mnemonic() != Mnemonic::Push || insn.op0_kind() != OpKind::Register {
        return None;
    }
    let reg = insn.op0_register();
    if !reg.is_gpr64() {
        return None;
    }
    let number = reg as usize - Register::RAX as usize;
    match regs.get(number)? {
        Val::Stack(frame) => Some(*frame),
        _ => None,
    }
}

/// The last call before step `before` whose first argument is the frame address `frame`, with
/// its step: what fills that slot.
fn clone_into(
    ix: &Index<'_>,
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    before: usize,
    frame: isize,
) -> Option<(usize, usize)> {
    // The clone's output: its first argument, or arm64's return slot (`x8`).
    let first: Reg = ix.isa.slot()?;
    let from = before.saturating_sub(LOOP_CALLS * 16);
    (from..before).rev().find_map(|at| match steps[at].op {
        Op::Call(callee) if regs[at][usize::from(first)] == Val::Stack(frame) => ix
            .func(callee)
            .is_ok_and(|func| func.size() <= MAX_CLONE)
            .then_some((callee, at)),
        _ => None,
    })
}

/// `(offset in the closure, source frame slot)` of the weak handle: the lowest 16-byte store into
/// the closure between the context's clone and the row builder call, of an `xmm` register loaded
/// from another frame slot.
fn weak_copy(
    ix: &Index<'_>,
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    from: usize,
    to: usize,
    closure: isize,
) -> Option<(isize, isize)> {
    xmm_copies(ix, steps, regs, from + 1, to)
        .into_iter()
        .map(|(into, source)| (into - closure, source))
        .filter(|&(into, _)| into > 0)
        .min()
}

/// `(to, from)` frame slots of each 16-byte copy through an `xmm` register among `steps[from..to]`.
fn xmm_copies(
    ix: &Index<'_>,
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    from: usize,
    to: usize,
) -> Vec<(isize, isize)> {
    if ix.isa == crate::index::Isa::Aarch64 {
        return q_copies(ix, steps, regs, from, to);
    }
    use iced_x86::{OpKind, Register};
    let frame_of = |at: usize, insn: &iced_x86::Instruction| {
        let base = insn.memory_base().full_register();
        if !base.is_gpr64() || insn.memory_index() != Register::None {
            return None;
        }
        match regs[at][base.number()] {
            Val::Stack(frame) => Some(frame + insn.memory_displacement64().cast_signed() as isize),
            _ => None,
        }
    };
    let mut loaded = [None::<isize>; 32];
    let mut found = Vec::new();
    for (at, step) in steps.iter().enumerate().take(to).skip(from) {
        let Some(code) = ix.image.read(step.at, usize::from(step.len)) else {
            continue;
        };
        let insn = iced_x86::Decoder::with_ip(64, code, step.at as u64, 0).decode();
        if insn.op_count() != 2 || insn.memory_size().size() != 16 {
            continue;
        }
        match (insn.op0_kind(), insn.op1_kind()) {
            (OpKind::Register, OpKind::Memory) if insn.op0_register().is_xmm() => {
                loaded[insn.op0_register().number()] = frame_of(at, &insn);
            }
            (OpKind::Memory, OpKind::Register) if insn.op1_register().is_xmm() => {
                if let (Some(into), Some(source)) =
                    (frame_of(at, &insn), loaded[insn.op1_register().number()])
                {
                    found.push((into, source));
                }
            }
            _ => {}
        }
    }
    found
}

/// [`xmm_copies`] on arm64: the `q` register loads and stores (`ldr`/`ldur`/`ldp` and their
/// stores, an offset or a pre-index) through a frame address.
fn q_copies(
    ix: &Index<'_>,
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    from: usize,
    to: usize,
) -> Vec<(isize, isize)> {
    let mut loaded = [None::<isize>; 32];
    let mut found = Vec::new();
    for (at, step) in steps.iter().enumerate().take(to).skip(from) {
        let Some(&[a, b, c, d]) = ix.image.read(step.at, 4) else {
            continue;
        };
        let Some(access) = q_access(u32::from_le_bytes([a, b, c, d])) else {
            continue;
        };
        let Val::Stack(frame) = regs[at][usize::from(access.base)] else {
            for &reg in access.regs.iter().flatten() {
                if access.load {
                    loaded[usize::from(reg)] = None;
                }
            }
            continue;
        };
        for (index, reg) in access.regs.into_iter().enumerate() {
            let Some(reg) = reg else { continue };
            let slot = frame + access.offset + 16 * index as isize;
            if access.load {
                loaded[usize::from(reg)] = Some(slot);
            } else if let Some(source) = loaded[usize::from(reg)] {
                found.push((slot, source));
            }
        }
    }
    found
}

/// A 16-byte SIMD load or store: its registers, base and offset.
#[derive(Debug, PartialEq, Eq)]
struct QAccess {
    load: bool,
    regs: [Option<Reg>; 2],
    base: Reg,
    offset: isize,
}

/// Decodes `ldr`/`str q` (unsigned offset, unscaled, pre-index) and `ldp`/`stp q` (signed offset,
/// pre-index). Post-index forms address the base itself.
fn q_access(word: u32) -> Option<QAccess> {
    let rt = (word & 0x1F) as Reg;
    let base = ((word >> 5) & 0x1F) as Reg;
    let single = |load: bool, offset: isize| {
        Some(QAccess {
            load,
            regs: [Some(rt), None],
            base,
            offset,
        })
    };
    let imm9 = || (((word >> 12) & 0x1FF) as i32) << 23 >> 23;
    match word & 0xFFC0_0000 {
        0x3DC0_0000 => return single(true, ((word >> 10) & 0xFFF) as isize * 16),
        0x3D80_0000 => return single(false, ((word >> 10) & 0xFFF) as isize * 16),
        // `ldp`/`stp q`: signed offset (`0xAD..`), pre-index (`0xAD8.`/`0xADC.`), post-index.
        0xAD40_0000 | 0xAD00_0000 | 0xADC0_0000 | 0xAD80_0000 | 0xACC0_0000 | 0xAC80_0000 => {
            let load = word & 0x0040_0000 != 0;
            let post = word & 0xFF00_0000 == 0xAC00_0000;
            let imm7 = ((((word >> 15) & 0x7F) as i32) << 25 >> 25) as isize * 16;
            return Some(QAccess {
                load,
                regs: [Some(rt), Some(((word >> 10) & 0x1F) as Reg)],
                base,
                offset: if post { 0 } else { imm7 },
            });
        }
        _ => {}
    }
    // `ldur`/`stur q` and the pre/post-indexed `ldr`/`str q`.
    match word & 0xFFE0_0C00 {
        0x3CC0_0000 | 0x3CC0_0C00 => single(true, imm9() as isize),
        0x3C80_0000 | 0x3C80_0C00 => single(false, imm9() as isize),
        0x3CC0_0400 => single(true, 0),
        0x3C80_0400 => single(false, 0),
        _ => None,
    }
}

/// The offset of the page byte: a byte store into the closure between the context's clone and
/// the row builder call.
fn page_store(
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    from: usize,
    to: usize,
    closure: isize,
) -> Option<isize> {
    let mut found = (from + 1..to)
        .filter_map(|at| match steps[at].op {
            Op::Store {
                base,
                offset,
                size: 1,
                ..
            } => match regs[at][usize::from(base)] {
                Val::Stack(frame) if frame + offset > closure => Some(frame + offset - closure),
                _ => None,
            },
            _ => None,
        })
        .filter(|&into| into < MAX_CLOSURE as isize)
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    match found[..] {
        [only] => Some(only),
        _ => None,
    }
}

/// [`context_clone`] for a render that clones the context in its own loop body, between the call
/// at step `from` and the row builder's at `to` (2.0.101652).
fn inlined_clone(
    steps: &[Step],
    regs: &[crate::index::flow::Regs],
    from: usize,
    to: usize,
    closure: isize,
) -> Found<(usize, Vec<usize>)> {
    let mut counted_regs = 0_u32;
    let mut size = 0;
    let mut counted = Vec::new();
    for at in from + 1..to {
        match steps[at].op {
            Op::Atomic { base, offset: 0 } => counted_regs |= 1 << base,
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 8,
            } => {
                if let Val::Stack(frame) = regs[at][usize::from(base)]
                    && let Ok(into) = usize::try_from(frame + offset - closure)
                    && into < MAX_CLOSURE
                {
                    size = size.max(into + 8);
                    if counted_regs & 1 << value != 0 {
                        counted.push(into);
                    }
                }
            }
            _ => {}
        }
        // A register loaded anew no longer holds the pointer that was counted.
        counted_regs &= !steps[at].writes;
    }
    counted.sort_unstable();
    counted.dedup();
    if counted.is_empty() {
        return Err("the loop body increments no pointer it stores into the closure".to_owned());
    }
    Ok((size, counted))
}

/// `(size, counted pointers)` the context clone writes: the size is the end of its last 8-byte
/// store into its output, the counted pointers the stores of a register it increments with a
/// `lock inc`.
fn context_clone(ix: &Index<'_>, clone: usize) -> Found<(usize, Vec<usize>)> {
    let func = ix.func(clone)?;
    let out = ix.isa.slot().ok_or("no first argument register")?;
    let steps = func.steps();
    let mut counted_regs = 0_u32;
    let mut end = 0_isize;
    let mut counted = Vec::new();
    crate::index::flow::follow(ix.isa, &steps, out, |step, holds| {
        let stored: &[(Reg, isize)] = match step.op {
            Op::Atomic { base, offset: 0 } => {
                counted_regs |= 1 << base;
                &[]
            }
            Op::Store {
                value: Value::Reg(value),
                base,
                offset,
                size: 8,
            } if holds(base) => &[(value, offset)],
            // arm64 stores the clone's words in pairs.
            Op::StorePair {
                values: [first, second],
                base,
                offset,
                size: 8,
            } if holds(base) => &[(first, offset), (second, offset + 8)],
            _ => &[],
        };
        for &(value, offset) in stored {
            end = end.max(offset + 8);
            if counted_regs & 1 << value != 0 {
                counted.push(offset);
            }
        }
    });
    let size = usize::try_from(end).map_err(|_| "the context clone stores nothing".to_owned())?;
    let mut counted = counted
        .into_iter()
        .filter_map(|offset| usize::try_from(offset).ok())
        .collect::<Vec<_>>();
    counted.sort_unstable();
    counted.dedup();
    if counted.is_empty() {
        return Err(format!(
            "the context clone {clone:#x} increments no pointer it stores"
        ));
    }
    Ok((size, counted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access(load: bool, regs: [Option<Reg>; 2], base: Reg, offset: isize) -> Option<QAccess> {
        Some(QAccess {
            load,
            regs,
            base,
            offset,
        })
    }

    /// Words from macOS Phoenix 2.0.101321's settings sidebar render.
    #[test]
    fn q_accesses_decode() {
        // ldp q0, q1, [x19, #0xf0]
        assert_eq!(
            q_access(0xAD47_8660),
            access(true, [Some(0), Some(1)], 19, 0xf0)
        );
        // stur q0, [x22, #0x38]
        assert_eq!(
            q_access(0x3C83_82C0),
            access(false, [Some(0), None], 22, 0x38)
        );
        // str q0, [x8, #0xc0]!
        assert_eq!(
            q_access(0x3C8C_0D00),
            access(false, [Some(0), None], 8, 0xc0)
        );
        // ldr q0, [x8, #0x700]
        assert_eq!(
            q_access(0x3DC1_C100),
            access(true, [Some(0), None], 8, 0x700)
        );
        // stp q0, q1, [x8]
        assert_eq!(
            q_access(0xAD00_0500),
            access(false, [Some(0), Some(1)], 8, 0)
        );
        // add x28, sp, #0x6b0
        assert_eq!(q_access(0x911A_C3FC), None);
    }
}
