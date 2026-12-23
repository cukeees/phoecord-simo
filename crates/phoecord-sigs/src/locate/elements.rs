//! Where the reference mod's element rules look: GPUI's container layout, the layout of a container's
//! children, and the window's stack of element IDs that names the element being laid out.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! Here are the container layout and the ID stack the element ID recorder reads, and
//! what the element rules engine writes: the style boxes, the layout request's `Style`, and
//! ([`element_rules`]) everything element rules hook, in one target.

use crate::{
    Found,
    index::{
        Func, Index, Native, Op, Reg, Step, Value,
        flow::{self, Val},
    },
    layout,
    locate::{
        arg_offset,
        gpui::Gpui,
        gpui_layout::{AXES, DivLayout, EDGES, GpuiLayout, StyleOffsets, sides, style_fields},
        image::ImgBuilders,
        kept, off_stack, one_decoded,
        paint::Paints,
        passes_on, regs_of, seeded_steps,
        selectable::holders,
        stack_arg,
        svg::{SvgBuilders, SvgLayout},
    },
    one, only,
};

/// What [`element_layout`] finds. Addresses are absolute in the image the index was built on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ElementLayout {
    /// `Window::with_image_cache` around `Div::request_layout`'s body: `(window, _, closure)`,
    /// the closure's first word the `Div`; the window is followed from where the ID is pushed,
    /// the rest is not checked. The `Div`'s own element ID is on the window's stack by then and
    /// its style not yet read.
    pub div_layout: usize,
    /// `SmallVec<[LayoutId; 2]>::extend` over a `Div`'s children: `(out, &[first, end, window,
    /// app])`, one [`layout::ANY_ELEMENT`] each.
    pub children_layout: usize,
    /// `Option<ElementId>` in `Interactivity`, `0xFF` when `None`.
    pub element_id: usize,
    pub id_stack: IdStack,
    /// The tag, an `ElementId`'s first byte, and the name's place of its `Name(SharedString)`
    /// and `NamedInteger(SharedString, u64)`.
    pub names: [(u8, usize); 2],
}

/// What PhoeCord's element ID recorder reads: [`ElementLayout`] and where a `Div` keeps its
/// boxed `Interactivity` ([`crate::locate::gpui_layout::DivLayout::interactivity`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ElementIds {
    pub layout: ElementLayout,
    /// The `Div`'s pointer to its `Interactivity`, in which [`ElementLayout::element_id`] is.
    pub interactivity: usize,
}

/// Locates [`ElementIds`]: [`element_layout`] and the `Div` layout GPUI's builders give.
pub fn element_ids(ix: &Index<'_>) -> Found<ElementIds> {
    let layout = element_layout(ix)?;
    let gpui = crate::locate::gpui::gpui(ix)?;
    let div = crate::locate::gpui_layout::gpui_layouts(ix, &gpui)?.div;
    if div.interactivity + 8 > div.size || layout.element_id >= div.interactivity_size {
        return Err(format!(
            "the ElementId at {:#x} is outside an Interactivity of {:#x}",
            layout.element_id, div.interactivity_size
        ));
    }
    Ok(ElementIds {
        layout,
        interactivity: div.interactivity,
    })
}

/// GPUI's layout engine, whose panics name this file.
const TAFFY_SOURCE: &str = "src/taffy.rs";

/// Locates GPUI's `TaffyLayoutEngine::layout_bounds(&mut self, LayoutId, scale_factor) ->
/// Bounds<Pixels>`: the one function that can panic in GPUI's [`TAFFY_SOURCE`] and calls itself,
/// for the parent's bounds it adds its origin to. What it returns is the node's absolute bounds in
/// the window, `[x, y, width, height]` in logical pixels (divided by the scale factor), which it
/// caches for the frame. On Stable 2.0.101321 (Win64) it takes `(&mut Bounds, &mut self,
/// LayoutId, _, scale_factor)` and returns the `&mut Bounds`.
pub fn layout_bounds(ix: &Index<'_>) -> Found<usize> {
    let found = ix
        .source(TAFFY_SOURCE)
        .iter()
        .filter(|func| func.calls().contains(&func.start))
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let start = only(found, "TaffyLayoutEngine::layout_bounds")?;
    passes_on(ix, &ix.func(start)?)?;
    Ok(start)
}

/// `Window`'s `SmallVec<[ElementId; inline]>` of the IDs from the root down to the element being
/// laid out or painted.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct IdStack {
    /// The inline entries, or the heap pointer and length once spilled.
    pub data: usize,
    /// The length while inline, the capacity once spilled.
    pub capacity: usize,
    pub inline: usize,
    /// One `ElementId`.
    pub entry: usize,
}

/// The most single-caller functions looked through between `Div`'s layout and its children's,
/// of which builds 2498 and 2.0.100805 have five on macOS and 2498 six on Linux.
const CLOSURES: usize = 8;

/// The instructions [`takes_children`] reads, enough for an x86 prologue's pushes before the
/// iterator's loads.
const CHILDREN_HEAD: usize = 32;

/// The panic of GPUI's `Drawable::request_layout`, which lays out `Div` and `Stateful<Div>`
/// through the function [`element_layout`] finds. Each codegen unit has a copy, so it witnesses
/// the function rather than finds it.
const REQUEST_LAYOUT: &[u8] = b"must call request_layout only once";

/// Locates [`ElementLayout`].
///
/// The children's layout is the one `extend` that takes a four-word iterator
/// (`IterMut<AnyElement>`, window, app), steps by `AnyElement` and calls each element's
/// `request_layout` through its vtable, with an inline capacity of two. Each function above it
/// is generic over its caller and so has one caller, up to `Div::request_layout`, or
/// `with_image_cache` where that is inlined, as on macOS, so every caller lays out a `Div`. The
/// `Drawable::request_layout`s among them push the element's ID before it and pop it after, the
/// others leave that to theirs; one panics with [`REQUEST_LAYOUT`], which a newer build formats
/// in a cold function two calls away. The window is followed from the push down to
/// `with_image_cache`, the first function to take it first.
pub fn element_layout(ix: &Index<'_>) -> Found<ElementLayout> {
    let names = names(ix)?;
    let candidates = ix
        .heads(CHILDREN_HEAD, |head| takes_children(ix, head))
        .filter(|func| steps_by_children(ix, func));
    one_decoded("children layout", candidates.iter(), |children| {
        let mut chain = vec![*children];
        for _ in 0..CLOSURES {
            let Ok(caller) = chain[chain.len() - 1].callers().one("caller") else {
                break;
            };
            chain.push(caller);
        }
        let top = chain[chain.len() - 1];
        let pushes = top
            .callers()
            .iter()
            .filter_map(|caller| id_push(ix, caller, top.start).ok())
            .collect::<Vec<_>>();
        let (element_id, id_stack, window) = only(pushes, "element ID push")?;
        let panics = ix
            .literal(REQUEST_LAYOUT)
            .iter()
            .map(|func| func.start)
            .collect::<Vec<_>>();
        if !top
            .callers()
            .iter()
            .any(|caller| panics_within(ix, caller.start, &panics, 2))
        {
            return Err("no Drawable::request_layout calls the div layout".to_owned());
        }
        let div_layout = window_first(ix, &chain, window)?;
        passes_on(ix, &ix.func(div_layout)?)?;
        passes_on(ix, children)?;
        Ok(ElementLayout {
            div_layout,
            children_layout: children.start,
            element_id,
            id_stack,
            names,
        })
    })
}

/// [`ElementLayout::names`], off `ElementId`'s derived `Debug`, of which each codegen unit has a
/// copy. It jumps by the tag to a case that takes its fields' places in the `ElementId` and loads
/// the variant's name.
fn names(ix: &Index<'_>) -> Found<[(u8, usize); 2]> {
    let copies = ix.literal(b"NamedInteger");
    let found = copies.iter().filter_map(|func| debug_names(ix, func));
    only(found.collect(), "ElementId's Debug")
}

fn debug_names(ix: &Index<'_>, func: &Func<'_>) -> Option<[(u8, usize); 2]> {
    let (this, name, len, first) = (
        ix.isa.arg(0)?,
        ix.isa.arg(1)?,
        ix.isa.arg(2)?,
        ix.isa.arg(3)?,
    );
    let mut found = [None; 2];
    for (tag, start) in (0..).zip(cases(ix, func)?) {
        let Some(steps) = case_steps(ix, func, start) else {
            continue;
        };
        let (mut stored, mut args) = (Vec::new(), None);
        flow::walk(
            ix.isa,
            &seeded_steps(ix, steps, &[(this, 0)]),
            |_, step, regs| match step.op {
                Op::Store {
                    value: Value::Reg(value),
                    ..
                } => {
                    stored.extend(arg_offset(regs[usize::from(value)]));
                }
                Op::Call(_) | Op::Jump(_) | Op::Ret => args = Some(*regs),
                _ => {}
            },
        );
        let Some(regs) = args else {
            continue;
        };
        let (Val::Addr(at), Val::Imm(len)) = (regs[usize::from(name)], regs[usize::from(len)])
        else {
            continue;
        };
        // `debug_tuple_field2_finish` takes the first of two fields as it is, the last and an
        // only one through a reference on the stack.
        let (place, field) = match ix.image.read(at, usize::try_from(len).ok()?) {
            Some(b"Name") if stored.len() == 1 => (0, Some(stored[0])),
            Some(b"NamedInteger") => (1, arg_offset(regs[usize::from(first)])),
            _ => continue,
        };
        if let Some(at) = field.and_then(|at| usize::try_from(at).ok()) {
            found[place].get_or_insert((tag, at));
        }
    }
    let [name, named_integer] = found;
    Some([name?, named_integer?])
}

/// A case of `func` from `start` to the call it ends in, through jumps to a tail other cases
/// share. x86-64 2498's cases `push` the name's length for the tail to `pop`, which
/// [`crate::index::op`] pairs only when adjacent.
fn case_steps(ix: &Index<'_>, func: &Func<'_>, start: usize) -> Option<Vec<Step>> {
    const HOPS: usize = 4;
    let (mut steps, mut case) = (Vec::new(), *func);
    case.start = start;
    for _ in 0..HOPS {
        let mut part = case.flat_steps();
        let end = part
            .iter()
            .position(|step| matches!(step.op, Op::Call(_) | Op::Jump(_) | Op::Ret))?;
        part.truncate(end + 1);
        steps.extend(part);
        match steps.last()?.op {
            Op::Jump(tail) if (func.start..func.end).contains(&tail) => case.start = tail,
            _ => return Some(paired_pushes(ix, steps)),
        }
    }
    None
}

/// `steps` with each x86 `pop reg` after a `push imm` as `reg = imm`.
fn paired_pushes(ix: &Index<'_>, mut steps: Vec<Step>) -> Vec<Step> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};
    let mut pushed = None;
    for step in &mut steps {
        let Native::X86(mnemonic @ (Mnemonic::Push | Mnemonic::Pop)) = step.native else {
            continue;
        };
        let Some(code) = ix.image.read(step.at, usize::from(step.len)) else {
            continue;
        };
        let insn = Decoder::new(64, code, DecoderOptions::NONE).decode();
        if mnemonic == Mnemonic::Push {
            pushed = matches!(
                insn.op0_kind(),
                OpKind::Immediate8to64 | OpKind::Immediate32to64
            )
            .then(|| insn.immediate(0));
        } else if let Some(value) = pushed.take()
            && insn.op0_register().full_register().is_gpr64()
            && let Ok(reg) = Reg::try_from(insn.op0_register().full_register().number())
        {
            step.op = Op::Imm { reg, value };
        }
    }
    steps
}

/// Where `func` jumps to for each value of its first argument's first byte, through a table: of
/// bytes from the table itself, or, where an entry is narrower, as on arm64, of instructions from
/// a case whose address is loaded too. Nothing says where the table ends, so what follows it can
/// add cases after the real ones.
fn cases(ix: &Index<'_>, func: &Func<'_>) -> Option<Vec<usize>> {
    let this = ix.isa.arg(0)?;
    let mut head = func.steps();
    head.truncate(head.iter().position(flow::jumps_away)?);
    let tag = head.iter().find_map(|step| match step.op {
        Op::Load {
            reg,
            base,
            offset: 0,
            size: 1,
        } if base == this => Some(reg),
        _ => None,
    })?;
    let (table, width) = head.iter().find_map(|step| match step.op {
        Op::LoadIndexed {
            base, index, size, ..
        } if index == tag => Some((base, usize::from(size))),
        _ => None,
    })?;
    // An `adrp`'s page comes before the address its `add` completes.
    let loaded = |in_table: bool| {
        head.iter().rev().find_map(|step| match step.op {
            Op::Addr { reg, target } if (reg == table) == in_table => Some(target),
            _ => None,
        })
    };
    let (table, near) = (loaded(true)?, loaded(false));
    let mut cases = Vec::new();
    loop {
        let case = match *ix.image.read(table + cases.len() * width, width)? {
            [ahead] => near? + 4 * usize::from(ahead),
            [low, high] => near? + 4 * usize::from(u16::from_le_bytes([low, high])),
            [a, b, c, d] => table.checked_add_signed(i32::from_le_bytes([a, b, c, d]) as isize)?,
            _ => return None,
        };
        if !(func.start..func.end).contains(&case) || cases.contains(&case) {
            return Some(cases);
        }
        cases.push(case);
    }
}

/// `with_image_cache(window, &Option<AnyImageCache>, closure)`: the outermost of `chain`,
/// innermost first, to take the window as its first argument, following it from the outermost,
/// which takes it as argument `window`. It tests the option behind its second argument, where
/// `with_optional_element_state`, of the same arity, tests the pointer it gets.
fn window_first(ix: &Index<'_>, chain: &[Func<'_>], mut window: usize) -> Found<usize> {
    for (inner, outer) in chain.iter().zip(&chain[1..]).rev() {
        if window == 0 {
            return if reads_option(ix, outer) {
                Ok(outer.start)
            } else {
                Err(format!(
                    "{:#x} takes the window first but reads no option",
                    outer.start
                ))
            };
        }
        let steps = outer.steps();
        let reg = ix.isa.arg(window).ok_or("the window comes on the stack")?;
        window = passed(ix, &steps, &holders(ix.isa, &steps, reg), inner.start)?;
    }
    Err("no function above the children's layout takes the window first".to_owned())
}

/// Whether `func`'s head reads what its second argument points to.
fn reads_option(ix: &Index<'_>, func: &Func<'_>) -> bool {
    const HEAD: usize = 24;
    let Some(arg) = ix.isa.arg(1) else {
        return false;
    };
    let steps = func.head(HEAD);
    let carriers = holders(ix.isa, &steps, arg);
    steps.iter().zip(carriers).any(|(step, set)| match step.op {
        Op::Load {
            base, offset: 0, ..
        }
        | Op::CmpMem {
            base, offset: 0, ..
        } => set & 1 << base != 0,
        _ => false,
    })
}

/// The one argument `callee` gets `held` as, per step the registers carrying it.
fn passed(ix: &Index<'_>, steps: &[Step], held: &[u32], callee: usize) -> Found<usize> {
    let gets = steps
        .iter()
        .zip(held)
        .filter(|(step, _)| step.op == Op::Call(callee))
        .flat_map(|(_, &set)| {
            (0..8).filter(move |&arg| ix.isa.arg(arg).is_some_and(|reg| set & 1 << reg != 0))
        })
        .collect();
    only(gets, &format!("the window {callee:#x} gets"))
}

/// Whether `func` panics with one of `panics`, the functions that load its message, itself or
/// through the cold functions it calls, `depth` deep.
fn panics_within(ix: &Index<'_>, func: usize, panics: &[usize], depth: usize) -> bool {
    panics.contains(&func)
        || depth > 0
            && ix.func(func).is_ok_and(|func| {
                func.calls()
                    .into_iter()
                    .any(|callee| panics_within(ix, callee, panics, depth - 1))
            })
}

/// Opens by loading `[first, end]` and `[window, app]` from its second argument.
fn takes_children(ix: &Index<'_>, head: &[Step]) -> bool {
    ix.isa
        .arg(1)
        .is_some_and(|iter| pair(head, iter, 0).is_some() && pair(head, iter, 16).is_some())
}

/// Steps through the children one `AnyElement` at a time, loads each one's object and vtable,
/// from which it calls `request_layout`, and checks an inline capacity of two.
fn steps_by_children(ix: &Index<'_>, func: &Func<'_>) -> bool {
    let steps = func.steps();
    let Some([first, _]) = ix.isa.arg(1).and_then(|iter| pair(&steps, iter, 0)) else {
        return false;
    };
    let stride = isize::try_from(layout::ANY_ELEMENT).unwrap_or(isize::MAX);
    let steps_by = steps
        .iter()
        .filter(|step| {
            step.op
                == Op::Offset {
                    reg: first,
                    base: first,
                    offset: stride,
                }
        })
        .count();
    let loaded = steps
        .iter()
        .position(|step| {
            matches!(step.op, Op::Load { reg, offset: 0, .. } | Op::LoadPair { regs: [reg, _], offset: 0, .. } if reg == first)
        })
        .map_or(steps.len(), |at| at + 1);
    let rest = &steps[loaded..];
    let held = holders(ix.isa, rest, first);
    let vtables = (0..rest.len())
        .filter(|&at| {
            let near = &rest[at..rest.len().min(at + 2)];
            match near[0].op {
                Op::Load {
                    base, offset: 8, ..
                }
                | Op::LoadPair {
                    base, offset: 8, ..
                } => (base == first || held[at] & 1 << base != 0) && pair(near, base, 8).is_some(),
                _ => false,
            }
        })
        .count();
    let inline_two = steps
        .iter()
        .any(|step| matches!(step.op, Op::Cmp { value: 2, .. }));
    steps_by >= 2 && vtables >= 2 && inline_two
}

/// The registers two words at `offset` from `base` are loaded into: one `ldp`, or a load of each
/// while `base` still holds what it held first.
fn pair(steps: &[Step], base: Reg, offset: isize) -> Option<[Reg; 2]> {
    let live = steps
        .iter()
        .position(|step| step.writes & 1 << base != 0)
        .map_or(steps.len(), |at| at + 1);
    let steps = &steps[..live];
    let load = |at| {
        steps.iter().find_map(|step| match step.op {
            Op::Load {
                reg,
                base: from,
                offset,
                size: 8,
            } if from == base && offset == at => Some(reg),
            _ => None,
        })
    };
    steps
        .iter()
        .find_map(|step| match step.op {
            Op::LoadPair {
                regs,
                base: from,
                offset: at,
                size: 8,
            } if from == base && at == offset => Some(regs),
            _ => None,
        })
        .or_else(|| Some([load(offset)?, load(offset + 8)?]))
}

/// In `Drawable::request_layout`, which calls `layout` with the window it takes: the
/// `Option<ElementId>` it tests for `None` before pushing it, the window's ID stack it pops
/// after, and the argument `layout` takes the window as.
fn id_push(ix: &Index<'_>, caller: &Func<'_>, layout: usize) -> Found<(usize, IdStack, usize)> {
    let isa = ix.isa;
    let window = isa.arg(1).ok_or("no argument registers")?;
    let steps = caller.steps();
    let holds_window = holders(ix.isa, &steps, window);
    let window_arg = passed(ix, &steps, &holds_window, layout)?;
    let window_base = |at: usize, base: u8| holds_window[at] & 1 << base != 0;
    let regs = regs_of(ix, &steps);
    let element_id = only(
        steps
            .windows(2)
            .zip(&regs)
            .filter_map(|(pair, regs)| {
                let off_stack = |base| off_stack(ix, regs, base);
                match (pair[0].op, pair[1].op) {
                    (
                        Op::Load {
                            reg,
                            base,
                            offset,
                            size: 1,
                        },
                        Op::Cmp {
                            reg: tested,
                            value: 0xFF,
                        },
                    ) if reg == tested && off_stack(base) => usize::try_from(offset).ok(),
                    (
                        Op::CmpMem {
                            base,
                            offset,
                            size: 1,
                            value: 0xFF,
                        },
                        _,
                    ) if off_stack(base) => usize::try_from(offset).ok(),
                    _ => None,
                }
            })
            .collect(),
        "ElementId None test",
    )?;
    let mut stacks = Vec::new();
    flow::walk(isa, &steps, |at, step, _| {
        let Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } = step.op
        else {
            return;
        };
        let near = steps.get(at + 1..at + 5).unwrap_or_default();
        let inline = near.iter().find_map(|next| match next.op {
            Op::Cmp { reg: tested, value } if tested == reg => Some(value),
            _ => None,
        });
        if let (true, Some(inline)) = (window_base(at, base), inline) {
            for (next, step) in near.iter().zip(at + 1..) {
                let length = match next.op {
                    Op::Imm { value, .. } => Some(value),
                    Op::Offset { base, offset, .. } if window_base(step, base) => {
                        u64::try_from(offset).ok()
                    }
                    _ => None,
                };
                // The test may read `capacity < inline + 1` (`cmp 0x21; jb` on x86-64 2498);
                // `id_stack` keeps the reading whose entries have an `ElementId`'s size.
                for inline in [inline, inline.saturating_sub(1)] {
                    stacks.extend(length.and_then(|length| id_stack(offset, inline, length)));
                }
            }
        }
    });
    let id_stack = only(stacks, "window ID stack")?;
    Ok((element_id, id_stack, window_arg))
}

/// A `SmallVec` whose capacity word, read at `capacity`, is compared with `inline`, and whose
/// heap length is at `length`, if its inline entries between the two are of a size an
/// `ElementId` can have.
fn id_stack(capacity: isize, inline: u64, length: u64) -> Option<IdStack> {
    let capacity = usize::try_from(capacity).ok()?;
    let inline = usize::try_from(inline).ok().filter(|&n| n > 1)?;
    let data = usize::try_from(length).ok()?.checked_sub(8)?;
    let bytes = capacity.checked_sub(data)?;
    let entry = bytes / inline;
    (bytes % inline == 0 && (24..=64).contains(&entry) && entry % 8 == 0).then_some(IdStack {
        data,
        capacity,
        inline,
        entry,
    })
}

/// Where a `Div` keeps its styles in its `Interactivity`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ElementStyles {
    /// The boxed base `StyleRefinement`.
    pub style: usize,
    /// The `Option<Box<StyleRefinement>>` applied while the pointer is over it.
    pub hover: usize,
}

/// Locates [`ElementStyles`] from the builders the settings page uses. The
/// base box is where `Svg` and `Img`, which hold their `Interactivity`
/// inline, keep theirs, and both slots lie inside the `Interactivity`.
pub fn element_styles(
    ix: &Index<'_>,
    gpui: &Gpui,
    layout: &GpuiLayout,
    svg: &SvgBuilders,
    img: &ImgBuilders,
) -> Found<ElementStyles> {
    let size = layout.div.interactivity_size;
    let style = style_box(ix, gpui.div_style_mut, layout.div.interactivity)?;
    let hover = hover_slot(ix, style, layout.style.mouse_cursor)?;
    let (svg, img) = (svg.style_box, img.style_box);
    if style != svg || style != img {
        return Err(format!(
            "the base style box is at {style:#x}, an Svg's {svg:#x}, an Img's {img:#x}"
        ));
    }
    if style == hover || style.max(hover) + 8 > size {
        return Err(format!(
            "style boxes {style:#x}, {hover:#x} outside an Interactivity of {size:#x}"
        ));
    }
    Ok(ElementStyles { style, hover })
}

/// Where `Div::style_mut` finds the base style: the box it loads from the
/// `Interactivity` it loads from the `Div`.
fn style_box(ix: &Index<'_>, style_mut: usize, interactivity: usize) -> Found<usize> {
    let div = ix.isa.arg(0).ok_or("no first argument register")?;
    let interactivity = isize::try_from(interactivity).map_err(|err| err.to_string())?;
    let boxes = ix
        .func(style_mut)?
        .steps()
        .windows(2)
        .filter_map(|pair| match (pair[0].op, pair[1].op) {
            (
                Op::Load {
                    reg,
                    base,
                    offset,
                    size: 8,
                },
                Op::Load {
                    base: inter,
                    offset: field,
                    size: 8,
                    ..
                },
            ) if base == div && offset == interactivity && inter == reg => {
                usize::try_from(field).ok()
            }
            _ => None,
        })
        .collect();
    only(boxes, "Div::style_mut's base style box")
}

/// The hover box: `Interactivity::paint` listens for the pointer when it is
/// set or when the base style has a cursor, so its test of the box is
/// followed by a load of the base style and a test of its cursor for `None`.
fn hover_slot(ix: &Index<'_>, style: usize, cursor: usize) -> Found<usize> {
    const WINDOW: usize = 8;
    let (style, cursor) = (
        isize::try_from(style).map_err(|err| err.to_string())?,
        isize::try_from(cursor).map_err(|err| err.to_string())?,
    );
    let slots = ix
        .source("div.rs")
        .iter()
        .flat_map(|func| {
            let steps = func.steps();
            (0..steps.len())
                .filter_map(|at| {
                    let window = &steps[at..steps.len().min(at + WINDOW)];
                    let Op::Load {
                        base: inter,
                        offset: slot,
                        size: 8,
                        ..
                    } = window.first()?.op
                    else {
                        return None;
                    };
                    let base = window[1..].iter().find_map(|step| match step.op {
                        Op::Load {
                            reg,
                            base,
                            offset,
                            size: 8,
                        } if base == inter && offset == style => Some(reg),
                        _ => None,
                    })?;
                    let tests_cursor = window.windows(2).any(|pair| {
                        pair[0].op
                            == (Op::CmpMem {
                                base,
                                offset: cursor,
                                size: 1,
                                value: 0xFF,
                            })
                            || matches!(
                                (pair[0].op, pair[1].op),
                                (
                                    Op::Load { reg, base: box_reg, offset, size: 1 },
                                    Op::Cmp { reg: tested, value: 0xFF },
                                ) if box_reg == base && offset == cursor && tested == reg
                            )
                    });
                    (slot != style && tests_cursor).then(|| usize::try_from(slot).ok())?
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    only(slots, "hover style box")
}

/// What [`node_layout`] finds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeLayout {
    /// `TaffyLayoutEngine::request_layout(engine, &mut Style, children,
    /// count)`, where every element hands the layout engine its finished
    /// style. `rem_size` and `scale_factor` ride in the first two float
    /// registers.
    ///
    /// Since Stable 2.0.101989 GPUI caches layout nodes: the request is
    /// `(engine, key, &mut Style, rem, scale, children, count)`, the cache
    /// key before the style; [`NodeLayout::style_arg`] says which.
    pub request: usize,
    /// The integer argument, counted from zero, the `&mut Style` is: 1, or 2
    /// where the cache key comes first. The rem size is the first float
    /// argument and the children's count the second integer one after it.
    #[serde(default = "style_arg_uncached")]
    pub style_arg: usize,
    pub style: NodeStyle,
}

/// [`NodeLayout::style_arg`] of builds before the node cache.
const fn style_arg_uncached() -> usize {
    1
}

/// The fields of the full `Style` a `node` rule writes, encoded as their
/// `StyleRefinement` counterparts. Read off the code by [`node_layout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NodeStyle {
    pub display: usize,
    pub position: usize,
    pub padding: [usize; 4],
    pub margin: [usize; 4],
    pub inset: [usize; 4],
    pub gap: [usize; 2],
    pub size: [usize; 2],
    pub min_size: [usize; 2],
    pub max_size: [usize; 2],
}

/// Locates [`NodeLayout`].
///
/// The request is the `taffy.rs` function that names the layout error it
/// expects never to see and keeps the style and the children without boxing
/// them. Its first call turns the `Style` into taffy's, and reads each field
/// `node_style` finds where it has it, a set of edges or sizes by its first
/// field or the address of it handed to a helper.
pub fn node_layout(ix: &Index<'_>) -> Found<NodeLayout> {
    const HEAD: usize = 24;
    let found = ix
        .literal(b"we should avoid taffy layout errors")
        .and(&ix.source("src/taffy.rs"))
        .filter(|func| {
            [(1, 0), (2, 2), (3, 2)]
                .into_iter()
                .all(|(arg, floats)| kept(ix, func, ix.isa.int_arg(arg, floats), HEAD))
                && !boxes_children(ix, func)
        })
        .iter()
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let (request, style_arg, to_taffy, read) =
        match one("TaffyLayoutEngine::request_layout", &found) {
            Ok(request) => {
                let to_taffy = ix.func(request)?.call(0)?;
                let read = reads(ix, &to_taffy);
                (request, style_arg_uncached(), to_taffy, read)
            }
            Err(why) => cached_request(ix).map_err(|cached| format!("{why}; {cached}"))?,
        };
    passes_on(ix, &ix.func(request)?)?;
    let style = node_style(ix)?;
    let fields = [
        style.display,
        style.position,
        style.padding[0],
        style.margin[0],
        style.inset[0],
        style.gap[0],
        style.size[0],
        style.min_size[0],
        style.max_size[0],
    ];
    for field in fields {
        if !read.contains(&field) {
            return Err(format!("{to_taffy:?} reads no Style field at {field:#x}"));
        }
    }
    Ok(NodeLayout {
        request,
        style_arg,
        style,
    })
}

/// The request on builds whose GPUI caches layout nodes (Stable 2.0.101989):
/// the `taffy.rs` body that names the layout error, `(engine, key, &mut
/// Style, rem, scale, children, count)`, converts the style itself and is
/// called first by the request and by every measured layout. Those hand it no
/// children, an empty slice whose dangling pointer is 8; the request is the
/// one caller that passes its own on. Returns the request, its style
/// argument, the body and what it reads through the style.
fn cached_request<'ix>(ix: &'ix Index<'ix>) -> Found<(usize, usize, Func<'ix>, Vec<usize>)> {
    const STYLE: usize = 2;
    const DANGLING: u64 = 8;
    let style = ix.isa.arg(STYLE).ok_or("no style argument register")?;
    let found = ix
        .literal(b"we should avoid taffy layout errors")
        .and(&ix.source("src/taffy.rs"))
        .iter()
        .flat_map(|body| {
            body.callers()
                .filter(|func| func.calls().first() == Some(&body.start))
                .iter()
                .filter(|func| {
                    let steps = func.steps();
                    let first = steps
                        .iter()
                        .position(|step| step.op == Op::Call(body.start))
                        .unwrap_or(steps.len());
                    !steps[..first].iter().any(|step| {
                        matches!(
                            step.op,
                            Op::Imm {
                                value: DANGLING,
                                ..
                            } | Op::Store {
                                value: Value::Imm(DANGLING),
                                ..
                            }
                        )
                    })
                })
                .map(|func| (func.start, body.start))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let (request, body) = one("the node cache's request", &found)?;
    let body = ix.func(body)?;
    let read = covered(ix, &body, style);
    Ok((request, STYLE, body, read))
}

/// Whether `func` stores its children, argument 2, anywhere but its own
/// stack: a measured layout of the request's shape boxes its closure there,
/// and the request only hands the children on. Win64 passes them on the
/// stack, so they are followed from where they are loaded, a whole word as
/// the request takes them; a load of less is of a closure's field.
fn boxes_children(ix: &Index<'_>, func: &Func<'_>) -> bool {
    let arg = ix.isa.int_arg(2, 2);
    let steps = func.steps();
    let regs = regs_of(ix, &steps);
    let load = steps
        .iter()
        .zip(&regs)
        .enumerate()
        .find_map(|(at, (step, regs))| {
            let Op::Load {
                reg,
                base,
                offset,
                size,
            } = step.op
            else {
                return None;
            };
            let Val::Stack(slot) = regs[usize::from(base)] else {
                return None;
            };
            (stack_arg(ix, slot + offset) == Some(arg)).then_some((reg, size, at))
        });
    let (children, from) = match (ix.isa.arg(arg), load) {
        (Some(reg), _) => (reg, 0),
        (None, Some((reg, 8, at))) => (reg, at + 1),
        (None, Some(_)) => return true,
        (None, None) => return false,
    };
    let (mut boxed, mut regs) = (false, regs[from..].iter());
    flow::follow(ix.isa, &steps[from..], children, |step, holds| {
        let regs = regs.next();
        let (held, base) = match step.op {
            Op::Store {
                value: Value::Reg(value),
                base,
                ..
            } => (holds(value), base),
            Op::StorePair { values, base, .. } => (values.into_iter().any(holds), base),
            _ => return,
        };
        boxed |= held && regs.is_some_and(|regs| off_stack(ix, regs, base));
    });
    boxed
}

/// Where the full `Style` keeps what a `node` rule writes.
///
/// `<Style as Refineable>::refine(style, refinement)` copies each field the
/// refinement sets into the `Style`, so its copies turn the refinement's
/// offsets, which its `Debug` names, into the `Style`'s. It opens by testing
/// the refinement's `display` for `None`. `StyleRefinement::refine` opens the
/// same way and copies each field to where it came from.
fn node_style(ix: &Index<'_>) -> Found<NodeStyle> {
    const HEAD: usize = 16;
    let named = style_fields(ix)?;
    let field = |name: &str| {
        named
            .get(name)
            .copied()
            .ok_or_else(|| format!("StyleRefinement Debug has no {name}"))
    };
    let display = field("display")?;
    let refines = ix.heads(HEAD, |head| tests_field(ix, head, display));
    one_decoded("Style::refine", refines.iter(), |refine| {
        let copied = refine_copies(ix, refine.steps());
        let to = |name: &str, size: u8| {
            let from = field(name)?;
            let into = copied
                .iter()
                .filter(|&&(at, _, width)| at == from && width == size)
                .map(|&(_, to, _)| to);
            only(into.collect(), &format!("{refine:?}'s {name}"))
        };
        let edges = |name| sides(name, EDGES, |side| to(side, 8));
        let axes = |name| sides(name, AXES, |side| to(side, 8));
        let style = NodeStyle {
            display: to("display", 1)?,
            position: to("position", 1)?,
            padding: edges("padding")?,
            margin: edges("margin")?,
            inset: edges("inset")?,
            gap: axes("gap")?,
            size: axes("size")?,
            min_size: axes("min_size")?,
            max_size: axes("max_size")?,
        };
        if style.display == display {
            return Err(format!("{refine:?} copies a refinement onto a refinement"));
        }
        Ok(style)
    })
}

/// Whether the head loads the byte at `offset` of its second argument, or of
/// a register holding it, and compares it with `0xFF`, an enum's `None`.
fn tests_field(ix: &Index<'_>, head: &[Step], offset: usize) -> bool {
    let (Some(arg), Ok(offset)) = (ix.isa.arg(1), isize::try_from(offset)) else {
        return false;
    };
    let (mut loaded, mut tested) = (None, false);
    flow::follow(ix.isa, head, arg, |step, holds| {
        tested |= matches!(step.op, Op::Cmp { reg, value: 0xFF } if Some(reg) == loaded);
        loaded = match step.op {
            Op::Load {
                reg,
                base,
                offset: at,
                size: 1,
            } if holds(base) && at == offset => Some(reg),
            _ => None,
        };
    });
    tested
}

/// `(from, to, size)` for each value a function's `steps` load from its
/// second argument at `from` and store, `size` bytes, into its first at `to`.
fn refine_copies(ix: &Index<'_>, steps: Vec<Step>) -> Vec<(usize, usize, u8)> {
    /// Where the second argument is seeded, past any offset into the first.
    const SECOND: isize = 1 << 20;
    let (Some(first), Some(second)) = (ix.isa.arg(0), ix.isa.arg(1)) else {
        return Vec::new();
    };
    let steps = seeded_steps(ix, steps, &[(first, 0), (second, SECOND)]);
    let mut copies = Vec::new();
    flow::walk(ix.isa, &steps, |_, step, regs| {
        let Op::Store {
            value: Value::Reg(value),
            base,
            offset,
            size,
        } = step.op
        else {
            return;
        };
        let into = arg_offset(regs[usize::from(base)]).map(|at| at + offset);
        let from = match regs[usize::from(value)] {
            Val::Spilled { slot, bias: 0 } => arg_offset(Val::Stack(slot)),
            _ => None,
        };
        if let (Some(to @ 0..SECOND), Some(from @ SECOND..)) = (into, from)
            && let (Ok(to), Ok(from)) = (usize::try_from(to), usize::try_from(from - SECOND))
        {
            copies.push((from, to, size));
        }
    });
    copies
}

/// The offsets a function returning through a slot loads through its first
/// argument, or a register holding it, or takes the address of.
fn reads(ix: &Index<'_>, func: &Func<'_>) -> Vec<usize> {
    let Some(arg) = ix.isa.slot_arg(0) else {
        return Vec::new();
    };
    reads_through(ix, func, arg)
}

/// Every byte `func` reads through the pointer it gets in `arg`, vector loads
/// included: the node cache's body copies the style's fields into its entry
/// 16 bytes at a time.
fn covered(ix: &Index<'_>, func: &Func<'_>, arg: Reg) -> Vec<usize> {
    let mut bytes = Vec::new();
    let mut read = |offset: isize, size: usize| {
        if let Ok(at) = usize::try_from(offset) {
            bytes.extend(at..at + size);
        }
    };
    flow::follow(ix.isa, &func.steps(), arg, |step, holds| {
        match step.op {
            Op::Load {
                base, offset, size, ..
            } if holds(base) => read(offset, size.into()),
            Op::LoadPair {
                base, offset, size, ..
            } if holds(base) => read(offset, 2 * usize::from(size)),
            _ => {}
        }
        if let Some(super::paint::Float::Load(load)) = super::paint::float(ix, step)
            && holds(load.base)
        {
            read(load.offset, load.regs.len() * load.size);
        }
    });
    bytes.sort_unstable();
    bytes.dedup();
    bytes
}

/// The offsets `func` reads through the pointer it gets in `arg`.
fn reads_through(ix: &Index<'_>, func: &Func<'_>, arg: Reg) -> Vec<usize> {
    let mut offsets = Vec::new();
    flow::follow(ix.isa, &func.steps(), arg, |step, holds| match step.op {
        Op::Load { base, offset, .. } | Op::Offset { base, offset, .. } if holds(base) => {
            offsets.extend(usize::try_from(offset));
        }
        Op::LoadPair {
            base, offset, size, ..
        } if holds(base) => {
            offsets.extend(usize::try_from(offset));
            offsets.extend(usize::try_from(offset).map(|at| at + usize::from(size)));
        }
        _ => {}
    });
    offsets
}

/// Everything element rules hook and write, as the loader's element rules engine takes it.
/// Code addresses are absolute in the image the index was built on.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ElementRules {
    /// The container layout and the ID stack ([`element_ids`]).
    pub ids: ElementIds,
    pub styles: ElementStyles,
    /// The `StyleRefinement` fields a rule writes.
    pub style: StyleOffsets,
    pub div: DivLayout,
    /// `Svg`'s layout, for rules ending in `svg`.
    pub svg: Found<SvgLayout>,
    /// The layout request, for rules ending in `node`, and the rem size painted lengths follow.
    pub nodes: Found<NodeLayout>,
    /// `Window`'s paints, for rules ending in `::text`, `::icon`, `::image` and `::box`.
    pub paints: Found<Paints>,
}

impl ElementRules {
    /// Every code address in it, as `(what, address)`, those not found left out.
    #[must_use]
    pub fn code(&self) -> Vec<(&'static str, usize)> {
        let mut code = vec![
            ("div layout", self.ids.layout.div_layout),
            ("children layout", self.ids.layout.children_layout),
        ];
        if let Ok(svg) = &self.svg {
            code.push(("svg layout", svg.layout));
        }
        if let Ok(nodes) = &self.nodes {
            code.push(("layout request", nodes.request));
        }
        if let Ok(paints) = &self.paints {
            code.extend([("paint glyph", paints.glyph), ("paint image", paints.image)]);
            code.extend(paints.svg.map(|svg| ("paint svg", svg)));
            code.push(("paint quad", paints.quad));
        }
        code
    }

    /// `self` with each code address mapped by `map`, such as to an RVA.
    #[must_use]
    pub fn map_code(mut self, map: impl Fn(usize) -> usize) -> Self {
        self.ids.layout.div_layout = map(self.ids.layout.div_layout);
        self.ids.layout.children_layout = map(self.ids.layout.children_layout);
        if let Ok(svg) = &mut self.svg {
            svg.layout = map(svg.layout);
        }
        if let Ok(nodes) = &mut self.nodes {
            nodes.request = map(nodes.request);
        }
        if let Ok(paints) = &mut self.paints {
            paints.glyph = map(paints.glyph);
            paints.image = map(paints.image);
            paints.svg = paints.svg.map(&map);
            paints.quad = map(paints.quad);
        }
        self
    }
}

/// Locates [`ElementRules`]: the container layout, the style boxes and the `StyleRefinement`
/// fields are needed, the `Svg` layout, the layout request and the paints each only by the
/// rules that end in what they style, so a miss of one leaves the others working.
pub fn element_rules(ix: &Index<'_>) -> Found<ElementRules> {
    let ids = element_ids(ix)?;
    let gpui = crate::locate::gpui::gpui(ix)?;
    let layout = crate::locate::gpui_layout::gpui_layouts(ix, &gpui)?;
    let svg = crate::locate::svg::svg_builders(ix)?;
    let img = crate::locate::image::img_builders(ix, layout.div.interactivity_size)?;
    let styles = element_styles(ix, &gpui, &layout, &svg, &img)?;
    let svg_layout = crate::locate::svg::svg_layout(ix, &svg);
    let nodes = node_layout(ix);
    let paints = crate::locate::paint::paints(ix);
    Ok(ElementRules {
        ids,
        styles,
        style: layout.style,
        div: layout.div,
        svg: svg_layout,
        nodes,
        paints,
    })
}

#[cfg(test)]
mod tests {
    use super::{IdStack, id_stack};

    #[test]
    fn an_id_stack_is_read_with_the_inline_count_its_entries_fit() {
        // x86-64 2498 compares the capacity with 0x21 for 0x20 inline entries.
        let stack = IdStack {
            data: 0x3708,
            capacity: 0x3C08,
            inline: 0x20,
            entry: 0x28,
        };
        assert_eq!(id_stack(0x3C08, 0x20, 0x3710), Some(stack));
        assert_eq!(id_stack(0x3C08, 0x21, 0x3710), None);
    }

    #[test]
    fn an_entry_of_no_element_id_size_is_no_stack() {
        // 0x500 bytes over 0x20 entries is 0x28 each; over 0x21 it does not divide.
        assert!(id_stack(0x3C08, 0x20, 0x3710).is_some());
        // Entries of 16 bytes are too small for an `ElementId`.
        assert_eq!(id_stack(0x3908, 0x20, 0x3710), None);
        // An inline count of one is no `SmallVec` of IDs.
        assert_eq!(id_stack(0x3730, 1, 0x3710), None);
    }
}
