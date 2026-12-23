//! The commands the client's own sounds are played with, for NotificationVolume (P.103) and
//! SecretRingToneEnabler (P.71).
//!
//! `discord-desktop-platform/src/sounds.rs` plays the app's sounds on a thread of its own. The
//! rest of the client asks for one by building a command on its stack and passing a pointer to it
//! to one `send` function: a `Play` for a one-shot sound (a notification, a mute, someone joining)
//! and a `Ring` for the looped call tones. Both carry the volume the thread plays at as an `f32`,
//! so a detour on `send` can change it, by kind of sound, before the thread sees it. Voice, video,
//! soundboard sounds and soundmoji do not go through these two.
//!
//! Nothing here is assumed about the commands: every offset is where the client's code stores the
//! field in the command it is about to send.
//!
//! - `Play` is built in the function the one logging `notification sound: playing` calls with the
//!   sound's volume: its tag, the `String` that `format!("sounds/{}")` just wrote, and the float
//!   that is the function's own volume argument.
//! - `Ring` is built in the function that picks `call_ringing` or `call_calling`: its tag, the
//!   `&'static str` name (null for silence) and the only float.

use std::collections::HashMap;

use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};

use crate::{
    Found,
    index::{
        Func, Index, Isa, Op, Reg, Step,
        flow::{self, Val},
    },
};

/// The sender of sound commands and where the two commands keep what the plugins read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SoundCommands {
    /// `fn(command: *mut Command)`, the command in the first argument register.
    pub send: usize,
    pub play: Play,
    pub ring: Ring,
    /// Whether the client bundles both [`SECRET_TONES`]: a tone that is not there would ring
    /// silently.
    pub secret_tones: bool,
}

/// The ring tones the client plays once in a thousand calls instead of `call_ringing`.
pub const SECRET_TONES: [&str; 2] = ["call_ringing_beat", "call_ringing_snow_halation"];

/// A one-shot sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Play {
    /// The command's first word.
    pub tag: u64,
    /// The offset of its `String`, `sounds/<name>`: capacity, pointer, length.
    pub name: usize,
    /// The offset of its volume, an `f32` from 0 to 1.
    pub volume: usize,
}

/// The looped call tone, ringing or calling.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Ring {
    /// The command's first word.
    pub tag: u64,
    /// The offset of the tone's name, an `Option<&'static str>`: pointer, length.
    pub name: usize,
    /// The offset of its volume, an `f32` from 0 to 1.
    pub volume: usize,
}

/// The format string of a one-shot sound's name, `sounds/{}`: a 7-byte literal, then an argument.
const SOUND_NAME: &[u8] = b"\x07sounds/\xC0";
/// The most a command is long: the thread copies 0x80 bytes of one.
const COMMAND: isize = 0x80;
/// The most a function is long that only passes the volume on to the one building the command
/// (Stable 2.0.101321).
const THUNK: usize = 0x80;

/// Locates [`SoundCommands`].
pub fn sound_commands(ix: &Index<'_>) -> Found<SoundCommands> {
    if !matches!(ix.isa, Isa::X86_64 { .. }) {
        return Err("only x86-64 is supported".to_owned());
    }
    let notify = ix
        .literal(b"notification sound: playing")
        .one("notification sound")?;
    let mut plays = Vec::new();
    for callee in notify.calls() {
        let Ok(player) = ix.func(callee) else {
            continue;
        };
        plays.extend(sent(ix, &player).iter().filter_map(play));
        if player.size() <= THUNK
            && let [inner] = player.calls()[..]
            && let Ok(inner) = ix.func(inner)
        {
            plays.extend(sent(ix, &inner).iter().filter_map(play));
        }
    }
    plays.dedup();
    let (send, play) = crate::one("one-shot sound command", &plays)?;

    let sender = ix.func(send)?;
    if sender.start != send {
        return Err(format!("the sound sender {send:#x} is no function's start"));
    }
    let mut rings = Vec::new();
    for func in sender.callers().and(&ix.literal(b"call_ringing")) {
        rings.extend(
            sent(ix, &func)
                .iter()
                .filter(|command| command.send == send)
                .filter_map(ring),
        );
    }
    rings.dedup();
    let ring = crate::one("call tone command", &rings)?;
    if ring.tag == play.tag {
        return Err("both sound commands have one tag".to_owned());
    }
    crate::locate::entry_hookable(ix, send)?;
    let bundled = |tone: &&str| !ix.text(format!("sounds/{tone}.mp3").as_bytes()).is_empty();
    Ok(SoundCommands {
        send,
        play,
        ring,
        secret_tones: SECRET_TONES.iter().all(bundled),
    })
}

/// What an SSE register or a stack slot is known to hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Held {
    #[default]
    Unknown,
    /// The function's float argument at a call as `play(name, len, file, volume)`.
    Volume,
    /// The start of the `String` that `format!("sounds/{}")` wrote.
    Name,
}

/// A store into a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stored {
    Imm(u64),
    Word,
    Float(Held),
    Block(Held),
}

/// A command a function builds on its stack and passes to `send`: the stores since the call
/// before, by offset.
#[derive(Debug)]
struct Sent {
    send: usize,
    tag: u64,
    fields: Vec<(usize, Stored)>,
}

fn play(sent: &Sent) -> Option<(usize, Play)> {
    let name = only_at(sent, |stored| stored == Stored::Block(Held::Name))?;
    let volume = float(sent, |held| held == Held::Volume)?;
    let apart = volume >= name + 0x18 || volume + 4 <= name;
    (name >= 8 && volume >= 8 && apart).then_some((
        sent.send,
        Play {
            tag: sent.tag,
            name,
            volume,
        },
    ))
}

fn ring(sent: &Sent) -> Option<Ring> {
    let volume = float(sent, |_| true)?;
    let words = sent
        .fields
        .iter()
        .filter(|(at, stored)| *at > 0 && matches!(stored, Stored::Word))
        .map(|&(at, _)| at)
        .collect::<Vec<_>>();
    // Nothing else is in this command, so the two words are the name's pointer and length.
    let [name, len] = words[..] else {
        return None;
    };
    (len == name + 8 && volume >= 8 && !(name..name + 16).contains(&volume)).then_some(Ring {
        tag: sent.tag,
        name,
        volume,
    })
}

/// The offset of the command's only float, when `is` holds of it.
fn float(sent: &Sent, is: impl Fn(Held) -> bool) -> Option<usize> {
    let mut floats = sent.fields.iter().filter_map(|&(at, stored)| match stored {
        Stored::Float(held) => Some((at, held)),
        _ => None,
    });
    let (at, held) = floats.next()?;
    (floats.next().is_none() && is(held)).then_some(at)
}

fn only_at(sent: &Sent, is: impl Fn(Stored) -> bool) -> Option<usize> {
    let mut found = sent.fields.iter().filter(|&&(_, stored)| is(stored));
    let &(at, _) = found.next()?;
    found.next().is_none().then_some(at)
}

/// The commands `func` builds on its stack and passes to a direct call.
fn sent(ix: &Index<'_>, func: &Func<'_>) -> Vec<Sent> {
    let steps = func.steps();
    let volume = match ix.isa {
        // The volume is the fourth argument.
        Isa::X86_64 { win64: true } => Register::XMM3,
        _ => Register::XMM0,
    };
    let mut floats = Floats::new(volume);
    let mut stores = HashMap::<isize, Stored>::new();
    let mut found = Vec::new();
    flow::walk(ix.isa, &steps, |index, step, regs| {
        floats.step(ix, step, regs, &mut stores);
        if let Op::Store {
            value,
            base,
            offset,
            size: 8,
        } = step.op
            && let Val::Stack(at) = regs[usize::from(base)]
        {
            let stored = flow::imm_of(value, regs).map_or(Stored::Word, Stored::Imm);
            stores.insert(at + offset, stored);
        }
        if !flow::calls(step) || flow::probes_stack(ix.isa, &steps, index) {
            return;
        }
        let arg = |n: usize| {
            ix.isa
                .arg(n)
                .map_or(Val::Unknown, |reg: Reg| regs[usize::from(reg)])
        };
        if let (Op::Call(send), Val::Stack(command)) = (step.op, arg(0))
            && let Some(&Stored::Imm(tag)) = stores.get(&command)
        {
            let mut fields = stores
                .iter()
                .filter(|&(at, _)| (command + 1..command + COMMAND).contains(at))
                .filter_map(|(at, &stored)| Some((usize::try_from(at - command).ok()?, stored)))
                .collect::<Vec<_>>();
            fields.sort_unstable_by_key(|&(at, _)| at);
            found.push(Sent { send, tag, fields });
        }
        let names = match (arg(0), arg(1)) {
            (Val::Stack(out), Val::Addr(format))
                if ix.image.read(format, SOUND_NAME.len()) == Some(SOUND_NAME) =>
            {
                Some(out)
            }
            _ => None,
        };
        stores.clear();
        floats.call(ix.isa, names);
    });
    found
}

/// The SSE registers and the stack slots they are spilled to, as far as the plugins' two fields
/// need them.
struct Floats {
    regs: [Held; 16],
    slots: HashMap<isize, Held>,
}

impl Floats {
    fn new(volume: Register) -> Self {
        let mut regs = [Held::Unknown; 16];
        regs[volume.number()] = Held::Volume;
        Self {
            regs,
            slots: HashMap::new(),
        }
    }

    /// A call keeps `xmm6` to `xmm15` on Win64 and none on System V; `names` is the slot it wrote
    /// the sound's name to.
    fn call(&mut self, isa: Isa, names: Option<isize>) {
        let kept = if isa == (Isa::X86_64 { win64: true }) {
            6
        } else {
            16
        };
        self.regs[..kept].fill(Held::Unknown);
        self.slots.retain(|_, held| *held == Held::Volume);
        if let Some(out) = names {
            self.slots.insert(out, Held::Name);
        }
    }

    fn step(
        &mut self,
        ix: &Index<'_>,
        step: &Step,
        regs: &flow::Regs,
        stores: &mut HashMap<isize, Stored>,
    ) {
        if let Op::Store { base, offset, .. } = step.op
            && let Val::Stack(at) = regs[usize::from(base)]
        {
            self.slots.remove(&(at + offset));
        }
        let Some(insn) = decode(ix, step) else {
            return;
        };
        let xmm = |operand: u32| {
            (insn.op_count() > operand && insn.op_kind(operand) == OpKind::Register)
                .then(|| insn.op_register(operand))
                .filter(|register| register.is_xmm())
                .map(Register::number)
        };
        let slot = || {
            if insn.memory_index() != Register::None {
                return None;
            }
            let base = insn.memory_base();
            if !base.is_gpr64() {
                return None;
            }
            match regs[base.number()] {
                Val::Stack(at) => {
                    let by = i64::from_ne_bytes(insn.memory_displacement64().to_ne_bytes());
                    Some(at + isize::try_from(by).ok()?)
                }
                _ => None,
            }
        };
        let single = insn.mnemonic() == Mnemonic::Movss;
        let moves = single
            || matches!(
                insn.mnemonic(),
                Mnemonic::Movups | Mnemonic::Movaps | Mnemonic::Movdqu | Mnemonic::Movdqa
            );
        match (xmm(0), xmm(1)) {
            (Some(into), Some(from)) if moves => self.regs[into] = self.regs[from],
            (Some(into), None) if moves => {
                self.regs[into] = slot()
                    .and_then(|at| self.slots.get(&at).copied())
                    .unwrap_or_default();
            }
            (Some(into), _) => self.regs[into] = Held::Unknown,
            (None, Some(from)) if moves => {
                if let Some(at) = slot() {
                    let held = self.regs[from];
                    self.slots.insert(at, held);
                    let stored = if single {
                        Stored::Float(held)
                    } else {
                        Stored::Block(held)
                    };
                    stores.insert(at, stored);
                }
            }
            _ => {}
        }
    }
}

fn decode(ix: &Index<'_>, step: &Step) -> Option<Instruction> {
    let code = ix.image.read(step.at, usize::from(step.len))?;
    let insn = Decoder::with_ip(64, code, step.at as u64, DecoderOptions::NONE).decode();
    (!insn.is_invalid()).then_some(insn)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAY: u64 = 1 << 63 | 1;

    /// Stable 2.0.101989's one-shot command, with the words the plugins do not read.
    fn command() -> Sent {
        Sent {
            send: 0x1000,
            tag: PLAY,
            fields: vec![
                (0x08, Stored::Word),
                (0x10, Stored::Word),
                (0x18, Stored::Block(Held::Name)),
                (0x28, Stored::Word),
                (0x30, Stored::Block(Held::Unknown)),
                (0x40, Stored::Word),
                (0x48, Stored::Float(Held::Volume)),
            ],
        }
    }

    #[test]
    fn a_one_shot_command_names_its_sound_and_carries_the_volume_it_was_given() {
        let expected = Play {
            tag: PLAY,
            name: 0x18,
            volume: 0x48,
        };
        assert_eq!(play(&command()), Some((0x1000, expected)));
        assert_eq!(ring(&command()), None);
    }

    #[test]
    fn a_layout_that_is_not_proven_is_no_command() {
        // The only float is not the volume the function was given.
        let mut other = command();
        other.fields[6].1 = Stored::Float(Held::Unknown);
        assert_eq!(play(&other), None);
        // Two floats: either could be the volume.
        let mut two = command();
        two.fields.push((0x50, Stored::Float(Held::Volume)));
        assert_eq!(play(&two), None);
        // No text that `sounds/{}` wrote.
        let mut nameless = command();
        nameless.fields[2].1 = Stored::Block(Held::Unknown);
        assert_eq!(play(&nameless), None);
    }

    #[test]
    fn a_call_tone_is_a_name_and_a_volume_and_nothing_else() {
        let tone = |fields| Sent {
            send: 0x1000,
            tag: 1 << 63,
            fields,
        };
        let fields = vec![
            (0x08, Stored::Word),
            (0x10, Stored::Word),
            (0x18, Stored::Float(Held::Unknown)),
        ];
        assert_eq!(
            ring(&tone(fields.clone())),
            Some(Ring {
                tag: 1 << 63,
                name: 0x08,
                volume: 0x18
            })
        );
        let mut more = fields.clone();
        more.push((0x20, Stored::Word));
        assert_eq!(ring(&tone(more)), None);
        let mut apart = fields;
        apart[1].0 = 0x20;
        assert_eq!(ring(&tone(apart)), None);
    }
}
