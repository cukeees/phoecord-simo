//! What FakeDeafen's marks on your own row under a voice channel need (task P.98, x86-64
//! Windows and Linux): where the row builder's member record keeps the mute and deafen flags
//! ([`voice_row`]), and how the user menu's builder is told that it is a voice row's
//! ([`voice_menu`]).
//!
//! The row builder (`voice_user_row`) hands its fifth argument, the member record, to the
//! function that picks the row's mute and deafen icons. That function names each icon by a string
//! key (`VOICE_CHANNEL_DEAFENED`, `SERVER_DEAFENED`, ...), so its code says which byte is which:
//! it ORs your own flag with the server's, then tests the server's alone to choose the text.
//!
//! The source is the same on both systems, the calls are not: the fifth argument is on the stack on
//! Windows, where its slot is never reused, and in `r8` on Linux (System V), from where the
//! function moves it to other registers and to a frame slot that later code may write over
//! ([`Arg`], [`Frame`]). Read on Linux 2.0.101989, 2.0.102028 and 2.0.102037.

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use std::collections::BTreeSet;

use crate::{
    Found,
    index::{Index, Isa},
    locate, one,
};

/// The string keys of the four icons, and whether each is a deafened one.
const KEYS: [(&[u8], bool); 4] = [
    (b"VOICE_CHANNEL_MUTED", false),
    (b"SERVER_MUTED", false),
    (b"VOICE_CHANNEL_DEAFENED", true),
    (b"SERVER_DEAFENED", true),
];
/// The name the user menu's builder gives the menu of a voice row.
const VOICE_MENU: &[u8] = b"GuildVoiceUserContextMenu";
/// The fifth argument at a Win64 function's entry, from `rsp`.
pub const ARG5: i64 = 0x28;

/// The integer arguments the row's hook passes on (`hooks::voice_user_row`).
const PASSED: usize = 12;

/// Where a voice row's member record keeps the flags its icons are drawn by (one byte each).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceRowFlags {
    /// The member muted themselves.
    pub self_mute: usize,
    /// The member deafened themselves.
    pub self_deaf: usize,
    /// The highest offset the row and its icons read in the record: a copy must reach past it.
    pub last: usize,
}

/// [`VoiceRowFlags`] of the row builder ([`super::views::voice_user_row`]): decoded from the one
/// function naming all four icons that reads its flags through a pointer ([`flags_of`]), and
/// taken only when the row builder reads the same four bytes of its own record and writes none of
/// it (so that it can be handed a copy).
pub fn voice_row(ix: &Index<'_>) -> Found<VoiceRowFlags> {
    let win64 = win64(ix)?;
    let at = super::views::voice_user_row(ix)?;
    let mut keys = Vec::new();
    let mut loaders: Option<BTreeSet<usize>> = None;
    for (key, deaf) in KEYS {
        let mut with = BTreeSet::new();
        for hit in ix.text(key) {
            keys.push((hit as u64, deaf));
            with.extend(ix.loaders(hit..hit + 1).iter().map(|f| f.start));
        }
        loaders = Some(match loaders {
            Some(all) => &all & &with,
            None => with,
        });
    }
    let found: Vec<Flags> = loaders
        .unwrap_or_default()
        .into_iter()
        .filter_map(|at| flags_of(&code(ix, at).ok()?, &keys, win64))
        .collect();
    let flags = one("the voice icons' flags", &found)?;
    let row = code(ix, at)?;
    if !win64 {
        passed_on(ix, at, &row)?;
    }
    let record = fifth(&row, win64).ok_or("the voice row's record argument is not decoded")?;
    if let Some(at) = written(&row, record) {
        // A copy handed to it instead would keep what it writes.
        return Err(format!("the voice row writes its record at +{at:#x}"));
    }
    let read = bytes_read(&row, record);
    let four = [
        flags.self_mute,
        flags.self_deaf,
        flags.server_mute,
        flags.server_deaf,
    ];
    if !four.iter().all(|at| read.contains(at)) {
        return Err(format!(
            "the voice row does not read the icons' flags {four:x?} in its record: {read:x?}"
        ));
    }
    let last = read
        .last()
        .copied()
        .unwrap_or_default()
        .max(flags.last)
        .max(super::views::VOICE_ROW_USER as u64 + 7);
    Ok(VoiceRowFlags {
        self_mute: flags.self_mute as usize,
        self_deaf: flags.self_deaf as usize,
        last: last as usize,
    })
}

/// Where the struct behind the user menu builder's fifth argument keeps the byte set for the menu
/// of a voice row: the byte tested right before the builder names the menu
/// `GuildVoiceUserContextMenu`. Builds that name it elsewhere miss.
pub fn voice_menu(ix: &Index<'_>) -> Found<usize> {
    let win64 = win64(ix)?;
    let builder = code(ix, locate::menu::user_menu_builder(ix)?)?;
    let names: Vec<u64> = ix.text(VOICE_MENU).iter().map(|&at| at as u64).collect();
    let options =
        fifth(&builder, win64).ok_or("the user menu's options argument is not decoded")?;
    if !win64 && !steady(&builder) {
        return Err("the user menu's builder moves its stack pointer past its opening".to_owned());
    }
    one(
        "the voice menu's flag",
        &place_flags(&builder, options, &names),
    )
    .map(|at| at as usize)
}

/// Whether the build is a Windows one; an error where it is not x86-64.
fn win64(ix: &Index<'_>) -> Found<bool> {
    match ix.isa {
        Isa::X86_64 { win64 } => Ok(win64),
        _ => Err("the voice row's flags are read on x86-64 only".to_owned()),
    }
}

/// How a function gets a pointer it is given.
#[derive(Debug, Clone, Copy)]
enum Arg {
    /// In the stack slot at `[rbp + n]`, which stays the argument's (Windows).
    Slot(i64),
    /// In this register at the entry (Linux).
    Register(Register),
}

/// The fifth argument of the function `code`.
fn fifth(code: &[Instruction], win64: bool) -> Option<Arg> {
    if win64 {
        stack_slot(code, ARG5).map(Arg::Slot)
    } else {
        Some(Arg::Register(Register::R8))
    }
}

/// Whether the row's hook hands the System V function `code` at `at` everything it takes: no more
/// than [`PASSED`] integers, and no float in a register, which the hook's own code may write over.
fn passed_on(ix: &Index<'_>, at: usize, code: &[Instruction]) -> Found<()> {
    if let Some(args) = locate::stack_arity(ix, &ix.func(at)?).filter(|&args| args > PASSED) {
        return Err(format!(
            "the voice row takes {args} arguments, more than its hook passes on"
        ));
    }
    if takes_float(code) {
        return Err("the voice row takes a float, which its hook does not pass on".to_owned());
    }
    Ok(())
}

/// Whether `code` reads one of `xmm0` to `xmm7` before it writes it or calls anything.
fn takes_float(code: &[Instruction]) -> bool {
    let mut written = Vec::new();
    for insn in code {
        if insn.mnemonic() == Mnemonic::Call {
            return false;
        }
        let xmm = |op: u32| {
            (op < insn.op_count() && insn.op_kind(op) == OpKind::Register)
                .then(|| insn.op_register(op))
                .filter(|reg| (Register::XMM0..=Register::XMM7).contains(reg))
        };
        // `xorps xmm0, xmm0` makes a zero of whatever was there.
        let zeroes = xmm(0).is_some() && xmm(0) == xmm(1);
        if !zeroes
            && (1..insn.op_count())
                .filter_map(xmm)
                .any(|reg| !written.contains(&reg))
        {
            return true;
        }
        written.extend(xmm(0));
    }
    false
}

/// The instructions of the function at `start`.
fn code(ix: &Index<'_>, start: usize) -> Found<Vec<Instruction>> {
    let func = ix.func(start)?;
    let bytes = ix
        .image
        .read(func.start, func.end - func.start)
        .ok_or_else(|| format!("the code at {start:#x} is not readable"))?;
    Ok(
        Decoder::with_ip(64, bytes, func.start as u64, DecoderOptions::NONE)
            .into_iter()
            .collect(),
    )
}

/// Where a function that keeps a frame in `rbp` finds the stack argument at `[rsp + arg]` of its
/// entry: the displacement from `rbp`, by a prologue of pushes, `sub rsp, n` and
/// `lea rbp, [rsp + m]`; a frame of a page or more is `mov eax, n`, a probe and `sub rsp, rax`.
pub(super) fn stack_slot(code: &[Instruction], arg: i64) -> Option<i64> {
    let (mut pushed, mut sub, mut eax) = (0_i64, 0_i64, None);
    for insn in code {
        match insn.mnemonic() {
            Mnemonic::Push => pushed += 8,
            Mnemonic::Sub if insn.op0_register() == Register::RSP => {
                sub = if insn.op1_register() == Register::RAX {
                    eax?
                } else {
                    insn.try_immediate(1).ok()? as i64
                };
            }
            Mnemonic::Mov if insn.op0_register() == Register::EAX => {
                eax = insn.try_immediate(1).ok().map(|n| n as i64);
            }
            Mnemonic::Lea
                if insn.op0_register() == Register::RBP && insn.memory_base() == Register::RSP =>
            {
                return Some(arg + pushed + sub - insn.memory_displacement64() as i64);
            }
            _ => {}
        }
    }
    None
}

/// Where a function that addresses its frame by `rsp` (Linux) keeps the pointer: its slots by their
/// distance from the entry's `rsp`, as the pushes of a call's stack arguments move `rsp`.
#[derive(Default)]
struct Frame {
    /// How far `rsp` is below the entry's.
    sunk: i64,
    /// `sunk` once the function's opening is through; `None` in it.
    body: Option<i64>,
    kept: Vec<i64>,
}

impl Frame {
    /// Takes the effect of `insn`, the pointer being in `holds`; whether it loads the pointer from
    /// a slot.
    fn step(&mut self, insn: &Instruction, holds: &[Register]) -> bool {
        let moves = insn.mnemonic() == Mnemonic::Mov;
        let slot = (insn.memory_base() == Register::RSP && insn.memory_index() == Register::None)
            .then(|| insn.memory_displacement64() as i64 - self.sunk);
        let gives = moves
            && insn.op0_kind() == OpKind::Register
            && insn.op0_register().is_gpr64()
            && slot.is_some_and(|at| self.kept.contains(&at));
        if let Some(at) = slot.filter(|_| writes(insn)) {
            let end = at + insn.memory_size().size() as i64;
            self.kept.retain(|kept| end <= *kept || kept + 8 <= at);
            if moves && insn.op1_kind() == OpKind::Register && holds.contains(&insn.op1_register())
            {
                self.kept.push(at);
            }
        }
        if self.body.is_none() && !sinks(insn) {
            self.body = Some(self.sunk);
        }
        match insn.mnemonic() {
            Mnemonic::Push => self.sunk += 8,
            Mnemonic::Pop => self.sunk -= 8,
            Mnemonic::Sub | Mnemonic::Add if insn.op0_register() == Register::RSP => {
                let by = insn.try_immediate(1).unwrap_or_default() as i64;
                self.sunk += if insn.mnemonic() == Mnemonic::Sub {
                    by
                } else {
                    -by
                };
            }
            // What follows is reached from the function's body, not from the way out before it.
            Mnemonic::Ret | Mnemonic::Jmp => self.sunk = self.body.unwrap_or_default(),
            _ => {}
        }
        gives
    }
}

/// Whether `insn` is one a System V function opens its frame with: a push or `sub rsp, n`.
fn sinks(insn: &Instruction) -> bool {
    insn.mnemonic() == Mnemonic::Push
        || insn.mnemonic() == Mnemonic::Sub && insn.op0_register() == Register::RSP
}

/// Whether `rsp` stays where the opening of `code` puts it until the way out, so that one
/// `[rsp + n]` is one slot all through it.
fn steady(code: &[Instruction]) -> bool {
    !code.iter().skip_while(|insn| sinks(insn)).any(sinks)
}

/// The registers holding one pointer and the bytes loaded through it, followed down the code in
/// address order.
#[derive(Default)]
struct Track {
    holds: Vec<Register>,
    /// The slots it is kept in, on Linux.
    frame: Option<Frame>,
    /// A register whose low byte is the byte at that offset of the struct.
    bytes: Vec<(Register, u64)>,
}

impl Track {
    /// The pointer as `arg` at a function's entry.
    fn of(arg: Arg) -> Track {
        match arg {
            Arg::Slot(_) => Track::default(),
            Arg::Register(reg) => Track {
                holds: vec![reg],
                frame: Some(Frame::default()),
                ..Track::default()
            },
        }
    }

    fn byte(&self, reg: Register) -> Option<u64> {
        let full = reg.full_register();
        self.bytes.iter().find(|(r, _)| *r == full).map(|b| b.1)
    }

    /// The offset `insn` loads one byte from, through the pointer.
    fn loads(&self, insn: &Instruction) -> Option<u64> {
        let byte = matches!(insn.mnemonic(), Mnemonic::Mov | Mnemonic::Movzx)
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_size().size() == 1;
        (byte && self.through(insn)).then(|| insn.memory_displacement64())
    }

    /// Whether `insn`'s memory operand is a field behind the pointer.
    fn through(&self, insn: &Instruction) -> bool {
        self.holds.contains(&insn.memory_base()) && insn.memory_index() == Register::None
    }

    /// Takes the effect of `insn`; `gives` says that it loads the pointer itself.
    fn step(&mut self, insn: &Instruction, gives: bool) {
        let gives = match &mut self.frame {
            Some(frame) => frame.step(insn, &self.holds),
            None => gives,
        };
        let loaded = self.loads(insn);
        let moved = insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Register
            && self.holds.contains(&insn.op1_register());
        if insn.mnemonic() == Mnemonic::Call {
            // What a call may overwrite: on Linux `rsi` and `rdi` too.
            let lost = [
                Register::RSI,
                Register::RDI,
                Register::RAX,
                Register::RCX,
                Register::RDX,
                Register::R8,
                Register::R9,
                Register::R10,
                Register::R11,
            ];
            let lost = &lost[if self.frame.is_some() { 0 } else { 2 }..];
            self.holds.retain(|r| !lost.contains(r));
            self.bytes.retain(|(r, _)| !lost.contains(r));
            return;
        }
        let reads_only = matches!(
            insn.mnemonic(),
            Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Push
        );
        if insn.op0_kind() != OpKind::Register || reads_only {
            return;
        }
        let to = insn.op0_register().full_register();
        self.holds.retain(|r| *r != to);
        self.bytes.retain(|(r, _)| *r != to);
        if let Some(at) = loaded {
            self.bytes.push((to, at));
        } else if moved || gives {
            self.holds.push(to);
        }
    }
}

/// The four flags of a member record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Flags {
    self_mute: u64,
    server_mute: u64,
    self_deaf: u64,
    server_deaf: u64,
    last: u64,
}

/// The flags `code` (its record the second argument) picks the four icons by: it ORs two pairs of bytes, one
/// before it names the muted icons and one before the deafened ones (`keys`: a key's address and
/// whether it is a deafened one), and tests one byte of each pair on its own, the server's (the
/// text then says so). `None` for any other code.
fn flags_of(code: &[Instruction], keys: &[(u64, bool)], win64: bool) -> Option<Flags> {
    let mut track = if win64 {
        Track {
            holds: vec![Register::RDX],
            ..Track::default()
        }
    } else {
        Track::of(Arg::Register(Register::RSI))
    };
    let mut pairs: Vec<(usize, [u64; 2])> = Vec::new();
    let mut alone = BTreeSet::new();
    let mut last = 0;
    for (i, insn) in code.iter().enumerate() {
        let regs = insn.op0_kind() == OpKind::Register && insn.op1_kind() == OpKind::Register;
        match insn.mnemonic() {
            Mnemonic::Or if regs => {
                if let (Some(a), Some(b)) = (
                    track.byte(insn.op0_register()),
                    track.byte(insn.op1_register()),
                ) {
                    pairs.push((i, [a, b]));
                }
            }
            Mnemonic::Test
                if insn.op1_kind() == OpKind::Immediate8
                    || regs && insn.op0_register() == insn.op1_register() =>
            {
                alone.extend(track.byte(insn.op0_register()));
            }
            _ => {}
        }
        if insn.memory_size().size() == 1 && track.through(insn) {
            last = last.max(insn.memory_displacement64());
        }
        track.step(insn, false);
    }
    let named = |from: usize| {
        code[from..].iter().find_map(|insn| {
            let to = insn
                .is_ip_rel_memory_operand()
                .then(|| insn.ip_rel_memory_address())?;
            keys.iter().find(|(at, _)| *at == to).map(|(_, deaf)| *deaf)
        })
    };
    // (your own flag, the server's) of a pair.
    let split = |[a, b]: [u64; 2]| match (alone.contains(&a), alone.contains(&b)) {
        (false, true) => Some((a, b)),
        (true, false) => Some((b, a)),
        _ => None,
    };
    let [(at_mute, mute), (at_deaf, deaf)] = pairs[..] else {
        return None;
    };
    if named(at_mute) != Some(false) || named(at_deaf) != Some(true) {
        return None;
    }
    let ((self_mute, server_mute), (self_deaf, server_deaf)) = (split(mute)?, split(deaf)?);
    Some(Flags {
        self_mute,
        server_mute,
        self_deaf,
        server_deaf,
        last,
    })
}

/// The offsets `code` reads one byte at, through the pointer `arg`.
fn bytes_read(code: &[Instruction], arg: Arg) -> BTreeSet<u64> {
    let mut track = Track::of(arg);
    let mut read = BTreeSet::new();
    for insn in code {
        // `or r11b, [record + n]` and `cmp` read a flag too.
        if insn.memory_size().size() == 1 && !writes(insn) && track.through(insn) {
            read.insert(insn.memory_displacement64());
        }
        track.step(insn, loads_slot(insn, arg));
    }
    read
}

/// Whether `insn` writes its memory operand.
fn writes(insn: &Instruction) -> bool {
    insn.op0_kind() == OpKind::Memory
        && !matches!(
            insn.mnemonic(),
            Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Push | Mnemonic::Call | Mnemonic::Jmp
        )
}

/// The first offset `code` writes at, through the pointer `arg`.
fn written(code: &[Instruction], arg: Arg) -> Option<u64> {
    let mut track = Track::of(arg);
    for insn in code {
        if writes(insn) && track.through(insn) {
            return Some(insn.memory_displacement64());
        }
        track.step(insn, loads_slot(insn, arg));
    }
    None
}

/// Whether `insn` loads the pointer `arg` from the stack slot it is in: `mov reg, [rbp + slot]`
/// (8 bytes).
fn loads_slot(insn: &Instruction, arg: Arg) -> bool {
    let Arg::Slot(slot) = arg else {
        return false;
    };
    insn.mnemonic() == Mnemonic::Mov
        && insn.op0_kind() == OpKind::Register
        && insn.op0_register().is_gpr64()
        && insn.memory_base() == Register::RBP
        && insn.memory_index() == Register::None
        && insn.memory_displacement64() as i64 == slot
}

/// Whether the bytes of `insn`'s memory operand, in the frame `base` points to, hold the one at
/// `slot`.
fn covers(insn: &Instruction, base: Register, slot: i64) -> bool {
    let at = insn.memory_displacement64() as i64;
    insn.memory_base() == base
        && insn.memory_index() == Register::None
        && (at..at + (insn.memory_size().size() as i64).max(1)).contains(&slot)
}

/// The option bytes (behind the pointer `arg`) that `code` tests right before it
/// loads one of `names`: `test r8, r8; je past; lea reg, [name]`, the register loaded from the
/// frame slot the builder copied the byte to, which nothing else writes.
fn place_flags(code: &[Instruction], arg: Arg, names: &[u64]) -> Vec<u64> {
    let base = match arg {
        Arg::Slot(_) => Register::RBP,
        Arg::Register(_) => Register::RSP,
    };
    let mut track = Track::of(arg);
    // The frame slots a byte of the options was copied to.
    let mut kept: Vec<(i64, u64)> = Vec::new();
    for insn in code {
        if insn.mnemonic() == Mnemonic::Mov
            && insn.op0_kind() == OpKind::Memory
            && insn.memory_base() == base
            && let Some(at) = track.byte(insn.op1_register())
        {
            kept.push((insn.memory_displacement64() as i64, at));
        }
        track.step(insn, loads_slot(insn, arg));
    }
    let mut found = BTreeSet::new();
    for (i, insn) in code.iter().enumerate() {
        let names_it = insn.mnemonic() == Mnemonic::Lea
            && insn.is_ip_rel_memory_operand()
            && names.contains(&insn.ip_rel_memory_address());
        let [test, jump] = code[i.saturating_sub(2)..i] else {
            continue;
        };
        if !names_it
            || jump.mnemonic() != Mnemonic::Je
            || jump.near_branch_target() <= insn.ip()
            || test.mnemonic() != Mnemonic::Test
            || test.op0_register() != test.op1_register()
        {
            continue;
        }
        let tested = test.op0_register();
        // The last thing written to the tested register: the frame slot.
        let from = code[..i - 2]
            .iter()
            .rev()
            .find(|b| {
                b.op0_kind() == OpKind::Register
                    && b.op0_register().full_register() == tested.full_register()
                    && !matches!(b.mnemonic(), Mnemonic::Test | Mnemonic::Cmp)
            })
            .filter(|b| b.mnemonic() == Mnemonic::Mov && b.memory_base() == base)
            .map(|b| b.memory_displacement64() as i64);
        let Some(from) = from else { continue };
        let written = code
            .iter()
            .filter(|b| {
                b.op0_kind() == OpKind::Memory
                    && covers(b, base, from)
                    && !matches!(b.mnemonic(), Mnemonic::Test | Mnemonic::Cmp)
            })
            .count();
        if let [(_, at)] = kept.iter().filter(|(s, _)| *s == from).collect::<Vec<_>>()[..]
            && written == 1
        {
            found.insert(*at);
        }
    }
    found.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u64 = 0x1000;
    /// Where the tests' two string keys are.
    const MUTED: u64 = 0x9000;
    const DEAFENED: u64 = 0x9100;
    const KEYS: [(u64, bool); 2] = [(MUTED, false), (DEAFENED, true)];

    fn insns(bytes: &[u8]) -> Vec<Instruction> {
        Decoder::with_ip(64, bytes, AT, DecoderOptions::NONE)
            .into_iter()
            .collect()
    }

    /// Code with `lea rdx, [rip + target]` appended.
    fn lea(code: &mut Vec<u8>, target: u64) {
        let next = AT + code.len() as u64 + 7;
        code.extend([0x48, 0x8d, 0x15]);
        code.extend(((target - next) as u32).to_le_bytes());
    }

    /// The icons' function in short, the record in `rdx`: the muted pair at `+0x71` (yours) and
    /// `+0x73`, the deafened one at `+0x72` and `+0x74`.
    fn icons(alone: [u8; 3]) -> Vec<Instruction> {
        let mut code = vec![
            0x48, 0x89, 0xd7, // mov rdi, rdx
            0x0f, 0xb6, 0x4a, 0x73, // movzx ecx, byte [rdx + 0x73]
            0x84, 0xc9, // test cl, cl
            0x8a, 0x57, 0x71, // mov dl, [rdi + 0x71]
            0x08, 0xca, // or dl, cl
            0x80, 0x7f, 0x78, 0x00, // cmp byte [rdi + 0x78], 0
        ];
        lea(&mut code, MUTED);
        code.extend([
            0x8a, 0x4f, 0x74, // mov cl, [rdi + 0x74]
            0x8a, 0x57, 0x72, // mov dl, [rdi + 0x72]
            0x08, 0xca, // or dl, cl
            0xf6, 0xc2, 0x01, // test dl, 1: both, not a flag of its own
        ]);
        code.extend(alone);
        lea(&mut code, DEAFENED);
        insns(&code)
    }

    #[test]
    fn your_own_flag_is_the_one_never_tested_alone() {
        let flags = flags_of(&icons([0xf6, 0xc1, 0x01]), &KEYS, true); // test cl, 1
        assert_eq!(
            flags,
            Some(Flags {
                self_mute: 0x71,
                server_mute: 0x73,
                self_deaf: 0x72,
                server_deaf: 0x74,
                last: 0x78,
            })
        );
        // Nothing says which of the deafened pair is yours: no guess.
        assert_eq!(flags_of(&icons([0x90, 0x90, 0x90]), &KEYS, true), None);
        // The keys the other way round are another function's.
        let swapped = [(MUTED, true), (DEAFENED, false)];
        assert_eq!(flags_of(&icons([0xf6, 0xc1, 0x01]), &swapped, true), None);
    }

    #[test]
    fn a_stack_argument_is_found_through_the_frame_register() {
        let code = insns(&[
            0x55, // push rbp
            0x48, 0x83, 0xec, 0x30, // sub rsp, 0x30
            0x48, 0x8d, 0x6c, 0x24, 0x20, // lea rbp, [rsp + 0x20]
        ]);
        assert_eq!(stack_slot(&code, ARG5), Some(0x40));
        assert_eq!(stack_slot(&code[..2], ARG5), None, "no frame register");
        let big = insns(&[
            0x55, // push rbp
            0xb8, 0x00, 0x20, 0, 0, // mov eax, 0x2000
            0x48, 0x29, 0xc4, // sub rsp, rax
            0x48, 0x8d, 0x6c, 0x24, 0x20, // lea rbp, [rsp + 0x20]
        ]);
        assert_eq!(stack_slot(&big, ARG5), Some(0x2010));
    }

    #[test]
    fn the_rows_own_reads_are_those_through_its_record() {
        let code = insns(&[
            0x48, 0x8b, 0x45, 0x40, // mov rax, [rbp + 0x40]
            0x8a, 0x48, 0x72, // mov cl, [rax + 0x72]
            0x0a, 0x48, 0x74, // or cl, [rax + 0x74]
            0x48, 0x8b, 0x45, 0x48, // mov rax, [rbp + 0x48]: another argument
            0x8a, 0x48, 0x10, // mov cl, [rax + 0x10]
        ]);
        assert_eq!(
            bytes_read(&code, Arg::Slot(0x40))
                .into_iter()
                .collect::<Vec<_>>(),
            [0x72, 0x74]
        );
        assert_eq!(written(&code, Arg::Slot(0x40)), None);
        let code = insns(&[
            0x48, 0x8b, 0x45, 0x40, // mov rax, [rbp + 0x40]
            0x88, 0x48, 0x72, // mov [rax + 0x72], cl
        ]);
        assert_eq!(written(&code, Arg::Slot(0x40)), Some(0x72));
    }

    #[test]
    fn the_voice_menu_is_told_by_the_byte_tested_before_its_name() {
        let menu = |again: &[u8]| {
            let mut code = vec![
                0x4c, 0x8b, 0x75, 0x40, // mov r14, [rbp + 0x40]
                0x41, 0x8a, 0x86, 0xb6, 0, 0, 0, // mov al, [r14 + 0xb6]
                0x88, 0x45, 0x10, // mov [rbp + 0x10], al
            ];
            code.extend(again);
            code.extend([
                0x44, 0x8a, 0x5d, 0x10, // mov r11b, [rbp + 0x10]
                0x45, 0x84, 0xdb, // test r11b, r11b
                0x74, 0x07, // je past the name
            ]);
            lea(&mut code, MUTED);
            place_flags(&insns(&code), Arg::Slot(0x40), &[MUTED])
        };
        assert_eq!(menu(&[]), [0xb6]);
        // The slot is written again: what is tested is not known.
        assert_eq!(menu(&[0x88, 0x5d, 0x10]), [0u64; 0]); // mov [rbp + 0x10], bl
    }

    /// Linux 2.0.101989's icons' function in short: the record in `rsi`, then in `r14`.
    #[test]
    fn the_flags_are_read_from_a_system_v_function() {
        let mut code = vec![
            0x49, 0x89, 0xf6, // mov r14, rsi
            0x0f, 0xb6, 0x76, 0x73, // movzx esi, byte [rsi + 0x73]
            0x40, 0x84, 0xf6, // test sil, sil
            0x41, 0x8a, 0x4e, 0x71, // mov cl, [r14 + 0x71]
            0x40, 0x08, 0xf1, // or cl, sil
            0x41, 0x80, 0x7e, 0x78, 0x00, // cmp byte [r14 + 0x78], 0
        ];
        lea(&mut code, MUTED);
        code.extend([
            0xff, 0x15, 0, 0, 0, 0, // call [rip]
            0x41, 0x8a, 0x4e, 0x74, // mov cl, [r14 + 0x74]
            0x41, 0x8a, 0x56, 0x72, // mov dl, [r14 + 0x72]
            0x08, 0xca, // or dl, cl
            0xf6, 0xc1, 0x01, // test cl, 1
        ]);
        lea(&mut code, DEAFENED);
        let code = insns(&code);
        assert_eq!(
            flags_of(&code, &KEYS, false),
            Some(Flags {
                self_mute: 0x71,
                server_mute: 0x73,
                self_deaf: 0x72,
                server_deaf: 0x74,
                last: 0x78,
            })
        );
        assert_eq!(flags_of(&code, &KEYS, true), None, "not Windows code");
    }

    const R8: Arg = Arg::Register(Register::R8);

    #[test]
    fn a_register_argument_is_followed_through_its_frame_slot() {
        let head = [
            0x41, 0x54, // push r12
            0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
            0x4d, 0x89, 0xc4, // mov r12, r8
            0x4c, 0x89, 0x64, 0x24, 0x08, // mov [rsp + 8], r12
            0x45, 0x31, 0xe4, // xor r12d, r12d
            0x41, 0x8a, 0x44, 0x24, 0x10, // mov al, [r12 + 0x10]: not the record any more
            0x50, // push rax
            0x4c, 0x8b, 0x64, 0x24, 0x10, // mov r12, [rsp + 0x10]: the slot, one push further
            0x58, // pop rax
        ];
        let read = |tail: &[u8]| {
            let code = insns(&[&head[..], tail].concat());
            (
                bytes_read(&code, R8).into_iter().collect::<Vec<_>>(),
                written(&code, R8),
            )
        };
        // mov al, [r12 + 0x72]; mov [r12 + 0x74], al
        let tail = [0x41, 0x8a, 0x44, 0x24, 0x72, 0x41, 0x88, 0x44, 0x24, 0x74];
        assert_eq!(read(&tail), (vec![0x72], Some(0x74)));
        assert_eq!(read(&tail[..5]), (vec![0x72], None));
        // The way out in the middle; the code after it finds the slot where the body does.
        let tail = [
            0x48, 0x83, 0xc4, 0x20, // add rsp, 0x20
            0x41, 0x5c, // pop r12
            0xc3, // ret
            0x48, 0x8b, 0x44, 0x24, 0x08, // mov rax, [rsp + 8]
            0x8a, 0x48, 0x71, // mov cl, [rax + 0x71]
            0x48, 0x89, 0x4c, 0x24, 0x08, // mov [rsp + 8], rcx: something else's now
            0x48, 0x8b, 0x44, 0x24, 0x08, // mov rax, [rsp + 8]
            0x8a, 0x48, 0x73, // mov cl, [rax + 0x73]
        ];
        assert_eq!(read(&tail), (vec![0x71], None));
    }

    #[test]
    fn the_voice_menu_is_told_on_linux_too() {
        let menu = |again: &[u8]| {
            let mut code = vec![
                0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
                0x41, 0x8a, 0x80, 0xb6, 0, 0, 0, // mov al, [r8 + 0xb6]
                0x88, 0x44, 0x24, 0x17, // mov [rsp + 0x17], al
            ];
            code.extend(again);
            code.extend([
                0x44, 0x8a, 0x4c, 0x24, 0x17, // mov r9b, [rsp + 0x17]
                0x45, 0x84, 0xc9, // test r9b, r9b
                0x74, 0x07, // je past the name
            ]);
            lea(&mut code, MUTED);
            let code = insns(&code);
            (steady(&code), place_flags(&code, R8, &[MUTED]))
        };
        assert_eq!(menu(&[]), (true, vec![0xb6]));
        // Written over by eight bytes at once: mov [rsp + 0x10], rcx.
        assert_eq!(menu(&[0x48, 0x89, 0x4c, 0x24, 0x10]), (true, vec![]));
        assert!(!menu(&[0x50]).0, "push rax: another slot is at rsp + 0x17");
    }

    #[test]
    fn a_float_argument_is_noticed_before_the_first_call() {
        let store = [0x0f, 0x11, 0x04, 0x24]; // movups [rsp], xmm0
        let zero = [0x0f, 0x57, 0xc0]; // xorps xmm0, xmm0
        let call = [0xff, 0x15, 0, 0, 0, 0]; // call [rip]
        assert!(takes_float(&insns(&store)));
        assert!(!takes_float(&insns(&[&zero[..], &store].concat())));
        assert!(!takes_float(&insns(&[&call[..], &store].concat())));
    }
}
