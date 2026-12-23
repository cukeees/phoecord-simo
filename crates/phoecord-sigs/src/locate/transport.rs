//! The in-process transport's hook targets that the other locators do not cover: the gateway's
//! frame inflater and per-frame handler, its outgoing encoder and `send_text`, and the two
//! functions a window's next-frame callback is asked for with.
//!
//! Each is anchored on a fact of the code that holds on every desktop build checked (0.1.0.2208 and
//! 0.1.0.2498): a log or redaction string only that code loads, who calls whom, and the shape of a
//! function's opening. Nothing here is a byte pattern of one build.

use std::collections::HashMap;

use crate::{
    Found,
    index::{
        Func, Index, Op, Step, Value,
        flow::{self, Val},
    },
    one,
};

/// Logged by the wrapper that inflates one gateway frame and hands its text to the per-frame
/// handler, when the `zstd-stream` decoder fails.
const ZSTD_FAILED: &[u8] = b"gateway: zstd-stream failed";
/// Logged by the function that encodes a background gateway command and sends it.
const BACKGROUND_DROPPED: &[u8] = b"gateway: background request dropped";
/// The redacted URL the connection's text sender logs: `send_text`'s one callee doing so, or
/// `send_text` itself where the build inlines it (Linux).
const TOKEN_REDACTED: &[u8] = b"/d/token<token>";
/// [`TOKEN_REDACTED`]'s two halves, which the Linux build's linker keeps apart (task 3.4.2).
const TOKEN_PARTS: [&[u8]; 2] = [b"/d/token", b"<token>"];
/// The per-frame handler is the wrapper's one large callee (7.5 KB and more on the builds seen).
const FRAME_HANDLER_MIN: usize = 0x1000;

/// x86-64 registers by `iced_x86` number.
const RCX: u8 = 1;
const RSI: u8 = 6;

/// The register integer argument `index` arrives in on `ix`'s ABI (Win64 or System V).
fn arg(ix: &Index<'_>, index: usize) -> Found<u8> {
    ix.isa
        .arg(index)
        .ok_or_else(|| format!("{:?} has no argument register {index}", ix.isa))
}

/// The incoming gateway path: the inflater and the per-frame handler, both called by the wrapper
/// that logs [`ZSTD_FAILED`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GatewayFrames {
    /// Inflates one frame into its JSON text: the wrapper's first call.
    pub inflate: usize,
    /// The per-frame handler that delivers the text: the wrapper's one large callee.
    pub frame: usize,
}

/// The one function loading `needle` at its start.
fn loader_of<'ix>(ix: &'ix Index<'ix>, needle: &[u8], what: &str) -> Found<Func<'ix>> {
    let anchors = ix.text(needle);
    let mut loaders = Vec::new();
    for at in anchors {
        loaders.extend(ix.loaders(at..at + 1).iter().map(|func| func.start));
    }
    loaders.sort_unstable();
    loaders.dedup();
    ix.func(one(what, &loaders)?)
}

/// [`loader_of`] on `whole`, else the one function loading every one of `parts` at its start:
/// a literal one binary keeps whole, another splits where its linker merged the pieces with
/// other strings (the Linux build, task 3.4.2).
fn loader_of_any<'ix>(
    ix: &'ix Index<'ix>,
    whole: &[u8],
    parts: &[&[u8]],
    what: &str,
) -> Found<Func<'ix>> {
    let whole = match loader_of(ix, whole, what) {
        Ok(func) => return Ok(func),
        Err(why) => why,
    };
    let mut common: Option<Vec<usize>> = None;
    for part in parts {
        let mut loaders = ix
            .text(part)
            .into_iter()
            .flat_map(|at| {
                ix.loaders(at..at + 1)
                    .iter()
                    .map(|f| f.start)
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        loaders.sort_unstable();
        loaders.dedup();
        common = Some(match common {
            None => loaders,
            Some(mut kept) => {
                kept.retain(|start| loaders.binary_search(start).is_ok());
                kept
            }
        });
    }
    match one(what, &common.unwrap_or_default()) {
        Ok(start) => ix.func(start),
        Err(parts) => Err(format!("{whole}; in parts: {parts}")),
    }
}

/// Distinct callees of `func` that are functions, in call order.
fn callees(ix: &Index<'_>, func: &Func<'_>) -> Vec<usize> {
    let mut seen = Vec::new();
    for callee in func.calls() {
        if ix.image.is_function(callee) && !seen.contains(&callee) {
            seen.push(callee);
        }
    }
    seen
}

pub fn gateway_frames(ix: &Index<'_>) -> Found<GatewayFrames> {
    let wrapper = loader_of(ix, ZSTD_FAILED, "zstd-stream wrapper")?;
    let called = callees(ix, &wrapper);
    let inflate = *called
        .first()
        .ok_or_else(|| format!("{wrapper:?} calls nothing"))?;
    let big = called
        .iter()
        .copied()
        .filter(|&callee| ix.func(callee).is_ok_and(|f| f.size() >= FRAME_HANDLER_MIN))
        .collect::<Vec<_>>();
    let frame = one("per-frame handler", &big)?;
    if frame == inflate {
        return Err(format!("{inflate:#x} is both the inflater and the handler"));
    }
    if ix.func(inflate)?.callers().len() != 1 {
        return Err(format!("inflater {inflate:#x} has other callers"));
    }
    Ok(GatewayFrames { inflate, frame })
}

/// The outgoing frame encoder: the first call of the function that logs [`BACKGROUND_DROPPED`],
/// which calls it on both of its paths. A function called from all over the client (its log and
/// tracing helpers, 7076 calls on Stable 2.0.101989) is not it, however often this one calls it.
pub fn gateway_send(ix: &Index<'_>) -> Found<usize> {
    let sender = loader_of(ix, BACKGROUND_DROPPED, "background request sender")?;
    let calls = sender
        .calls()
        .into_iter()
        .filter(|&callee| ix.image.is_function(callee))
        .collect::<Vec<_>>();
    let encoder = *calls
        .first()
        .ok_or_else(|| format!("{sender:?} calls nothing"))?;
    const FEW: usize = 64;
    if calls.iter().filter(|&&callee| callee == encoder).count() >= 2
        && ix.call_sites(encoder).len() <= FEW
    {
        return Ok(encoder);
    }
    // 2.0.x queues the typed command and encodes it later: the encoder is then called from the
    // connection loop that also calls the sender, and is the one callee of it that starts the
    // frame with the `"op"` key.
    let mut found = sender
        .callers()
        .iter()
        .flat_map(Func::calls)
        .filter(|&callee| ix.image.is_function(callee))
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    found.retain(|&callee| ix.func(callee).is_ok_and(|func| writes_op_key(&func)));
    one("gateway frame encoder", &found)
        .or_else(|why| {
            encoder_before_send_text(ix, &sender).map_err(|second| format!("{why}; {second}"))
        })
        .map_err(|why| format!("{sender:?} calls {encoder:#x} only once; {why}"))
}

/// The encoder as the connection loop's callee whose output it hands `send_text` as its frame
/// right after, at two sites or more. Canary 2.0.101978 encodes through a dispatcher on the
/// command's kind, which writes no `"op"` key itself.
fn encoder_before_send_text(ix: &Index<'_>, sender: &Func<'_>) -> Found<usize> {
    let send_text = gateway_send_text(ix)?;
    let mut sites = HashMap::<usize, usize>::new();
    for caller in sender.callers().iter() {
        for encoder in frame_sites(ix, caller, send_text)?.into_iter().flatten() {
            *sites.entry(encoder).or_default() += 1;
        }
    }
    let found = sites
        .into_iter()
        .filter(|&(_, count)| count >= 2)
        .map(|(encoder, _)| encoder)
        .collect::<Vec<_>>();
    one("encoder before send_text", &found)
}

/// The sites in `caller` that call `send_text` as `send_text(out, session, frame)`, with both the
/// output and the frame `String` in stack slots. Each holds the function called right before,
/// when that one returned the frame through its own output slot.
fn frame_sites(ix: &Index<'_>, caller: &Func<'_>, send_text: usize) -> Found<Vec<Option<usize>>> {
    let out = usize::from(ix.isa.slot().ok_or("no return slot register")?);
    let frame = usize::from(arg(ix, 2)?);
    let mut sites = Vec::new();
    let mut last = None;
    flow::walk(ix.isa, &caller.flat_steps(), |_, step, regs| {
        let Op::Call(callee) = step.op else {
            return;
        };
        if callee == send_text
            && let (Val::Stack(_), Val::Stack(slot)) = (regs[out], regs[frame])
        {
            sites.push(
                last.filter(|&(_, written)| written == slot)
                    .map(|(encoder, _)| encoder),
            );
        }
        last = match regs[out] {
            Val::Stack(slot) if callee != send_text && ix.image.is_function(callee) => {
                Some((callee, slot))
            }
            _ => None,
        };
    });
    Ok(sites)
}

/// Whether `func` stores the two bytes `op` (the frame's first key) as a 16-bit immediate.
fn writes_op_key(func: &Func<'_>) -> bool {
    func.steps().iter().any(|step| {
        matches!(
            step.op,
            Op::Store {
                value: Value::Imm(0x706f),
                size: 2,
                ..
            }
        )
    })
}

/// The connection loop's `send_text(out, session, frame)`: the only caller of the text sender that
/// logs the redacted [`TOKEN_REDACTED`] URL, which it calls once.
///
/// The Linux build inlines that logging into `send_text`, so the function loading the URL is
/// `send_text` itself and its only caller is the connection loop, which hands it a frame at many
/// sites.
pub fn gateway_send_text(ix: &Index<'_>) -> Found<usize> {
    let sender = loader_of_any(ix, TOKEN_REDACTED, &TOKEN_PARTS, "redacted token sender")?;
    let callers = sender
        .callers()
        .iter()
        .map(|func| func.start)
        .collect::<Vec<_>>();
    let caller = ix.func(one("send_text", &callers)?)?;
    let calls = caller
        .calls()
        .into_iter()
        .filter(|&callee| callee == sender.start)
        .count();
    if calls <= 1 {
        return Ok(caller.start);
    }
    let frames = frame_sites(ix, &caller, sender.start)?.len();
    if frames >= 2 {
        return Ok(sender.start);
    }
    Err(format!(
        "{caller:?} calls the text sender {sender:?} {calls} times, {frames} of them with a frame"
    ))
}

/// What asking a window for one more frame needs (task 2.4.9's motion).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FrameRequests {
    /// `frame_schedule(window, word)`: boxes a 16-byte closure and pushes it on the window's
    /// next-frame list.
    pub schedule: usize,
    /// Offset in a `Window` of its next-frame callbacks, as `schedule` reads it.
    pub callbacks: usize,
    /// The closure's vtable: drop, size `0x10`, align 8, `call_once`.
    pub closure_vtable: usize,
    /// `App::notify(app, index, version)`.
    pub notify: usize,
}

/// The `Window` field `steps` reads through the window argument and then checks for a borrow
/// (`cmp qword [list + 0x10], 0`): `mov rsi, rcx; …; mov r, [rsi + disp]; cmp [r + 0x10], 0` on
/// Win64. On System V the window arrives in `rdi` and is read through `rdi` or a copy of it.
fn callbacks_read(steps: &[Step], isa: crate::index::Isa) -> Option<usize> {
    const RDI: u8 = 7;
    if isa == crate::index::Isa::Aarch64 {
        return callbacks_read_arm64(steps);
    }
    let win64 = matches!(isa, crate::index::Isa::X86_64 { win64: true });
    let mut window = Vec::new();
    if win64 {
        if steps
            .iter()
            .any(|step| step.op == Op::Move { dst: RSI, src: RCX })
        {
            window.push(RSI);
        }
    } else {
        window.push(RDI);
        window.extend(steps.iter().filter_map(|step| match step.op {
            Op::Move { dst, src: RDI } => Some(dst),
            _ => None,
        }));
    }
    if window.is_empty() {
        return None;
    }
    steps
        .windows(2)
        .find_map(|pair| match (pair[0].op, pair[1].op) {
            (
                Op::Load {
                    reg,
                    base: from,
                    offset,
                    size: 8,
                },
                Op::CmpMem {
                    base,
                    offset: 0x10,
                    size: 8,
                    value: 0,
                },
            ) if base == reg && window.contains(&from) && offset >= 0x1000 => {
                usize::try_from(offset).ok()
            }
            _ => None,
        })
}

/// [`callbacks_read`] on arm64, where the borrow check is a load and a branch: the window
/// arrives in `x0` and is read through it or a copy, `ldr x23, [x19, #0x3830]; ldr x8, [x23,
/// #0x10]` on macOS 2.0.101321 (P.89).
fn callbacks_read_arm64(steps: &[Step]) -> Option<usize> {
    let mut window = vec![0];
    window.extend(steps.iter().filter_map(|step| match step.op {
        Op::Move { dst, src: 0 } => Some(dst),
        _ => None,
    }));
    steps
        .windows(2)
        .find_map(|pair| match (pair[0].op, pair[1].op) {
            (
                Op::Load {
                    reg,
                    base: from,
                    offset,
                    size: 8,
                },
                Op::Load {
                    base,
                    offset: 0x10,
                    size: 8,
                    ..
                },
            ) if base == reg && window.contains(&from) && offset >= 0x1000 => {
                usize::try_from(offset).ok()
            }
            _ => None,
        })
}

/// `frame_schedule`: of the siblings that read the window's next-frame list, the one that
/// allocates its closure as `alloc(0x10, 8)` through the host allocator `alloc` and fills it with
/// a word and a `u32`. `App::notify` is
/// then the callee of the closure's `call_once`'s second callee that reshuffles its two `u32`
/// arguments (`mov r9d, r8d; mov r8d, edx`).
pub fn frame_requests(ix: &Index<'_>, alloc: usize) -> Found<FrameRequests> {
    const HEAD: usize = 40;
    let (size_reg, align_reg) = (arg(ix, 0)?, arg(ix, 1)?);
    let win64 = matches!(ix.isa, crate::index::Isa::X86_64 { win64: true });
    let mut found = Vec::new();
    for site in ix.call_sites(alloc) {
        let Some(func) = ix.function(site) else {
            continue;
        };
        if site - func.start > 0x80 {
            continue;
        }
        let head = func.head(HEAD);
        let Some(at) = head.iter().position(|step| step.at == site) else {
            continue;
        };
        let sized = head[..at].iter().rev().take(3).any(|step| {
            step.op
                == Op::Imm {
                    reg: size_reg,
                    value: 0x10,
                }
        }) && head[..at].iter().rev().take(3).any(|step| {
            step.op
                == Op::Imm {
                    reg: align_reg,
                    value: 8,
                }
        });
        // The closure is `(u64, u32)`: its `u32` goes to `[box + 8]` right after the
        // allocation. A sibling boxing a 16-byte copy (`movups`) is another closure (Linux).
        let fills_u32 = head[at + 1..].iter().take(6).any(|step| {
            matches!(
                step.op,
                Op::Store {
                    offset: 8,
                    size: 4,
                    ..
                }
            )
        });
        if let (true, true, Some(callbacks)) =
            (sized, fills_u32, callbacks_read(&head[..at], ix.isa))
        {
            found.push((func.start, callbacks));
        }
    }
    found.sort_unstable();
    found.dedup();
    let (schedule, callbacks) = one("frame_schedule", &found).map_err(|why| {
        let at = found
            .iter()
            .map(|(start, callbacks)| format!("{start:#x} (+{callbacks:#x})"))
            .collect::<Vec<_>>();
        format!("{why}: {}", at.join(", "))
    })?;
    let image = ix.image;
    let vtables = ix
        .func(schedule)?
        .loads()
        .into_iter()
        .filter(|&vtable| {
            let read = |at: usize| image.read_usize(vtable.checked_add(at)?);
            read(8) == Some(0x10)
                && read(16) == Some(8)
                && read(24).is_some_and(|call| image.is_function(call))
        })
        .collect::<Vec<_>>();
    let mut vtables = vtables;
    vtables.sort_unstable();
    vtables.dedup();
    let closure_vtable = one("frame closure vtable", &vtables)?;
    let call_once = image
        .read_usize(closure_vtable + 24)
        .ok_or("closure vtable unreadable")?;
    let call_once = ix.func(call_once)?;
    let outer = *callees(ix, &call_once)
        .get(1)
        .ok_or_else(|| format!("call_once {call_once:?} makes no second call"))?;
    let outer = ix.func(outer)?;
    // `App::notify(app, index, version)` moves its `u32`s one register on: `mov r9d, r8d;
    // mov r8d, edx` on Win64, `mov ecx, edx; mov edx, esi` on System V.
    let (index, version, third) = (arg(ix, 1)?, arg(ix, 2)?, arg(ix, 3)?);
    let notifies = callees(ix, &outer)
        .into_iter()
        .filter(|&callee| {
            ix.func(callee).is_ok_and(|func| {
                let head = func.head(HEAD_NOTIFY);
                let reshuffles = head.windows(2).any(|pair| {
                    pair[0].op
                        == Op::Move {
                            dst: third,
                            src: version,
                        }
                        && pair[1].op
                            == Op::Move {
                                dst: version,
                                src: index,
                            }
                });
                reshuffles || spills_ids(&head, index)
            })
        })
        .collect::<Vec<_>>();
    // On System V the shuffle also opens unrelated panic helpers the closure calls, so only the
    // call fed from the `(index, version)` pairs counts.
    let notifies = if win64 {
        notifies
    } else if ix.isa == crate::index::Isa::Aarch64 {
        arm64_notify(ix, &outer, index, version)
    } else {
        sysv_notify(ix, &outer, index, version)
    };
    let notify = one("App::notify", &notifies)?;
    Ok(FrameRequests {
        schedule,
        callbacks,
        closure_vtable,
        notify,
    })
}

/// `App::notify` as macOS arm64 2.0.101321 calls it (P.89): in a loop over `(index, version)`
/// pairs, `ldp w1, w2, [x24], #8; mov x0, x19; bl notify`, where `notify` spills the two as one
/// pair as it opens (`stp w1, w2, [sp, #8]`).
fn arm64_notify(ix: &Index<'_>, outer: &Func<'_>, index: u8, version: u8) -> Vec<usize> {
    let steps = outer.steps();
    let mut found = Vec::new();
    for (at, step) in steps.iter().enumerate() {
        let Op::LoadPair {
            regs: [first, second],
            size: 4,
            ..
        } = step.op
        else {
            continue;
        };
        if first != index || second != version {
            continue;
        }
        let Some(target) = steps[at + 1..]
            .iter()
            .take(3)
            .find_map(|step| match step.op {
                Op::Call(target) => Some(target),
                _ => None,
            })
        else {
            continue;
        };
        let spills = ix.func(target).is_ok_and(|func| {
            func.head(HEAD_NOTIFY).iter().any(|step| {
                matches!(step.op, Op::StorePair {
                    values: [a, b],
                    size: 4,
                    ..
                } if a == index && b == version)
            })
        });
        if spills {
            found.push(target);
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// `App::notify` as the Linux build calls it: in a loop over `(index, version)` pairs, `mov esi,
/// [p]; mov edx, [p + 4]` and a call, either direct or through a register the function loaded
/// from the GOT before the loop (`mov rbp, [rip + slot]; …; call rbp`).
fn sysv_notify(ix: &Index<'_>, outer: &Func<'_>, index: u8, version: u8) -> Vec<usize> {
    let steps = outer.steps();
    let mut found = Vec::new();
    for (at, pair) in steps.windows(2).enumerate() {
        let (
            Op::Load {
                reg: first,
                base,
                offset: 0,
                size: 4,
            },
            Op::Load {
                reg: second,
                base: other,
                offset: 4,
                size: 4,
            },
        ) = (pair[0].op, pair[1].op)
        else {
            continue;
        };
        if first != index || second != version || base != other {
            continue;
        }
        let Some(call) = steps[at + 2..]
            .iter()
            .take(3)
            .find(|step| matches!(step.op, Op::Call(_) | Op::Other) && ix.image.is_code(step.at))
        else {
            continue;
        };
        let target = match call.op {
            Op::Call(target) => Some(target),
            // The register call reads its target from the last GOT slot the function loaded.
            _ => steps[..at].iter().rev().find_map(|step| match step.op {
                Op::Global {
                    target,
                    store: false,
                } => ix.image.read_usize(target),
                _ => None,
            }),
        };
        if let Some(target) = target.filter(|&target| ix.image.is_function(target)) {
            found.push(target);
        }
    }
    found.sort_unstable();
    found.dedup();
    found
}

/// The steps `App::notify` is told by from its head.
const HEAD_NOTIFY: usize = 20;

/// Whether `head` stores the `u32` in `index` (`edx` on Win64, `esi` on System V) and another
/// `u32` right after it in one frame: `App::notify`'s entity index and version. 2.0.3 no longer
/// reshuffles them into `r8d` and `r9d` first, but still spills both.
fn spills_ids(head: &[crate::index::Step], index: u8) -> bool {
    head.iter().any(|step| {
        let Op::Store {
            value: crate::index::Value::Reg(reg),
            base,
            offset,
            size: 4,
        } = step.op
        else {
            return false;
        };
        if reg != index {
            return false;
        }
        head.iter().any(|other| {
            matches!(other.op, Op::Store {
                value: crate::index::Value::Reg(value),
                base: b,
                offset: next,
                size: 4,
            } if b == base && next == offset + 4 && value != index)
        })
    })
}

/// The literal `ClientState`'s `Serialize` impl loads: the struct name, then its first field.
const CLIENT_STATE: &[u8] = b"ClientStateguild_versions";
/// [`CLIENT_STATE`]'s two halves, apart in the Linux build (task 3.4.2).
const CLIENT_STATE_PARTS: [&[u8]; 2] = [b"ClientState", b"guild_versions"];

/// The first two field names of `ClientState`, side by side in the strings of a build whose
/// serializer writes JSON straight into its buffer. That one never names the struct, so
/// [`CLIENT_STATE`] is gone there (Canary 2.0.101722).
const CLIENT_STATE_FIELDS: &[u8] = b"guild_versionshighest_last_message_id";
/// The first field's name.
const GUILD_VERSIONS: &[u8] = b"guild_versions";
/// [`CLIENT_STATE_FIELDS`]'s two names, apart in the Linux build (2.0.101828).
const CLIENT_STATE_FIELD_PARTS: [&[u8]; 2] = [GUILD_VERSIONS, b"highest_last_message_id"];

/// The `ClientState` serializer `IDENTIFY`'s builder calls, and how it takes the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ClientStateSerializer {
    pub func: usize,
    /// Which argument the state is, counting from 0: 1 where the result goes through a return
    /// slot (`fn(out, &self)`), 0 where JSON is written straight into the serializer
    /// (`fn(&self, &mut serializer) -> error`).
    pub state_arg: u8,
    /// Byte offset in the state of `guild_versions`, a `BTreeMap`.
    pub guild_versions: usize,
}

/// How many different words of the state the serializer reads: it checks each optional field.
const STATE_WORDS: usize = 4;

/// Locates [`ClientStateSerializer`]: the only function loading the literal that starts with the
/// struct's name and its first field, or both halves where they are apart, or its first two
/// fields, together or apart, where the struct is not named.
pub fn client_state(ix: &Index<'_>) -> Found<ClientStateSerializer> {
    const WHAT: &str = "ClientState serializer";
    let func = loader_of_any(ix, CLIENT_STATE, &CLIENT_STATE_PARTS, WHAT).or_else(|named| {
        loader_of_any(ix, CLIENT_STATE_FIELDS, &CLIENT_STATE_FIELD_PARTS, WHAT)
            .map_err(|fields| format!("{named}; by its fields: {fields}"))
    })?;
    let steps = func.steps();
    let taken = [0_u8, 1]
        .into_iter()
        .filter_map(|arg| {
            let entry = ix.isa.arg(usize::from(arg))?;
            let guild_versions = guild_versions_of(ix, &steps, entry)?;
            Some(ClientStateSerializer {
                func: func.start,
                state_arg: arg,
                guild_versions,
            })
        })
        .collect::<Vec<_>>();
    one("ClientState serializer's state argument", &taken)
}

/// The offset of `guild_versions` in the state, if `entry` is the argument that holds it: the
/// serializer reads [`STATE_WORDS`] or more words of the state, and the first address it takes in
/// the state after loading the field's name is the field's.
fn guild_versions_of(
    ix: &Index<'_>,
    steps: &[crate::index::Step],
    entry: crate::index::Reg,
) -> Option<usize> {
    let mut words = Vec::<isize>::new();
    let mut named = false;
    let mut field = None::<isize>;
    crate::index::flow::follow(ix.isa, steps, entry, |step, holds| match step.op {
        Op::Load {
            base,
            offset,
            size: 8,
            ..
        } if holds(base) && !words.contains(&offset) => words.push(offset),
        Op::Addr { target, .. } => {
            named |= ix.image.read(target, GUILD_VERSIONS.len()) == Some(GUILD_VERSIONS);
        }
        Op::Offset { base, offset, .. } if named && field.is_none() && holds(base) => {
            field = Some(offset);
        }
        _ => {}
    });
    (words.len() >= STATE_WORDS).then_some(())?;
    usize::try_from(field?).ok()
}

/// `bytes`'s static `Bytes` vtable, `[clone, to_vec, to_mut, is_unique, drop]`: the one whose
/// `clone` loads the vtable itself (a static `Bytes` clones into another static one), whose
/// `is_unique` is `xor eax, eax; ret` and whose `drop` is a bare `ret`. The shared and promotable
/// vtables' `drop`s free memory; nothing else has this shape.
pub fn bytes_static(ix: &Index<'_>) -> Found<usize> {
    let image = ix.image;
    let starts_with = |addr: usize, code: &[u8]| {
        image
            .read(addr, code.len())
            .is_some_and(|bytes| bytes == code)
    };
    // `clone` is a leaf without unwind data, so the index has not decoded it: its first
    // instructions are read here, and one of them must load the vtable.
    let loads_itself = |clone: usize, vtable: usize| {
        image.read(clone, 0x20).is_some_and(|code| {
            crate::x86::disasm(code, clone, 8)
                .iter()
                .any(|line| line.target == Some(vtable))
        })
    };
    let mut found = Vec::new();
    for seg in image.segments.iter().filter(|seg| !seg.executable) {
        let words = seg.bytes.len() / 8;
        for i in 0..words.saturating_sub(4) {
            let vtable = seg.addr + i * 8;
            let read = |at: usize| image.read_usize(vtable + at);
            let (Some(drop), Some(is_unique)) = (read(32), read(24)) else {
                continue;
            };
            if !(image.is_code(drop)
                && starts_with(drop, &[0xC3])
                && starts_with(is_unique, &[0x31, 0xC0, 0xC3]))
            {
                continue;
            }
            let fns = [read(0), read(8), read(16)];
            if fns.iter().all(|f| f.is_some_and(|f| image.is_code(f)))
                && fns[0].is_some_and(|clone| loads_itself(clone, vtable))
            {
                found.push(vtable);
            }
        }
    }
    one("static Bytes vtable", &found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{DataHits, Format, Image, Pdata, Segment};
    use crate::index::Isa;
    use std::borrow::Cow;

    const BASE: usize = 0x1_4000_0000;
    const TEXT: usize = BASE + 0x1000;
    const RDATA: usize = BASE + 0x8000;
    const PDATA: usize = BASE + 0x9000;

    /// A made-up Win64 image: `functions` laid out in `.text` at their RVAs, the anchor strings in
    /// `.rdata`, and a `.pdata` entry per function.
    struct Mock {
        text: Vec<u8>,
        rdata: Vec<u8>,
        funcs: Vec<(usize, usize)>,
    }

    impl Mock {
        fn new() -> Mock {
            Mock {
                text: vec![0xCC; 0x6000],
                rdata: vec![0; 0x400],
                funcs: Vec::new(),
            }
        }

        /// A string in `.rdata`; its address.
        fn string(&mut self, at: usize, s: &[u8]) -> usize {
            self.rdata[at..at + s.len()].copy_from_slice(s);
            RDATA + at
        }

        /// A function at `addr` made of `code`, padded with `nop`s to `size` and ending in `ret`.
        fn func(&mut self, addr: usize, size: usize, code: &[Insn]) {
            let mut bytes = Vec::new();
            for insn in code {
                let ip = addr + bytes.len();
                match *insn {
                    Insn::Call(to) => {
                        bytes.push(0xE8);
                        bytes.extend(rel32(ip + 5, to));
                    }
                    Insn::LeaRdx(to) => {
                        bytes.extend([0x48, 0x8D, 0x15]);
                        bytes.extend(rel32(ip + 7, to));
                    }
                    Insn::MovRbpRip(slot) => {
                        bytes.extend([0x48, 0x8B, 0x2D]);
                        bytes.extend(rel32(ip + 7, slot));
                    }
                    Insn::Raw(raw) => bytes.extend_from_slice(raw),
                }
            }
            bytes.resize(size - 1, 0x90);
            bytes.push(0xC3);
            let at = addr - TEXT;
            self.text[at..at + size].copy_from_slice(&bytes);
            self.funcs.push((addr, addr + size));
        }

        fn image(&self) -> Image<'_> {
            let mut funcs = self.funcs.clone();
            funcs.sort_unstable();
            let mut pdata = Vec::new();
            for (start, end) in funcs {
                pdata.extend(((start - BASE) as u32).to_le_bytes());
                pdata.extend(((end - BASE) as u32).to_le_bytes());
                pdata.extend(0u32.to_le_bytes());
            }
            let len = pdata.len();
            let seg = |addr, bytes: Vec<u8>, executable| Segment {
                addr,
                bytes: Cow::Owned(bytes),
                executable,
                writable: false,
            };
            Image {
                path: "mock.exe".into(),
                format: Format::Pe,
                build_id: None,
                segments: vec![
                    seg(TEXT, self.text.clone(), true),
                    seg(RDATA, self.rdata.clone(), false),
                    seg(PDATA, pdata, false),
                ],
                eh_frame_hdr: None,
                arm_exidx: None,
                pdata: Pdata::new(0x8664, BASE, PDATA, len),
                pointer_width: 8,
                function_starts: None,
                data_hits: DataHits::default(),
            }
        }
    }

    impl Mock {
        /// The same functions as a Linux build has them: an ELF whose functions come from
        /// `.eh_frame_hdr` (task 3.4.2).
        fn elf_image(&self) -> Image<'_> {
            const EH: usize = BASE + 0xA000;
            let funcs = self
                .funcs
                .iter()
                .map(|&(start, end)| (start, end, None))
                .collect::<Vec<_>>();
            let seg = |addr, bytes: Vec<u8>, executable| Segment {
                addr,
                bytes: Cow::Owned(bytes),
                executable,
                writable: false,
            };
            Image {
                path: "discord-phoenix".into(),
                format: Format::Elf,
                build_id: None,
                segments: vec![
                    seg(TEXT, self.text.clone(), true),
                    seg(RDATA, self.rdata.clone(), false),
                    seg(EH, crate::image::test_eh_frame(EH, &funcs), false),
                ],
                eh_frame_hdr: Some(EH),
                arm_exidx: None,
                pdata: None,
                pointer_width: 8,
                function_starts: None,
                data_hits: DataHits::default(),
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Insn {
        Call(usize),
        LeaRdx(usize),
        /// `mov rbp, [rip + slot]`: a GOT load.
        MovRbpRip(usize),
        Raw(&'static [u8]),
    }

    fn rel32(next: usize, to: usize) -> [u8; 4] {
        i32::try_from(to as isize - next as isize)
            .unwrap()
            .to_le_bytes()
    }

    /// The gateway's shapes as both checked builds have them, at made-up addresses.
    fn gateway() -> Mock {
        let mut m = Mock::new();
        let zstd = m.string(0x00, b"gateway: zstd-stream failed; reconnecting");
        let dropped = m.string(0x40, b"gateway: background request dropped");
        let token = m.string(0x80, b"/d/token<token>");
        let (wrapper, inflate, handler) = (TEXT, TEXT + 0x100, TEXT + 0x1000);
        m.func(
            wrapper,
            0x40,
            &[Insn::Call(inflate), Insn::LeaRdx(zstd), Insn::Call(handler)],
        );
        m.func(inflate, 0x20, &[]);
        m.func(handler, 0x1200, &[]);
        let (sender, encoder) = (TEXT + 0x200, TEXT + 0x300);
        m.func(
            sender,
            0x40,
            &[
                Insn::Call(encoder),
                Insn::LeaRdx(dropped),
                Insn::Call(encoder),
            ],
        );
        m.func(encoder, 0x20, &[]);
        let (send_text, text_sender) = (TEXT + 0x400, TEXT + 0x500);
        m.func(send_text, 0x20, &[Insn::Call(text_sender)]);
        m.func(text_sender, 0x20, &[Insn::LeaRdx(token)]);
        m
    }

    #[test]
    fn the_gateway_targets_are_found_by_their_strings_and_calls() {
        let m = gateway();
        let image = m.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert_eq!(
            gateway_frames(&ix),
            Ok(GatewayFrames {
                inflate: TEXT + 0x100,
                frame: TEXT + 0x1000,
            })
        );
        assert_eq!(gateway_send(&ix), Ok(TEXT + 0x300));
        assert_eq!(gateway_send_text(&ix), Ok(TEXT + 0x400));
    }

    #[test]
    fn a_second_caller_or_a_missing_anchor_is_a_miss_not_a_guess() {
        let mut m = gateway();
        // Another caller of the text sender: `send_text` is no longer the only one.
        m.func(TEXT + 0x600, 0x20, &[Insn::Call(TEXT + 0x500)]);
        // The encoder called only once.
        m.func(
            TEXT + 0x200,
            0x40,
            &[Insn::Call(TEXT + 0x300), Insn::LeaRdx(RDATA + 0x40)],
        );
        let image = m.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert!(gateway_send_text(&ix).is_err());
        assert!(gateway_send(&ix).is_err());
        let empty = Mock::new();
        let image = empty.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert!(gateway_frames(&ix).is_err());
    }

    #[test]
    fn a_helper_called_from_everywhere_is_not_the_encoder() {
        let mut m = gateway();
        m.func(TEXT + 0x3000, 0x400, &[Insn::Call(TEXT + 0x300); 100]);
        let image = m.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert!(gateway_send(&ix).is_err());
    }

    /// The Linux build's connection loop: `send_text` logs the redacted URL itself and takes the
    /// frame the encoder wrote to a stack slot, `encoded` times; one more frame comes from
    /// elsewhere. The background sender calls no encoder twice.
    fn linux_loop(encoded: usize) -> Mock {
        // sub rsp, 0x100
        const FRAME: &[u8] = &[0x48, 0x81, 0xEC, 0x00, 0x01, 0x00, 0x00];
        // lea rdi, [rsp + 0x60]
        const FRAME_OUT: &[u8] = &[0x48, 0x8D, 0x7C, 0x24, 0x60];
        // lea rdi, [rsp + 0x10]; lea rdx, [rsp + 0x60]; mov rsi, r14
        const SEND: &[u8] = &[
            0x48, 0x8D, 0x7C, 0x24, 0x10, 0x48, 0x8D, 0x54, 0x24, 0x60, 0x4C, 0x89, 0xF6,
        ];
        let mut m = Mock::new();
        let dropped = m.string(0x00, b"gateway: background request dropped");
        let token = m.string(0x40, b"/d/tokensku_name");
        let redacted = m.string(0x60, b"<token>event");
        let (sender, helper) = (TEXT + 0x200, TEXT + 0x280);
        let (encoder, send_text, other) = (TEXT + 0x300, TEXT + 0x400, TEXT + 0x500);
        m.func(sender, 0x40, &[Insn::Call(helper), Insn::LeaRdx(dropped)]);
        m.func(helper, 0x20, &[]);
        m.func(encoder, 0x20, &[]);
        m.func(other, 0x20, &[]);
        m.func(
            send_text,
            0x40,
            &[Insn::LeaRdx(token), Insn::LeaRdx(redacted)],
        );
        let mut code = vec![Insn::Raw(FRAME), Insn::Call(sender)];
        for _ in 0..encoded {
            code.extend([
                Insn::Raw(FRAME_OUT),
                Insn::Call(encoder),
                Insn::Raw(SEND),
                Insn::Call(send_text),
            ]);
        }
        code.extend([Insn::Call(other), Insn::Raw(SEND), Insn::Call(send_text)]);
        m.func(TEXT + 0x1000, 0x200, &code);
        m
    }

    /// `send_text` with its logging inlined is the function loading the URL, not the connection
    /// loop calling it, and the encoder is the callee that writes the frames it is handed.
    #[test]
    fn the_linux_loop_hands_send_text_the_encoder_s_frames() {
        let isa = Isa::X86_64 { win64: false };
        let m = linux_loop(3);
        let image = m.elf_image();
        let ix = Index::new(&image, isa);
        assert_eq!(gateway_send_text(&ix), Ok(TEXT + 0x400));
        assert_eq!(gateway_send(&ix), Ok(TEXT + 0x300));
        // One encoded frame is not enough to tell the encoder.
        let m = linux_loop(1);
        let image = m.elf_image();
        let ix = Index::new(&image, isa);
        assert_eq!(gateway_send_text(&ix), Ok(TEXT + 0x400));
        assert!(gateway_send(&ix).is_err());
        // Read as Win64 the registers hold no frame: a miss, never the loop itself.
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert!(gateway_send_text(&ix).is_err());
    }

    /// `frame_schedule` and its siblings, the closure's `call_once` and `App::notify`, shaped as on
    /// both checked builds.
    #[test]
    fn frame_requests_follow_the_closure_to_app_notify() {
        const MOV_RSI_RCX: &[u8] = &[0x48, 0x89, 0xCE];
        // mov r14, [rsi + 0x3558]; cmp qword [r14 + 0x10], 0
        const LIST: &[u8] = &[
            0x4C, 0x8B, 0xB6, 0x58, 0x35, 0x00, 0x00, 0x49, 0x83, 0x7E, 0x10, 0x00,
        ];
        const SIZE_16: &[u8] = &[0xB9, 0x10, 0x00, 0x00, 0x00, 0xBA, 0x08, 0x00, 0x00, 0x00];
        const SIZE_32: &[u8] = &[0xB9, 0x20, 0x00, 0x00, 0x00, 0xBA, 0x08, 0x00, 0x00, 0x00];
        // mov r9d, r8d; mov r8d, edx
        const SHUFFLE: &[u8] = &[0x45, 0x89, 0xC1, 0x41, 0x89, 0xD0];
        // mov [rax], rdi; mov dword [rax + 8], ebx: the `(u64, u32)` closure.
        const FILL: &[u8] = &[0x48, 0x89, 0x38, 0x89, 0x58, 0x08];
        let mut m = Mock::new();
        let alloc = TEXT + 0x100;
        let (schedule, sibling) = (TEXT + 0x200, TEXT + 0x300);
        let (call_once, first, outer) = (TEXT + 0x400, TEXT + 0x480, TEXT + 0x500);
        let (other, notify) = (TEXT + 0x600, TEXT + 0x700);
        let vtable = RDATA + 0x100;
        for (i, word) in [0, 0x10, 8, call_once].into_iter().enumerate() {
            let at = 0x100 + 8 * i;
            m.rdata[at..at + 8].copy_from_slice(&word.to_le_bytes());
        }
        m.func(alloc, 0x20, &[]);
        m.func(
            schedule,
            0x60,
            &[
                Insn::Raw(MOV_RSI_RCX),
                Insn::Raw(LIST),
                Insn::Raw(SIZE_16),
                Insn::Call(alloc),
                Insn::Raw(FILL),
                Insn::LeaRdx(vtable),
            ],
        );
        // A sibling boxing a bigger closure: not the one.
        m.func(
            sibling,
            0x60,
            &[
                Insn::Raw(MOV_RSI_RCX),
                Insn::Raw(LIST),
                Insn::Raw(SIZE_32),
                Insn::Call(alloc),
            ],
        );
        m.func(call_once, 0x40, &[Insn::Call(first), Insn::Call(outer)]);
        m.func(first, 0x20, &[]);
        m.func(outer, 0x40, &[Insn::Call(other), Insn::Call(notify)]);
        m.func(other, 0x20, &[]);
        m.func(notify, 0x40, &[Insn::Raw(SHUFFLE)]);
        let image = m.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert_eq!(
            frame_requests(&ix, alloc),
            Ok(FrameRequests {
                schedule,
                callbacks: 0x3558,
                closure_vtable: vtable,
                notify,
            })
        );
        // Without the allocator's call shape nothing is picked.
        assert!(frame_requests(&ix, other).is_err());
    }

    /// The static `Bytes` vtable by its self-loading `clone`, its `false` `is_unique` and its empty
    /// `drop`; the `ClientState` serializer by its literal.
    #[test]
    fn the_static_bytes_vtable_and_the_client_state_serializer() {
        let mut m = Mock::new();
        let (clone, other, is_unique, drop, shared_drop) = (
            TEXT + 0x100,
            TEXT + 0x140,
            TEXT + 0x180,
            TEXT + 0x1a0,
            TEXT + 0x1c0,
        );
        let (vtable, shared) = (RDATA + 0x200, RDATA + 0x240);
        // clone: lea rcx, [vtable]; ret (a leaf: no `.pdata` entry).
        let mut code = vec![0x48, 0x8D, 0x0D];
        code.extend(rel32(clone + 7, vtable));
        code.push(0xC3);
        m.text[clone - TEXT..clone - TEXT + code.len()].copy_from_slice(&code);
        m.text[other - TEXT] = 0xC3;
        m.text[is_unique - TEXT..is_unique - TEXT + 3].copy_from_slice(&[0x31, 0xC0, 0xC3]);
        m.text[drop - TEXT] = 0xC3;
        // A shared vtable: its `drop` does work.
        m.text[shared_drop - TEXT..shared_drop - TEXT + 2].copy_from_slice(&[0x90, 0xC3]);
        for (at, words) in [
            (0x200, [clone, other, other, is_unique, drop]),
            (0x240, [other, other, other, is_unique, shared_drop]),
        ] {
            for (i, w) in words.into_iter().enumerate() {
                m.rdata[at + 8 * i..at + 8 * i + 8].copy_from_slice(&w.to_le_bytes());
            }
        }
        let literal = m.string(0x300, b"ClientStateguild_versionshighest_last_message_id");
        m.func(
            TEXT + 0x400,
            0x40,
            &[
                // mov rdi, rdx; mov r14, [rdx + 0x40]; mov rbx, [rdx]; mov r13, [rdx + 0x10];
                // mov r12, [rdx + 0x20]
                Insn::Raw(&[
                    0x48, 0x89, 0xD7, 0x4C, 0x8B, 0x72, 0x40, 0x48, 0x8B, 0x1A, 0x4C, 0x8B, 0x6A,
                    0x10, 0x4C, 0x8B, 0x62, 0x20,
                ]),
                Insn::LeaRdx(literal),
                Insn::LeaRdx(literal + b"ClientState".len()),
                // lea rdx, [rdi + 0x88]
                Insn::Raw(&[0x48, 0x8D, 0x97, 0x88, 0x00, 0x00, 0x00]),
            ],
        );
        let image = m.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert_eq!(bytes_static(&ix), Ok(vtable));
        assert_ne!(bytes_static(&ix), Ok(shared));
        assert_eq!(
            client_state(&ix),
            Ok(ClientStateSerializer {
                func: TEXT + 0x400,
                state_arg: 1,
                guild_versions: 0x88,
            })
        );
    }

    /// Canary 2.0.101722: the serializer writes JSON straight into its buffer, so it names no
    /// struct and takes the state first, the serializer second.
    #[test]
    fn the_client_state_serializer_that_writes_json() {
        let mut m = Mock::new();
        let brace = m.string(0x280, b"{");
        let fields = m.string(0x300, b"guild_versionshighest_last_message_idread_state");
        // mov rdi, rdx; mov rsi, rcx; mov r15, [rcx + 0x40]; mov r14, [rcx]; mov rbp, [rcx + 0x10];
        // mov r13, [rcx + 0x20]; mov rcx, [rdx]
        const READS: &[u8] = &[
            0x48, 0x89, 0xD7, 0x48, 0x89, 0xCE, 0x4C, 0x8B, 0x79, 0x40, 0x4C, 0x8B, 0x31, 0x48,
            0x8B, 0x69, 0x10, 0x4C, 0x8B, 0x69, 0x20, 0x48, 0x8B, 0x0A,
        ];
        // lea rdx, [rdi + 8]
        const FORMATTER: &[u8] = &[0x48, 0x8D, 0x57, 0x08];
        // lea rbx, [rsi + 0x88]
        const FIELD: &[u8] = &[0x48, 0x8D, 0x9E, 0x88, 0x00, 0x00, 0x00];
        m.func(
            TEXT + 0x400,
            0x60,
            &[
                Insn::Raw(READS),
                Insn::LeaRdx(brace),
                Insn::Raw(FORMATTER),
                Insn::LeaRdx(fields),
                Insn::Raw(FIELD),
            ],
        );
        let image = m.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert_eq!(
            client_state(&ix),
            Ok(ClientStateSerializer {
                func: TEXT + 0x400,
                state_arg: 0,
                guild_versions: 0x88,
            })
        );
    }

    /// Linux Canary 2.0.101828: the same serializer with System V's registers, its field names
    /// apart from each other. Another function loads the second name alone.
    #[test]
    fn the_linux_client_state_serializer_that_writes_json() {
        let mut m = Mock::new();
        let brace = m.string(0x280, b"{");
        let first = m.string(0x300, b"guild_versionschannel_stubs");
        let second = m.string(0x340, b"highest_last_message_idread_state_version");
        // mov r14, rsi; mov rbx, rdi; mov r12, [rdi + 0x40]; mov rbp, [rdi]; mov r13, [rdi + 0x10];
        // mov rax, [rdi + 0x20]; mov rdi, [rsi]
        const READS: &[u8] = &[
            0x49, 0x89, 0xF6, 0x48, 0x89, 0xFB, 0x4C, 0x8B, 0x67, 0x40, 0x48, 0x8B, 0x2F, 0x4C,
            0x8B, 0x6F, 0x10, 0x48, 0x8B, 0x47, 0x20, 0x48, 0x8B, 0x3E,
        ];
        // lea rsi, [r14 + 8]
        const FORMATTER: &[u8] = &[0x49, 0x8D, 0x76, 0x08];
        // lea r15, [rbx + 0x88]
        const FIELD: &[u8] = &[0x4C, 0x8D, 0xBB, 0x88, 0x00, 0x00, 0x00];
        // lea rcx, [rbx + 0x40]
        const NEXT_FIELD: &[u8] = &[0x48, 0x8D, 0x4B, 0x40];
        m.func(
            TEXT + 0x400,
            0x60,
            &[
                Insn::Raw(READS),
                Insn::LeaRdx(brace),
                Insn::Raw(FORMATTER),
                Insn::LeaRdx(first),
                Insn::Raw(FIELD),
                Insn::Raw(NEXT_FIELD),
                Insn::LeaRdx(second),
            ],
        );
        m.func(TEXT + 0x500, 0x40, &[Insn::LeaRdx(second)]);
        let image = m.elf_image();
        let ix = Index::new(&image, Isa::X86_64 { win64: false });
        assert_eq!(
            client_state(&ix),
            Ok(ClientStateSerializer {
                func: TEXT + 0x400,
                state_arg: 0,
                guild_versions: 0x88,
            })
        );
    }

    /// A function that names the fields but reads no state is not taken for the serializer.
    #[test]
    fn a_client_state_serializer_without_a_state_is_refused() {
        let mut m = Mock::new();
        let fields = m.string(0x300, b"guild_versionshighest_last_message_id");
        m.func(TEXT + 0x400, 0x40, &[Insn::LeaRdx(fields)]);
        let image = m.image();
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert!(client_state(&ix).is_err());
    }

    /// The Linux build's shapes (task 3.4.2): the redacted URL and `ClientState`'s name split from
    /// what follows them, `frame_schedule` taking System V's registers, and `App::notify` called
    /// through a register loaded from the GOT inside the `(index, version)` loop, past a panic
    /// helper that shuffles its arguments the same way.
    #[test]
    fn the_linux_build_s_transport_targets() {
        // mov rbx, rdi; mov r12, [rbx + 0x3850]; cmp qword [r12 + 0x10], 0
        const LIST: &[u8] = &[
            0x48, 0x89, 0xFB, 0x4C, 0x8B, 0xA3, 0x50, 0x38, 0x00, 0x00, 0x49, 0x83, 0x7C, 0x24,
            0x10, 0x00,
        ];
        // mov edi, 0x10; mov esi, 8
        const SIZE_16: &[u8] = &[0xBF, 0x10, 0x00, 0x00, 0x00, 0xBE, 0x08, 0x00, 0x00, 0x00];
        // mov [rax], r15; mov dword [rax + 8], ebp
        const FILL: &[u8] = &[0x4C, 0x89, 0x38, 0x89, 0x68, 0x08];
        // mov esi, [r15]; mov edx, [r15 + 4]; mov rdi, rbx; call rbp
        const PAIR_CALL: &[u8] = &[
            0x41, 0x8B, 0x37, 0x41, 0x8B, 0x57, 0x04, 0x48, 0x89, 0xDF, 0xFF, 0xD5,
        ];
        // mov ecx, edx; mov edx, esi
        const SHUFFLE: &[u8] = &[0x89, 0xD1, 0x89, 0xF2];
        let mut m = Mock::new();
        let token = m.string(0x00, b"/d/tokensku_name");
        let redacted = m.string(0x20, b"<token>event");
        let client = m.string(0x40, b"ClientStatePresenceUpdate");
        let field = m.string(0x60, b"guild_versionschannel_stubs");
        let (send_text, text_sender, serializer) = (TEXT + 0x400, TEXT + 0x500, TEXT + 0x580);
        m.func(send_text, 0x20, &[Insn::Call(text_sender)]);
        m.func(
            text_sender,
            0x40,
            &[Insn::LeaRdx(token), Insn::LeaRdx(redacted)],
        );
        m.func(
            serializer,
            0x40,
            &[
                // mov rbx, rsi; mov r14, [rsi + 0x40]; mov r15, [rsi]; mov r13, [rsi + 0x10];
                // mov r12, [rsi + 0x20]
                Insn::Raw(&[
                    0x48, 0x89, 0xF3, 0x4C, 0x8B, 0x76, 0x40, 0x4C, 0x8B, 0x3E, 0x4C, 0x8B, 0x6E,
                    0x10, 0x4C, 0x8B, 0x66, 0x20,
                ]),
                Insn::LeaRdx(client),
                Insn::LeaRdx(field),
                // lea rsi, [rbx + 0x88]
                Insn::Raw(&[0x48, 0x8D, 0xB3, 0x88, 0x00, 0x00, 0x00]),
            ],
        );

        let alloc = TEXT + 0x100;
        let schedule = TEXT + 0x200;
        let (call_once, first, outer) = (TEXT + 0x600, TEXT + 0x680, TEXT + 0x700);
        let (panicky, notify) = (TEXT + 0x800, TEXT + 0x900);
        let vtable = RDATA + 0x100;
        let got = RDATA + 0x200;
        for (i, word) in [0, 0x10, 8, call_once].into_iter().enumerate() {
            let at = 0x100 + 8 * i;
            m.rdata[at..at + 8].copy_from_slice(&word.to_le_bytes());
        }
        m.rdata[0x200..0x208].copy_from_slice(&notify.to_le_bytes());
        m.func(alloc, 0x20, &[]);
        m.func(
            schedule,
            0x80,
            &[
                Insn::Raw(LIST),
                Insn::Raw(SIZE_16),
                Insn::Call(alloc),
                Insn::Raw(FILL),
                Insn::LeaRdx(vtable),
            ],
        );
        m.func(call_once, 0x40, &[Insn::Call(first), Insn::Call(outer)]);
        m.func(first, 0x20, &[]);
        m.func(
            outer,
            0x80,
            &[
                Insn::MovRbpRip(got),
                Insn::Raw(PAIR_CALL),
                Insn::Call(panicky),
            ],
        );
        m.func(panicky, 0x40, &[Insn::Raw(SHUFFLE)]);
        m.func(notify, 0x40, &[]);

        let image = m.elf_image();
        let ix = Index::new(&image, Isa::X86_64 { win64: false });
        assert_eq!(gateway_send_text(&ix), Ok(send_text));
        assert_eq!(
            client_state(&ix),
            Ok(ClientStateSerializer {
                func: serializer,
                state_arg: 1,
                guild_versions: 0x88,
            })
        );
        assert_eq!(
            frame_requests(&ix, alloc),
            Ok(FrameRequests {
                schedule,
                callbacks: 0x3850,
                closure_vtable: vtable,
                notify,
            })
        );
        // The same code read as Win64 finds none of it.
        let ix = Index::new(&image, Isa::X86_64 { win64: true });
        assert!(frame_requests(&ix, alloc).is_err());
    }
}
