//! What makes the client keep every message alert back, toast and sound, for an account outside
//! its access experiment (#1096).
//!
//! Before it decides anything else about a new message (the user's settings, mutes, focus), the
//! client asks each of its domain modules whether alerts are held right now: one function pointer
//! in each record of a static table. All but one answer with the same `xor eax, eax; ret`. The one
//! that does more lives in `client_access.rs`: it reads the state of the access experiment
//! (`…-phoenix-app-access`) and answers 0 for an account that has access, 1 while that is not known
//! yet and 2 for one that has none. Any answer but 0 drops the alert without a word in the client's
//! log. The sign-in page's own read, which `access_gate` stands in for, is a different function, so
//! an account let past the page still gets no alerts. `access_enforced` does not help either: the
//! hold has the flag's read inlined.
//!
//! The table is found from the function that shows a message's alert, the one that writes
//! `message alert` to the log: of its callees, the decision walks the table. The record's size, the
//! pointer's place in it and the number of records are read from that walk. Seen on Stable
//! 2.0.101989.

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{Func, Index, Isa, Op, Step, op},
    one,
};

/// What the function that shows a message's alert writes to the log at debug level.
const ALERT: &[u8] = b"message alert";
/// The file the hold is in: a hold of another module is not ours to lift.
const SOURCE: &str = "client_access.rs";
/// `xor eax, eax; ret`, the answer of a module that never holds an alert.
const NEVER: [u8; 3] = [0x31, 0xC0, 0xC3];
/// How many instructions behind the load of the pointer its call and the test of the answer are.
const ASKED_WITHIN: usize = 8;
/// The most records the table may have (31 on Stable 2.0.101989).
const MOST: usize = 256;

/// The walk over the modules' records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Walk {
    table: usize,
    count: usize,
    size: usize,
    slot: usize,
}

/// The entry of the access module's "are alerts held?", `fn(client) -> u8`: 0 lets them through.
pub fn alert_hold(ix: &Index<'_>) -> Found<usize> {
    if ix.isa != (Isa::X86_64 { win64: true }) {
        return Err("the alert hold is only located on Windows x86-64".into());
    }
    let alert = ix.literal(ALERT).one("message alert")?;
    let mut walks: Vec<Walk> = alert
        .calls()
        .into_iter()
        .filter_map(|callee| walk(ix, &ix.func(callee).ok()?))
        .collect();
    walks.sort_unstable();
    walks.dedup();
    let walk = one("walk over the alert holds", &walks)?;

    let mut holds = Vec::new();
    for record in 0..walk.count {
        let at = walk.table + record * walk.size + walk.slot;
        let hold = ix
            .image
            .read_usize(at)
            .filter(|&hold| ix.image.is_code(hold))
            .ok_or_else(|| format!("the alert hold at {at:#x} is no code"))?;
        if ix.image.read(hold, NEVER.len()) != Some(&NEVER[..]) {
            holds.push(hold);
        }
    }
    holds.sort_unstable();
    holds.dedup();
    let access = ix.source(SOURCE);
    holds.retain(|&hold| access.iter().any(|func| func.start == hold));
    one("the access module's alert hold", &holds)
}

/// The walk `func` makes over a static table, asking each record's function for a `bool`-like
/// byte.
fn walk(ix: &Index<'_>, func: &Func<'_>) -> Option<Walk> {
    let steps = func.steps();
    let mut slots: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter_map(|(at, step)| {
            let Op::Load {
                size: 8, offset, ..
            } = step.op
            else {
                return None;
            };
            let slot = usize::try_from(offset).ok().filter(|&slot| slot > 0)?;
            let next = &steps[at + 1..steps.len().min(at + 1 + ASKED_WITHIN)];
            let call = next.iter().position(|step| {
                insn(ix, step).is_some_and(|insn| insn.mnemonic() == Mnemonic::Call)
            })?;
            // The answer is a byte, tested right behind the call.
            next[call + 1..]
                .iter()
                .take(3)
                .any(|step| tests_al(ix, step))
                .then_some(slot)
        })
        .collect();
    slots.dedup();
    let sizes: Vec<usize> = steps.iter().filter_map(|step| scaled(ix, step)).collect();
    let mut tables: Vec<(usize, usize)> = func
        .calls()
        .into_iter()
        .filter_map(|callee| table(ix, callee))
        .collect();
    tables.sort_unstable();
    tables.dedup();
    let (&[slot], &[(table, count)]) = (&slots[..], &tables[..]) else {
        return None;
    };
    let &size = sizes.first()?;
    (sizes.iter().all(|&other| other == size) && slot + 8 <= size && count <= MOST).then_some(
        Walk {
            table,
            count,
            size,
            slot,
        },
    )
}

/// The table a getter answers with: `lea rax, [table]; mov edx, count; ret`.
fn table(ix: &Index<'_>, getter: usize) -> Option<(usize, usize)> {
    /// The getter's length: 7, 5 and 1 bytes.
    const LEN: usize = 13;
    let steps = op::decode_head(ix.image, ix.isa, getter, getter + LEN, 3);
    match steps[..] {
        [
            Step {
                op: Op::Addr { reg: 0, target },
                ..
            },
            Step {
                op: Op::Imm { reg: 2, value },
                ..
            },
            Step { op: Op::Ret, .. },
        ] if value > 0 => Some((target, usize::try_from(value).ok()?)),
        _ => None,
    }
}

/// The record size of `imul reg, rdx, size`, a count turned into bytes.
fn scaled(ix: &Index<'_>, step: &Step) -> Option<usize> {
    let insn = insn(ix, step)?;
    (insn.mnemonic() == Mnemonic::Imul
        && insn.op_count() == 3
        && insn.op1_register() == Register::RDX)
        .then(|| usize::try_from(insn.immediate(2)).ok())
        .flatten()
}

/// Whether `step` is `test al, al`.
fn tests_al(ix: &Index<'_>, step: &Step) -> bool {
    insn(ix, step).is_some_and(|insn| {
        insn.mnemonic() == Mnemonic::Test
            && insn.op0_register() == Register::AL
            && insn.op1_kind() == OpKind::Register
            && insn.op1_register() == Register::AL
    })
}

fn insn(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    (!insn.is_invalid()).then_some(insn)
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;
    use crate::image::{DataHits, Format, Image, Pdata, Segment};

    const BASE: usize = 0x1_4000_0000;
    const TEXT: usize = BASE + 0x1000;
    const RDATA: usize = BASE + 0x8000;
    const PDATA: usize = BASE + 0x9000;

    const ALERTS: usize = TEXT;
    const DECIDE: usize = TEXT + 0x100;
    const HOLD: usize = TEXT + 0x200;
    const OTHER: usize = TEXT + 0x300;
    const GETTER: usize = TEXT + 0x400;
    const NO: usize = TEXT + 0x420;

    const TEXTS: usize = RDATA;
    const PATHS: usize = RDATA + 0x20;
    const LOCATIONS: usize = RDATA + 0x80;
    const TABLE: usize = RDATA + 0x100;
    const SIZE: usize = 0x40;
    const SLOT: usize = 0x18;

    fn rel32(next: usize, to: usize) -> [u8; 4] {
        i32::try_from(to as isize - next as isize)
            .unwrap()
            .to_le_bytes()
    }

    /// An opcode with a rel32 behind it, at `at`.
    fn rel(at: usize, opcode: &[u8], to: usize) -> Vec<u8> {
        let mut bytes = opcode.to_vec();
        bytes.extend(rel32(at + opcode.len() + 4, to));
        bytes
    }

    /// An image whose alert decision asks `records`, the table's functions.
    fn find(records: &[usize]) -> Found<usize> {
        let mut text = vec![0xCC; 0x1000];
        let mut funcs = Vec::new();
        let mut put = |at: usize, code: &[u8], bounded: bool| {
            text[at - TEXT..at - TEXT + code.len()].copy_from_slice(code);
            if bounded {
                funcs.push((at, at + code.len()));
            }
        };

        // `lea rdx, "message alert"; call decide; ret`.
        let mut code = rel(ALERTS, &[0x48, 0x8D, 0x15], TEXTS);
        code.extend(rel(ALERTS + 7, &[0xE8], DECIDE));
        code.push(0xC3);
        put(ALERTS, &code, true);

        // `call getter; imul rdi, rdx, SIZE; next: mov rax, [rbx + SLOT]; mov rcx, rsi; call rax;
        // test al, al; jne next; ret`.
        let mut code = rel(DECIDE, &[0xE8], GETTER);
        code.extend([0x48, 0x69, 0xFA, SIZE as u8, 0, 0, 0]);
        code.extend([0x48, 0x8B, 0x43, SLOT as u8]);
        code.extend([0x48, 0x89, 0xF1, 0xFF, 0xD0, 0x84, 0xC0, 0x75, 0xF3, 0xC3]);
        put(DECIDE, &code, true);

        // A hold names a location of its own file: `lea rdx, location; ret`.
        for (at, location) in [(HOLD, LOCATIONS), (OTHER, LOCATIONS + 0x18)] {
            let mut code = rel(at, &[0x48, 0x8D, 0x15], location);
            code.push(0xC3);
            put(at, &code, true);
        }

        // `lea rax, table; mov edx, count; ret`, and `xor eax, eax; ret`.
        let mut code = rel(GETTER, &[0x48, 0x8D, 0x05], TABLE);
        code.push(0xBA);
        code.extend(u32::try_from(records.len()).unwrap().to_le_bytes());
        code.push(0xC3);
        put(GETTER, &code, false);
        put(NO, &NEVER, false);

        let mut data = vec![0u8; 0x800];
        let mut write = |at: usize, bytes: &[u8]| {
            data[at - RDATA..at - RDATA + bytes.len()].copy_from_slice(bytes);
        };
        write(TEXTS, ALERT);
        for (n, path) in [&b"src/client_access.rs"[..], b"src/family_center.rs"]
            .into_iter()
            .enumerate()
        {
            let (text, location) = (PATHS + n * 0x20, LOCATIONS + n * 0x18);
            write(text, path);
            write(location, &text.to_le_bytes());
            write(location + 8, &path.len().to_le_bytes());
            write(location + 16, &[7, 0, 0, 0, 9, 0, 0, 0]);
        }
        for (n, hold) in records.iter().enumerate() {
            write(TABLE + n * SIZE + SLOT, &hold.to_le_bytes());
        }

        let mut pdata = Vec::new();
        funcs.sort_unstable();
        for (start, end) in funcs {
            pdata.extend(u32::try_from(start - BASE).unwrap().to_le_bytes());
            pdata.extend(u32::try_from(end - BASE).unwrap().to_le_bytes());
            pdata.extend(0u32.to_le_bytes());
        }
        let len = pdata.len();
        let segment = |addr, bytes: Vec<u8>, executable| Segment {
            addr,
            bytes: Cow::Owned(bytes),
            executable,
            writable: false,
        };
        let image = Image {
            path: "mock.exe".into(),
            format: Format::Pe,
            build_id: None,
            segments: vec![
                segment(TEXT, text, true),
                segment(RDATA, data, false),
                segment(PDATA, pdata, false),
            ],
            eh_frame_hdr: None,
            arm_exidx: None,
            pdata: Pdata::new(0x8664, BASE, PDATA, len),
            pointer_width: 8,
            function_starts: None,
            data_hits: DataHits::default(),
        };
        alert_hold(&Index::new(&image, Isa::X86_64 { win64: true }))
    }

    #[test]
    fn the_one_module_that_may_hold_alerts_is_found() {
        assert_eq!(find(&[NO, NO, HOLD, NO]), Ok(HOLD));
    }

    #[test]
    fn a_hold_of_another_module_is_left_alone() {
        assert_eq!(find(&[OTHER, NO, HOLD]), Ok(HOLD));
        assert!(find(&[OTHER, NO]).is_err());
    }

    #[test]
    fn a_table_that_is_not_all_functions_or_has_no_hold_is_refused() {
        assert!(find(&[NO, NO]).is_err());
        assert!(find(&[NO, TABLE, HOLD]).is_err());
    }
}
