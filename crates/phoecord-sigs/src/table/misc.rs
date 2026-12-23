//! Signature-table names of the behaviour plugins (AlwaysTrust, NoUnblockToJump, MessageLogger)
//! and the CDN picture URL builders, found structurally (see [`super`]).
//!
//! On 0.1.0.2498 each value equals the AOB table's; on 2.0.101321 and 2.0.101329 each is the one
//! function of the same shape.

use crate::{
    Found,
    index::{Func, Index, Isa, Native, Op, Step, Value, flow},
    one,
};

/// Every name of this area with its RVA (`rva` turns an address into one), or why it missed.
pub fn names(ix: &Index<'_>, rva: &dyn Fn(usize) -> usize) -> Vec<(String, Found<usize>)> {
    let mut found: Vec<(String, Found<usize>)> = Vec::new();
    let mut put = |name: &str, value: Found<usize>| found.push((name.to_owned(), value.map(rva)));

    let download = suspicious_download(ix);
    put("link_suspicious_download", download.clone());
    put(
        "link_protocol_trusted",
        download.and_then(|download| protocol_trusted(ix, download)),
    );
    put("jump_rejection", jump_rejection(ix));
    put("last_editable_pick", last_editable_pick(ix));
    found
}

/// Whether `func` loads a string starting with `prefix`.
fn loads_prefix(ix: &Index<'_>, func: &Func<'_>, prefix: &[u8]) -> bool {
    func.loads()
        .into_iter()
        .any(|at| ix.image.read(at, prefix.len()) == Some(prefix))
}

/// Whether `func` writes `value` as the first word of what its first argument points to, through
/// any register (the out pointer is moved into a callee-saved one first). The Linux build makes
/// some of its constants from another ([`adjusted`]).
fn stores_first_word(ix: &Index<'_>, func: &Func<'_>, value: u64) -> bool {
    let steps = func.steps();
    steps.iter().enumerate().any(|(at, step)| match step.op {
        Op::Store {
            value: Value::Imm(imm),
            offset: 0,
            size: 8,
            ..
        } => imm == value,
        // `movabs rax, imm; mov [out], rax`.
        Op::Store {
            value: Value::Reg(reg),
            offset: 0,
            size: 8,
            ..
        } => {
            let mut writes = steps[..at]
                .iter()
                .rev()
                .filter(|before| before.writes & 1 << reg != 0);
            let imm = |step: &Step| match step.op {
                Op::Imm { value, .. } => Some(value),
                _ => None,
            };
            writes.next().is_some_and(|last| {
                imm(last)
                    .or_else(|| adjusted(ix, last, writes.next().and_then(imm)?))
                    .is_some_and(|stored| stored == value)
            })
        }
        _ => None::<()>.is_some(),
    })
}

/// What `step` leaves in the 64-bit register it changes when that held `before`: `inc reg` and
/// `or reg, imm`, as in Linux's `movabs rax, 8000000000000000h; or rax, 2`.
fn adjusted(ix: &Index<'_>, step: &Step, before: u64) -> Option<u64> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind};
    if !matches!(step.native, Native::X86(Mnemonic::Inc | Mnemonic::Or)) {
        return None;
    }
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let ins = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    if ins.op0_kind() != OpKind::Register || !ins.op0_register().is_gpr64() {
        return None;
    }
    match (ins.mnemonic(), ins.op_count()) {
        (Mnemonic::Inc, 1) => Some(before.wrapping_add(1)),
        (Mnemonic::Or, 2)
            if matches!(
                ins.op1_kind(),
                OpKind::Immediate8to64 | OpKind::Immediate32to64
            ) =>
        {
            Some(before | ins.immediate(1))
        }
        _ => None,
    }
}

/// `suspicious_download(out: *mut Option<Sus>, url, len) -> out`: the one function that loads the
/// download paths it looks for (`…/downloads/releases/download…archive/refs/…`) and writes
/// `None` (`u64::MAX`) as its output's first word.
fn suspicious_download(ix: &Index<'_>) -> Found<usize> {
    let mut found = ix
        .text(b"archive/refs")
        .into_iter()
        .flat_map(|hit| ix.loaders(hit..hit + 1).iter().copied().collect::<Vec<_>>())
        .filter(|func| stores_first_word(ix, func, u64::MAX))
        .map(|func| func.start)
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    one("suspicious download detector", &found)
}

/// `is_protocol_trusted(ctx, url, len) -> bool`. The link classifier is the caller of
/// [`suspicious_download`] that also loads `/quest-preview`; of its callees, the protocol check is
/// the one that a small "open unless trusted" wrapper also calls first, testing its answer.
///
/// The Linux build (2.0.101989) has no such function. The classifier and the wrapper hand the
/// check's address to one function shared with the website check, and the check itself takes
/// `(url, len, defaults, count, …)` and also answers a caller outside the link dialog, so neither
/// can stand for this one: the name misses there.
fn protocol_trusted(ix: &Index<'_>, download: usize) -> Found<usize> {
    const WRAPPER: usize = 0x80;
    let classifiers = ix
        .func(download)?
        .callers()
        .iter()
        .filter(|func| loads_prefix(ix, func, b"/quest-preview"))
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let classifier = ix.func(one("link classifier", &classifiers)?)?;
    let mut callees = classifier.calls();
    callees.sort_unstable();
    callees.dedup();
    let found = callees
        .into_iter()
        .filter(|&callee| {
            ix.func(callee).is_ok_and(|check| {
                check.size() <= WRAPPER
                    && check.callers().len() == 2
                    && check.callers().iter().any(|wrapper| {
                        wrapper.start != classifier.start
                            && wrapper.size() <= WRAPPER
                            && wrapper.calls().first() == Some(&callee)
                            && tests_after_call(wrapper, callee)
                    })
            })
        })
        .collect::<Vec<_>>();
    one("protocol trust check", &found)
}

/// Whether `func` tests `al` right after its call to `callee`.
fn tests_after_call(func: &Func<'_>, callee: usize) -> bool {
    let steps = func.steps();
    steps.windows(2).any(|pair| {
        matches!(pair[0].op, Op::Call(target) if target == callee)
            && matches!(pair[1].native, Native::X86(iced_x86::Mnemonic::Test))
    })
}

/// `jump_rejection(out: *mut JumpRejection, client, message) -> out`: the one function that
/// writes the three refusals (`0x8000_0000_0000_0001`, `…02`) and "allowed"
/// (`0x8000_0000_0000_0000`) as its output's first word, and formats the refusal's text.
fn jump_rejection(ix: &Index<'_>) -> Found<usize> {
    const ALLOWED: u64 = 0x8000_0000_0000_0000;
    let mut found = ix
        .literal(b"a Display implementation returned an error")
        .iter()
        .filter(|func| {
            (0..3).all(|kind| stores_first_word(ix, func, ALLOWED | kind))
                && checks_client_message_first(ix, func)
        })
        .map(|func| func.start)
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    one("jump rejection check", &found)
}

/// Whether `func` first asks a check about `(client, message)`, its second and third arguments
/// moved into the first and second, and branches on the answer.
fn checks_client_message_first(ix: &Index<'_>, func: &Func<'_>) -> bool {
    let (Some(first), Some(second), Some(third)) = (ix.isa.arg(0), ix.isa.arg(1), ix.isa.arg(2))
    else {
        return false;
    };
    let steps = func.steps();
    let Some(call) = steps.iter().position(|step| matches!(step.op, Op::Call(_))) else {
        return false;
    };
    let moved = |dst, src| {
        steps[..call]
            .iter()
            .any(|step| step.op == Op::Move { dst, src })
    };
    moved(first, second)
        && moved(second, third)
        && steps
            .get(call + 1)
            .is_some_and(|step| matches!(step.native, Native::X86(iced_x86::Mnemonic::Test)))
}

/// The predicate `chat::EditLastMessage`'s scan calls on each message, newest first:
/// `fn(&&user, &(message, deleted)) -> Option<&Message>` that answers `None` for a deleted entry
/// (`cmp byte [entry + 8], 0`), else calls the editable check and hands the message back when it
/// says yes. Its one caller walks the list, 16 bytes a step.
///
/// On 0.1.0.2498 and 2.0.101321 the editable check is called on `&message.inner` (`+0x10`, an
/// `Op::Offset` materializing the pointer), the pick is a `cmovne`, and the caller's own stride is
/// `-0x10` (walking backwards from the end): [`last_editable_pick_old`]. Canary 2.0.101441 inlines
/// the field read into the call's own arguments instead of passing a reference (no `Op::Offset` at
/// 0x10 survives: offset 0x10 shows up only as a plain field compare, `CmpMem`, part of a user-id
/// match unrelated to the call), picks with `cmove` (the editable check's own truth value flipped,
/// not a meaningful change), and the caller now steps `+0x10` through what reads as the same list
/// in the other direction: [`last_editable_pick_either`], tried only when the old, more specific
/// shape matches nothing, since 2.0.101321 also has one unrelated predicate that the broader shape
/// alone would equally match (so the two are never merged into one query).
///
/// The Linux build (2.0.101989) compiles the newer shape, but reads the predicate's address out of
/// the GOT once and calls it through the register ([`scans`]), and the predicate's own call is to
/// an imported `memcmp` ([`calls_once`]).
fn last_editable_pick(ix: &Index<'_>) -> Found<usize> {
    one(
        "last editable message predicate",
        &last_editable_pick_old(ix),
    )
    .or_else(|first| {
        one(
            "last editable message predicate",
            &last_editable_pick_either(ix),
        )
        .map_err(|second| format!("{first}; with either cmov and stride: {second}"))
    })
}

/// Candidates sharing the deleted check, exactly one call and a `cmovne`, called from exactly one
/// scan that steps `-0x10`: the shape 0.1.0.2498 and 2.0.101321 compile.
fn last_editable_pick_old(ix: &Index<'_>) -> Vec<usize> {
    last_editable_heads(ix, 0x40)
        .into_iter()
        .filter(|func| {
            func.steps()
                .iter()
                .any(|step| matches!(step.native, Native::X86(iced_x86::Mnemonic::Cmovne)))
                && func
                    .steps()
                    .iter()
                    .any(|step| matches!(step.op, Op::Offset { offset: 0x10, .. }))
        })
        .filter(|func| {
            let callers = func.callers();
            callers.len() == 1
                && callers.iter().all(|scan| {
                    scan.steps()
                        .iter()
                        .any(|step| matches!(step.op, Op::Offset { offset: -0x10, .. }))
                })
        })
        .map(|func| func.start)
        .collect()
}

/// [`last_editable_pick_old`], widened for Canary 2.0.101441: either polarity of the pick
/// (`cmovne` or `cmove`), no requirement that the editable check still takes `&message.inner` by
/// address, and the scan's stride taken either way round.
fn last_editable_pick_either(ix: &Index<'_>) -> Vec<usize> {
    last_editable_heads(ix, 0x80)
        .into_iter()
        .filter(|func| {
            func.steps().iter().any(|step| {
                matches!(
                    step.native,
                    Native::X86(iced_x86::Mnemonic::Cmovne | iced_x86::Mnemonic::Cmove)
                )
            })
        })
        .filter(|func| {
            let callers = scans(ix, func);
            callers.len() == 1
                && callers.iter().all(|scan| {
                    scan.steps().iter().any(|step| {
                        matches!(
                            step.op,
                            Op::Offset {
                                offset: 0x10 | -0x10,
                                ..
                            }
                        )
                    })
                })
        })
        .map(|func| func.start)
        .collect()
}

/// Functions no bigger than `small` that open with the deleted check and make exactly one call.
fn last_editable_heads<'ix>(ix: &'ix Index<'ix>, small: usize) -> Vec<Func<'ix>> {
    let Some(entry) = ix.isa.arg(1) else {
        return Vec::new();
    };
    ix.heads(4, |head| {
        head.iter().any(|step| {
            matches!(step.op, Op::CmpMem { base, offset: 8, size: 1, value: 0 } if base == entry)
        })
    })
    .iter()
    .filter(|func| func.size() <= small && calls_once(ix, func))
    .copied()
    .collect()
}

/// Whether `ix` is a Linux x86-64 build, which calls other crates and libraries through the GOT.
fn through_got(ix: &Index<'_>) -> bool {
    matches!(ix.isa, Isa::X86_64 { win64: false })
}

/// Whether `func` makes exactly one call. An imported function has no address in the image, so
/// [`Func::calls`] leaves out a Linux build's call to one.
fn calls_once(ix: &Index<'_>, func: &Func<'_>) -> bool {
    match func.calls().len() {
        0 if through_got(ix) => func.steps().iter().filter(|step| flow::calls(step)).count() == 1,
        calls => calls == 1,
    }
}

/// The functions that call `func`: by name, else (Linux) through a register they load its address
/// into from the GOT.
fn scans<'ix>(ix: &'ix Index<'ix>, func: &Func<'ix>) -> Vec<Func<'ix>> {
    let callers = func.callers();
    if !callers.is_empty() || !through_got(ix) {
        return callers.iter().copied().collect();
    }
    let mut found = ix
        .image
        .pointers_to(func.start)
        .into_iter()
        .flat_map(|slot| {
            ix.loaders(slot..slot + 1)
                .iter()
                .copied()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    found.sort_unstable_by_key(|scan| scan.start);
    found.dedup_by_key(|scan| scan.start);
    found
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::{
        image::{Format, Segment, test_eh_frame},
        index::test_image::{BASE, image},
    };

    /// Where the made-up Linux image keeps its GOT and its one literal.
    const GOT: usize = BASE + 0x200;
    const TEXT: usize = BASE + 0x300;

    /// `read` over a made-up Linux image of `funcs` (offset from [`BASE`], code) with `got` at
    /// [`GOT`].
    fn linux<T>(funcs: &[(usize, &[u8])], got: &[usize], read: impl Fn(&Index<'_>) -> T) -> T {
        const EH: usize = BASE + 0x1000;
        let segment = |addr, bytes, executable| Segment {
            addr,
            bytes: Cow::Owned(bytes),
            executable,
            writable: false,
        };
        let mut code = vec![0xcc; 0x200];
        for &(at, bytes) in funcs {
            code[at..at + bytes.len()].copy_from_slice(bytes);
        }
        let ranges = funcs
            .iter()
            .map(|&(at, bytes)| (BASE + at, BASE + at + bytes.len(), None))
            .collect::<Vec<_>>();
        let mut img = image(Format::Elf, Vec::new());
        img.segments = vec![
            segment(BASE, code, true),
            segment(
                GOT,
                got.iter().flat_map(|at| at.to_le_bytes()).collect(),
                false,
            ),
            segment(
                TEXT,
                b"a Display implementation returned an error".to_vec(),
                false,
            ),
            segment(EH, test_eh_frame(EH, &ranges), false),
        ];
        img.eh_frame_hdr = Some(EH);
        read(&Index::new(&img, Isa::X86_64 { win64: false }))
    }

    /// A predicate whose only call is to an import.
    const PICK: [u8; 24] = [
        0x80, 0x7e, 0x08, 0x00, // cmp byte [rsi+8], 0
        0x75, 0x11, // jne to the ret
        0x53, // push rbx
        0x48, 0x8b, 0x1e, // mov rbx, [rsi]
        0xff, 0x15, 0xf8, 0x01, 0x00, 0x00, // call [GOT + 8]
        0x85, 0xc0, // test eax, eax
        0x48, 0x0f, 0x44, 0xc3, // cmove rax, rbx
        0x5b, // pop rbx
        0xc3, // ret
    ];

    /// A scan at `at` that calls the predicate through a register.
    fn scan(at: usize) -> Vec<u8> {
        let slot = i32::try_from(GOT - BASE - at - 7).unwrap().to_le_bytes();
        let mut code = vec![0x4c, 0x8b, 0x25]; // mov r12, [GOT]
        code.extend(slot);
        code.extend([
            0x48, 0x8d, 0x5b, 0x10, // lea rbx, [rbx+10h]
            0x41, 0xff, 0xd4, // call r12
            0xc3, // ret
        ]);
        code
    }

    #[test]
    fn a_predicate_called_through_a_register_is_the_last_editable_pick() {
        let got = [BASE, 0];
        let (one, two) = (scan(0x40), scan(0x80));
        assert_eq!(
            linux(&[(0, &PICK), (0x40, &one)], &got, last_editable_pick),
            Ok(BASE)
        );
        // Not the predicate when nothing scans with it, or when two functions do.
        assert!(linux(&[(0, &PICK)], &got, last_editable_pick).is_err());
        let both: [(usize, &[u8]); 3] = [(0, &PICK), (0x40, &one), (0x80, &two)];
        assert!(linux(&both, &got, last_editable_pick).is_err());
    }

    /// A check that writes "allowed" as is and the two refusals made from it, the second with
    /// `or rax, second`.
    fn rejection(second: u8) -> Vec<u8> {
        const ALLOWED: [u8; 10] = [0x48, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0x80]; // mov rax, 8000...h
        const STORE: [u8; 3] = [0x48, 0x89, 0x03]; // mov [rbx], rax
        let mut code = vec![
            0x53, // push rbx
            0x48, 0x89, 0xfb, // mov rbx, rdi
            0x48, 0x89, 0xf7, // mov rdi, rsi
            0x48, 0x89, 0xd6, // mov rsi, rdx
            0xe8, 0xf1, 0x00, 0x00, 0x00, // call BASE + 100h
            0x84, 0xc0, // test al, al
        ];
        code.extend(ALLOWED);
        code.extend(STORE);
        code.extend(ALLOWED);
        code.extend([0x48, 0xff, 0xc0]); // inc rax
        code.extend(STORE);
        code.extend(ALLOWED);
        code.extend([0x48, 0x83, 0xc8, second]); // or rax, second
        code.extend(STORE);
        code.extend([0x48, 0x8d, 0x3d]); // lea rdi, [TEXT]
        let next = code.len() + 4;
        code.extend(i32::try_from(TEXT - BASE - next).unwrap().to_le_bytes());
        code.extend([0x5b, 0xc3]); // pop rbx; ret
        code
    }

    #[test]
    fn refusals_made_from_the_allowed_value_are_read() {
        let on = |second| {
            linux(
                &[(0, &rejection(second)), (0x100, &[0xc3])],
                &[],
                jump_rejection,
            )
        };
        assert_eq!(on(2), Ok(BASE));
        assert!(on(4).is_err());
    }
}
