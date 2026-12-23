//! The chat autocomplete's emoji suggestions: the step that collects the emoji search's matches
//! into suggestions, and how a match tells a custom (server) emoji from a Unicode one.
//!
//! The composer's autocomplete builder (the one function of `composer_autocomplete_query.rs`
//! that compares the typed character with `#`, `:` and `@`) runs an emoji search for `:` and
//! hands its matches, a `Vec` of mention suggestions, to a collect step: a loop over the
//! `vec::IntoIter` of those matches that turns each into an emoji suggestion. The converter
//! asks one small helper for the match's emoji id: `Some` only when the match's `kind` byte is
//! the emoji kind and its `Option<u64>` id tag is set, which only a custom emoji has.
//!
//! Taking a custom emoji out of the iterator before the collect step runs leaves the builder to
//! make everything from the shorter list: its suggestion list, the section boundaries it derives
//! from it, and the selected row, which it clamps to the list it built. Filtering the builder's
//! returned state instead would leave the last two pointing into the longer list.
//!
//! Where the build still has the `AutocompleteItem` serde serializer, its `kind`, `emoji`
//! variant and `id` must agree with what the helper's code says.

use std::collections::{BTreeMap, BTreeSet};

use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{Func, Index, Op},
    locate::serde_layout,
    one,
};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Autocomplete {
    /// The composer's autocomplete builder, which calls [`Autocomplete::collect`].
    pub build: usize,
    /// The collect step: `collect(out, iter)` with the matches' `vec::IntoIter` second.
    pub collect: usize,
    /// The iterator's read cursor, a pointer to the next match.
    pub ptr: usize,
    /// The iterator's end pointer.
    pub end: usize,
    /// One match's size, the collect step's stride.
    pub item_size: usize,
    /// The match's `kind` byte.
    pub kind: usize,
    /// The `kind` an emoji match has.
    pub emoji: u8,
    /// The match's `id` tag, a byte whose low bit is set when the match has an id: a custom
    /// emoji has one, a Unicode emoji none.
    pub id: usize,
}

/// What the emoji id helper reads of a match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EmojiId {
    kind: usize,
    emoji: u8,
    id: usize,
}

/// The `vec::IntoIter` loop of a collect step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Loop {
    ptr: usize,
    end: usize,
    stride: usize,
}

pub fn autocomplete(ix: &Index<'_>) -> Found<Autocomplete> {
    let build = builder(ix)?;
    let mut callees = build.calls();
    callees.sort_unstable();
    callees.dedup();
    let mut found = Vec::new();
    for at in callees {
        let Ok(collect) = ix.func(at) else {
            continue;
        };
        let Some(looped) = into_iter_loop(ix, collect.start, collect.size()) else {
            continue;
        };
        let mut converters = collect.calls();
        converters.sort_unstable();
        converters.dedup();
        for convert in converters {
            let Ok(convert) = ix.func(convert) else {
                continue;
            };
            let mut helpers = convert.calls();
            helpers.sort_unstable();
            helpers.dedup();
            found.extend(
                helpers
                    .into_iter()
                    .filter_map(|helper| emoji_id(ix, helper))
                    .map(|item| (collect.start, looped, item)),
            );
        }
    }
    found.sort_unstable_by_key(|&(collect, ..)| collect);
    found.dedup();
    // Each trigger has its own collect step (`#` channels, `:` emoji): the emoji one is the
    // first reached from the builder's test for `:`.
    let starts = found.iter().map(|&(c, ..)| c).collect::<BTreeSet<_>>();
    let emoji = reached_on(ix, &build, b':', &starts)?;
    let (collect, looped, item) = match found
        .iter()
        .filter(|&&(c, ..)| c == emoji)
        .copied()
        .collect::<Vec<_>>()[..]
    {
        [one] => one,
        ref other => {
            return Err(format!(
                "{} emoji match layouts for the `:` collect step",
                other.len()
            ));
        }
    };
    let Loop { ptr, end, stride } = looped;
    if item.kind >= stride || item.id.checked_add(16).is_none_or(|e| e > stride) {
        return Err("autocomplete emoji match fields outside the stride".into());
    }
    agrees_with_serde(ix, item)?;
    Ok(Autocomplete {
        build: build.start,
        collect,
        ptr,
        end,
        item_size: stride,
        kind: item.kind,
        emoji: item.emoji,
        id: item.id,
    })
}

fn builder<'a>(ix: &'a Index<'a>) -> Found<Func<'a>> {
    let candidates = ix
        .source("autocomplete_query.rs")
        .iter()
        .filter_map(|func| {
            let triggers: BTreeSet<_> = func
                .steps()
                .iter()
                .filter_map(|step| match step.op {
                    Op::Cmp { value, .. } | Op::CmpMem { value, .. } => Some(value),
                    _ => None,
                })
                .collect();
            b"#:@"
                .iter()
                .all(|&c| triggers.contains(&u64::from(c)))
                .then_some(func.start)
        })
        .collect::<Vec<_>>();
    ix.func(one("autocomplete builder", &candidates)?)
}

/// The one of `starts` that `build` calls first after it finds `trigger`: from each
/// `cmp r32, trigger` and its `je` (or the fall-through of its `jne`), the straight path that
/// follows jumps, passes over conditional branches and stops at another trigger test, a return
/// or a trap. The Linux build calls the collect step through the GOT, so an indirect call is
/// taken for the callee the index resolves it to.
fn reached_on(
    ix: &Index<'_>,
    build: &Func<'_>,
    trigger: u8,
    starts: &BTreeSet<usize>,
) -> Found<usize> {
    const TRIGGERS: [u8; 3] = *b"#:@";
    let code = decode(ix, build.start, build.size(), 1 << 16);
    let calls = build.calls_at().into_iter().collect::<BTreeMap<_, _>>();
    let at = code
        .iter()
        .enumerate()
        .map(|(n, ins)| (ins.ip() as usize, n))
        .collect::<BTreeMap<_, _>>();
    let tests = |ins: &Instruction| {
        (ins.mnemonic() == Mnemonic::Cmp
            && ins.op0_kind() == OpKind::Register
            && matches!(ins.op1_kind(), OpKind::Immediate8to32 | OpKind::Immediate32))
        .then(|| u8::try_from(ins.immediate(1)).ok())
        .flatten()
        .filter(|c| TRIGGERS.contains(c))
    };
    let mut reached = BTreeSet::new();
    for (n, ins) in code.iter().enumerate() {
        if tests(ins) != Some(trigger) {
            continue;
        }
        let Some(branch) = code.get(n + 1) else {
            continue;
        };
        let mut next = match branch.mnemonic() {
            Mnemonic::Je => at.get(&(branch.near_branch_target() as usize)).copied(),
            Mnemonic::Jne => Some(n + 2),
            _ => continue,
        };
        let mut seen = BTreeSet::new();
        while let Some(i) = next.filter(|&i| seen.insert(i)) {
            let Some(ins) = code.get(i) else {
                break;
            };
            if tests(ins).is_some() {
                break;
            }
            next = match ins.flow_control() {
                FlowControl::Call | FlowControl::IndirectCall => {
                    let callee = if ins.is_call_near() {
                        Some(ins.near_branch_target() as usize)
                    } else {
                        calls.get(&(ins.ip() as usize)).copied()
                    };
                    if let Some(callee) = callee.filter(|callee| starts.contains(callee)) {
                        reached.insert(callee);
                        break;
                    }
                    Some(i + 1)
                }
                FlowControl::UnconditionalBranch => {
                    at.get(&(ins.near_branch_target() as usize)).copied()
                }
                FlowControl::Return
                | FlowControl::Interrupt
                | FlowControl::Exception
                | FlowControl::IndirectBranch => None,
                _ => Some(i + 1),
            };
        }
    }
    match reached.into_iter().collect::<Vec<_>>()[..] {
        [one] => Ok(one),
        ref other => Err(format!(
            "{} collect steps reached on `{}`",
            other.len(),
            char::from(trigger)
        )),
    }
}

/// The instructions in `len` bytes from `start`, at most `limit`.
fn decode(ix: &Index<'_>, start: usize, len: usize, limit: usize) -> Vec<Instruction> {
    let Some(code) = ix.image.read(start, len) else {
        return Vec::new();
    };
    let mut decoder = Decoder::with_ip(64, code, start as u64, DecoderOptions::NONE);
    let mut out = Vec::new();
    while decoder.can_decode() && out.len() < limit {
        out.push(decoder.decode());
    }
    out
}

/// `[reg + disp]` with no index, as `(reg number, disp)`.
fn mem(ins: &Instruction) -> Option<(usize, usize)> {
    (ins.memory_index() == Register::None && ins.memory_base().is_gpr64())
        .then(|| {
            Some((
                ins.memory_base().number(),
                usize::try_from(ins.memory_displacement64()).ok()?,
            ))
        })
        .flatten()
}

/// The emoji id helper: `cmp byte [a0 + kind], emoji; sete al; and al, [a0 + id];
/// mov rdx, [a0 + id + 8]; movzx eax, al; ret`, an `Option<u64>` returned in `rax:rdx`.
fn emoji_id(ix: &Index<'_>, at: usize) -> Option<EmojiId> {
    let a0 = usize::from(ix.isa.arg(0)?);
    let code = decode(ix, at, 32, 6);
    let [cmp, sete, and, mov, movzx, ret] = &code[..] else {
        return None;
    };
    let (base, kind) = mem(cmp).filter(|_| {
        cmp.mnemonic() == Mnemonic::Cmp
            && cmp.op0_kind() == OpKind::Memory
            && cmp.memory_size().size() == 1
            && cmp.op1_kind() == OpKind::Immediate8
    })?;
    let emoji = u8::try_from(cmp.immediate(1)).ok()?;
    let (and_base, id) = mem(and).filter(|_| {
        and.mnemonic() == Mnemonic::And
            && and.op0_register() == Register::AL
            && and.op1_kind() == OpKind::Memory
    })?;
    let (mov_base, value) = mem(mov).filter(|_| {
        mov.mnemonic() == Mnemonic::Mov
            && mov.op0_register() == Register::RDX
            && mov.op1_kind() == OpKind::Memory
    })?;
    (base == a0
        && and_base == a0
        && mov_base == a0
        && Some(value) == id.checked_add(8)
        && sete.mnemonic() == Mnemonic::Sete
        && sete.op0_register() == Register::AL
        && movzx.mnemonic() == Mnemonic::Movzx
        && movzx.op0_register() == Register::EAX
        && movzx.op1_register() == Register::AL
        && ret.mnemonic() == Mnemonic::Ret)
        .then_some(EmojiId { kind, emoji, id })
}

/// A collect step's loop over the `vec::IntoIter` in its second argument: two fields loaded
/// from it before any call (the read cursor and the end), compared with each other, the cursor
/// stepped by the stride and written back to its field.
fn into_iter_loop(ix: &Index<'_>, start: usize, len: usize) -> Option<Loop> {
    let a1 = usize::from(ix.isa.arg(1)?);
    let code = decode(ix, start, len, 4096);
    let mut fields = BTreeMap::new();
    for ins in code.iter().take_while(|ins| !ins.is_call_near()) {
        if ins.mnemonic() == Mnemonic::Mov
            && ins.op0_kind() == OpKind::Register
            && ins.op0_register().is_gpr64()
            && ins.op1_kind() == OpKind::Memory
            && let Some((base, disp)) = mem(ins)
            && base == a1
        {
            fields.insert(ins.op0_register().number(), disp);
        }
    }
    let mut loops = Vec::new();
    for ins in &code {
        if ins.mnemonic() != Mnemonic::Cmp
            || ins.op0_kind() != OpKind::Register
            || ins.op1_kind() != OpKind::Register
        {
            continue;
        }
        let (a, b) = (ins.op0_register().number(), ins.op1_register().number());
        let (Some(&fa), Some(&fb)) = (fields.get(&a), fields.get(&b)) else {
            continue;
        };
        for (cursor, ptr, end) in [(a, fa, fb), (b, fb, fa)] {
            let steps = code.iter().filter_map(|add| {
                (add.mnemonic() == Mnemonic::Add
                    && add.op0_kind() == OpKind::Register
                    && add.op0_register().number() == cursor
                    && matches!(
                        add.op1_kind(),
                        OpKind::Immediate32to64 | OpKind::Immediate8to64
                    ))
                .then(|| usize::try_from(add.immediate(1)).ok())
                .flatten()
            });
            let written = code.iter().any(|store| {
                store.mnemonic() == Mnemonic::Mov
                    && store.op0_kind() == OpKind::Memory
                    && store.op1_kind() == OpKind::Register
                    && store.op1_register().number() == cursor
                    && mem(store).is_some_and(|(_, disp)| disp == ptr)
            });
            if written {
                loops.extend(steps.map(|stride| Loop { ptr, end, stride }));
            }
        }
    }
    loops.sort_unstable_by_key(|l| (l.ptr, l.end, l.stride));
    loops.dedup();
    match loops[..] {
        [one] if one.stride > 0 && one.stride.is_multiple_of(8) && one.ptr != one.end => Some(one),
        _ => None,
    }
}

/// Where the build still serializes `AutocompleteItem`, its `kind`, `emoji` variant and `id`
/// must be where the helper reads them.
fn agrees_with_serde(ix: &Index<'_>, item: EmojiId) -> Found<()> {
    let funcs = serde_layout::serializers(ix, b"AutocompleteItem", &[b"name", b"insert"])?;
    let func = match funcs[..] {
        [] => return Ok(()),
        [one] => one,
        ref many => return Err(format!("{} AutocompleteItem serializers", many.len())),
    };
    let steps = func.steps();
    let offset = |name| serde_layout::offset(ix, &steps, name);
    let ser = |name| serde_layout::field_serializer(ix, &steps, name);
    let kinds = ix
        .func(ser(b"kind")?)?
        .calls()
        .into_iter()
        .filter_map(|at| ix.func(at).ok())
        .filter(|kind| serde_layout::variant(ix, *kind, b"user") == Ok(0))
        .collect::<Vec<_>>();
    let [kinds] = kinds[..] else {
        return Err("autocomplete user kind changed".into());
    };
    let emoji = serde_layout::variant(ix, kinds, b"emoji")
        .map_err(|e| format!("autocomplete emoji kind: {e}"))?;
    if offset(b"kind")? != item.kind || offset(b"id")? != item.id || emoji != u64::from(item.emoji)
    {
        return Err("autocomplete emoji helper disagrees with the item serializer".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::{
        image::{Format, Segment},
        index::{
            Isa,
            test_image::{BASE, image},
        },
    };

    fn with<T>(code: &[u8], read: impl Fn(&Index<'_>) -> T) -> T {
        // Padded with `int3`, so a fixed-size read past the code stays in the segment.
        let mut code = code.to_vec();
        code.resize(code.len() + 64, 0xcc);
        let img = image(Format::Pe, code);
        read(&Index::new(&img, Isa::X86_64 { win64: true }))
    }

    /// The emoji id helper of Stable 2.0.101989 (Windows): `cmp byte [rcx+12Ah], 5; sete al;
    /// and al, [rcx]; mov rdx, [rcx+8]; movzx eax, al; ret`.
    const HELPER: [u8; 20] = [
        0x80, 0xb9, 0x2a, 0x01, 0x00, 0x00, 0x05, // cmp byte [rcx+12Ah], 5
        0x0f, 0x94, 0xc0, // sete al
        0x22, 0x01, // and al, [rcx]
        0x48, 0x8b, 0x51, 0x08, // mov rdx, [rcx+8]
        0x0f, 0xb6, 0xc0, // movzx eax, al
        0xc3, // ret
    ];

    #[test]
    fn the_helper_gives_kind_emoji_and_id() {
        assert_eq!(
            with(&HELPER, |ix| emoji_id(ix, BASE)),
            Some(EmojiId {
                kind: 0x12a,
                emoji: 5,
                id: 0
            })
        );
    }

    #[test]
    fn another_helper_shape_is_no_match() {
        // The id value not right after its tag.
        let mut other = HELPER;
        other[15] = 0x10;
        assert_eq!(with(&other, |ix| emoji_id(ix, BASE)), None);
        // `setne`: every kind but the emoji one.
        let mut other = HELPER;
        other[8] = 0x95;
        assert_eq!(with(&other, |ix| emoji_id(ix, BASE)), None);
        // The kind read off rdx, not the match in rcx.
        let mut other = HELPER;
        other[1] = 0xba;
        assert_eq!(with(&other, |ix| emoji_id(ix, BASE)), None);
    }

    /// A collect step's loop: the iterator's fields loaded off rdx, the cursor compared with the
    /// end, stepped by 130h and written back.
    const LOOP: [u8; 34] = [
        0x4c, 0x8b, 0x62, 0x10, // mov r12, [rdx+10h]
        0x48, 0x8b, 0x1a, // mov rbx, [rdx]
        0x48, 0x8b, 0x7a, 0x08, // mov rdi, [rdx+8]
        0x4c, 0x8b, 0x6a, 0x18, // mov r13, [rdx+18h]
        0x4c, 0x39, 0xef, // cmp rdi, r13
        0x48, 0x81, 0xc7, 0x30, 0x01, 0x00, 0x00, // add rdi, 130h
        0x48, 0x89, 0x78, 0x08, // mov [rax+8], rdi
        0x4c, 0x39, 0xef, // cmp rdi, r13
        0xc3, // ret
        0xcc,
    ];

    #[test]
    fn the_loop_gives_cursor_end_and_stride() {
        assert_eq!(
            with(&LOOP, |ix| into_iter_loop(ix, BASE, LOOP.len())),
            Some(Loop {
                ptr: 8,
                end: 0x18,
                stride: 0x130
            })
        );
    }

    #[test]
    fn a_loop_that_never_writes_its_cursor_back_is_no_match() {
        let mut other = LOOP;
        other[28] = 0x10; // mov [rax+10h], rdi
        assert_eq!(
            with(&other, |ix| into_iter_loop(ix, BASE, other.len())),
            None
        );
    }

    /// A builder's dispatch: `#` jumps to a call of B, `:` to a jump then a call of A.
    const DISPATCH: [u8; 34] = [
        0x41, 0x83, 0xfe, 0x23, // cmp r14d, 23h
        0x74, 0x0c, // je +0Ch (the `#` arm)
        0x41, 0x83, 0xfe, 0x3a, // cmp r14d, 3Ah
        0x74, 0x0c, // je +0Ch (the `:` arm)
        0xc3, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, // ret
        0xe8, 0x23, 0x00, 0x00, 0x00, // call B (BASE + 3Ah)
        0xc3, // ret
        0xeb, 0x02, // jmp +2
        0xcc, 0xcc, //
        0xe8, 0x0f, 0x00, 0x00, 0x00, // call A (BASE + 30h)
        0xc3, // ret
    ];

    /// [`DISPATCH`] as the Linux build has it: both collect steps are called through the GOT,
    /// at `BASE + 100h` (A) and `BASE + 108h` (B).
    const GOT_DISPATCH: [u8; 36] = [
        0x41, 0x83, 0xfe, 0x23, // cmp r14d, 23h
        0x74, 0x0c, // je +0Ch (the `#` arm)
        0x41, 0x83, 0xfe, 0x3a, // cmp r14d, 3Ah
        0x74, 0x0d, // je +0Dh (the `:` arm)
        0xc3, 0xcc, 0xcc, 0xcc, 0xcc, 0xcc, // ret
        0xff, 0x15, 0xf0, 0x00, 0x00, 0x00, // call [BASE + 108h]
        0xc3, // ret
        0xeb, 0x02, // jmp +2
        0xcc, 0xcc, //
        0xff, 0x15, 0xdd, 0x00, 0x00, 0x00, // call [BASE + 100h]
        0xc3, // ret
    ];

    /// The collect step the builder `dispatch` reaches on `trigger`, of A at `BASE + 30h` and B
    /// at `BASE + 3Ah`.
    fn collect_on(dispatch: &[u8], trigger: u8) -> Found<usize> {
        const EH: usize = BASE + 0x1000;
        let (a, b) = (BASE + 0x30, BASE + 0x3a);
        let segment = |addr, bytes, executable| Segment {
            addr,
            bytes: Cow::Owned(bytes),
            executable,
            writable: false,
        };
        let mut code = dispatch.to_vec();
        code.resize(0x100, 0xcc);
        code[0x30] = 0xc3;
        code[0x3a] = 0xc3;
        let got = [a, b].iter().flat_map(|at| at.to_le_bytes()).collect();
        let funcs = [
            (BASE, BASE + dispatch.len(), None),
            (a, a + 1, None),
            (b, b + 1, None),
        ];
        let mut img = image(Format::Elf, Vec::new());
        img.segments = vec![
            segment(BASE, code, true),
            segment(BASE + 0x100, got, false),
            segment(EH, crate::image::test_eh_frame(EH, &funcs), false),
        ];
        img.eh_frame_hdr = Some(EH);
        let ix = Index::new(&img, Isa::X86_64 { win64: false });
        reached_on(&ix, &ix.func(BASE)?, trigger, &BTreeSet::from([a, b]))
    }

    #[test]
    fn a_collect_step_called_through_the_got_is_reached() {
        let on = |c| collect_on(&GOT_DISPATCH, c);
        assert_eq!(on(b':'), Ok(BASE + 0x30));
        assert_eq!(on(b'#'), Ok(BASE + 0x3a));
        assert!(on(b'@').is_err());
    }

    #[test]
    fn each_trigger_reaches_its_own_collect_step() {
        let (a, b) = (BASE + 0x30, BASE + 0x3a);
        let on = |c| collect_on(&DISPATCH, c);
        assert_eq!(on(b':'), Ok(a));
        assert_eq!(on(b'#'), Ok(b));
        assert!(on(b'@').is_err());
    }
}
