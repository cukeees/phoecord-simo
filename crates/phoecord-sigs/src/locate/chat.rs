//! The chat pane's message commands (reply, edit), which the message menu's
//! items and the row's hover buttons run.

use std::collections::HashMap;

use crate::arm64::Insn;

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op, Reg, Step, flow::Val},
    one,
};

/// The menu items' handlers for one command each, and the pane's type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PaneCommands {
    /// `fn(pane: &WeakEntity<ChatPaneView>, app: &&mut App, message_id: &u64,
    /// window: &mut Window)`, which upgrades the pane and runs the command
    /// in its update.
    pub reply: usize,
    pub edit: usize,
    /// `TypeId::of::<ChatPaneView>()`, which every pane handle carries.
    pub pane_type: [u8; 16],
    /// Optional selectable text mouse-down listener. A miss must not disable the commands.
    #[serde(default)]
    pub selection_down: Option<usize>,
    /// Offset in the `App` of the pointer to its entities' reference counts (an `Arc`), which
    /// every weak handle's `Weak` equals. Optional: a miss must not disable the commands.
    #[serde(default)]
    pub ref_counts: Option<usize>,
}

/// `MessageCommand` numbers, as `chat/message_command.rs` matches them.
const REPLY: u64 = 0;
const EDIT: u64 = 1;

/// `chat/message_command.rs` runs a command on the pane.
///
/// 100825 files that function under `chat.rs` and only its callees under
/// `message_command.rs`. Its one caller is the runner, and the runner's
/// busiest caller the shim every menu item's update callback calls with the
/// command in `edx`:
///
/// ```text
/// callback: ..; pcmpeqb xmm0, [pane TypeId]; ..; mov dl, command; call shim
/// thunk:    jmp callback          (the callback's vtable `call_once`)
/// handler:  ..; lea rax, [vtable]; ..; call update_entity
/// ```
pub fn pane_commands(ix: &Index<'_>) -> Found<PaneCommands> {
    let mut runner = ix
        .source("message_command.rs")
        .iter()
        .flat_map(|func| {
            let callers = func.callers().iter().copied().collect::<Vec<_>>();
            std::iter::once(*func).chain(callers)
        })
        .filter_map(|func| func.callers().one("").ok())
        .filter(|runner| runner.callers().iter().count() >= 2)
        .collect::<Vec<_>>();
    runner.sort_unstable_by_key(|func| func.start);
    runner.dedup_by_key(|func| func.start);
    let [runner] = runner.as_slice() else {
        return Err(format!("message command runners: {runner:?}"));
    };
    let shim = runner
        .callers()
        .iter()
        .max_by_key(|func| func.flat_callers().iter().count())
        .copied()
        .ok_or("message command runner has no callers")?;
    let callbacks = shim.flat_callers();
    let runner_callers = runner.callers();
    let callback = |command: u64| {
        // 101441 keeps at least one item's own small callback calling the
        // runner directly instead of through the shared shim (the shim's
        // own callers cover a dispatcher merged from several actions that
        // carries no command of its own, and no pane type check either:
        // that is hoisted to its own callers, unlike a real item's own
        // closure). Candidates come from both routes, since which one a
        // given command uses is no longer fixed; a plain literal count can
        // still be ambiguous on its own (101441 duplicates at least one
        // closure across codegen units), so the one actually wired to the
        // menu's own item of this name is kept, exactly as the menu check
        // below would have required of whichever this returned anyway.
        let mut candidates = callbacks
            .iter()
            .filter(|func| passes(ix, func, shim.start, command))
            .chain(
                runner_callers
                    .iter()
                    .filter(|func| func.start != shim.start)
                    .filter(|func| passes(ix, func, runner.start, command)),
            )
            .copied()
            .collect::<Vec<_>>();
        candidates.sort_unstable_by_key(|func| func.start);
        candidates.dedup_by_key(|func| func.start);
        let id: &[u8] = if command == REPLY { b"reply" } else { b"edit" };
        let wired = candidates
            .iter()
            .filter(|func| handler(ix, func).is_ok_and(|handler| menu_item_runs(ix, id, handler)))
            .collect::<Vec<_>>();
        match wired.as_slice() {
            [func] => Ok(**func),
            _ => Err(format!(
                "message command {command} callbacks: {candidates:?}, wired: {wired:?}"
            )),
        }
    };
    let (reply, edit) = (callback(REPLY)?, callback(EDIT)?);
    let pane_type = pane_type(ix, &edit)?;
    if pane_type != self::pane_type(ix, &reply)? {
        return Err("reply and edit check different pane types".to_owned());
    }
    let (reply, edit) = (handler(ix, &reply)?, handler(ix, &edit)?);
    // The numbers are the enum's order, so the menu's own items confirm them.
    for (id, handler) in [(&b"reply"[..], reply), (b"edit", edit)] {
        if !menu_item_runs(ix, id, handler) {
            return Err(format!(
                "the menu's {:?} item does not run {handler:#x}",
                String::from_utf8_lossy(id)
            ));
        }
    }
    Ok(PaneCommands {
        reply,
        edit,
        pane_type,
        selection_down: selection_down(ix),
        ref_counts: ref_counts(ix, reply),
    })
}

/// Where the `App` keeps its entities' reference counts, from the end of the update the command's
/// `handler` runs: `App::update` flushes the effects, which first takes the dropped entities under
/// the counts' lock.
///
/// ```text
/// handler: call update_entity(app, ..)
/// update_entity: ..; call finish_update(app)      -> call flush_effects(app)
/// flush_effects: mov rsi, [app + REF_COUNTS]; ..; lock cmpxchg [rsi + 0x10], rcx
/// ```
///
/// Only calls handed the `App` as their first argument are followed, and each function counts for
/// the first such lock; all that have one must agree.
fn ref_counts(ix: &Index<'_>, handler: usize) -> Option<usize> {
    /// `update_entity`, `finish_update`, `flush_effects`.
    const DEPTH: usize = 3;
    let app = ix.isa.arg(0)?;
    let mut level = ix.function(handler)?.calls();
    let mut seen = std::collections::HashSet::new();
    let mut found = Vec::new();
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for callee in level {
            if !seen.insert(callee) {
                continue;
            }
            let Some(func) = ix.function(callee).filter(|f| f.start == callee) else {
                continue;
            };
            let steps = func.steps();
            found.extend(locked_field(ix.isa, &steps, app));
            crate::index::flow::follow(ix.isa, &steps, app, |step, holds| {
                if let Op::Call(target) | Op::Jump(target) = step.op
                    && holds(app)
                {
                    next.push(target);
                }
            });
        }
        level = next;
    }
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [at] => Some(*at),
        _ => None,
    }
}

/// The offset of the first field of `entry`'s struct that points at an `Arc` whose value starts
/// with a lock taken right after the pointer is loaded. Offsets inside an entity handle (whose own
/// `Weak` is locked the same way) are passed over: an `App` starts with a longer head.
fn locked_field(isa: Isa, steps: &[Step], entry: Reg) -> Option<usize> {
    /// The strong and weak counts before an `Arc`'s value.
    const VALUE: isize = 0x10;
    /// Steps between the pointer's load and the lock.
    const NEAR: usize = 8;
    const FIELDS: std::ops::Range<isize> = 0x20..0x1000;
    let mut fields = Vec::new();
    crate::index::flow::follow(isa, steps, entry, |step, holds| {
        if let Op::Load {
            reg,
            base,
            offset,
            size: 8,
        } = step.op
            && holds(base)
            && FIELDS.contains(&offset)
            && offset % 8 == 0
        {
            fields.push((step.at, reg, offset));
        }
    });
    fields.into_iter().find_map(|(at, reg, offset)| {
        let from = steps.iter().position(|step| step.at == at)? + 1;
        let mut value = None;
        for step in steps[from..].iter().take(NEAR) {
            match step.op {
                Op::Atomic {
                    base,
                    offset: VALUE,
                } if base == reg => {
                    return usize::try_from(offset).ok();
                }
                Op::Atomic { base, offset: 0 } if value == Some(base) => {
                    return usize::try_from(offset).ok();
                }
                Op::Offset {
                    reg: to,
                    base,
                    offset: VALUE,
                } if base == reg => value = Some(to),
                Op::Call(_) => return None,
                _ => {}
            }
            if step.writes & 1 << reg != 0 {
                return None;
            }
        }
        None
    })
}

#[test]
fn the_counts_field_is_the_first_whose_arc_is_locked_right_after_its_load() {
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };
    let isa = Isa::X86_64 { win64: true };
    let field = |code: &[u8]| {
        let img = image(Format::Pe, code.to_vec());
        let steps = op::decode(&img, isa, BASE, BASE + code.len());
        locked_field(isa, &steps, 1)
    };
    // mov rsi, rcx; mov rax, [rsi+0x40]; mov rsi, [rsi+0x68]; lea rbx, [rsi+0x10];
    // lock cmpxchg [rsi+0x10], rcx
    let flush = [
        0x48, 0x89, 0xce, 0x48, 0x8b, 0x46, 0x40, 0x48, 0x8b, 0x76, 0x68, 0x48, 0x8d, 0x5e, 0x10,
        0xf0, 0x48, 0x0f, 0xb1, 0x4e, 0x10,
    ];
    assert_eq!(field(&flush), Some(0x68));
    // An entity handle's own `Weak` (+8) is not an `App`'s field.
    let mut handle = flush;
    handle[10] = 0x08;
    assert_eq!(field(&handle), None);
    // The strong count (+0) is no lock.
    let mut strong = flush;
    strong[20] = 0x00;
    assert_eq!(field(&strong), None);
}

/// Linux GPUI's selectable text listener, not the editor or the window's event dispatch.
/// The mouse-up listener also checks the left button, but passes a constant click count.
fn selection_down(ix: &Index<'_>) -> Option<usize> {
    if ix.isa != (Isa::X86_64 { win64: false }) || ix.image.format != crate::image::Format::Elf {
        return None;
    }
    ix.source("gpui/src/components/selectable.rs")
        .filter(|f| selection_listener(&f.steps()))
        .one("selectable text mouse down")
        .ok()
        .map(|f| f.start)
}

fn selection_listener(steps: &[Step]) -> bool {
    // System V: (closure, event, phase, window, app). Check the event's left button,
    // saved arguments and phase dispatch before the first call. The same saved event
    // supplies both the word-sized count and Shift in the multi-click branch.
    let mut prologue = steps
        .iter()
        .take(24)
        .take_while(|s| !matches!(s.op, Op::Call(_)));
    let button = Op::CmpMem {
        base: 6,
        offset: 16,
        size: 1,
        value: 2,
    };
    let Some(event) = prologue.clone().find_map(|s| match s.op {
        Op::Move { src: 6, dst } => Some(dst),
        _ => None,
    }) else {
        return false;
    };
    if !prologue.clone().any(|s| s.op == button)
        || ![1, 8].iter().all(|arg| {
            prologue
                .clone()
                .any(|s| matches!(s.op, Op::Move { src, .. } if src == *arg))
        })
        || !prologue.any(|s| matches!(s.native, Native::X86(iced_x86::Mnemonic::Test)))
    {
        return false;
    }
    steps.windows(5).any(|w| {
        let Op::Load {
            reg,
            base,
            offset: 8,
            size: 8,
        } = w[0].op
        else {
            return false;
        };
        base == event
            && w[1].op == (Op::Cmp { reg, value: 1 })
            && w[2..].iter().any(
                |s| matches!(s.op, Op::Load { base, offset: 19, size: 1, .. } if base == event),
            )
    })
}

#[test]
fn only_the_selector_reading_count_and_shift_from_the_saved_down_event_matches() {
    use crate::{
        image::Format,
        index::{
            op,
            test_image::{BASE, image},
        },
    };
    // Synthetic System V listener with a left-button check, saved arguments, phase
    // branch and the two event reads. A constant count (as on mouse-up) is not enough.
    let code = [
        0x80, 0x7e, 0x10, 0x02, // cmp byte [rsi+16], 2
        0x49, 0x89, 0xcd, // mov r13, rcx
        0x4d, 0x89, 0xc4, // mov r12, r8
        0x48, 0x89, 0xf3, // mov rbx, rsi
        0x84, 0xd2, 0x74, 0x01, 0x90, // test dl, dl; jz past nop
        0x48, 0x8b, 0x43, 0x08, // mov rax, [rbx+8]
        0x48, 0x83, 0xf8, 0x01, // cmp rax, 1
        0x0f, 0x95, 0xc0, 0xf6, 0xd0, // setne al; not al
        0x0f, 0xb6, 0x53, 0x13, // movzx edx, byte [rbx+19]
    ];
    let matches = |bytes: &[u8]| {
        let img = image(Format::Elf, bytes.to_vec());
        selection_listener(&op::decode(
            &img,
            Isa::X86_64 { win64: false },
            BASE,
            BASE + bytes.len(),
        ))
    };
    assert!(matches(&code));
    for index in [2, 21, 25, code.len() - 1] {
        let mut other = code;
        other[index] += 1;
        assert!(!matches(&other));
    }
}

/// Whether some menu builds its item with id `id` around a click handler that
/// calls `handler`.
///
/// The closure's vtable, whose `call` slot calls the handler, is loaded a few
/// small calls below the item's constructor, and the builder names the item
/// right after constructing it, by a literal or through the actions' id
/// function:
///
/// ```text
/// call item_ctor; ..; lea r8, ["reply"]; mov r9d, 5; call with_id
/// call item_ctor; jmp tail; .. tail: mov edi, r13d; call action_id; ..
/// ```
///
/// 2498 builds them in `MessageContextMenu` itself, 100825 in a helper it
/// calls (Windows, macOS) or a closure over `MessageAction`s (Linux).
fn menu_item_runs(ix: &Index<'_>, id: &[u8], handler: usize) -> bool {
    item_sites(ix, handler)
        .iter()
        .any(|(builder, at)| item_id(ix, builder, *at).as_deref() == Some(id))
}

/// The calls to the constructors of items whose click closure calls
/// `handler`, as each builder's flat step index.
fn item_sites<'ix>(ix: &'ix Index<'_>, handler: usize) -> Vec<(Func<'ix>, usize)> {
    const SLOTS: [usize; 3] = [0x18, 0x20, 0x28];
    const DEPTH: usize = 3;
    const SMALL: usize = 0x200;
    let Some(handler) = ix.function(handler) else {
        return Vec::new();
    };
    let mut level = handler
        .callers()
        .iter()
        .flat_map(|call| ix.image.pointers_to(call.start))
        .flat_map(|slot| SLOTS.iter().filter_map(move |&at| slot.checked_sub(at)))
        .flat_map(|vtable| {
            ix.loaders(vtable..vtable + 1)
                .iter()
                .copied()
                .collect::<Vec<_>>()
        })
        .filter(|loader| loader.size() <= SMALL)
        .collect::<Vec<_>>();
    let mut sites = Vec::new();
    for _ in 0..DEPTH {
        let mut next = Vec::new();
        for func in &level {
            for caller in func.callers().iter() {
                if caller.size() <= SMALL {
                    next.push(*caller);
                    continue;
                }
                let steps = caller.flat_steps();
                sites.extend(
                    steps
                        .iter()
                        .enumerate()
                        .filter(|(_, step)| step.op == Op::Call(func.start))
                        .map(|(at, _)| (*caller, at)),
                );
            }
        }
        next.sort_unstable_by_key(|func| func.start);
        next.dedup_by_key(|func| func.start);
        level = next;
    }
    sites.sort_unstable_by_key(|(func, at)| (func.start, *at));
    sites.dedup_by_key(|(func, at)| (func.start, *at));
    sites
}

/// The id the item constructed at `builder`'s step `at` is named: from the
/// first call after it that is handed a literal id or calls an id function
/// with an action number, following jumps to a shared tail.
fn item_id(ix: &Index<'_>, builder: &Func<'_>, at: usize) -> Option<Vec<u8>> {
    /// Steps before the constructor that set the action number.
    const BEFORE: usize = 16;
    const AFTER: usize = 24;
    let (value, len) = (ix.isa.slot_arg(1)?, ix.isa.slot_arg(2)?);
    let action = ix.isa.arg(0)?;
    let steps = builder.flat_steps();
    let mut path = steps[at.saturating_sub(BEFORE)..=at].to_vec();
    let mut next = at + 1;
    while path.len() < BEFORE + AFTER {
        let Some(step) = steps.get(next) else {
            break;
        };
        match step.op {
            Op::Jump(target) if (builder.start..builder.end).contains(&target) => {
                next = steps.iter().position(|step| step.at == target)?;
            }
            _ => {
                path.push(*step);
                next += 1;
            }
        }
    }
    let ctor = path.iter().position(|step| step.at == steps[at].at)?;
    let regs = crate::locate::regs_of(ix, &path);
    let named = path
        .iter()
        .enumerate()
        .skip(ctor + 1)
        .find_map(|(index, step)| {
            let Op::Call(callee) = step.op else {
                return None;
            };
            if let (Val::Addr(text), Val::Imm(size)) = (
                regs[index][usize::from(value)],
                regs[index][usize::from(len)],
            ) {
                return ix
                    .image
                    .read(text, usize::try_from(size).ok()?)
                    .map(<[u8]>::to_vec);
            }
            match regs[index][usize::from(action)] {
                Val::Imm(number) => action_id(ix, callee, usize::try_from(number).ok()?),
                _ => None,
            }
        });
    named.or_else(|| {
        // Canary 2.0.101584 switches on the action's byte, builds each case's item, and names it
        // in one shared tail that hands the id function the action itself: the case's number is
        // the action's.
        let number = case_of(ix, builder, steps[at].at)?;
        let callee = path.iter().skip(ctor + 1).find_map(|step| match step.op {
            Op::Call(callee) => Some(callee),
            _ => None,
        })?;
        action_id(ix, callee, number)
    })
}

/// The number of the case of `func`'s jump table whose code holds `site`: the case whose
/// target is the last one at or before it, when exactly one number picks that target.
fn case_of(ix: &Index<'_>, func: &Func<'_>, site: usize) -> Option<usize> {
    const CASES: usize = 256;
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return None;
    }
    let table = jump_table(&func.steps())?;
    let mut targets = Vec::new();
    for index in 0..CASES {
        let Some(offset) = ix.image.read(table + 4 * index, 4) else {
            break;
        };
        let offset = i32::from_le_bytes(offset.try_into().ok()?);
        let Some(target) = table.checked_add_signed(isize::try_from(offset).ok()?) else {
            break;
        };
        if !(func.start..func.end).contains(&target) {
            break;
        }
        targets.push(target);
    }
    let case = targets.iter().copied().filter(|&t| t <= site).max()?;
    let mut numbers = targets.iter().enumerate().filter(|&(_, &t)| t == case);
    let (number, _) = numbers.next()?;
    numbers.next().is_none().then_some(number)
}

/// The table an x86 switch indexes: an address loaded right before an indexed 4-byte load from it.
fn jump_table(steps: &[Step]) -> Option<usize> {
    steps.iter().enumerate().find_map(|(at, step)| {
        let Op::Addr { reg, target } = step.op else {
            return None;
        };
        steps[at + 1..]
            .iter()
            .take(3)
            .any(|step| {
                matches!(step.op, Op::LoadIndexed { base, scale: 4, size: 4, .. } if base == reg)
            })
            .then_some(target)
    })
}

/// What `func`, an action's id function, returns for action `number`: the
/// `&'static str` the case its jump table picks returns. x86 tables hold each
/// case's offset from the table as an `i32`.
fn action_id(ix: &Index<'_>, func: usize, number: usize) -> Option<Vec<u8>> {
    const CASES: usize = 256;
    const LONGEST: u64 = 64;
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return None;
    }
    // A leaf id function may have no unwind entry (Canary 2.0.101584): its cases then lie
    // within a short reach of its start.
    const LEAF: usize = 0x200;
    let (start, end) = match ix.function(func) {
        Some(func) => (func.start, func.end),
        None => (func, func.checked_add(LEAF)?),
    };
    let steps = crate::index::op::decode(ix.image, ix.isa, start, end);
    let table = jump_table(&steps)?;
    if number >= CASES {
        return None;
    }
    let mut case = None;
    for index in 0..=number {
        let offset = i32::from_le_bytes(ix.image.read(table + 4 * index, 4)?.try_into().ok()?);
        let target = table.checked_add_signed(isize::try_from(offset).ok()?)?;
        if !(start..end).contains(&target) {
            return None;
        }
        case = Some(target);
    }
    // The case's own steps up to its `ret`, through jumps to a tail it shares with other cases
    // (Canary 2.0.101584 sets the pointer, jumps, and sets the length there).
    let mut block = Vec::new();
    let mut from = case?;
    while block.len() < 8 {
        let steps = crate::index::op::decode(ix.image, ix.isa, from, end);
        let mut jumped = false;
        for step in steps.into_iter().take(8 - block.len()) {
            match step.op {
                Op::Jump(target) if (start..end).contains(&target) => {
                    from = target;
                    jumped = true;
                    break;
                }
                Op::Ret => {
                    block.push(step);
                    break;
                }
                _ => block.push(step),
            }
        }
        if !jumped {
            break;
        }
    }
    let ret = block.iter().position(|step| step.op == Op::Ret)?;
    let regs = crate::locate::regs_of(ix, &block[..=ret]);
    // A `&str` comes back in the first two return registers.
    let (Val::Addr(text), Val::Imm(size @ 1..=LONGEST)) = (regs[ret][0], regs[ret][2]) else {
        return None;
    };
    ix.image
        .read(text, usize::try_from(size).ok()?)
        .map(<[u8]>::to_vec)
}

/// Whether `func` calls `shim` with `command` in the second argument. A
/// short arm64 shim is inlined into the flattened steps, which then reach
/// its first instruction in place of the call. The function's last action
/// can also be a tail jump straight into `shim` instead of a `call`.
///
/// 101441 merges every menu action's callback into one shared function: a
/// jump table sets a per-action register to its own literal and jumps into
/// one shared tail that moves it into the argument register and tail-calls
/// `shim`. A single forward walk would meet all of the table's arms at that
/// tail and conclude the register could be anything, so this instead walks
/// backward from each call to `shim` over plain register copies
/// (`Op::Move`), and where a point has several such arms jumping in, checks
/// each on its own rather than merging them.
fn passes(ix: &Index<'_>, func: &Func<'_>, shim: usize, command: u64) -> bool {
    let Some(arg) = ix.isa.arg(1) else {
        return false;
    };
    let steps = func.flat_steps();
    let index_of = |addr: usize| steps.binary_search_by_key(&addr, |step| step.at).ok();
    // Every jump or branch's target index, with the indices of the steps
    // that reach it that way (a switch's arms share one target, a loop's
    // back edge is harmless here since the search below cannot revisit a
    // register at a step it has already queued).
    let mut joins = HashMap::<usize, Vec<usize>>::new();
    for (at, step) in steps.iter().enumerate() {
        if let Op::Jump(target) | Op::Branch(target) = step.op
            && let Some(into) = index_of(target)
        {
            joins.entry(into).or_default().push(at);
        }
    }
    let reaches_shim = |step: &Step| {
        matches!(step.op, Op::Call(target) | Op::Jump(target) if target == shim) || step.at == shim
    };
    let call_sites = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| reaches_shim(step))
        .map(|(at, _)| at);
    call_sites.into_iter().any(|call_at| {
        let mut seen = std::collections::HashSet::<(Reg, usize)>::new();
        let mut work = vec![(arg, call_at)];
        while let Some((reg, before)) = work.pop() {
            if !seen.insert((reg, before)) {
                continue;
            }
            let mut at = before;
            loop {
                if let Some(preds) = joins.get(&at) {
                    work.extend(preds.iter().map(|&pred| (reg, pred + 1)));
                    // A join's own step still falls through from `at - 1`
                    // when that step does not itself end execution; this
                    // loop keeps scanning it below. Otherwise there is no
                    // further physical predecessor to this arm.
                    if at == 0 || matches!(steps[at - 1].op, Op::Jump(_) | Op::Ret) {
                        break;
                    }
                }
                let Some(prior) = at.checked_sub(1) else {
                    break;
                };
                at = prior;
                match steps[at].op {
                    Op::Imm { reg: set, value } if set == reg => {
                        if value == command {
                            return true;
                        }
                        break;
                    }
                    Op::Move { dst, src } if dst == reg => {
                        work.push((src, at));
                        break;
                    }
                    _ if steps[at].writes & (1 << reg) != 0 => break,
                    _ => {}
                }
            }
        }
        false
    })
}

/// The 16 bytes the callback compares the pane's type with.
fn pane_type(ix: &Index<'_>, callback: &Func<'_>) -> Found<[u8; 16]> {
    if ix.isa == Isa::Aarch64 {
        return built_type(ix, callback);
    }
    let target = callback
        .steps()
        .iter()
        .find_map(|step| match step.op {
            Op::Global {
                target,
                store: false,
            } => Some(target),
            _ => None,
        })
        .ok_or("pane command callback reads no type")?;
    ix.image
        .read(target, 16)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| "pane type unreadable".to_owned())
}

/// The handler loading the closure vtable whose `call_mut` is `callback`
/// (its `call_once` is a jump to it).
fn handler(ix: &Index<'_>, callback: &Func<'_>) -> Found<usize> {
    const CALL_MUT: usize = 0x20;
    let vtables = ix
        .image
        .pointers_to(callback.start)
        .into_iter()
        .filter_map(|slot| slot.checked_sub(CALL_MUT))
        .filter(|&vtable| {
            ix.image
                .read_usize(vtable + 0x10)
                .is_some_and(|align| align.is_power_of_two() && align <= 16)
        })
        .collect::<Vec<_>>();
    let vtable = match vtables.as_slice() {
        [vtable] => *vtable,
        vtables => return Err(format!("pane command vtables: {vtables:x?}")),
    };
    ix.loaders(vtable..vtable + 1)
        .one("pane command handler")
        .map(|func| func.start)
}

/// The pane type an arm64 callback builds as two `movz` + three `movk`
/// halves, in its own steps or, on 100825, in an outlined stub too long to
/// inline into them. The compare doesn't order them, so the order is the one
/// whose 16 bytes the image also keeps as data.
fn built_type(ix: &Index<'_>, callback: &Func<'_>) -> Found<[u8; 16]> {
    /// The longest stub looked into, 16 instructions.
    const STUB: usize = 0x40;
    let stubs = callback
        .calls()
        .into_iter()
        .filter_map(|callee| ix.function(callee))
        .filter(|stub| stub.size() <= STUB)
        .map(|stub| stub.steps());
    let mut halves = Vec::new();
    for steps in std::iter::once(callback.flat_steps()).chain(stubs) {
        halves.extend(moved_halves(&steps));
    }
    let mut types = Vec::new();
    for &low in &halves {
        for &high in halves.iter().filter(|&&high| high != low) {
            let mut bytes = [0; 16];
            bytes[..8].copy_from_slice(&low.to_le_bytes());
            bytes[8..].copy_from_slice(&high.to_le_bytes());
            if !ix.text(&bytes).is_empty() {
                types.push(bytes);
            }
        }
    }
    types.sort_unstable();
    types.dedup();
    one("pane type", &types)
}

/// The 64-bit values `steps` build with a `movz` and three `movk`s.
fn moved_halves(steps: &[Step]) -> Vec<u64> {
    let mut regs = [(0u64, 0u8); 32];
    let mut halves = Vec::new();
    for step in steps {
        match step.native {
            Native::Arm64(Insn::MovZ {
                rd,
                imm,
                wide: true,
            }) => regs[usize::from(rd)] = (imm, 1),
            Native::Arm64(Insn::MovK {
                rd,
                imm,
                shift,
                wide: true,
            }) => {
                let (value, set) = &mut regs[usize::from(rd)];
                *value = *value & !(0xFFFF << shift) | u64::from(imm) << shift;
                *set += 1;
                if *set == 4 {
                    halves.push(*value);
                }
            }
            _ => {
                for (reg, slot) in regs.iter_mut().enumerate() {
                    if step.writes & 1 << reg != 0 {
                        *slot = (0, 0);
                    }
                }
            }
        }
    }
    halves
}
