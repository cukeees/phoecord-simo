//! The profile surface on the running Phoenix (task 2.3.14): the [`ProfileClient`] of
//! [`crate::ui::profile::ProfileHook`].
//!
//! * **Whose profile:** the view keeps the viewed user's id at [`USER_ID_OFFSET`]. A read that
//!   fails turns the surface off for the rest of the run; a value that is no snowflake leaves
//!   that one view without the sections (said once), and the others are still drawn. Checked
//!   live on the profile panel beside a DM (the owner, 2026-11-29) and on the member popout
//!   (ken, 2026-12-04); the full-profile modal was not checked.
//! * **The facts:** what [`Seen`] kept of the client's own profile answers (linked accounts and
//!   the server asked for) and what the plugins' [`Models`] know (platforms, picture links,
//!   permissions), so only an in-process launch has any.
//! * **Drawing:** a text element for each of the sections' [`lines`], through the shared
//!   [`Builders::append`]; strings are kept by [`intern`]. Unstyled, and nothing is clickable.
//!   With the UI kit (2.4.9) the sections are styled and their buttons clickable; in an
//!   in-process launch PermissionsViewer's roles button and ViewIcons' picture buttons run the
//!   plugins' user menu entries ([`KitShared::set_menu`], 2.4.16), so their windows open.
//!
//! * **Where:** the popout and the panel beside a DM are built, inside `ProfileView`'s render, as
//!   `div`s that are then turned into elements. [`install_card`] redirects those two calls, and
//!   the sections are pushed into the frame just before. Without it they follow the whole view,
//!   which on a popout is outside the popout (seen live on 0.1.0.2498).
//!   A frame is still outside the card, so the sections are first offered to the card's body
//!   (`profile-body`). The render appends the card's footer (the "View Full Profile" button, the
//!   message box) to that `div` with one call, `(out, body, footer)`, which is redirected too,
//!   and the sections go in before the footer. Found by [`footer_call`]: the child push right
//!   before the call to the preview's body, told by what the pushing function does
//!   ([`child_push`]), since its bytes differ from one client build to the next.
//! * **Linux (3.4.4):** the client calls through GOT slots (`call [rip + slot]`), so the frames'
//!   calls are found by the slots that hold `into_any_element`, and redirected by pointing the
//!   call at a slot of ours. The footer is pushed into the body by a call found by following the
//!   body's stack slot from its name on ([`footer_call_sysv`]): the render is laid out otherwise
//!   than on Windows, with the preview's body built inline before the card's.

// The card redirect (`install_card`) runs where the hooks do; its helpers stay for the tests.
#![cfg_attr(not(native_hooks), allow(dead_code, unused_imports))]

use crate::found::View;
#[cfg(native_hooks)]
use crate::hooks::ProcessMemory;
use crate::hooks::abi::Memory;
#[cfg(any(all(windows, target_arch = "x86_64"), target_os = "macos"))]
use crate::hooks::context_menu::redirect_call;
#[cfg(all(windows, target_arch = "x86_64"))]
use crate::hooks::element::CHILDREN;
use crate::hooks::element::{Builders, Child, ElementError, Two, intern};
use crate::hooks::guard::LogFn;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use crate::linux::detour::redirect_call;
use crate::log::Logger;
use crate::ui::kit::{Axis, Node, Surface};
use crate::ui::profile::{Facts, Models, ProfileClient, ProfileHook, Section, Seen, lines};
use crate::ui::profile_ui::{self, ProfileAction, ProfileState};
use phoecord_i18n::{Args, Localizer};
use phoecord_transport::config::Config;
use phoecord_transport::menu::MenuClick;
use std::cell::Cell;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Offset in `ProfileView` (render's `self`, [`RenderCall::state`]) of the viewed user's id, a
/// `u64`. Phoenix 0.1.0.2208: on the panel beside a DM the id is at `0x260` and four more
/// places, `0x1018` among them (private recon note `re-2-3-10-render-abi-2026-11-29.md`, "Live
/// read"); on the member popout only at `0x1018` (ken, 2026-12-04, equal to the client's "Copy
/// User ID"; `0x260` held no snowflake there, which had turned the surface off).
/// This is 0.1.0.2208's; the running build's is `view_layout::current().profile_user`
/// (`+0x10a0` on 0.1.0.2498, read live 2026-12-07).
pub const USER_ID_OFFSET: usize = 0x1018;

/// Whether `id` can be a user's id at `now_ms` (Unix milliseconds): its time is after the first
/// day of Discord's epoch and not in the future. Pointers and small numbers are neither.
pub fn is_snowflake(id: u64, now_ms: u64) -> bool {
    /// Discord's epoch, 2015-01-01, in Unix milliseconds.
    const EPOCH_MS: u64 = 1_420_070_400_000;
    const DAY_MS: u64 = 86_400_000;
    let age = id >> 22;
    age >= DAY_MS && EPOCH_MS + age <= now_ms.saturating_add(DAY_MS)
}

/// What the client's profile answers said, filled once the surface asked for it.
static SEEN: OnceLock<Arc<Mutex<Seen>>> = OnceLock::new();

/// The process's [`Seen`]; from the first call on, [`observe_response`] fills it.
pub fn seen() -> Arc<Mutex<Seen>> {
    SEEN.get_or_init(Arc::default).clone()
}

/// One REST answer on its way to the client. Without the profile surface nothing is kept.
pub fn observe_response(method: &str, url: &str, status: u16, body: &[u8]) {
    if let Some(seen) = SEEN.get() {
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .observe(method, url, status, body);
    }
}

/// Asks for the profile answer of a user and keeps it in [`seen`]: on the proxy transport the
/// client's answers go through the proxy, so the loader never sees them itself. Called on the UI
/// thread: it must hand the work to another thread.
pub type ProfileFetch = Box<dyn Fn(u64) + Send + Sync>;

/// How long one open profile goes on asking for its answer, and how often.
const ASK_FOR: Duration = Duration::from_secs(5);
const ASK_AGAIN: Duration = Duration::from_millis(500);
/// When a user whose answer never came is asked for again, and one whose answer is held is
/// refreshed: a profile left open is drawn over and over.
const RETRY_AFTER: Duration = Duration::from_secs(30);
const REFRESH_AFTER: Duration = Duration::from_secs(300);

/// When a user's answer was first and last asked for.
#[derive(Clone, Copy)]
struct Asked {
    first: Instant,
    last: Instant,
}

/// Whether a view of a user whose answer was asked for at `asked` goes on waiting for it (so
/// the view is drawn again), and whether to ask again now. A held answer is asked for again only
/// after [`REFRESH_AFTER`].
fn ask(asked: &mut Option<Asked>, now: Instant, known: bool) -> (bool, bool) {
    let stale = if known { REFRESH_AFTER } else { RETRY_AFTER };
    let a = match asked {
        Some(a) if now.duration_since(a.last) < stale => a,
        _ => {
            *asked = Some(Asked {
                first: now,
                last: now,
            });
            return (!known, true);
        }
    };
    let waiting = !known && now.duration_since(a.first) < ASK_FOR;
    let again = waiting && now.duration_since(a.last) >= ASK_AGAIN;
    if again {
        a.last = now;
    }
    (waiting, again)
}

thread_local! {
    /// The `ProfileView` render running on this thread whose frame is not made yet.
    static RENDERING: Cell<Option<RenderCall>> = const { Cell::new(None) };
}

/// What the redirected calls draw with and then call.
static CARD: OnceLock<Card> = OnceLock::new();

struct Card {
    /// The profile hook, given the frame as the render's `out`.
    hook: Box<dyn ViewHook>,
    /// The same, given the card's body.
    body: Box<dyn ViewHook>,
    /// The client's `into_any_element`, which the redirected calls were for.
    into_any: Two,
}

/// The string each frame is named by, next to the call that turns it into an element
/// (0.1.0.2498: `panel-frame` `0xd8` bytes before it, `popout-frame` `0x134`).
const FRAMES: [&[u8]; 2] = [b"panel-frame", b"popout-frame"];
/// How far before the call the frame's name is looked for.
const NAMED_WITHIN: usize = 0x200;
/// More call sites than this are not the frames'.
const MOST_SITES: usize = 4;

/// The call that appends the card's footer to its body: `fn(out, body, &footer) -> out`, the
/// footer an optional element.
type BodyEnd = unsafe extern "C-unwind" fn(usize, usize, usize) -> usize;

/// The client's footer-appending function, once its call is redirected.
static BODY: OnceLock<BodyEnd> = OnceLock::new();

/// How that function starts on 0.1.0.2498 up to 2.0.101652: it pushes an optional child into
/// `body + 0x40`, a `Div`'s children. `push rbp, rsi; sub rsp, 0x58; lea rbp, [rsp+0x50];
/// mov [rbp], -2; mov rsi, rcx; movups xmm0, [r8]; movups xmm1, [r8+0x10];
/// movaps [rbp-0x20], xmm1; movaps [rbp-0x30], xmm0; mov [rbp-8], rdx; lea rcx, [rdx+0x40];
/// lea rdx, [rbp-0x30]; call`. Later builds compile the same function otherwise (2.0.101989
/// passes the child on without copying it, 2.0.102155 copies it through other registers), and
/// [`child_push`] tells those by what they do.
#[cfg(all(windows, target_arch = "x86_64"))]
const CHILD_PUSH: [u8; 52] = [
    0x55, 0x56, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x8D, 0x6C, 0x24, 0x50, 0x48, 0xC7, 0x45, 0x00, 0xFE,
    0xFF, 0xFF, 0xFF, 0x48, 0x89, 0xCE, 0x41, 0x0F, 0x10, 0x00, 0x41, 0x0F, 0x10, 0x48, 0x10, 0x0F,
    0x29, 0x4D, 0xE0, 0x0F, 0x29, 0x45, 0xD0, 0x48, 0x89, 0x55, 0xF8, 0x48, 0x8D, 0x4A, 0x40, 0x48,
    0x8D, 0x55, 0xD0, 0xE8,
];
/// How much of a function [`child_push`] reads (2.0.102155: `0x57` bytes to its `ret`).
#[cfg(all(windows, target_arch = "x86_64"))]
const PUSH_READ: usize = 0x80;
/// The id of the card's body.
#[cfg_attr(target_os = "macos", allow(dead_code))]
const BODY_NAME: &[u8] = b"profile-body";
/// The id of the body of a profile being previewed, which the function the render calls right
/// after the footer names.
#[cfg(all(windows, target_arch = "x86_64"))]
const PREVIEW_NAME: &[u8] = b"preview-body";
/// How far into that function its name is looked for (0.1.0.2498: `0x25`).
#[cfg(all(windows, target_arch = "x86_64"))]
const PREVIEW_WITHIN: usize = 0x80;
/// How far before a frame's call the body's name is looked for (0.1.0.2498: `0x2550`).
#[cfg_attr(target_os = "macos", allow(dead_code))]
const BODY_WITHIN: usize = 0x4000;

/// Whether `code`, a function's start (Win64), is `fn(out, div, &child) -> out` that pushes the
/// child into `div`'s children and moves the `div` to `out`. It is run in the head from its first
/// instruction to its `ret`, and everything it does must be exactly this:
///
/// 1. one call with `div +` [`CHILDREN`] and the child, as given or as a whole copy (its 32
///    bytes) on the function's own stack;
/// 2. one call `(out, div, size)`, the move, with room for the children in `size`;
/// 3. a return of `out`.
///
/// Between them only registers and its own stack may change: a branch, a third call, a write
/// elsewhere or an instruction not known here is a no.
#[cfg(all(windows, target_arch = "x86_64"))]
fn child_push(code: &[u8]) -> bool {
    use iced_x86::{Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
    use std::collections::HashMap;

    /// What a register or a stack slot holds.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Holds {
        Out,
        /// The address this far into the `div`.
        Div(u64),
        /// The address this far into the child.
        Child(u64),
        /// The address of the function's own stack, from its `rsp` at entry.
        Stack(i64),
        /// 16 bytes of the child, from this far in.
        Bytes(u64),
        Number(u64),
    }
    type Regs = HashMap<Register, Holds>;

    /// The address of `ins`'s memory operand.
    fn address(ins: &Instruction, regs: &Regs) -> Option<Holds> {
        if ins.memory_index() != Register::None || ins.segment_prefix() != Register::None {
            return None;
        }
        let far = ins.memory_displacement64();
        match regs.get(&ins.memory_base())? {
            Holds::Div(at) => Some(Holds::Div(at.wrapping_add(far))),
            Holds::Child(at) => Some(Holds::Child(at.wrapping_add(far))),
            Holds::Stack(at) => Some(Holds::Stack(at.wrapping_add(far as i64))),
            _ => None,
        }
    }

    let mut regs: Regs = HashMap::from([
        (Register::RCX, Holds::Out),
        (Register::RDX, Holds::Div(0)),
        (Register::R8, Holds::Child(0)),
        (Register::RSP, Holds::Stack(0)),
    ]);
    let mut stack: HashMap<i64, Holds> = HashMap::new();
    let mut calls = 0;
    for ins in Decoder::with_ip(64, code, 0, DecoderOptions::NONE) {
        if ins.is_invalid() {
            return false;
        }
        let kinds = (ins.op0_kind(), ins.op1_kind());
        let Some(&Holds::Stack(rsp)) = regs.get(&Register::RSP) else {
            return false;
        };
        match (ins.mnemonic(), kinds) {
            (Mnemonic::Nop, _) => {}
            (Mnemonic::Push, (OpKind::Register, _)) => {
                regs.insert(Register::RSP, Holds::Stack(rsp - 8));
                stack.remove(&(rsp - 8));
            }
            (Mnemonic::Pop, (OpKind::Register, _)) => {
                regs.remove(&ins.op0_register());
                regs.insert(Register::RSP, Holds::Stack(rsp + 8));
            }
            (Mnemonic::Sub | Mnemonic::Add, (OpKind::Register, _))
                if ins.op0_register() == Register::RSP
                    && matches!(kinds.1, OpKind::Immediate8to64 | OpKind::Immediate32to64) =>
            {
                let by = ins.immediate(1) as i64;
                let by = if ins.mnemonic() == Mnemonic::Sub {
                    -by
                } else {
                    by
                };
                regs.insert(Register::RSP, Holds::Stack(rsp + by));
            }
            (Mnemonic::Lea, (OpKind::Register, OpKind::Memory)) => {
                let Some(at) = address(&ins, &regs) else {
                    return false;
                };
                regs.insert(ins.op0_register(), at);
            }
            (Mnemonic::Mov, (OpKind::Register, OpKind::Register)) => {
                let (to, from) = (ins.op0_register(), ins.op1_register());
                // A part of a register is not followed.
                if to.full_register() != to || from.full_register() != from {
                    return false;
                }
                match regs.get(&from).copied() {
                    Some(held) => regs.insert(to, held),
                    None => regs.remove(&to),
                };
            }
            (
                Mnemonic::Mov,
                (
                    OpKind::Register,
                    OpKind::Immediate32 | OpKind::Immediate64 | OpKind::Immediate32to64,
                ),
            ) => {
                let to = ins.op0_register().full_register();
                regs.insert(to, Holds::Number(ins.immediate(1)));
            }
            // Loads: of the child's bytes, or of what was kept on the stack.
            (
                Mnemonic::Mov | Mnemonic::Movups | Mnemonic::Movaps,
                (OpKind::Register, OpKind::Memory),
            ) => {
                let to = ins.op0_register();
                let held = match address(&ins, &regs) {
                    Some(Holds::Child(at)) if to.is_xmm() => Some(Holds::Bytes(at)),
                    Some(Holds::Stack(at)) if to.is_gpr64() => stack.get(&at).copied(),
                    _ => None,
                };
                let Some(held) = held else {
                    return false;
                };
                regs.insert(to, held);
            }
            // Stores: on its own stack only, below what the caller has there.
            (
                Mnemonic::Mov | Mnemonic::Movups | Mnemonic::Movaps,
                (OpKind::Memory, OpKind::Register | OpKind::Immediate32to64),
            ) => {
                let size = ins.memory_size().size() as i64;
                let Some(Holds::Stack(at)) = address(&ins, &regs) else {
                    return false;
                };
                if at < rsp || at + size > 0 {
                    return false;
                }
                stack.retain(|&slot, held| {
                    let room = if matches!(held, Holds::Bytes(_)) {
                        16
                    } else {
                        8
                    };
                    slot + room <= at || at + size <= slot
                });
                if kinds.1 == OpKind::Register
                    && let Some(&held) = regs.get(&ins.op1_register())
                {
                    stack.insert(at, held);
                }
            }
            (Mnemonic::Call, (OpKind::NearBranch64, _)) => {
                let arg = |reg| regs.get(&reg).copied();
                let as_expected = match calls {
                    0 => {
                        let child = match arg(Register::RDX) {
                            Some(Holds::Child(0)) => true,
                            Some(Holds::Stack(at)) => {
                                stack.get(&at) == Some(&Holds::Bytes(0))
                                    && stack.get(&(at + 16)) == Some(&Holds::Bytes(16))
                            }
                            _ => false,
                        };
                        child && arg(Register::RCX) == Some(Holds::Div(CHILDREN as u64))
                    }
                    1 => {
                        arg(Register::RCX) == Some(Holds::Out)
                            && arg(Register::RDX) == Some(Holds::Div(0))
                            && matches!(arg(Register::R8), Some(Holds::Number(size))
                                if size > CHILDREN as u64 && size <= 0x400)
                    }
                    _ => false,
                };
                if !as_expected {
                    return false;
                }
                calls += 1;
                // What a call keeps (Win64); the child was consumed by the first one.
                regs.retain(|reg, _| {
                    matches!(
                        reg,
                        Register::RBX
                            | Register::RBP
                            | Register::RSI
                            | Register::RDI
                            | Register::RSP
                            | Register::R12
                            | Register::R13
                            | Register::R14
                            | Register::R15
                    )
                });
            }
            (Mnemonic::Ret, _) => {
                return calls == 2 && rsp == 0 && regs.get(&Register::RAX) == Some(&Holds::Out);
            }
            _ => return false,
        }
    }
    false
}

/// The call that appends the card's footer: after the `lea` of [`BODY_NAME`] and before
/// `frame`, a frame's call, the child push with no other call between it and the first call to
/// the preview's body, which must be given what the push made (its `out`). `code` starts at
/// address `at`; `named`, `pushes` and `previews` say what is at an address.
#[cfg(all(windows, target_arch = "x86_64"))]
fn footer_call(
    code: &[u8],
    at: usize,
    frame: usize,
    named: &dyn Fn(usize, &[u8]) -> bool,
    pushes: &dyn Fn(usize) -> bool,
    previews: &dyn Fn(usize) -> bool,
) -> Option<usize> {
    use iced_x86::{Decoder, DecoderOptions, FlowControl, Mnemonic, OpKind, Register};
    let end = frame.checked_sub(at)?.min(code.len());
    let from = end.saturating_sub(BODY_WITHIN);
    let window = &code[from..end];
    let name = window.windows(7).enumerate().position(|(i, w)| {
        // `lea r64, [rip + rel32]`
        matches!(w[0], 0x48 | 0x4C)
            && w[1] == 0x8D
            && w[2] & 0xC7 == 0x05
            && named(relative(at + from + i + 7, &w[3..]), BODY_NAME)
    })?;
    // The frame's slots `rcx` and `rdx` were last given: `lea r, [rbp + d]`.
    let mut slots: [Option<(Register, u64)>; 2] = [None; 2];
    // The last call, when it was a child push, and the slot of its `out`.
    let mut pushed: Option<(usize, (Register, u64))> = None;
    let start = from + name;
    let decoder = Decoder::with_ip(
        64,
        &code[start..end],
        (at + start) as u64,
        DecoderOptions::NONE,
    );
    for ins in decoder {
        if ins.is_invalid() {
            return None;
        }
        match ins.flow_control() {
            FlowControl::Next => {
                if ins.op_count() == 0 || ins.op0_kind() != OpKind::Register {
                    continue;
                }
                let slot = match ins.op0_register().full_register() {
                    Register::RCX => &mut slots[0],
                    Register::RDX => &mut slots[1],
                    _ => continue,
                };
                let from_frame = ins.mnemonic() == Mnemonic::Lea
                    && matches!(ins.memory_base(), Register::RBP | Register::RSP)
                    && ins.memory_index() == Register::None;
                *slot = from_frame.then(|| (ins.memory_base(), ins.memory_displacement64()));
            }
            FlowControl::Call if ins.op0_kind() == OpKind::NearBranch64 => {
                let target = ins.near_branch_target() as usize;
                let [out, given] = std::mem::take(&mut slots);
                if previews(target) {
                    return pushed
                        .filter(|&(_, made)| given == Some(made))
                        .map(|(site, _)| site);
                }
                pushed = out
                    .filter(|_| given.is_some() && pushes(target))
                    .map(|out| (ins.ip() as usize, out));
            }
            // Any other call or a branch: what follows is not right after the push.
            _ => {
                slots = [None; 2];
                pushed = None;
            }
        }
    }
    None
}

/// How a `Div`'s child pushes start on Linux (2.0.101321), `(out, div, &child) -> out`: one
/// pushes an optional child into `div + 0x40` (`push r14; push rbx; push rax; mov rbx, rsi;
/// mov r14, rdi; lea rdi, [rsi+0x40]; mov rsi, rdx; call [rip+..]`), the others first turn the
/// child into an element on the stack (`push r14; push rbx; sub rsp, 0x48; mov rbx, rsi;
/// mov r14, rdi; lea rdi, [rsp+0x28]; mov rsi, rdx; call [rip+..]`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const SYSV_PUSHES: [&[u8]; 2] = [
    &[
        0x41, 0x56, 0x53, 0x50, 0x48, 0x89, 0xF3, 0x49, 0x89, 0xFE, 0x48, 0x8D, 0x7E, 0x40, 0x48,
        0x89, 0xD6, 0xFF, 0x15,
    ],
    &[
        0x41, 0x56, 0x53, 0x48, 0x83, 0xEC, 0x48, 0x48, 0x89, 0xF3, 0x49, 0x89, 0xFE, 0x48, 0x8D,
        0x7C, 0x24, 0x28, 0x48, 0x89, 0xD6, 0xFF, 0x15,
    ],
];

/// Whether `start`, a function's first bytes, is one of [`SYSV_PUSHES`].
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn sysv_push(start: &[u8]) -> bool {
    SYSV_PUSHES.iter().any(|p| start.starts_with(p))
}

/// The call that appends the card's footer on Linux (System V): from the `lea` of [`BODY_NAME`]
/// (within [`BODY_WITHIN`] before `frame`), the body's stack slot is followed through the calls
/// that take it in `rsi` and give it back in `rdi` (the builder's methods) and through
/// `rep movsb` copies; the last of those calls that is a child push ([`sysv_push`]) is the
/// footer's. `code` starts at address `at`; `named` says what string is at an address, `target`
/// what function a call goes to (`None` for an indirect call through a register).
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn footer_call_sysv(
    code: &[u8],
    at: usize,
    frame: usize,
    named: &dyn Fn(usize, &[u8]) -> bool,
    pushes: &dyn Fn(usize) -> bool,
    target: &dyn Fn(Callee) -> Option<usize>,
) -> Option<usize> {
    use iced_x86::{Decoder, DecoderOptions, Mnemonic, OpKind, Register};
    use std::collections::HashMap;
    let end = frame.checked_sub(at)?.min(code.len());
    let from = end.saturating_sub(BODY_WITHIN);
    let window = &code[from..end];
    let name = window.windows(7).enumerate().position(|(i, w)| {
        matches!(w[0], 0x48 | 0x4C)
            && w[1] == 0x8D
            && w[2] & 0xC7 == 0x05
            && named(relative(at + from + i + 7, &w[3..]), BODY_NAME)
    })?;
    let start = from + name;
    let decoder = Decoder::with_ip(
        64,
        &code[start..end],
        (at + start) as u64,
        DecoderOptions::NONE,
    );
    // The stack offset each register holds the address of (`lea r, [rsp + d]`).
    let mut regs: HashMap<Register, i64> = HashMap::new();
    // The body's stack offset, once the first call (its name's) gives it.
    let mut body: Option<i64> = None;
    let mut named_yet = false;
    let mut found = None;
    for ins in decoder {
        if ins.is_invalid() {
            break;
        }
        let reg0 = (ins.op_count() > 0 && ins.op0_kind() == OpKind::Register)
            .then(|| ins.op0_register().full_register());
        match ins.mnemonic() {
            Mnemonic::Lea
                if ins.memory_base() == Register::RSP && ins.memory_index() == Register::None =>
            {
                if let Some(r) = reg0 {
                    regs.insert(r, ins.memory_displacement64() as i64);
                }
            }
            Mnemonic::Mov
                if ins.op_count() == 2
                    && ins.op1_kind() == OpKind::Register
                    && ins.op0_register().size() == 8 =>
            {
                let from = regs.get(&ins.op1_register().full_register()).copied();
                if let Some(r) = reg0 {
                    match from {
                        Some(v) => regs.insert(r, v),
                        None => regs.remove(&r),
                    };
                }
            }
            Mnemonic::Movsb if ins.has_rep_prefix() => {
                let (to, from) = (regs.get(&Register::RDI), regs.get(&Register::RSI));
                if let Some(b) = body {
                    if from == Some(&b) {
                        body = to.copied();
                    } else if to == Some(&b) {
                        return found;
                    }
                }
                regs.remove(&Register::RDI);
                regs.remove(&Register::RSI);
                regs.remove(&Register::RCX);
            }
            Mnemonic::Call => {
                let (out, this) = (
                    regs.get(&Register::RDI).copied(),
                    regs.get(&Register::RSI).copied(),
                );
                let callee = match ins.op0_kind() {
                    OpKind::NearBranch64 => {
                        target(Callee::Function(ins.near_branch_target() as usize))
                    }
                    OpKind::Memory if ins.is_ip_rel_memory_operand() => {
                        target(Callee::Slot(ins.ip_rel_memory_address() as usize))
                    }
                    _ => None,
                };
                if !named_yet {
                    named_yet = true;
                    body = out;
                } else if let Some(b) = body {
                    if this == Some(b) {
                        if callee.is_some_and(pushes) {
                            found = Some(ins.ip() as usize);
                        }
                        body = out;
                    } else if out == Some(b) {
                        // The slot is taken for something else: the body has moved on.
                        return found;
                    }
                }
                if body.is_none() {
                    return found;
                }
                for r in [
                    Register::RAX,
                    Register::RCX,
                    Register::RDX,
                    Register::RSI,
                    Register::RDI,
                    Register::R8,
                    Register::R9,
                    Register::R10,
                    Register::R11,
                ] {
                    regs.remove(&r);
                }
            }
            Mnemonic::Cmp | Mnemonic::Test | Mnemonic::Push => {}
            _ => {
                if let Some(r) = reg0 {
                    regs.remove(&r);
                }
            }
        }
    }
    found
}

/// Marks the render a redirected call belongs to.
struct CardMark {
    /// A render that made no frame was reported (once).
    none_said: AtomicBool,
    log: LogFn,
}

impl ViewHook for CardMark {
    fn before(&self, call: &RenderCall) {
        RENDERING.set(Some(*call));
    }

    fn after(&self, _call: &RenderCall) {
        if RENDERING.take().is_some() && !self.none_said.swap(true, Ordering::AcqRel) {
            (self.log)("profile surface: a profile view was drawn without a popout or panel frame");
        }
    }
}

/// The address a `call rel32` or a `lea reg, [rip + rel32]` ending at `end` points to.
fn relative(end: usize, rel: &[u8]) -> usize {
    let rel = i32::from_le_bytes([rel[0], rel[1], rel[2], rel[3]]);
    end.wrapping_add_signed(rel as isize)
}

/// Where a call goes: straight to a function, or through the pointer in a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Callee {
    Function(usize),
    Slot(usize),
}

/// The call at `code[i..]` (address `at + i`) and its length: `call rel32` (`E8`) or
/// `call [rip + rel32]` (`FF 15`, how Phoenix on Linux calls through its GOT).
fn call_at(code: &[u8], i: usize, at: usize) -> Option<(Callee, usize)> {
    match code.get(i..)? {
        [0xE8, rel @ ..] if rel.len() >= 4 => {
            Some((Callee::Function(relative(at + i + 5, rel)), 5))
        }
        [0xFF, 0x15, rel @ ..] if rel.len() >= 4 => {
            Some((Callee::Slot(relative(at + i + 6, rel)), 6))
        }
        _ => None,
    }
}

/// The function the call at `site` goes to, read from the running code (and its slot).
#[cfg(native_hooks)]
fn callee_of(site: usize) -> Option<usize> {
    let mut code = [0u8; 6];
    if !ProcessMemory.read(site, &mut code) {
        return None;
    }
    match call_at(&code, 0, site)?.0 {
        Callee::Function(f) => Some(f),
        Callee::Slot(slot) => ProcessMemory.word(slot),
    }
}

/// The calls to `into_any` in `code` (which starts at address `at`) that turn a profile's frame
/// into an element: those with a `lea` of a frame's name before them, with no other such call in
/// between. A call reaches `into_any` directly or through one of `slots`. `named` says whether
/// the string at an address starts with the name.
fn frame_calls(
    code: &[u8],
    at: usize,
    into_any: usize,
    slots: &[usize],
    named: &dyn Fn(usize, &[u8]) -> bool,
) -> Vec<usize> {
    let calls: Vec<(usize, usize)> = (0..code.len())
        .filter(|&i| matches!(code[i], 0xE8 | 0xFF))
        .filter_map(|i| match call_at(code, i, at)? {
            (Callee::Function(f), len) if f == into_any => Some((i, len)),
            (Callee::Slot(slot), len) if slots.contains(&slot) => Some((i, len)),
            _ => None,
        })
        .collect();
    let mut found = Vec::new();
    let mut previous = 0;
    for (call, len) in calls {
        let from = call.saturating_sub(NAMED_WITHIN).max(previous);
        previous = call + len;
        let names_a_frame = code[from..call].windows(7).enumerate().any(|(i, w)| {
            // `lea r64, [rip + rel32]`
            matches!(w[0], 0x48 | 0x4C) && w[1] == 0x8D && w[2] & 0xC7 == 0x05 && {
                let target = relative(at + from + i + 7, &w[3..]);
                FRAMES.iter().any(|name| named(target, name))
            }
        });
        if names_a_frame {
            found.push(at + call);
        }
    }
    found
}

/// What a redirected call runs: the frame gets the sections, then becomes an element.
///
/// # Safety
/// Called only from a call [`install_card`] redirected, with that call's arguments.
#[cfg(native_hooks)]
unsafe extern "C-unwind" fn card_into_any(out: usize, div: usize) {
    let Some(card) = CARD.get() else {
        // Not reached: `CARD` is set before the first call is redirected.
        return;
    };
    if let Some(call) = RENDERING.take() {
        let frame = RenderCall { out: div, ..call };
        // A panic must not unwind into the client's render.
        let drawn = std::panic::catch_unwind(AssertUnwindSafe(|| card.hook.after(&frame)));
        if drawn.is_err() {
            Logger::from_env().log("profile surface: a draw into a profile frame failed");
        }
    }
    // SAFETY: the client's own call, with its arguments.
    unsafe { (card.into_any)(out, div) }
}

/// What the redirected body call runs: the body gets the sections, then its footer. The frame
/// call that follows finds no mark and adds nothing.
///
/// # Safety
/// Called only from the call [`install_card`] redirected, with that call's arguments.
#[cfg(native_hooks)]
unsafe extern "C-unwind" fn card_body(out: usize, body: usize, footer: usize) -> usize {
    // `BODY` is set before the call is redirected.
    let Some(&end) = BODY.get() else {
        return out;
    };
    let draw_into = |div: usize| {
        if let Some(card) = CARD.get()
            && let Some(call) = RENDERING.take()
        {
            let frame = RenderCall { out: div, ..call };
            // A panic must not unwind into the client's render.
            let drawn = std::panic::catch_unwind(AssertUnwindSafe(|| card.body.after(&frame)));
            if drawn.is_err() {
                Logger::from_env().log("profile surface: a draw into a profile's body failed");
            }
        }
    };
    // Windows: the call appends the footer, so the sections go in before it.
    #[cfg(windows)]
    {
        draw_into(body);
        // SAFETY: the client's own call, with its arguments.
        unsafe { end(out, body, footer) }
    }
    // Linux (3.4.4): the call found appends the card's content under its banner (the name,
    // the bio, the widgets; the footer comes later, outside the body), so the sections go after
    // it, at the body's end: where Windows draws them (seen live: before it they sat above the
    // name).
    #[cfg(not(windows))]
    {
        // SAFETY: the client's own call, with its arguments; it moves the body to `out`.
        let returned = unsafe { end(out, body, footer) };
        draw_into(out);
        returned
    }
}

/// Puts the surface inside the profile's frames: redirects the calls that turn them into
/// elements, and says how many. When they cannot be found nothing is changed and `client` is
/// registered to draw after the view. `slots` are the image's pointers to `into_any` that its
/// calls go through (Linux; none on Windows, where the calls are direct).
///
/// # Safety
/// `code` must be the client's code at address `at`, `into_any` the address of its
/// `into_any_element` of a `div`, `slots` pointers to it, and `client`'s builders that client's
/// own.
#[cfg(native_hooks)]
pub unsafe fn install_card<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    code: &[u8],
    at: usize,
    into_any: usize,
    slots: &[usize],
    client: PhoenixProfile<M>,
) {
    let log = client.log.clone();
    let named = |address: usize, name: &[u8]| {
        let mut read = [0u8; 16];
        ProcessMemory.read(address, &mut read[..name.len()]) && read.starts_with(name)
    };
    let sites = if client.kit.is_some() {
        frame_calls(code, at, into_any, slots, &named)
    } else {
        Vec::new()
    };
    if sites.is_empty() || sites.len() > MOST_SITES || CARD.get().is_some() {
        log(&format!(
            "profile surface: sections go after the view ({} calls look like a profile's frame)",
            sites.len()
        ));
        crate::ui::profile::register(hooks, client);
        return;
    }
    // SAFETY: the caller's contract: this is the client's function.
    let into_any: Two = unsafe { std::mem::transmute(into_any) };
    // Set before the first redirect; without a mark the redirected calls only pass on.
    let body = sites
        .iter()
        .min()
        .and_then(|&frame| footer_site(code, at, frame, &named));
    let client = Arc::new(client.into_card());
    let _ = CARD.set(Card {
        hook: Box::new(ProfileHook(Placed::frame(client.clone()))),
        body: Box::new(ProfileHook(Placed::body(client))),
        into_any,
    });
    let mut redirected = 0;
    for site in sites {
        // SAFETY: `site` is a call to `into_any` (direct or through its slot), and
        // `card_into_any` has its signature.
        match unsafe { redirect_call(site, card_into_any as *const () as usize) } {
            Ok(_) => redirected += 1,
            Err(e) => log(&format!("profile surface: a frame is left ({e})")),
        }
    }
    log(&format!(
        "profile surface: sections go into the profile's frames ({redirected} calls)"
    ));
    match body {
        Some(site) => {
            // The old target is kept before the call is redirected to the wrapper that needs it.
            if let Some(end) = callee_of(site) {
                // SAFETY: `footer_site` matched the target: the client's `(out, body, &footer)`.
                let end: BodyEnd = unsafe { std::mem::transmute(end) };
                let _ = BODY.set(end);
                // SAFETY: `site` is a call to that function, and `card_body` has its signature.
                match unsafe { redirect_call(site, card_body as *const () as usize) } {
                    Ok(_) => log("profile surface: sections go into the card's body"),
                    Err(e) => log(&format!("profile surface: the body is left ({e})")),
                }
            } else {
                log("profile surface: the body is left (its call cannot be read)");
            }
        }
        None => log("profile surface: sections stay below the card (no footer call)"),
    }
    hooks.add(
        View::Profile,
        CardMark {
            none_said: AtomicBool::new(false),
            log,
        },
    );
}

/// The call that appends the card's footer, before `frame`, a frame's call: [`footer_call`] on
/// Windows, [`footer_call_sysv`] on Linux.
#[cfg(all(windows, target_arch = "x86_64"))]
fn footer_site(
    code: &[u8],
    at: usize,
    frame: usize,
    named: &dyn Fn(usize, &[u8]) -> bool,
) -> Option<usize> {
    footer_site_in(&ProcessMemory, code, at, frame, named)
}

/// [`footer_site`], with the functions the calls go to read from `memory`.
#[cfg(all(windows, target_arch = "x86_64"))]
fn footer_site_in(
    memory: &dyn Memory,
    code: &[u8],
    at: usize,
    frame: usize,
    named: &dyn Fn(usize, &[u8]) -> bool,
) -> Option<usize> {
    let pushes = |address: usize| {
        let mut read = [0u8; PUSH_READ];
        memory.read(address, &mut read) && (read.starts_with(&CHILD_PUSH) || child_push(&read))
    };
    let previews = |address: usize| {
        let mut read = [0u8; PREVIEW_WITHIN];
        memory.read(address, &mut read)
            && read.windows(7).enumerate().any(|(i, w)| {
                matches!(w[0], 0x48 | 0x4C)
                    && w[1] == 0x8D
                    && w[2] & 0xC7 == 0x05
                    && named(relative(address + i + 7, &w[3..]), PREVIEW_NAME)
            })
    };
    footer_call(code, at, frame, named, &pushes, &previews)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn footer_site(
    code: &[u8],
    at: usize,
    frame: usize,
    named: &dyn Fn(usize, &[u8]) -> bool,
) -> Option<usize> {
    let pushes = |address: usize| {
        let mut read = [0u8; 24];
        ProcessMemory.read(address, &mut read) && sysv_push(&read)
    };
    let target = |callee: Callee| match callee {
        Callee::Function(f) => Some(f),
        Callee::Slot(slot) => ProcessMemory.word(slot),
    };
    footer_call_sysv(code, at, frame, named, &pushes, &target)
}

/// macOS (P.89): the footer's call is not read from arm64 code yet.
#[cfg(target_os = "macos")]
fn footer_site(
    _code: &[u8],
    _at: usize,
    _frame: usize,
    _named: &dyn Fn(usize, &[u8]) -> bool,
) -> Option<usize> {
    None
}

/// The room for a line of a small profile, in pixels: a popout is 278 wide, and the body's padding
/// takes 32 (the border and padding of the panel below it take 26).
const LINE: f32 = 246.0;

/// About how wide `node` is drawn, rather too wide than too narrow.
fn width_of(node: &Node) -> f32 {
    match node {
        Node::Text { text, size, .. } => crate::ui::spotify_player::text_width(text, size.px()),
        Node::Image { width, .. } => *width,
        Node::Icon { size, .. } => *size,
        Node::Box(b) => {
            let style = crate::hooks::kit_draw::surface_style(b.surface, b.axis, b.gap);
            if let Some(crate::hooks::style::Length::Px(width)) = style.width {
                return width;
            }
            let inside = b.children.iter().map(width_of);
            let inside = match b.axis {
                Axis::Row => {
                    inside.sum::<f32>() + b.gap * b.children.len().saturating_sub(1) as f32
                }
                Axis::Column => inside.fold(0.0, f32::max),
            };
            inside + style.padding.map_or(0.0, |p| p.left + p.right)
        }
    }
}

/// Lays every row that wraps out as lines of at most [`LINE`] pixels. The client gives such a row
/// all the width its children want and the popout grows with it, so the lines are broken here.
fn narrow(node: &mut Node) {
    let Node::Box(boxed) = node else {
        return;
    };
    if !boxed.wrap {
        boxed.children.iter_mut().for_each(narrow);
        return;
    }
    let gap = boxed.gap;
    let mut lines: Vec<Vec<Node>> = Vec::new();
    let mut left = 0.0;
    for child in std::mem::take(&mut boxed.children) {
        let width = width_of(&child);
        match lines.last_mut() {
            Some(line) if gap + width <= left => {
                left -= gap + width;
                line.push(child);
            }
            _ => {
                left = LINE - width;
                lines.push(vec![child]);
            }
        }
    }
    boxed.wrap = false;
    boxed.axis = Axis::Column;
    boxed.children = lines.into_iter().map(|line| Node::row(gap, line)).collect();
}

/// Where in a profile the sections are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// After the view, or in its frame: a panel of its own, below the card.
    Outside,
    /// In the card's body, as part of the profile.
    Body,
}

/// The surface drawing at one [`Place`].
struct Placed<M> {
    client: Arc<PhoenixProfile<M>>,
    place: Place,
}

impl<M> Placed<M> {
    fn frame(client: Arc<PhoenixProfile<M>>) -> Placed<M> {
        Placed {
            client,
            place: Place::Outside,
        }
    }

    fn body(client: Arc<PhoenixProfile<M>>) -> Placed<M> {
        Placed {
            client,
            place: Place::Body,
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ProfileClient for Placed<M> {
    fn facts(&self, call: &RenderCall) -> Option<Facts> {
        self.client.facts(call)
    }

    fn text(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.client.text(key, args)
    }

    fn enabled(&self, plugin: &str) -> bool {
        self.client.enabled(plugin)
    }

    fn append(&self, call: &RenderCall, sections: &[Section]) {
        self.client.append(call, sections);
    }

    fn append_facts(&self, call: &RenderCall, facts: &Facts, sections: &[Section]) {
        self.client.draw_at(self.place, call, facts, sections);
    }
}

/// The profile surface's view of the running client.
pub struct PhoenixProfile<M> {
    memory: M,
    builders: Builders,
    seen: Arc<Mutex<Seen>>,
    models: Models,
    config: Config,
    strings: Localizer,
    log: LogFn,
    off: AtomicBool,
    /// A view without a user id was reported (once).
    no_id_said: AtomicBool,
    /// The UI kit's drawing (2.4.9), when the style functions are found.
    kit: Option<Kit>,
    /// On the proxy transport: where the answers come from.
    fetch: Option<ProfileFetch>,
    asked: Mutex<std::collections::HashMap<u64, Option<Asked>>>,
    /// The sections go into the frames ([`install_card`]), not after the view.
    card: bool,
    /// The first sections drawn were reported, with where.
    pushed_said: AtomicBool,
}

/// What the profile draws with the UI kit.
pub struct Kit {
    /// With layout, and clicks when found.
    pub builders: Builders,
    pub frames: Option<crate::hooks::frames::Frames>,
    pub shared: Arc<KitShared>,
}

/// Runs a plugin's menu entry for a click on the profile: `(plugin, entry, the menu's ids)`.
/// Called on the UI thread: it must hand the work to another thread.
pub type ProfileMenu = Box<dyn Fn(&'static str, &'static str, MenuClick) + Send + Sync>;

/// What the draws and the clicks share.
pub struct KitShared {
    inner: Mutex<KitInner>,
    /// Where a click runs a plugin's menu entry; unset, the pictures open in the browser.
    menu: OnceLock<ProfileMenu>,
}

struct KitInner {
    motions: crate::ui::motion::Motions,
    actions: crate::ui::actions::Actions<ProfileAction>,
    state: ProfileState,
    /// The view entity of the last profile drawn, by user.
    entities: std::collections::HashMap<u64, u64>,
}

impl KitShared {
    pub fn new(frames: bool) -> Arc<KitShared> {
        Arc::new(KitShared {
            inner: Mutex::new(KitInner {
                motions: crate::ui::motion::Motions::new(frames),
                actions: crate::ui::actions::Actions::default(),
                state: ProfileState::default(),
                entities: std::collections::HashMap::new(),
            }),
            menu: OnceLock::new(),
        })
    }

    /// Runs plugins' menu entries through `menu` from now on. The first one set stays.
    pub fn set_menu(&self, menu: ProfileMenu) {
        let _ = self.menu.set(menu);
    }

    /// Whether a click can run a plugin's menu entry.
    pub fn has_menu(&self) -> bool {
        self.menu.get().is_some()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, KitInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The click of `key` (less [`PROFILE_KEYS`]): acts, and returns the view entity to notify.
    pub fn press(&self, key: usize, open: &dyn Fn(&str)) -> Option<u64> {
        let action = self.lock().actions.get(key).cloned()?;
        match action {
            ProfileAction::OpenUrl(url) => {
                open(&url);
                None
            }
            ProfileAction::CopyText(text) => {
                crate::ui::clipboard::copy_later(&text);
                None
            }
            ProfileAction::Expand { plugin, user } => {
                let mut inner = self.lock();
                inner.state.toggle(plugin, user);
                inner.entities.get(&user).copied()
            }
            ProfileAction::Picture { .. } => {
                match (profile_ui::menu_of(&action), self.menu.get()) {
                    (Some((plugin, entry, click)), Some(menu)) => menu(plugin, entry, click),
                    // Without the plugins in the client a picture still opens in the browser.
                    _ => {
                        if let ProfileAction::Picture { url, .. } = &action {
                            open(url);
                        }
                    }
                }
                None
            }
        }
    }

    /// Routes the profile keys' clicks here.
    pub fn route(self: &Arc<KitShared>) -> bool {
        let shared = self.clone();
        crate::hooks::click::route(PROFILE_KEYS, move |key, app| {
            if let Some(entity) = shared.press(key, &|url| {
                open_url(url);
            }) {
                // SAFETY: a click runs on the UI thread with the client's own app, outside a
                // draw.
                unsafe { crate::hooks::frames::notify(app, entity) };
            }
        })
    }
}

/// The click keys of the profile: past the message rows'.
pub const PROFILE_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (1 << 20);

pub use crate::shell::{may_open, open_url};

impl<M: Memory + Send + Sync + 'static> PhoenixProfile<M> {
    /// `config` decides which plugins are on and `lang` the strings, both as at start.
    ///
    /// # Safety
    /// `builders` must be the client's own functions, and the surface registered only on
    /// `ProfileView`'s render in that client.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        seen: Arc<Mutex<Seen>>,
        models: Models,
        config: Config,
        lang: &str,
        log: LogFn,
    ) -> PhoenixProfile<M> {
        PhoenixProfile {
            memory,
            builders,
            seen,
            models,
            config,
            strings: Localizer::new(lang),
            log,
            off: AtomicBool::new(false),
            no_id_said: AtomicBool::new(false),
            kit: None,
            fetch: None,
            asked: Mutex::default(),
            card: false,
            pushed_said: AtomicBool::new(false),
        }
    }

    /// Draws into the frames ([`install_card`]) from now on.
    fn into_card(mut self) -> PhoenixProfile<M> {
        self.card = true;
        self
    }

    /// Asks `fetch` for the answers [`seen`] does not hold.
    pub fn with_fetch(mut self, fetch: ProfileFetch) -> PhoenixProfile<M> {
        self.fetch = Some(fetch);
        self
    }

    /// Draws with the UI kit from now on.
    pub fn with_kit(mut self, kit: Kit) -> PhoenixProfile<M> {
        self.kit = Some(kit);
        self
    }
}

impl<M> PhoenixProfile<M> {
    /// Turns the surface off for the rest of the run, saying why the first time.
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("profile surface: off ({why})"));
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ProfileClient for PhoenixProfile<M> {
    fn facts(&self, call: &RenderCall) -> Option<Facts> {
        if self.off.load(Ordering::Acquire) {
            return None;
        }
        let mut id = [0u8; 8];
        if !self.memory.read(
            call.state + crate::hooks::view_layout::current().profile_user,
            &mut id,
        ) {
            self.turn_off("the view's user id cannot be read");
            return None;
        }
        let id = u64::from_le_bytes(id);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        if !is_snowflake(id, now) {
            // One kind of profile view laid out otherwise must not take the others' sections.
            if !self.no_id_said.swap(true, Ordering::AcqRel) {
                (self.log)(
                    "profile surface: a view holds no user id where it is expected; it is left as it is",
                );
            }
            return None;
        }
        let seen = self
            .seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .facts(id);
        if let Some(fetch) = &self.fetch {
            let (waiting, again) = ask(
                self.asked
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entry(id)
                    .or_default(),
                Instant::now(),
                seen.is_some(),
            );
            if again {
                fetch(id);
            }
            if waiting && let Some(frames) = self.kit.as_ref().and_then(|k| k.frames) {
                // SAFETY: the client's own functions, with this render's window and context.
                let _ = unsafe { frames.request(&self.memory, call.window, call.cx) };
            }
        }
        let mut facts = seen.unwrap_or_default();
        self.models.fill(&mut facts, id);
        (facts != Facts::default()).then_some(facts)
    }

    fn text(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut values = Args::new();
        for (name, value) in args {
            // A count is a number, so the string picks its plural form.
            match (*name, value.parse::<u32>()) {
                ("count", Ok(n)) => values.set(name.to_string(), n),
                _ => values.set(name.to_string(), value.to_string()),
            }
        }
        self.strings.t_args(key, &values)
    }

    fn enabled(&self, plugin: &str) -> bool {
        // The setting a plugin's profile section also needs, on by default.
        let gate = match plugin {
            "user_voice_show" => Some("showInUserProfileModal"),
            _ => None,
        };
        self.config.is_enabled(plugin)
            && gate.is_none_or(|key| {
                self.config
                    .plugins
                    .get(plugin)
                    .and_then(|t| t.get(key))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
            })
    }

    fn append_facts(&self, call: &RenderCall, facts: &Facts, sections: &[Section]) {
        self.draw_at(Place::Outside, call, facts, sections);
    }

    fn append(&self, call: &RenderCall, sections: &[Section]) {
        // A line the full store has no room for is left out.
        let children: Vec<Child> = lines(sections)
            .iter()
            .filter_map(|line| intern(line))
            .map(Child::Text)
            .collect();
        // SAFETY: `new`'s contract: the builders are the client's own, and this runs from the
        // wrap of `ProfileView`'s render, right after it, on the UI thread.
        if let Err(e) = unsafe { self.builders.append(&self.memory, call.out, &children) } {
            self.turn_off(match e {
                ElementError::Unreadable => "the render's output cannot be read",
                ElementError::NotAnElement => "the render's output is not an element",
                ElementError::NoText => "the client's text element is not found",
            });
        }
    }
}

impl<M: Memory + Send + Sync + 'static> PhoenixProfile<M> {
    /// The sections drawn with the kit at `place`.
    fn draw_at(&self, place: Place, call: &RenderCall, facts: &Facts, sections: &[Section]) {
        let Some(kit) = &self.kit else {
            return self.append(call, sections);
        };
        let Some(user) = self
            .memory
            .word(call.state + crate::hooks::view_layout::current().profile_user)
            .map(|w| w as u64)
        else {
            return;
        };
        let now = std::time::Instant::now();
        let ui = |key: &str, args: &[(&str, &str)]| self.text(key, args);
        let (nodes, moving) = {
            let mut inner = kit.shared.lock();
            if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
                inner.entities.insert(user, entity);
            }
            let KitInner {
                motions,
                actions,
                state,
                ..
            } = &mut *inner;
            let mut ctx = profile_ui::Ctx {
                motions,
                actions,
                now,
                ui: &ui,
                clickable: kit.builders.clicks.is_some(),
                menus: kit.shared.has_menu(),
                images: kit.builders.images.is_some(),
                // A popout's panel is opaque and dark: the theme is not behind the sections.
                theme: if place == Place::Outside && self.card {
                    None
                } else {
                    facts.theme
                },
            };
            let nodes = profile_ui::nodes(user, facts, sections, state, &mut ctx);
            (nodes, motions.moving(now))
        };
        let mut all = Node::column(12.0, nodes);
        // A popout is as wide as its widest part: a row of chips would widen it.
        if place == Place::Body || self.card {
            narrow(&mut all);
        }
        match place {
            Place::Body => all = all.surface(Surface::Inset),
            Place::Outside if self.card => all = all.surface(Surface::Floating),
            Place::Outside => {}
        }
        let draw = crate::hooks::kit_draw::KitDraw {
            builders: &kit.builders,
            key_base: PROFILE_KEYS,
        };
        // SAFETY: `new`'s contract: the builders are the client's own, and this runs on the UI
        // thread from `ProfileView`'s render: from its wrap, or from a redirected frame call.
        let Some(child) = (unsafe { draw.draw(&all) }) else {
            return;
        };
        // SAFETY: as above; for a frame `out` is its `div`, not yet an element.
        let added = unsafe {
            if place == Place::Body {
                kit.builders.push_into(call.out, child)
            } else if self.card {
                // The popout's frame is a flex row: without this the panel stands beside it.
                kit.builders.stack_children(call.out);
                kit.builders.push_into(call.out, child)
            } else {
                kit.builders.append(&self.memory, call.out, &[child])
            }
        };
        if let Err(e) = added {
            self.turn_off(match e {
                ElementError::Unreadable => "the render's output cannot be read",
                ElementError::NotAnElement => "the render's output is not an element",
                ElementError::NoText => "the client's text element is not found",
            });
            return;
        }
        if !self.pushed_said.swap(true, Ordering::AcqRel) {
            (self.log)(match (place, self.card) {
                (Place::Body, _) => "profile surface: sections pushed into the card's body",
                (Place::Outside, true) => "profile surface: sections pushed into a profile frame",
                (Place::Outside, false) => "profile surface: sections drawn after the view",
            });
        }
        if moving && let Some(frames) = kit.frames {
            // SAFETY: the client's own functions, with this render's window and context.
            let _ = unsafe { frames.request(&self.memory, call.window, call.cx) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use crate::ui::profile::Row;

    const NOW: u64 = 1_800_000_000_000;
    const USER: u64 = 715_548_813_896_581_222;
    const STATE: usize = 0x5000_0000;

    /// The view's id word at `STATE`, and the render's output wherever the test put it.
    struct Fake {
        id: Option<u64>,
        out: usize,
    }

    impl Memory for Fake {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let word = if addr == STATE + USER_ID_OFFSET {
                self.id
            } else {
                addr.checked_sub(self.out)
                    .filter(|off| *off < 32 && off % 8 == 0)
                    .map(|off| [0x11, 0x22, 0x33, 0][off / 8])
            };
            match word {
                Some(w) if buf.len() == 8 => {
                    buf.copy_from_slice(&w.to_le_bytes());
                    true
                }
                _ => false,
            }
        }
    }

    fn seen() -> Arc<Mutex<Seen>> {
        let mut seen = Seen::default();
        let body = format!(
            r#"{{"user":{{"id":"{USER}"}},"connected_accounts":[{{"type":"github","name":"me"}}]}}"#
        );
        seen.observe(
            "GET",
            &format!("https://discord.com/api/v9/users/{USER}/profile"),
            200,
            body.as_bytes(),
        );
        Arc::new(Mutex::new(seen))
    }

    fn surface(id: Option<u64>, out: usize, log: &Arc<Mutex<Vec<String>>>) -> PhoenixProfile<Fake> {
        let mut config = Config::default();
        config.set_enabled("show_connections", true).unwrap();
        let sink = log.clone();
        let log: LogFn = Arc::new(move |line: &str| sink.lock().unwrap().push(line.into()));
        // SAFETY: the builders are the stand-ins; nothing is registered in a client.
        unsafe {
            PhoenixProfile::new(
                Fake { id, out },
                stand_in::BUILDERS,
                seen(),
                Models::default(),
                config,
                "ru",
                log,
            )
        }
    }

    fn call(out: usize) -> RenderCall {
        RenderCall {
            view: View::Profile,
            out,
            state: STATE,
            window: 0x20,
            cx: 0x40,
        }
    }

    /// Puts `op` and the `rel32` that reaches `to` at the end of `code`, which starts at `at`.
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn to(code: &mut Vec<u8>, at: usize, op: &[u8], to: usize) -> usize {
        let site = at + code.len();
        code.extend_from_slice(op);
        let end = at + code.len() + 4;
        code.extend_from_slice(&((to as i64 - end as i64) as i32).to_le_bytes());
        site
    }

    #[test]
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn the_footer_call_is_the_child_push_right_before_the_previews_body() {
        const AT: usize = 0x1000;
        const NAME: usize = 0x9000;
        const PUSH: usize = 0x7000;
        const PREVIEW: usize = 0x8000;
        const OTHER: usize = 0x6000;
        const LEA_RCX: [u8; 3] = [0x48, 0x8D, 0x8D];
        const LEA_RDX: [u8; 3] = [0x48, 0x8D, 0x95];
        // `lea rcx, [rbp + out]; lea rdx, [rbp + body]; call function`, or `None` without a
        // call: the site.
        let call = |code: &mut Vec<u8>, out: u32, body: u32, function: usize| {
            code.extend_from_slice(&LEA_RCX);
            code.extend_from_slice(&out.to_le_bytes());
            code.extend_from_slice(&LEA_RDX);
            code.extend_from_slice(&body.to_le_bytes());
            to(code, AT, &[0xE8], function)
        };
        let find = |code: &[u8], frame: usize, name: usize| {
            footer_call(
                code,
                AT,
                frame,
                &|a, n| a == name && n == BODY_NAME,
                &|a| a == PUSH,
                &|a| a == PREVIEW,
            )
        };
        // A push before the name, the name, two pushes, `between`, the preview, a push.
        let render = |between: &[u8], preview_of: u32| {
            let mut code = Vec::new();
            call(&mut code, 0x100, 0x200, PUSH);
            to(&mut code, AT, &[0x4C, 0x8D, 0x05], NAME);
            call(&mut code, 0x100, 0x200, PUSH);
            let footer = call(&mut code, 0x200, 0x100, PUSH);
            code.extend_from_slice(between);
            let preview = call(&mut code, 0x300, preview_of, PREVIEW);
            let last = call(&mut code, 0x200, 0x300, PUSH);
            (code, footer, preview, last)
        };
        // `nop; xor eax, eax; mov [rbp + 0x10], al`, what stands there in the client.
        let (code, footer, preview, last) = render(&[0x90, 0x31, 0xC0, 0x88, 0x45, 0x10], 0x200);
        assert_eq!(find(&code, last, NAME), Some(footer));
        // Nothing without the preview's call before the frame's, and nothing without the name.
        assert_eq!(find(&code, preview, NAME), None);
        assert_eq!(find(&code, last, 0), None);
        // Nothing when the preview is given something else than the push made.
        let (code, .., last) = render(&[], 0x100);
        assert_eq!(find(&code, last, NAME), None);
        // Nothing when a call or a branch stands between them.
        let other = (OTHER as i32).to_le_bytes();
        let (code, .., last) = render(&[&[0xE8][..], &other].concat(), 0x200);
        assert_eq!(find(&code, last, NAME), None);
        let (code, .., last) = render(&[0x74, 0x00], 0x200);
        assert_eq!(find(&code, last, NAME), None);
    }

    /// `push rbp; push rsi; sub rsp, room; lea rbp, [rsp + room - 8]; mov [rbp], -2`.
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn push_opening(room: u8) -> Vec<u8> {
        let mut code = vec![0x55, 0x56, 0x48, 0x83, 0xEC, room];
        code.extend([0x48, 0x8D, 0x6C, 0x24, room - 8]);
        code.extend([0x48, 0xC7, 0x45, 0x00, 0xFE, 0xFF, 0xFF, 0xFF]);
        code
    }

    /// `call; nop; mov r8d, 0x88; mov rcx, rsi; mov rdx, [rbp-8]; call; mov rax, rsi;
    /// add rsp, room; pop rsi; pop rbp; ret`.
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn push_ending(room: u8) -> Vec<u8> {
        let mut code = vec![0xE8, 0, 0, 0, 0, 0x90, 0x41, 0xB8, 0x88, 0, 0, 0];
        code.extend([0x48, 0x89, 0xF1, 0x48, 0x8B, 0x55, 0xF8, 0xE8, 0, 0, 0, 0]);
        code.extend([0x48, 0x89, 0xF0, 0x48, 0x83, 0xC4, room, 0x5E, 0x5D, 0xC3]);
        code
    }

    /// The child handed on as given (2.0.101989): `mov rsi, rcx; mov [rbp-8], rdx;
    /// lea rcx, [rdx+0x40]; mov rdx, r8`.
    #[cfg(all(windows, target_arch = "x86_64"))]
    const PUSH_GIVEN: [u8; 14] = [
        0x48, 0x89, 0xCE, 0x48, 0x89, 0x55, 0xF8, 0x48, 0x8D, 0x4A, 0x40, 0x4C, 0x89, 0xC2,
    ];
    /// The child copied first (2.0.102155): `mov rax, rdx; mov rsi, rcx; movups xmm0, [r8];
    /// movups xmm1, [r8+0x10]; lea rdx, [rbp-0x30]; movaps [rdx+0x10], xmm1; movaps [rdx], xmm0;
    /// mov [rbp-8], rax; lea rcx, [rax+0x40]`.
    #[cfg(all(windows, target_arch = "x86_64"))]
    const PUSH_COPIED: [u8; 34] = [
        0x48, 0x89, 0xD0, 0x48, 0x89, 0xCE, 0x41, 0x0F, 0x10, 0x00, 0x41, 0x0F, 0x10, 0x48, 0x10,
        0x48, 0x8D, 0x55, 0xD0, 0x0F, 0x29, 0x4A, 0x10, 0x0F, 0x29, 0x02, 0x48, 0x89, 0x45, 0xF8,
        0x48, 0x8D, 0x48, 0x40,
    ];

    #[test]
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn a_child_push_is_told_by_what_it_does_on_every_build() {
        let given = [push_opening(0x38), PUSH_GIVEN.into(), push_ending(0x38)].concat();
        let copied = [push_opening(0x58), PUSH_COPIED.into(), push_ending(0x58)].concat();
        // 2.0.101652 and before: the opening is `CHILD_PUSH`, its call's opcode the last byte.
        let older = [&CHILD_PUSH[..51], &push_ending(0x58)].concat();
        for code in [&given, &copied, &older] {
            assert!(child_push(code));
            // Whatever follows the `ret` is another function's.
            assert!(child_push(&[&code[..], &[0xCC, 0x06]].concat()));
            // One that is cut before its `ret` is none.
            assert!(!child_push(&code[..code.len() - 1]));
        }
    }

    #[test]
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn a_function_that_does_anything_else_is_no_child_push() {
        let with = |middle: &[u8], ending: &[u8]| {
            child_push(&[&push_opening(0x58)[..], middle, ending].concat())
        };
        let ending = push_ending(0x58);
        assert!(with(&PUSH_GIVEN, &ending));
        let changed = |code: &[u8], at: usize, byte: u8| {
            let mut code = code.to_vec();
            code[at] = byte;
            code
        };
        // Another field of the `div`, and a child from somewhere else (`mov rdx, r9`).
        assert!(!with(&changed(&PUSH_GIVEN, 10, 0x48), &ending));
        assert!(!with(&changed(&PUSH_GIVEN, 13, 0xCA), &ending));
        // Half of the child copied twice, and its halves swapped on the stack.
        assert!(!with(&changed(&PUSH_COPIED, 14, 0x00), &ending));
        assert!(!with(&changed(&PUSH_COPIED, 22, 0x20), &ending));
        // A write outside its own stack: `mov [rdx], rcx`, `mov [rbp + 0x60], rcx`.
        assert!(!with(
            &[&[0x48, 0x89, 0x0A][..], &PUSH_GIVEN].concat(),
            &ending
        ));
        assert!(!with(
            &[&[0x48, 0x89, 0x4D, 0x60][..], &PUSH_GIVEN].concat(),
            &ending
        ));
        // A branch, a third call.
        assert!(!with(&[&[0x74, 0x00][..], &PUSH_GIVEN].concat(), &ending));
        assert!(!with(
            &PUSH_GIVEN,
            &[&[0xE8, 0, 0, 0, 0][..], &ending].concat()
        ));
        // A move too small to hold the children, and a return of something else (`rbp`).
        assert!(!with(&PUSH_GIVEN, &changed(&ending, 8, 0x40)));
        assert!(!with(&PUSH_GIVEN, &changed(&ending, 26, 0xE8)));
        assert!(!child_push(&[]));
    }

    /// The footer's call on real clients: runs only when `PHOECORD_PHOENIX_EXE` names one or more
    /// local exes (separated like `PATH`), as `tests/real_access_gate.rs`.
    #[test]
    #[cfg(all(windows, target_arch = "x86_64"))]
    fn the_footer_call_is_found_on_the_given_builds() {
        struct Sections<'a>(Vec<(usize, &'a [u8])>);
        impl Memory for Sections<'_> {
            fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
                self.0.iter().any(|(at, bytes)| {
                    let from = addr.checked_sub(*at);
                    match from.and_then(|from| bytes.get(from..from + buf.len())) {
                        Some(found) => {
                            buf.copy_from_slice(found);
                            true
                        }
                        None => false,
                    }
                })
            }
        }
        let Some(paths) = std::env::var_os("PHOECORD_PHOENIX_EXE") else {
            return;
        };
        for path in std::env::split_paths(&paths) {
            let data = std::fs::read(&path).unwrap();
            let pe = crate::pe::Pe::parse(&data).unwrap();
            let sections = [".text", ".rdata"].map(|name| {
                let at = pe.section(name).unwrap().virtual_address as usize;
                (at, pe.section_bytes(name).unwrap())
            });
            let (at, code) = sections[0];
            let memory = Sections(sections.into());
            let named = |address: usize, name: &[u8]| {
                let mut read = [0u8; 16];
                memory.read(address, &mut read[..name.len()]) && read.starts_with(name)
            };
            // The `lea` of the panel's frame stands just before the frame's call.
            let sites: Vec<Option<usize>> = code
                .windows(7)
                .enumerate()
                .filter(|(i, w)| {
                    matches!(w[0], 0x48 | 0x4C)
                        && w[1] == 0x8D
                        && w[2] & 0xC7 == 0x05
                        && named(relative(at + i + 7, &w[3..]), FRAMES[0])
                })
                .map(|(i, _)| footer_site_in(&memory, code, at, at + i, &named))
                .collect();
            println!("{}: {sites:x?}", path.display());
            assert!(matches!(sites[..], [Some(_)]), "{}", path.display());
        }
    }

    #[test]
    fn the_frames_calls_are_those_named_just_before() {
        const AT: usize = 0x1000;
        const INTO_ANY: usize = 0x200;
        let mut code = Vec::new();
        let mut put = |prefix: &[u8], len: usize, to: usize| {
            let start = code.len();
            code.extend_from_slice(prefix);
            let rel = to as i64 - (AT + start + len) as i64;
            code.extend((rel as i32).to_le_bytes());
            AT + start
        };
        let lea = [0x4C, 0x8D, 0x05];
        // The panel's frame, an unnamed call after it, then the popout's.
        put(&lea, 7, 0x9000);
        let panel = put(&[0xE8], 5, INTO_ANY);
        put(&[0xE8], 5, INTO_ANY);
        put(&lea, 7, 0x9100);
        put(&[0xE8], 5, 0x300);
        let popout = put(&[0xE8], 5, INTO_ANY);
        let named = |address: usize, name: &[u8]| {
            (address, name) == (0x9000, b"panel-frame".as_slice())
                || (address, name) == (0x9100, b"popout-frame".as_slice())
        };
        assert_eq!(
            frame_calls(&code, AT, INTO_ANY, &[], &named),
            [panel, popout]
        );
        assert_eq!(frame_calls(&code, AT, 0x400, &[], &named), [0usize; 0]);
    }

    #[test]
    fn on_linux_the_frames_calls_go_through_the_slots_of_into_any() {
        const AT: usize = 0x1000;
        const SLOT: usize = 0x8000;
        let mut code = Vec::new();
        let mut put = |prefix: &[u8], to: usize| {
            let start = code.len();
            code.extend_from_slice(prefix);
            let rel = to as i64 - (AT + start + prefix.len() + 4) as i64;
            code.extend((rel as i32).to_le_bytes());
            AT + start
        };
        // `lea rdx, [panel-frame]`, a call through another slot, then `call [rip + SLOT]`.
        put(&[0x48, 0x8D, 0x15], 0x9000);
        put(&[0xFF, 0x15], 0x8008);
        let panel = put(&[0xFF, 0x15], SLOT);
        // Unnamed: left.
        put(&[0xFF, 0x15], SLOT);
        let named =
            |address: usize, name: &[u8]| (address, name) == (0x9000, b"panel-frame".as_slice());
        assert_eq!(frame_calls(&code, AT, 0x200, &[SLOT], &named), [panel]);
        assert_eq!(frame_calls(&code, AT, 0x200, &[], &named), [0usize; 0]);
    }

    #[test]
    fn a_linux_child_push_is_told_by_its_first_bytes() {
        // 2.0.101321's two shapes, followed by the slot's offset.
        let optional = [
            0x41, 0x56, 0x53, 0x50, 0x48, 0x89, 0xF3, 0x49, 0x89, 0xFE, 0x48, 0x8D, 0x7E, 0x40,
            0x48, 0x89, 0xD6, 0xFF, 0x15, 0x21, 0xA3, 0xDD, 0x04,
        ];
        let element = [
            0x41, 0x56, 0x53, 0x48, 0x83, 0xEC, 0x48, 0x48, 0x89, 0xF3, 0x49, 0x89, 0xFE, 0x48,
            0x8D, 0x7C, 0x24, 0x28, 0x48, 0x89, 0xD6, 0xFF, 0x15, 0x9D,
        ];
        assert!(sysv_push(&optional));
        assert!(sysv_push(&element));
        // A style setter: `push rbp; push r15; ...`.
        assert!(!sysv_push(&[0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55]));
    }

    /// `lea r, [rsp + disp32]` for `rdi` (7), `rsi` (6) or `rdx` (2).
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn lea_rsp(reg: u8, disp: u32) -> Vec<u8> {
        let mut b = vec![0x48, 0x8D, 0x84 | (reg << 3), 0x24];
        b.extend(disp.to_le_bytes());
        b
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn the_linux_footer_call_follows_the_bodys_stack_slot() {
        const AT: usize = 0x10_0000;
        let (name, id_slot, style, push_slot, other_push) =
            (0x9000, 0x8000, 0x7000, 0x8008, 0x7100);
        let mut code: Vec<u8> = Vec::new();
        let rel = |code: &Vec<u8>, len: usize, to: usize| {
            ((to as i64 - (AT + code.len() + len) as i64) as i32).to_le_bytes()
        };
        let call_slot = |code: &mut Vec<u8>, slot: usize| {
            let r = rel(code, 6, slot);
            let at = AT + code.len();
            code.extend([0xFF, 0x15]);
            code.extend(r);
            at
        };
        let call = |code: &mut Vec<u8>, to: usize| {
            let r = rel(code, 5, to);
            code.push(0xE8);
            code.extend(r);
        };
        // `lea rdx, [name]`; the id: `(rdi = 0xc90, rsi = 0x630)`.
        let r = rel(&code, 7, name);
        code.extend([0x48, 0x8D, 0x15]);
        code.extend(r);
        code.extend(lea_rsp(7, 0xc90));
        code.extend(lea_rsp(6, 0x630));
        call_slot(&mut code, id_slot);
        // A style: the body moves from 0xc90 to 0xfa0.
        code.extend(lea_rsp(7, 0xfa0));
        code.extend(lea_rsp(6, 0xc90));
        call(&mut code, style);
        // Another div's child: not the body's.
        code.extend(lea_rsp(7, 0x630));
        code.extend(lea_rsp(6, 0xb0));
        code.extend(lea_rsp(2, 0x150));
        call(&mut code, other_push);
        // The footer, into the body.
        code.extend(lea_rsp(7, 0x630));
        code.extend(lea_rsp(6, 0xfa0));
        code.extend(lea_rsp(2, 0x150));
        let footer = call_slot(&mut code, push_slot);
        // A style after it, then the frame's call.
        code.extend(lea_rsp(7, 0xc90));
        code.extend(lea_rsp(6, 0x630));
        call(&mut code, style);
        let frame = AT + code.len();
        code.extend([0x90; 8]);
        let named = |a: usize, n: &[u8]| a == name && n == BODY_NAME;
        let pushes = |a: usize| a == 0x5000 || a == other_push;
        let target = |c: Callee| match c {
            Callee::Function(f) => Some(f),
            Callee::Slot(s) if s == push_slot => Some(0x5000),
            Callee::Slot(_) => Some(0x5100),
        };
        assert_eq!(
            footer_call_sysv(&code, AT, frame, &named, &pushes, &target),
            Some(footer)
        );
        // Without the body's name nothing is found.
        assert_eq!(
            footer_call_sysv(&code, AT, frame, &|_, _| false, &pushes, &target),
            None
        );
    }

    #[test]
    fn a_render_that_makes_no_frame_is_reported_once() {
        let said = Arc::new(Mutex::new(Vec::new()));
        let sink = said.clone();
        let mark = CardMark {
            none_said: AtomicBool::new(false),
            log: Arc::new(move |line: &str| sink.lock().unwrap().push(line.to_string())),
        };
        mark.before(&call(1));
        // A frame takes the mark.
        assert!(RENDERING.take().is_some());
        mark.after(&call(1));
        assert!(said.lock().unwrap().is_empty());
        for _ in 0..2 {
            mark.before(&call(1));
            mark.after(&call(1));
        }
        assert_eq!(said.lock().unwrap().len(), 1);
    }

    #[test]
    fn in_a_frame_a_wrapping_row_is_broken_into_lines_that_fit() {
        let lines = |children: Vec<Node>, gap: f32| {
            let mut all = Node::column(12.0, vec![Node::row(gap, children).wrap_children()]);
            narrow(&mut all);
            let rows = all.boxed().unwrap().children[0].boxed().unwrap();
            assert_eq!((rows.axis, rows.wrap), (Axis::Column, false));
            rows.children
                .iter()
                .map(|line| {
                    let line = line.boxed().unwrap();
                    assert_eq!((line.axis, line.gap), (Axis::Row, gap));
                    line.children.len()
                })
                .collect::<Vec<_>>()
        };
        // ShowConnections' icons: as many as fit side by side.
        let icons = |n| vec![Node::row(0.0, vec![Node::image("u", 32.0, 32.0)]); n];
        assert_eq!(lines(icons(5), 6.0), [5]);
        assert_eq!(lines(icons(10), 6.0), [6, 4]);
        // Chips of text too, and one wider than the line has it to itself.
        let chip = |text: &str| Node::pill(text, crate::ui::kit::Tone::Muted);
        let long = "a very long name of a badge that no line of the panel could ever hold";
        assert_eq!(lines(vec![chip("a"), chip("b"), chip(long)], 6.0), [2, 1]);
        assert_eq!(lines(Vec::new(), 6.0), [0; 0]);
    }

    #[test]
    fn a_snowflake_is_neither_a_pointer_nor_from_the_future() {
        assert!(is_snowflake(USER, NOW));
        assert!(is_snowflake(581_491_940_152_049_676, NOW));
        for not in [0, 1, 0x0273_7c79_c390, 0x7fff_ffff_ffff, u64::MAX] {
            assert!(!is_snowflake(not, NOW), "{not:#x}");
        }
    }

    #[test]
    fn the_viewed_users_sections_are_written_after_the_clients_element() {
        use stand_in::Call;
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let log = Arc::default();
        stand_in::take();
        ProfileHook(surface(Some(USER), at, &log)).after(&call(at));
        let calls = stand_in::take();
        let written: Vec<&str> = calls
            .iter()
            .filter_map(|c| match c {
                Call::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(written, ["Интеграции", "me · GitHub"]);
        // The client's element first, then the two lines, under one new root.
        let pushed: Vec<[u64; 4]> = calls
            .iter()
            .filter_map(|c| match c {
                Call::Push { child, .. } => Some(*child),
                _ => None,
            })
            .collect();
        assert_eq!(pushed.len(), 3);
        assert_eq!(pushed[0], [0x11, 0x22, 0x33, 0]);
        assert!(pushed[1..].iter().all(|child| child[0] == 0x7E));
        assert!(matches!(calls.last(), Some(Call::IntoAny { out, .. }) if *out == at));
        assert!(log.lock().unwrap().is_empty());
    }

    #[test]
    fn a_user_with_nothing_seen_is_left_alone_and_the_surface_stays_on() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let log = Arc::default();
        let client = surface(Some(581_491_940_152_049_676), at, &log);
        stand_in::take();
        assert_eq!(client.facts(&call(at)), None);
        assert!(log.lock().unwrap().is_empty());
        assert!(stand_in::take().is_empty());
    }

    #[test]
    fn a_failed_read_turns_the_surface_off() {
        let log = Arc::default();
        let mut client = surface(None, 0, &log);
        assert_eq!(client.facts(&call(0)), None);
        // Even with a good id afterwards it stays off, and says so once.
        client.memory.id = Some(USER);
        assert_eq!(client.facts(&call(0)), None);
        assert_eq!(client.facts(&call(0)), None);
        let lines = log.lock().unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("cannot be read"), "{lines:?}");
    }

    #[test]
    fn a_view_without_a_user_id_is_skipped_and_the_next_one_is_still_read() {
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let log = Arc::default();
        let mut client = surface(Some(0x0273_7c79_c390), at, &log);
        assert_eq!(client.facts(&call(at)), None);
        assert_eq!(client.facts(&call(at)), None);
        // A view with an id: its facts are looked up (none seen here), and nothing is off.
        client.memory.id = Some(USER);
        assert!(!client.off.load(Ordering::Acquire));
        let lines = log.lock().unwrap();
        assert_eq!(lines.len(), 1, "said once: {lines:?}");
        assert!(lines[0].contains("no user id"), "{lines:?}");
    }

    fn one_section() -> Vec<Section> {
        vec![Section {
            plugin: "show_connections",
            title: "t".into(),
            rows: vec![Row {
                text: "r".into(),
                detail: None,
                action: None,
            }],
        }]
    }

    #[test]
    fn an_output_that_is_no_element_turns_the_surface_off() {
        let log = Arc::default();
        let client = surface(Some(USER), 0x9000, &log);
        stand_in::take();
        // `out` is not where the memory has the element: it cannot be read.
        client.append(&call(0xdead_0000), &one_section());
        assert_eq!(client.facts(&call(0xdead_0000)), None);
        assert!(stand_in::take().is_empty());
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_button_runs_the_plugins_menu_entry_and_a_picture_falls_back_to_the_browser() {
        let picture = ProfileAction::Picture {
            url: "https://cdn.discordapp.com/avatars/7/a.png?size=4096".into(),
            kind: crate::ui::profile::Kind::Avatar,
            user: 7,
            guild: Some(3),
        };
        let opened = Mutex::new(Vec::<String>::new());
        let open = |url: &str| opened.lock().unwrap().push(url.into());
        // No menu: the picture opens in the browser.
        let shared = KitShared::new(false);
        let pk = shared.lock().actions.key(&picture);
        assert_eq!(shared.press(pk, &open), None);
        assert_eq!(opened.lock().unwrap().len(), 1);
        // With a menu it runs its plugin's entry, and nothing opens in the browser.
        let ran = Arc::new(Mutex::new(Vec::new()));
        let sink = ran.clone();
        shared.set_menu(Box::new(move |plugin, entry, click| {
            sink.lock().unwrap().push((plugin, entry, click));
        }));
        assert!(shared.has_menu());
        shared.press(pk, &open);
        assert_eq!(opened.lock().unwrap().len(), 1);
        let ran = ran.lock().unwrap();
        let user = MenuClick::User {
            user_id: 7,
            guild_id: Some(3),
            channel_id: None,
        };
        assert_eq!(*ran, [("view_icons", "view_avatar", user)]);
    }

    #[test]
    fn the_switches_and_strings_are_the_configs() {
        let client = surface(Some(USER), 0, &Arc::default());
        assert!(client.enabled("show_connections"));
        assert!(!client.enabled("review_db"));
        assert_eq!(client.text("phoenix-profile-reviews", &[]), "Отзывы");
        assert_eq!(
            client.text("phoenix-profile-group-members", &[("count", "3")]),
            "Участников: 3"
        );
    }

    #[test]
    fn the_opener_takes_https_only() {
        assert!(may_open("https://cdn.discordapp.com/a.png"));
        assert!(!may_open("spotify://track/1"));
        assert!(!may_open("http://example.com"));
        assert!(!may_open("file:///C:/Windows/system32/calc.exe"));
        assert!(!may_open("https://a b"));
    }

    #[test]
    fn an_unknown_profile_is_asked_for_again_for_a_while_then_afresh_on_a_later_open() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut asked = None;
        assert_eq!(ask(&mut asked, at(0), false), (true, true));
        assert_eq!(ask(&mut asked, at(100), false), (true, false));
        assert_eq!(ask(&mut asked, at(600), false), (true, true));
        assert_eq!(ask(&mut asked, at(700), true), (false, false));
        assert_eq!(ask(&mut asked, at(4_900), false), (true, true));
        assert_eq!(ask(&mut asked, at(5_100), false), (false, false));
        // A held answer is left alone while the profile is redrawn, and refreshed much later.
        assert_eq!(ask(&mut asked, at(60_000), true), (false, false));
        assert_eq!(ask(&mut asked, at(310_000), true), (false, true));
        // One that never came is tried again after a while.
        assert_eq!(ask(&mut asked, at(320_000), false), (false, false));
        assert_eq!(ask(&mut asked, at(341_000), false), (true, true));
    }
}
