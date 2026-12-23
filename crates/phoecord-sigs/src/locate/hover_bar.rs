//! The message hover bar's builder, wrapper and native button builder (P.96).
//!
//! On Phoenix 2.0.x the hover bar is a Phoenix node row built by
//! `build(state, row, animate) -> Node` (the function that calls the "hover-bar-more" button
//! builder). It appends native buttons with `append(row, button)` and wraps the row with
//! `wrap(content, opacity) -> Node`, which gives the container the element id `"hover-bar"`.
//! The native button builder takes `(context, key, key_len, icon, label, action, ...)` and returns
//! a node handle.
//!
//! The locator anchors on the exact string literals `"hover-bar"` and `"hover-bar-more"`; the
//! rest is read from the call graph of those two functions. x86-64 only: the node ABI is checked
//! apart for Win64 and System V, and without it nothing is put into the bar.

use super::favorite_media::{
    self,
    flow::{Abi, decode},
    returning_calls,
};
use crate::{
    Found,
    index::{Index, Isa, Op, Value},
    one,
};
use iced_x86::Register;

/// The container's element id, the exact literal (not `hover-bar-more` or `hover-bar-reply`).
const HOVER_BAR: &[u8] = b"hover-bar";
/// The More button's element id, unique to its builder.
const HOVER_BAR_MORE: &[u8] = b"hover-bar-more";
/// The message id in the state both builders take, copied into the native buttons' context.
const STATE_MESSAGE: isize = 0x58;
/// The keyed component the loader makes room for.
const COMPONENT_SIZE: usize = 0x168;

/// Where the hover bar is built and how to add a native button to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HoverBar {
    /// Constructor and both name setters used by the wrapper, only on the verified
    /// node ABI. Never treat a Phoenix node as a GPUI Div.
    #[serde(default)]
    pub mount: Option<[usize; 3]>,
    /// Keyed GPUI component constructor, consuming node push and node fallback boxer (Win64).
    #[serde(default)]
    pub component: Option<[usize; 3]>,
    /// Keyed GPUI component constructor that boxes the fallback node it is given, and the
    /// consuming node push (System V).
    #[serde(default)]
    pub node_component: Option<[usize; 2]>,
    /// `fn(state, row, animate) -> Node`: the hover bar builder.
    pub build: usize,
    /// `fn(content, opacity) -> Node`: wraps the content row in the `"hover-bar"` container.
    pub wrap: usize,
    /// `fn(context, key, key_len, icon, label, action, ..) -> Node`: one native button.
    pub button: usize,
    /// `fn(row: Node, child: Node) -> Node`: appends a button to the row, consuming both.
    pub append: usize,
}

/// Locates the hover bar's builder, wrapper, native button builder and append helper.
pub fn hover_bar(ix: &Index<'_>) -> Found<HoverBar> {
    let more_lit = one("hover bar more literal", &ix.literal_bases(HOVER_BAR_MORE))?;
    let more = ix
        .flat_loaders(more_lit..more_lit + 1)
        .one("hover bar more builder")?
        .start;

    // The container id is the `hover-bar` literal that is not a button id (`hover-bar-more`,
    // `hover-bar-reply`), loaded by a function whose caller also calls the More builder.
    let mut wraps = Vec::new();
    for base in ix.literal_bases(HOVER_BAR) {
        let exact = ix
            .image
            .read(base, HOVER_BAR.len() + 1)
            .is_some_and(|bytes| {
                bytes[..HOVER_BAR.len()] == *HOVER_BAR && bytes[HOVER_BAR.len()] != b'-'
            });
        if !exact {
            continue;
        }
        for loader in ix.flat_loaders(base..base + 1) {
            let called_from_build = loader.callers().iter().any(|caller| {
                ix.func(caller.start)
                    .is_ok_and(|f| f.calls().contains(&more))
            });
            if called_from_build {
                wraps.push(loader.start);
            }
        }
    }
    let wrap = one("hover bar wrap", &wraps)?;

    let wrap_func = ix.func(wrap)?;
    let more_func = ix.func(more)?;
    let wrap_calls = wrap_func.calls();
    let more_calls = more_func.calls_at();

    // The builder is the caller of `wrap` that calls the More button builder.
    let build = wrap_func
        .callers()
        .filter(|caller| {
            ix.func(caller.start)
                .is_ok_and(|f| f.calls().contains(&more))
        })
        .one("hover bar build")?
        .start;

    // The More builder calls the i18n lookup, the native button builder, `Div::id` and `append`.
    // Only the native button builder is not also called by `wrap`.
    let button = one(
        "hover bar button",
        &more_calls
            .iter()
            .map(|&(_, callee)| callee)
            .filter(|callee| !wrap_calls.contains(callee))
            .collect::<Vec<_>>(),
    )?;

    // The last call of the More builder (and of `wrap`) is `append(row, child)`.
    let append = more_calls
        .last()
        .map(|&(_, callee)| callee)
        .ok_or("the More builder calls nothing")?;

    // `Div::id` is the call right after the native button builder in the More builder.
    let button_pos = more_calls
        .iter()
        .position(|&(_, callee)| callee == button)
        .ok_or("the native button call is missing")?;
    let set_id = more_calls
        .get(button_pos + 1)
        .map(|&(_, callee)| callee)
        .ok_or("the Div::id call is missing")?;
    let (mount, component, node_component) = if ix.isa == (Isa::X86_64 { win64: false }) {
        let mount = sysv_mount(ix, build, wrap, append, set_id);
        let component = mount.and_then(|m| sysv_component(ix, append, m[1]));
        (mount, None, component)
    } else {
        let mount = node_mount(ix, build, wrap, append, set_id);
        let component = mount.and_then(|m| component_mount(ix, append, m[1]));
        (mount, component, None)
    };
    Ok(HoverBar {
        mount,
        component,
        node_component,
        build,
        wrap,
        button,
        append,
    })
}

/// [`node_mount`] for System V: the same two branches, setters and child list, read from the
/// decoded steps, since the registers differ from build to build.
fn sysv_mount(
    ix: &Index<'_>,
    build: usize,
    wrap: usize,
    append: usize,
    set_id: usize,
) -> Option<[usize; 3]> {
    let wrap_func = ix.func(wrap).ok()?;
    let calls = wrap_func.calls();
    let [new, name, test, ..] = calls.as_slice() else {
        return None;
    };
    if *test != set_id || *name == set_id || !calls.contains(&append) {
        return None;
    }
    let state = ix.isa.arg(0)?;
    let reads_message = |start: usize| {
        ix.func(start).is_ok_and(|f| {
            f.head(24).iter().any(|s| {
                matches!(s.op, Op::Load { base, offset: STATE_MESSAGE, size: 8, .. } if base == state)
            })
        })
    };
    let branch = wrap_func.callers().iter().find(|f| f.start != build)?.start;
    let goes_to_branch = ix
        .func(build)
        .ok()?
        .steps()
        .iter()
        .any(|s| matches!(s.op, Op::Jump(to) | Op::Call(to) if to == branch));
    // `append` makes the row unique, then pushes the child into its list.
    let [_, push] = returning_calls(ix.func(append).ok()?)[..] else {
        return None;
    };
    let push = ix.func(push).ok()?;
    let list = push.steps();
    let stores = |start: usize, at: isize| {
        ix.func(start).is_ok_and(|f| {
            f.steps().iter().any(
                |s| matches!(s.op, Op::Store { value: Value::Reg(_), offset, size: 8, .. } if offset == at),
            )
        })
    };
    let name = ix.func(*name).ok()?;
    let marks_name = ix
        .image
        .read(name.start, name.size())?
        .windows(7)
        .any(|w| w == [0x80, 0xa0, 0xfc, 0, 0, 0, 0xfb]);
    (favorite_media::pooled(ix, *new)
        && reads_message(build)
        && reads_message(branch)
        && goes_to_branch
        && spills_first_float(ix, wrap)?
        && list
            .iter()
            .any(|s| matches!(s.op, Op::Offset { offset: 0xb0, .. }))
        && list.iter().any(|s| {
            matches!(
                s.op,
                Op::Load {
                    offset: 0xd0,
                    size: 8,
                    ..
                }
            )
        })
        && shifts_by(ix, push.start, 5)?
        && stores(set_id, 0x70)
        && stores(set_id, 0x78)
        && marks_name)
        .then_some([*new, name.start, *test])
}

/// Whether `func` keeps its first float argument before it calls anything: the wrapper's opacity.
fn spills_first_float(ix: &Index<'_>, func: usize) -> Option<bool> {
    let code = decode(ix, ix.function(func)?)?;
    Some(
        code.iter()
            .take_while(|i| !i.is_call_near() && !i.is_call_near_indirect())
            .any(|i| (0..i.op_count()).any(|n| n > 0 && i.op_register(n) == Register::XMM0)),
    )
}

/// Whether `func` scales an index by `1 << bits`: the size of a child in the list.
fn shifts_by(ix: &Index<'_>, func: usize, bits: u8) -> Option<bool> {
    let code = decode(ix, ix.function(func)?)?;
    Some(
        code.iter()
            .any(|i| i.mnemonic() == iced_x86::Mnemonic::Shl && i.immediate8() == bits),
    )
}

/// [`component_mount`] for System V. The constructor taking a node as the fallback boxes it
/// itself, so there is no boxer to find.
fn sysv_component(ix: &Index<'_>, append: usize, name: usize) -> Option<[usize; 2]> {
    let path = favorite_media::backend_component(ix).ok()?;
    let common = returning_calls(ix.func(append).ok()?);
    let push = ix.func(path.push).ok()?;
    // Box the component, then exactly what `append` does.
    if common.len() != 2
        || returning_calls(push).get(1..)? != common
        || favorite_media::element_size(ix, path.push).ok()? != COMPONENT_SIZE
        || !push.steps().iter().any(|s| {
            matches!(
                s.op,
                Op::Store {
                    value: Value::Imm(10),
                    size: 4,
                    ..
                }
            )
        })
    {
        return None;
    }
    let make = favorite_media::node_component(ix, Abi::of(ix.isa).ok()?, path.keyed).ok()?;
    // Both take their key as the node's name setter does.
    let key = *ix.func(name).ok()?.calls().first()?;
    if *returning_calls(ix.func(make).ok()?).first()? != key {
        return None;
    }
    // The renderer returns its element through a slot: its captures are the second argument.
    let render = ix.func(ix.image.read_usize(path.vtable + 40)?).ok()?;
    let captures = ix.isa.arg(1)?;
    let reads_captures = render
        .head(24)
        .iter()
        .any(|s| matches!(s.op, Op::Load { base, offset, .. } if base == captures && offset > 0));
    let writes_element = returning_calls(render).iter().rev().take(3).any(|&callee| {
        let head = ix.func(callee).ok().and_then(|f| match f.head(1).first() {
            Some(s) => match s.op {
                Op::Jump(to) => Some(to),
                _ => Some(callee),
            },
            None => None,
        });
        head.and_then(|at| {
            let f = ix.func(at).ok()?;
            Some(returns_element(ix.image.read(at, f.size())?, Register::RDI))
        })
        .unwrap_or(false)
    });
    (reads_captures && writes_element).then_some([make, path.push])
}

/// Match both branches of the Win64 action builder. The loaded message is
/// captured by the native action context. The opacity is the second wrap
/// argument. append consumes two node handles and returns the unique owner.
fn node_mount(
    ix: &Index<'_>,
    build: usize,
    wrap: usize,
    append: usize,
    set_id: usize,
) -> Option<[usize; 3]> {
    let calls = ix.func(wrap).ok()?.calls();
    let [new, name, test, ..] = calls.as_slice() else {
        return None;
    };
    if *test != set_id || *name == set_id || !calls.contains(&append) {
        return None;
    }
    let body = |address| {
        let f = ix.func(address).ok()?;
        ix.image.read(address, f.size())
    };
    let has = |bytes: &[u8], pat: &[u8]| bytes.windows(pat.len()).any(|w| w == pat);
    let load = &[0x48, 0x8b, 0x79, 0x58][..]; // mov rdi,[rcx+58h]
    let branch = ix
        .func(wrap)
        .ok()?
        .callers()
        .iter()
        .find(|f| f.start != build)?
        .start;
    let push = *ix.func(append).ok()?.calls().get(1)?;
    let inner = body(push)?;
    (has(body(build)?.get(..80)?, load)
        && has(body(branch)?.get(..64)?, &[0x48, 0x8b, 0x41, 0x58])
        && ix.func(build).ok()?.calls().contains(&branch)
        && has(body(wrap)?.get(..50)?, &[0x0f, 0x28, 0xf1])
        // Stable stores ptr/len directly. Canary stores a tagged static string.
        && ((has(body(set_id)?, &[0x48, 0x89, 0x78, 0x70]) && has(body(set_id)?, &[0x48,0x89,0x70,0x78]))
            || (has(body(set_id)?, &[0xc6,0x45,0xc8,0x18]) && has(body(set_id)?, &[0x4c,0x89,0x45,0xd8]) && has(body(set_id)?, &[0x48,0x83,0xc1,0x60])))
        && has(body(*name)?, &[0x80, 0xa0, 0xfc, 0, 0, 0, 0xfb])
        && has(inner, &[0x48, 0x8d, 0xbe, 0xb0, 0, 0, 0])
        && has(inner, &[0x48, 0x8b, 0x81, 0xd0, 0, 0, 0])
        && has(inner, &[0x49, 0xc1, 0xe0, 5]))
    .then_some([*new, *name, *test])
}

// Compare both data flows, rather than treating a test id on a container as a
// GPUI ElementId. On these Win64 clients append stores a tag-0 node handle.
// Only the component push stores the boxed tag-10 element with its renderer.
fn component_mount(ix: &Index<'_>, append: usize, name: usize) -> Option<[usize; 3]> {
    let path = favorite_media::backend_component(ix).ok()?;
    let body = |address| {
        let f = ix.func(address).ok()?;
        ix.image.read(address, f.size())
    };
    let has = |bytes: &[u8], pat: &[u8]| bytes.windows(pat.len()).any(|w| w == pat);
    let common = ix.func(append).ok()?.calls();
    let push = ix.func(path.push).ok()?.calls();
    let bytes = body(path.push)?;
    if common.len() != 2
        || push.get(2..)? != common
        || bytes.len() != 168
        || !has(bytes, &[0x41, 0xb8, 0x68, 1, 0, 0])
        || !has(bytes, &[0xc7, 0x02, 10, 0, 0, 0, 0x48, 0x89, 0x72, 8])
    {
        return None;
    }
    let keyed = body(path.keyed)?;
    let calls = ix.func(path.keyed).ok()?.calls();
    let key = *ix.func(name).ok()?.calls().first()?;
    let render = ix.image.read_usize(path.vtable + 40)?;
    if keyed.len() != 137
        || calls.len() != 2
        || calls[0] != key
        || !has(keyed, &[0x48, 0x8b, 0x55, 0x48])
        || !has(keyed, &[0x48, 0x89, 0x4e, 8, 0x48, 0x89, 0x7e, 0x10])
        || !has(keyed, &[0x48, 0x89, 0x86, 0x60, 1, 0, 0])
        || !has(
            body(render)?.get(..128)?,
            &[0x48, 0x8b, 0x82, 0xd8, 4, 0, 0],
        )
    {
        return None;
    }
    // The last normal render call before temporary cleanup returns the erased
    // element via an output pointer. Follow the actual tail jump (the padding
    // between adjacent functions differs between Stable and Canary).
    let calls = ix.func(render).ok()?.calls();
    let thunk = *calls.get(calls.len().checked_sub(3)?)?;
    let jump = ix.image.read(thunk, 5)?;
    if jump[0] != 0xe9 {
        return None;
    }
    let convert =
        (thunk + 5).checked_add_signed(i32::from_le_bytes(jump[1..].try_into().ok()?) as isize)?;
    if !returns_element(body(convert)?, Register::RCX) {
        return None;
    }
    // Win64 duplicates the fallback converters across codegen units. They
    // must all resolve to ONE node boxer. Do not select an arbitrary copy.
    let mut boxers = Vec::new();
    for caller in ix.func(key).ok()?.callers() {
        let Ok(f) = ix.func(caller.start) else {
            continue;
        };
        if f.size() != 241 {
            continue;
        }
        let calls = f.calls();
        let [key_fn, boxer, _] = calls.as_slice() else {
            continue;
        };
        if *key_fn != key {
            continue;
        }
        let b = body(*boxer)?;
        if b.len() == 98
            && has(b, &[0xb9, 8, 0, 0, 0, 0xba, 8, 0, 0, 0])
            && has(
                b,
                &[
                    0x48, 0x89, 0x38, 0x48, 0x89, 0x46, 8, 0x48, 0xc7, 6, 5, 0, 0, 0,
                ],
            )
        {
            boxers.push(*boxer);
        }
    }
    boxers.sort_unstable();
    boxers.dedup();
    let [boxer] = boxers.as_slice() else {
        return None;
    };
    Some([path.keyed, path.push, *boxer])
}

// An AnyElement return initializes four words, including the final zero
// following the dynamic element's vtable. Only inspect the normal path.
fn returns_element(code: &[u8], slot: Register) -> bool {
    use iced_x86::{Decoder, Mnemonic, OpKind};
    let mut out = Register::None;
    let mut fields = 0;
    for ins in Decoder::new(64, code, 0) {
        if ins.mnemonic() == Mnemonic::Ret {
            return fields == 15;
        }
        if ins.mnemonic() != Mnemonic::Mov {
            continue;
        }
        if out == Register::None && ins.op0_kind() == OpKind::Register && ins.op1_register() == slot
        {
            out = ins.op0_register();
        }
        if out != Register::None
            && ins.op0_kind() == OpKind::Memory
            && ins.memory_base() == out
            && ins.memory_index() == Register::None
        {
            let at = ins.memory_displacement64();
            if at <= 24 && at.is_multiple_of(8) {
                fields |= 1 << (at / 8);
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `mov r14, rdi`, the four words of an `AnyElement` through `r14`, `mov rax, r14; ret`, as
    /// Linux Phoenix writes them.
    #[test]
    fn an_element_is_returned_through_the_abis_own_slot() {
        let code = [
            0x49, 0x89, 0xfe, // mov r14, rdi
            0x49, 0x89, 0x1e, // mov [r14], rbx
            0x49, 0x89, 0x46, 0x08, // mov [r14+8], rax
            0x49, 0x89, 0x46, 0x10, // mov [r14+10h], rax
            0x49, 0xc7, 0x46, 0x18, 0, 0, 0, 0, // mov qword [r14+18h], 0
            0x4c, 0x89, 0xf0, // mov rax, r14
            0xc3,
        ];
        assert!(returns_element(&code, Register::RDI));
        assert!(!returns_element(&code, Register::RCX));
        // Without the last word it is some other value.
        let short = [&code[..14], &code[22..]].concat();
        assert!(!returns_element(&short, Register::RDI));
    }
}
