//! What draws and computes Phoenix's pending friend and message request counts.

use crate::{
    Found,
    index::{
        Func, Index, Isa, Op, Reg, Step, Value,
        flow::{self, Val},
    },
    locate::{CodePatch, entry_hookable, regs_of, stack_arity},
    one,
};

/// The id the DM list gives its pending friend requests badge.
pub const FRIENDS_BADGE: &[u8] = b"dm-friends-badge";
/// The id the DM list gives its message requests badge.
pub const MESSAGE_REQUESTS_BADGE: &[u8] = b"dm-message-requests-badge";
/// The Friends page's Pending tab label.
const PENDING_TAB: &[u8] = b"FRIENDS_SECTION_PENDING";
/// How far past the load of its id the call drawing a badge is.
const BADGE_REACH: usize = 0x40;
/// The id 2.0.x gives the DM list's Friends row, whose function draws its badge.
const FRIENDS_ROW: &[u8] = b"dm-friends-row";
/// The id 2.0.x gives the DM list's Message Requests row link.
const MESSAGE_REQUESTS_LINK: &[u8] = b"dm-message-requests-link";
/// The largest badge builder 2.0.x calls with a count, `fn(out, count, flag) -> out`.
const ROW_BADGE: usize = 0x100;

/// What draws the DM list's pending counts.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PendingCounts {
    /// The DM list's row badge, `fn(out, id: &str, count: u32, _, _) -> out`,
    /// which draws [`FRIENDS_BADGE`] and [`MESSAGE_REQUESTS_BADGE`] only. Linux
    /// builds give each id its own copy of it.
    pub badges: Vec<usize>,
    /// `u32 f(&RelationshipStore)`, the incoming friend and game friend
    /// requests the DM list's Friends row and the inbox's Friends tab show.
    pub friend_requests: usize,
    /// `u32 f(&Store)`, the message requests the DM list's Message Requests
    /// row and the Home button's count show.
    pub message_requests: usize,
}

/// `xor eax, eax; ret; nop`: a `u32` count that answers 0. Four bytes, so the writer stores them
/// in one go.
#[cfg(desktop_locators)]
const ZERO_X86: [u8; 4] = [0x31, 0xC0, 0xC3, 0x90];

/// The patches that make the friend requests count answer 0 (NoPendingCount).
///
/// The DM list's Friends row and badge, the inbox's Friends tab and, on the builds where the Home
/// button's count and badge call it (2498: both do), the Home button's count all read this one
/// function; the badge's count argument is its result. On x86-64 the patch is the function's
/// entry; a Home count or badge that adds the tallies itself (Stable 2.0.101989) gets its own
/// saturating sum patched to 0 (`saturation_x86`), and builds where neither holds are refused:
/// patching only the function would leave the Home count.
///
/// The macOS arm64 build copies the count into the Home count and badge instead of calling it
/// (each calls the relationship tally and runs the same loop), so there every copy gets its own
/// patch: the saturating sum that ends the count, `csel xD, xA, xK, lo` with `xK` = `u32::MAX`,
/// becomes `mov xD, #0` ([`saturation_arm64`]). The counter first, then the Home count and badge
/// that do not call it.
pub fn friend_requests_patches(ix: &Index<'_>) -> Found<Vec<CodePatch>> {
    let found = pending_counts(ix)?;
    let homes = [
        ("Home count", home_count(ix, &found)?),
        ("Home badge", home_badge(ix, &found)?),
    ];
    match ix.isa {
        #[cfg(desktop_locators)]
        Isa::X86_64 { .. } => {
            let mut patches = vec![CodePatch::at(ix, found.friend_requests, &ZERO_X86)?];
            for (what, home) in homes {
                if home.friend_requests == FriendRequests::Called {
                    continue;
                }
                // Stable 2.0.101989 adds the tallies' incoming words in the Home count and badge
                // themselves, as the counter does: their own saturating sum answers 0 too.
                let func = ix.func(home.func)?;
                let code = ix
                    .image
                    .read(func.start, func.size())
                    .ok_or_else(|| format!("the {what} at {:#x} is unmapped", func.start))?;
                let (site, zero) = saturation_x86(code, func.start).ok_or_else(|| {
                    format!(
                        "the {what} does not call the friend requests count and ends it in no \
                         single saturating sum of two stack words; patching the count would \
                         leave it"
                    )
                })?;
                patches.push(CodePatch::at(ix, site, &zero)?);
            }
            Ok(patches)
        }
        Isa::Aarch64 => {
            let mut copies = vec![("friend requests count", found.friend_requests)];
            copies.extend(
                homes
                    .into_iter()
                    .filter(|(_, home)| home.friend_requests != FriendRequests::Called)
                    .map(|(what, home)| (what, home.func)),
            );
            copies
                .into_iter()
                .map(|(what, func)| {
                    let func = ix.func(func)?;
                    let (site, dest) = saturation_arm64(ix, &func).ok_or_else(|| {
                        format!(
                            "the {what} at {:#x} ends in no single saturating sum of a stack \
                             word",
                            func.start
                        )
                    })?;
                    CodePatch::at(ix, site, &mov_zero_arm64(dest).to_le_bytes())
                })
                .collect()
        }
        Isa::Thumb2 => Err("Desktop Phoenix has no Thumb-2 build".into()),
    }
}

/// The friend requests count's last step in an x86-64 copy of it (Stable 2.0.101989's Home
/// count and badge): the two tallies' incoming words read from the stack and added, kept under
/// `u32::MAX`:
///
/// ```text
/// mov    rA, [rsp + word]
/// add    rA, [rsp + word]
/// mov    eK, 0xffffffff
/// cmp    rA, rK
/// cmovae rA, rK
/// ```
///
/// `(site of the cmovae, xor eA, eA padded with nops to its length)` when the code at `ip` holds
/// exactly one, and nothing reads the flags the `xor` sets before they are written again.
#[cfg(desktop_locators)]
fn saturation_x86(code: &[u8], ip: usize) -> Option<(usize, Vec<u8>)> {
    use iced_x86::{Code, Decoder, DecoderOptions, FlowControl, Instruction, OpKind, Register};
    let mut decoder = Decoder::with_ip(64, code, ip as u64, DecoderOptions::NONE);
    let insns: Vec<Instruction> =
        std::iter::from_fn(|| decoder.can_decode().then(|| decoder.decode())).collect();
    let stack_word = |insn: &Instruction| {
        insn.op_count() == 2
            && insn.op0_kind() == OpKind::Register
            && insn.op1_kind() == OpKind::Memory
            && insn.memory_base() == Register::RSP
            && insn.memory_index() == Register::None
    };
    let found = insns.windows(5).enumerate().filter_map(|(at, w)| {
        let [load, add, max, cmp, cmov] = w else {
            return None;
        };
        let sum = load.op0_register();
        let ok = load.code() == Code::Mov_r64_rm64
            && stack_word(load)
            && add.code() == Code::Add_r64_rm64
            && stack_word(add)
            && add.op0_register() == sum
            && max.code() == Code::Mov_r32_imm32
            && max.immediate32() == u32::MAX
            && matches!(cmp.code(), Code::Cmp_rm64_r64 | Code::Cmp_r64_rm64)
            && cmp.op0_kind() == OpKind::Register
            && cmp.op1_kind() == OpKind::Register
            && cmov.code() == Code::Cmovae_r64_rm64
            && cmov.op1_kind() == OpKind::Register
            && cmov.op0_register() == sum
            && cmov.op1_register() == max.op0_register().full_register()
            && [cmp.op0_register(), cmp.op1_register()]
                == [sum, max.op0_register().full_register()];
        ok.then_some((at + 4, sum))
    });
    let found = found.collect::<Vec<_>>();
    let [(at, sum)] = found[..] else {
        return None;
    };
    let cmov = insns[at];
    // No one reads the flags `xor` leaves until a call, a return or a write of them.
    for insn in &insns[at + 1..] {
        if insn.rflags_read() != 0 {
            return None;
        }
        if insn.rflags_written() != 0
            || matches!(
                insn.flow_control(),
                FlowControl::Call | FlowControl::Return | FlowControl::IndirectCall
            )
        {
            break;
        }
    }
    let n = sum.number() as u8;
    let mut zero = if n >= 8 {
        vec![0x45, 0x31, 0xC0 | (n - 8) << 3 | (n - 8)]
    } else {
        vec![0x31, 0xC0 | n << 3 | n]
    };
    let len = cmov.len();
    if zero.len() > len {
        return None;
    }
    zero.resize(len, 0x90);
    Some((cmov.ip() as usize, zero))
}

/// `movz xD, #0`.
fn mov_zero_arm64(dest: u32) -> u32 {
    0xD280_0000 | dest
}

/// The friend requests count's last step in an arm64 copy of it: the incoming tally word read
/// back from the stack, plus the loop's count, kept under `u32::MAX`:
///
/// ```text
/// ldr  xT, [sp, #word]
/// mov  wK, #-1
/// add  xA, xT, xL        (either order)
/// cmp  xA, xK
/// csel xD, xA, xK, lo
/// ```
///
/// `(site of the csel, D)` when `func` holds exactly one.
fn saturation_arm64(ix: &Index<'_>, func: &Func<'_>) -> Option<(usize, u32)> {
    let bytes = ix.image.read(func.start, func.size())?;
    let (words, _) = bytes.as_chunks::<4>();
    let words = words
        .iter()
        .map(|w| u32::from_le_bytes(*w))
        .collect::<Vec<_>>();
    let mut found = words.windows(5).enumerate().filter_map(|(i, w)| {
        let site = func.start + (i + 4) * 4;
        saturation_at(w).map(|dest| (site, dest))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// [`saturation_arm64`]'s five instructions, by their words: `D` when they match.
fn saturation_at(w: &[u32]) -> Option<u32> {
    let reg = |word: u32, shift: u32| word >> shift & 0x1F;
    // ldr xT, [sp, #imm] (64-bit, unsigned offset)
    let [ldr, movn, add, cmp, csel] = *w else {
        return None;
    };
    if ldr & 0xFFC0_03E0 != 0xF940_03E0 {
        return None;
    }
    let loaded = reg(ldr, 0);
    // mov wK, #-1 (movn wK, #0)
    if movn & 0xFFFF_FFE0 != 0x1280_0000 {
        return None;
    }
    let max = reg(movn, 0);
    // add xA, xN, xM (shifted register, no shift)
    if add & 0xFFE0_FC00 != 0x8B00_0000 || (reg(add, 5) != loaded && reg(add, 16) != loaded) {
        return None;
    }
    let sum = reg(add, 0);
    // cmp xA, xK (subs xzr, xA, xK)
    if cmp != 0xEB00_001F | max << 16 | sum << 5 {
        return None;
    }
    // csel xD, xA, xK, lo
    if csel & 0xFFFF_FC00 != 0x9A80_3000 | max << 16 || reg(csel, 5) != sum {
        return None;
    }
    Some(reg(csel, 0))
}

/// The DM list draws both badges through one builder, each call just after the
/// load of its id. The friends count comes from the call whose result the count
/// argument was copied from.
pub fn pending_counts(ix: &Index<'_>) -> Found<PendingCounts> {
    if ix.text(FRIENDS_BADGE).is_empty() {
        return row_pending_counts(ix);
    }
    let (list, friends_call, badge) = badge_call(ix, FRIENDS_BADGE)?;
    let (requests_list, requests_call, requests_badge) = badge_call(ix, MESSAGE_REQUESTS_BADGE)?;
    let badges = if badge == requests_badge {
        vec![badge]
    } else if same_shape(ix, badge, requests_badge) || same_arity(ix, badge, requests_badge) {
        vec![badge, requests_badge]
    } else {
        return Err(format!(
            "the DM badges are drawn by {badge:#x} and {requests_badge:#x}"
        ));
    };
    let count_arg = ix.isa.slot_arg(2).ok_or("no count argument register")?;
    let friend_requests = count_source(ix, &list, friends_call, count_arg)?;
    let message_requests = count_source(ix, &requests_list, requests_call, count_arg)?;
    if !is_friend_counter(ix, friend_requests) {
        return Err(format!(
            "friend requests count at {friend_requests:#x} compares no type with 3"
        ));
    }
    Ok(PendingCounts {
        badges,
        friend_requests,
        message_requests,
    })
}

/// Whether `func` counts the incoming friend requests: it compares a type with 3, or adds up
/// relationship tallies (Windows since 2.0.3).
fn is_friend_counter(ix: &Index<'_>, func: usize) -> bool {
    ix.func(func)
        .is_ok_and(|counter| counts_incoming(&counter) || !called_tallies(ix, &counter).is_empty())
}

/// [`pending_counts`] on 2.0.x, whose DM rows give their badges no id: each row's function
/// passes its count straight to a small `fn(out, count: u32, flag) -> out` badge builder, a copy
/// per row. The Friends row is the function loading [`FRIENDS_ROW`], the Message Requests row
/// the one loading [`MESSAGE_REQUESTS_LINK`]; in each, the badge is the one small callee whose
/// count argument is a call's result (the friend requests counter for the Friends row), and the
/// two badges are copies of one generic.
fn row_pending_counts(ix: &Index<'_>) -> Found<PendingCounts> {
    let row = |id: &[u8]| {
        let name = String::from_utf8_lossy(id).into_owned();
        let loads = ix
            .text(id)
            .into_iter()
            .flat_map(|at| ix.loads_of(at..at + 1))
            .filter_map(|(site, _)| ix.function(site).map(|func| func.start))
            .collect::<Vec<_>>();
        crate::only(loads, &format!("{name} load")).and_then(|start| ix.func(start))
    };
    let friends = row(FRIENDS_ROW)?;
    let requests = row(MESSAGE_REQUESTS_LINK)?;
    let friend_badges = row_badges(ix, &friends)
        .into_iter()
        .filter(|&(_, source)| is_friend_counter(ix, source))
        .collect::<Vec<_>>();
    let (badge, friend_requests) = one("the Friends row badge", &friend_badges)?;
    let request_badges = row_badges(ix, &requests)
        .into_iter()
        .filter(|&(other, _)| other == badge || same_code(ix, badge, other, false))
        .collect::<Vec<_>>();
    let (requests_badge, message_requests) =
        one("the Message Requests row badge", &request_badges)?;
    let mut badges = vec![badge, requests_badge];
    badges.dedup();
    Ok(PendingCounts {
        badges,
        friend_requests,
        message_requests,
    })
}

/// `(badge, count source)` for each small callee of `row` whose first argument after the return
/// slot is the result of an earlier call.
fn row_badges(ix: &Index<'_>, row: &Func<'_>) -> Vec<(usize, usize)> {
    let Some(count_arg) = ix.isa.slot_arg(0) else {
        return Vec::new();
    };
    let mut found = row
        .calls_at()
        .into_iter()
        .filter(|&(_, callee)| ix.func(callee).is_ok_and(|func| func.size() <= ROW_BADGE))
        .filter_map(|(site, callee)| {
            let source = count_source(ix, row, site, count_arg)
                .or_else(|err| passed_count(ix, row, site, count_arg).ok_or(err))
                .ok()?;
            (source != callee).then_some((callee, source))
        })
        .collect::<Vec<_>>();
    found.sort_unstable();
    found.dedup();
    found
}

/// How a Home count or badge gets the friend requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FriendRequests {
    /// Counted in its own code, so a hook on the friend requests count misses it.
    Inlined,
    /// Through [`PendingCounts::friend_requests`], whose hook already applies.
    Called,
    /// From the relationship tallies [`PendingCounts::friend_requests`] also
    /// adds up. Their hook moves only the incoming requests, so the count's
    /// original still answers what it leaves, the game friend requests.
    Tallied,
}

/// A Home count or badge and how it gets the friend requests.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct Home {
    pub func: usize,
    pub friend_requests: FriendRequests,
}

/// `u32 f(&RelationshipStore)`, the number on the Home button.
///
/// It adds other counts to the friend requests `friend_requests` counts,
/// inlined but for its one call, which counts the game friend requests. The
/// Home button is the other caller of that which counts incoming requests and
/// returns a plain count. Newer builds call `friend_requests` itself instead,
/// and Windows calls the tallies `friend_requests` adds up and the message
/// requests count.
pub fn home_count(ix: &Index<'_>, found: &PendingCounts) -> Found<Home> {
    // Build 2383 adds a memoized `(out, cell, &Store, _)` caller, later builds
    // an `(out, &Store)` one.
    let plain = |func: &Func<'_>| {
        !returns_badge(ix, func) && !reads_arg(ix, func, 1) && !reads_arg(ix, func, 2)
    };
    home(
        ix,
        found.friend_requests,
        "Home count",
        |func| counts_incoming(func) && plain(func),
        plain,
        |func| plain(func) && func.calls().contains(&found.message_requests),
    )
}

/// The one Home count or badge among the callers of the game friend requests
/// count that `inlined` accepts, or else among the callers of
/// `friend_requests` that `called` accepts. Where `friend_requests` adds up
/// relationship tallies, it is the one caller of everything `friend_requests`
/// calls that `tallied` accepts.
fn home(
    ix: &Index<'_>,
    friend_requests: usize,
    what: &str,
    inlined: impl Fn(&Func<'_>) -> bool,
    called: impl Fn(&Func<'_>) -> bool,
    tallied: impl Fn(&Func<'_>) -> bool,
) -> Found<Home> {
    let home = |func: Func<'_>, how| Home {
        func: func.start,
        friend_requests: how,
    };
    let counter = ix.func(friend_requests)?;
    if let Some(first) = called_tallies(ix, &counter).first() {
        let sources = counter.calls();
        return first
            .callers()
            .filter(|func| {
                let calls = func.calls();
                func.start != friend_requests
                    && sources.iter().all(|source| calls.contains(source))
                    && tallied(func)
            })
            .one(what)
            .map(|func| home(func, FriendRequests::Tallied));
    }
    game_requests(ix, friend_requests)
        .and_then(|game| {
            game.callers()
                .filter(|func| func.start != friend_requests && inlined(func))
                .one(what)
        })
        .map(|func| home(func, FriendRequests::Inlined))
        .or_else(|err| {
            ix.func(friend_requests)?
                .callers()
                .filter(|func| {
                    store_calls(ix, func).is_ok_and(|calls| calls.contains(&friend_requests))
                        && called(func)
                })
                .one(what)
                .map(|func| home(func, FriendRequests::Called))
                .map_err(|_| err)
        })
}

/// What `func` calls while its first argument register still holds the store
/// it was passed.
fn store_calls(ix: &Index<'_>, func: &Func<'_>) -> Found<Vec<usize>> {
    let store = ix.isa.arg(0).ok_or("no first argument register")?;
    let mut calls = Vec::new();
    flow::follow(ix.isa, &func.steps(), store, |step, holds| {
        if let Op::Call(target) = step.op
            && holds(store)
        {
            calls.push(target);
        }
    });
    Ok(calls)
}

/// Whether `func` reads argument register `index` before writing it.
fn reads_arg(ix: &Index<'_>, func: &Func<'_>, index: usize) -> bool {
    let Some(arg) = ix.isa.arg(index) else {
        return false;
    };
    for step in func.steps() {
        let reads = match step.op {
            Op::Move { src, .. } => src == arg,
            Op::Load { base, .. } | Op::Offset { base, .. } => base == arg,
            Op::Store { value, base, .. } => base == arg || value == Value::Reg(arg),
            _ => false,
        };
        if reads {
            return true;
        }
        if step.writes & 1 << arg != 0 || matches!(step.op, Op::Call(_)) {
            return false;
        }
    }
    false
}

/// `(state, count) f(&Store, _)`, a badge built from the friend requests count
/// and returned in the first two return registers.
///
/// State 2 is a count, state 1 an unread dot. The badge is the caller of the
/// game friend requests count which returns a count beside its state. It shares
/// [`home_count`]'s friend requests but not its message requests.
pub fn home_badge(ix: &Index<'_>, found: &PendingCounts) -> Found<Home> {
    home(
        ix,
        found.friend_requests,
        "Home badge",
        |func| returns_badge(ix, func),
        |func| returns_badge(ix, func) && !reads_arg(ix, func, 2),
        |func| returns_badge(ix, func),
    )
}

/// The tally words the Friends page reads, `out[0..=4]`.
const TAB_WORDS: u8 = 0b1_1111;

/// How many tallies a build keeps. macOS keeps a second one with the first's
/// loop, which x86 builds inline into the Friends page.
pub const TALLIES: usize = 2;

/// Each `fn(out: &mut [u64; N], &RelationshipStore) -> out` that tallies the
/// relationships by type, with `N` 8 until build 2498 and 5 since.
///
/// The Friends page badges its Pending tab with the incoming requests in
/// `out[1]`, and shows the tab while `out[1..=4]` adds up to more than 0. A
/// tally is what the page, which loads the tab's label, reaches in at most two
/// calls that compares a relationship type with 3 and 4 and fills its return
/// slot. Tallies the entry hook can't take are left out.
pub fn relationship_counts(ix: &Index<'_>) -> Found<Vec<usize>> {
    /// How many callers up from the label's loaders the Friends page may be: Canary 2.0.101584
    /// builds the tab's label in a helper three calls below the page. Linux 2.0.101989 is a
    /// fourth below it: it keeps one more helper of the tabs out of line than Windows does.
    const UP: usize = 4;
    let labels = ix.literal(PENDING_TAB).iter().copied().collect::<Vec<_>>();
    let mut tallies = tallies_reached(ix, &labels);
    let mut roots = labels;
    for _ in 0..UP {
        if !tallies.is_empty() {
            break;
        }
        let mut callers = roots
            .iter()
            .flat_map(|func| func.callers().iter().copied().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        callers.sort_unstable_by_key(|func| func.start);
        callers.dedup_by_key(|func| func.start);
        roots.extend(callers);
        roots.sort_unstable_by_key(|func| func.start);
        roots.dedup_by_key(|func| func.start);
        tallies = tallies_reached(ix, &roots);
    }
    if tallies.len() > TALLIES {
        return Err(format!(
            "relationship counts matched {} times",
            tallies.len()
        ));
    }
    if tallies.is_empty() {
        return Err(format!(
            "no relationship tally is called near the Pending tab's label or its callers up to \
             {UP} calls above"
        ));
    }
    let (hookable, refused) = tallies
        .into_iter()
        .partition::<Vec<_>, _>(|&tally| entry_hookable(ix, tally).is_ok());
    if hookable.is_empty() {
        return Err(format!(
            "no tally can be hooked, {refused:x?} set x16 and x17 as they open"
        ));
    }
    Ok(hookable)
}

/// The tallies `roots` reach in at most two calls: those that sort the relationship types, or
/// else those that switch on them.
fn tallies_reached(ix: &Index<'_>, roots: &[Func<'_>]) -> Vec<usize> {
    let near = roots.iter().flat_map(Func::calls).collect::<Vec<_>>();
    let reached = near
        .iter()
        .filter_map(|&callee| ix.func(callee).ok())
        .flat_map(|func| func.calls())
        .chain(near.iter().copied())
        .filter_map(|callee| ix.func(callee).ok())
        .collect::<Vec<_>>();
    let tallies = tallies_among(ix, &reached);
    if !tallies.is_empty() {
        return tallies;
    }
    // Canary 2.0.102037 memoizes each tally in a small wrapper: the tally is one call further.
    let unwrapped = reached
        .iter()
        .filter_map(|func| wrapped_tally(ix, func))
        .filter_map(|tally| ix.func(tally).ok())
        .collect::<Vec<_>>();
    tallies_among(ix, &unwrapped)
}

/// The tallies among `reached`: those that sort the relationship types, or else those that
/// switch on them.
fn tallies_among(ix: &Index<'_>, reached: &[Func<'_>]) -> Vec<usize> {
    let tallies_by = |sorts: fn(&Func<'_>) -> bool| {
        let mut sorting = reached
            .iter()
            .filter(|func| sorts(func))
            .map(|func| (func.start, filled_words(ix, func)))
            .collect::<Vec<_>>();
        sorting.sort_unstable();
        sorting.dedup();
        // arm64 builds keep a 5-word tally beside the 8-word one, so the 5
        // words the page reads only qualify where no 8-word tally is left.
        let widest = if sorting.iter().any(|&(_, words)| words == u8::MAX) {
            u8::MAX
        } else {
            TAB_WORDS
        };
        sorting
            .into_iter()
            .filter(|&(_, words)| words & widest == widest)
            .map(|(callee, _)| callee)
            .collect::<Vec<_>>()
    };
    let tallies = tallies_by(sorts_relationships);
    if tallies.is_empty() {
        tallies_by(switches_relationships)
    } else {
        tallies
    }
}

/// The relationship tallies `counter` calls and adds the incoming words of,
/// which Windows does since 2.0.3.
///
/// Where the counter calls no tally itself but small wrappers that memoize one (Canary
/// 2.0.102037), the wrappers: what the Home count and badge call beside the counter.
fn called_tallies<'ix>(ix: &'ix Index<'ix>, counter: &Func<'_>) -> Vec<Func<'ix>> {
    let mut calls = counter.calls();
    calls.sort_unstable();
    calls.dedup();
    let callees = calls
        .into_iter()
        .filter_map(|callee| ix.func(callee).ok())
        .collect::<Vec<_>>();
    let tallies = callees
        .iter()
        .filter(|tally| is_tally(ix, tally))
        .copied()
        .collect::<Vec<_>>();
    if !tallies.is_empty() {
        return tallies;
    }
    callees
        .into_iter()
        .filter(|wrapper| wrapped_tally(ix, wrapper).is_some())
        .collect()
}

/// Whether `func` tallies the relationships by type into the words the Friends page reads.
fn is_tally(ix: &Index<'_>, func: &Func<'_>) -> bool {
    (sorts_relationships(func) || switches_relationships(func))
        && filled_words(ix, func) & TAB_WORDS == TAB_WORDS
}

/// The largest memoizing wrapper of a tally (Canary 2.0.102037's are 0x183 and 0x1a6 bytes).
const TALLY_WRAPPER: usize = 0x400;

/// The one tally `func` calls when `func` is a small wrapper and no tally itself: Canary
/// 2.0.102037 keeps each tally's last result in a cache cell and calls the tally on a miss,
/// copying its words into its own return slot.
fn wrapped_tally(ix: &Index<'_>, func: &Func<'_>) -> Option<usize> {
    if func.size() > TALLY_WRAPPER || is_tally(ix, func) {
        return None;
    }
    let mut tallies = func
        .calls()
        .into_iter()
        .filter(|&callee| ix.func(callee).is_ok_and(|tally| is_tally(ix, &tally)))
        .collect::<Vec<_>>();
    tallies.sort_unstable();
    tallies.dedup();
    match tallies[..] {
        [tally] => Some(tally),
        _ => None,
    }
}

/// Whether `func` compares one register with 3 and with 4, the last two
/// relationship types.
fn sorts_relationships(func: &Func<'_>) -> bool {
    let steps = func.steps();
    let compared = |value| {
        steps.iter().fold(0_u32, |regs, step| match step.op {
            Op::Cmp { reg, value: with } if with == value => regs | 1 << reg,
            _ => regs,
        })
    };
    compared(3) & compared(4) != 0
}

/// Whether `func` switches on relationship types 1 to 4 through a jump table,
/// indexed by the type less 1 after a bound check against 3, which Windows
/// compiles its tally to since 2.0.3. Linux 2.0.100825 loads the table's
/// address between the check and the load.
fn switches_relationships(func: &Func<'_>) -> bool {
    let steps = func.steps();
    steps.iter().enumerate().any(|(at, step)| {
        let Op::Cmp { reg, value: 3 } = step.op else {
            return false;
        };
        matches!(steps.get(at + 1).map(|step| step.op), Some(Op::Branch(_)))
            && steps.iter().skip(at + 2).take(2).any(
                |step| matches!(step.op, Op::LoadIndexed { index, scale: 4, .. } if index == reg),
            )
    })
}

/// The words of the counts `func` returns through a slot that it writes, as a
/// bit per word.
fn filled_words(ix: &Index<'_>, func: &Func<'_>) -> u8 {
    let Some(slot) = ix.isa.slot() else {
        return 0;
    };
    let mut words = 0_u8;
    let mut fill = |offset: isize| {
        if offset % 8 == 0
            && let Ok(word @ 0..8) = usize::try_from(offset / 8)
        {
            words |= 1 << word;
        }
    };
    flow::follow(ix.isa, &func.steps(), slot, |step, holds| match step.op {
        Op::Store {
            base,
            offset,
            size: 8,
            ..
        } if holds(base) => fill(offset),
        Op::StorePair {
            base,
            offset,
            size: 8,
            ..
        } if holds(base) => {
            fill(offset);
            fill(offset + 8);
        }
        _ => {}
    });
    words
}

/// The function loading the UI id `id`, and the site and callee of the call
/// that draws its badge, the first after the load.
fn badge_call<'ix>(ix: &'ix Index<'ix>, id: &[u8]) -> Found<(Func<'ix>, usize, usize)> {
    let name = String::from_utf8_lossy(id);
    // The ids are packed back to back without a NUL, so `literal` misses them.
    let loads = ix
        .text(id)
        .into_iter()
        .flat_map(|at| ix.loads_of(at..at + 1))
        .map(|(site, _)| site)
        .collect::<Vec<_>>();
    let load = one(&format!("{name} load"), &loads)?;
    let list = ix
        .function(load)
        .ok_or_else(|| format!("the {name} load at {load:#x} is in no function"))?;
    let (site, badge) = list
        .calls_at()
        .into_iter()
        .find(|&(site, _)| site > load)
        .filter(|&(site, _)| site - load <= BADGE_REACH)
        .ok_or_else(|| format!("no call follows the {name} load at {load:#x}"))?;
    Ok((list, site, badge))
}

/// Follows the count argument of the call at `site` in `list` back through
/// register copies and stack spills to the call that returned it.
fn count_source(ix: &Index<'_>, list: &Func<'_>, site: usize, mut reg: Reg) -> Found<usize> {
    let steps = list.steps();
    let regs = regs_of(ix, &steps);
    let frame = |index: usize, base: Reg, offset: isize| match regs[index][usize::from(base)] {
        Val::Stack(at) => Some(at + offset),
        _ => None,
    };
    // The frame slot the count was reloaded from, while looking for its store.
    let mut spilled = None;
    let before = steps.partition_point(|step| step.at < site);
    for (index, step) in steps[..before].iter().enumerate().rev() {
        if let Some(slot) = spilled {
            if let Op::Store {
                value,
                base,
                offset,
                ..
            } = step.op
                && frame(index, base, offset) == Some(slot)
            {
                let Value::Reg(value) = value else {
                    return Err(format!("the count at {:#x} is a constant", step.at));
                };
                reg = value;
                spilled = None;
            }
            continue;
        }
        match step.op {
            Op::Move { dst, src } if dst == reg => reg = src,
            Op::Load {
                reg: dst,
                base,
                offset,
                ..
            } if dst == reg && frame(index, base, offset).is_some() => {
                spilled = frame(index, base, offset);
            }
            Op::Call(target) if reg == ix.isa.ret() => {
                if let Some(callee) = list.through_outlined(target) {
                    return Ok(callee);
                }
            }
            Op::Call(_) if ix.isa.caller_saved() & 1 << reg != 0 => {
                return Err(format!("a call at {:#x} clobbers the count", step.at));
            }
            _ if step.writes & 1 << reg != 0 => {
                return Err(format!("the count at {:#x} is no call's result", step.at));
            }
            _ => {}
        }
    }
    Err(format!("the badge call at {site:#x} has no count source"))
}

/// The count source of a badge call whose count is one of `row`'s own arguments: the call
/// every caller of `row` passes in that argument. Canary 2.0.101987 counts the friend requests
/// in the Friends row's caller and passes the count in.
fn passed_count(ix: &Index<'_>, row: &Func<'_>, site: usize, reg: Reg) -> Option<usize> {
    let arg = count_arg_of(ix, row, site, reg)?;
    let mut sources = Vec::new();
    for caller in row.callers().iter() {
        for (call, callee) in caller.calls_at() {
            if callee == row.start {
                sources.push(count_source(ix, caller, call, arg).ok()?);
            }
        }
    }
    sources.dedup();
    match sources[..] {
        [source] => Some(source),
        _ => None,
    }
}

/// The argument register `row` was passed the count in that it hands on in `reg` at `site`,
/// when nothing between the entry and `site` writes it but moves.
fn count_arg_of(ix: &Index<'_>, row: &Func<'_>, site: usize, mut reg: Reg) -> Option<Reg> {
    let steps = row.steps();
    let before = steps.partition_point(|step| step.at < site);
    for step in steps[..before].iter().rev() {
        match step.op {
            Op::Move { dst, src } if dst == reg => reg = src,
            Op::Call(_) if ix.isa.caller_saved() & 1 << reg != 0 => return None,
            _ if step.writes & 1 << reg != 0 => return None,
            _ => {}
        }
    }
    (0..4)
        .filter_map(|index| ix.isa.arg(index))
        .any(|arg| arg == reg)
        .then_some(reg)
}

/// The one call `friend_requests` passes its store to, which counts the game
/// friend requests. Newer builds also call a relationship predicate.
fn game_requests<'ix>(ix: &'ix Index<'ix>, friend_requests: usize) -> Found<Func<'ix>> {
    let mut calls = store_calls(ix, &ix.func(friend_requests)?)?;
    calls.dedup();
    let [game_requests] = calls[..] else {
        return Err(format!(
            "friend requests count at {friend_requests:#x} passes its store to {} calls, not 1",
            calls.len()
        ));
    };
    ix.func(game_requests)
}

/// Whether `func` compares a relationship type with 3, an incoming request.
fn counts_incoming(func: &Func<'_>) -> bool {
    func.steps().iter().any(|step| {
        matches!(
            step.op,
            Op::Cmp { value: 3, .. }
                | Op::CmpMem {
                    value: 3,
                    size: 1,
                    ..
                }
        )
    })
}

/// Whether `func` can answer state 2, directly or through a register it moves
/// to the return register, and sets the second return register after its
/// last call or on the way to a return.
fn returns_badge(ix: &Index<'_>, func: &Func<'_>) -> bool {
    let second: Reg = match ix.isa {
        Isa::X86_64 { .. } => 2,
        Isa::Aarch64 => 1,
        Isa::Thumb2 => return false,
    };
    let ret = ix.isa.ret();
    let steps = func.steps();
    let tail = steps
        .iter()
        .rposition(|step| matches!(step.op, Op::Call(_)))
        .map_or(&steps[..], |last| &steps[last + 1..]);
    let returned = steps.iter().fold(1_u32 << ret, |regs, step| match step.op {
        Op::Move { dst, src } if dst == ret => regs | 1 << src,
        _ => regs,
    });
    let state = steps
        .iter()
        .any(|step| matches!(step.op, Op::Imm { reg, value: 2 } if returned & 1 << reg != 0));
    let sets_second = |run: &[Step]| run.iter().any(|step| step.writes & 1 << second != 0);
    let before_ret = steps.iter().enumerate().any(|(at, step)| {
        step.op == Op::Ret && {
            let start = steps[..at]
                .iter()
                .rposition(|step| matches!(step.op, Op::Call(_) | Op::Branch(_) | Op::Jump(_)))
                .map_or(0, |last| last + 1);
            sets_second(&steps[start..at])
        }
    });
    state && (sets_second(tail) || before_ret)
}

/// Whether two copies of the badge builder read the same stack arguments:
/// build 2383 compiles one per id with different code.
fn same_arity(ix: &Index<'_>, first: usize, second: usize) -> bool {
    let arity = |func: usize| ix.func(func).ok().and_then(|func| stack_arity(ix, &func));
    let first = arity(first);
    first.is_some() && first == arity(second)
}

/// Whether `first` and `second` run the same instructions, whatever they
/// branch to or call, but for a few in 32. Each copy of a generic calls its
/// own copies of others, and macOS outlines different runs of each.
fn same_shape(ix: &Index<'_>, first: usize, second: usize) -> bool {
    same_code(ix, first, second, true)
}

/// [`same_shape`], comparing the constants too when `constants`; without, two copies of a
/// generic that differ only in the strings and hashes they pass (2.0.x's row badges) match.
fn same_code(ix: &Index<'_>, first: usize, second: usize, constants: bool) -> bool {
    let shape = |func: usize| {
        ix.func(func).map(|func| {
            func.flat_steps()
                .iter()
                .map(|step| {
                    let op = match step.op {
                        Op::Call(_) => Op::Call(0),
                        Op::Jump(_) => Op::Jump(0),
                        Op::Branch(_) => Op::Branch(0),
                        Op::Addr { reg, .. } => Op::Addr { reg, target: 0 },
                        Op::Global { store, .. } => Op::Global { target: 0, store },
                        Op::Imm { reg, .. } if !constants => Op::Imm { reg, value: 0 },
                        Op::Store {
                            value: Value::Imm(_),
                            base,
                            offset,
                            size,
                        } if !constants => Op::Store {
                            value: Value::Imm(0),
                            base,
                            offset,
                            size,
                        },
                        op => op,
                    };
                    (step.len, op)
                })
                .collect::<Vec<_>>()
        })
    };
    let (Ok(first), Ok(second)) = (shape(first), shape(second)) else {
        return false;
    };
    // Longest common subsequence, as outlining moves a few steps around.
    let mut row = vec![0_usize; second.len() + 1];
    for step in &first {
        let mut diagonal = 0;
        for (at, other) in second.iter().enumerate() {
            let above = row[at + 1];
            row[at + 1] = if step == other {
                diagonal + 1
            } else {
                above.max(row[at])
            };
            diagonal = above;
        }
    }
    let common = row[second.len()];
    first.len().max(second.len()) <= common + common / 32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Home count's end on macOS 2.0.101321, at 0x109535328.
    const HOME_END: [u32; 5] = [
        0xF940_0BE8, // ldr x8, [sp, #0x10]
        0x1280_0009, // mov w9, #-1
        0x8B14_0108, // add x8, x8, x20
        0xEB09_011F, // cmp x8, x9
        0x9A89_3113, // csel x19, x8, x9, lo
    ];

    #[test]
    fn the_saturating_sum_of_the_count_is_found() {
        assert_eq!(saturation_at(&HOME_END), Some(19));
        assert_eq!(mov_zero_arm64(19), 0xD280_0013);
    }

    #[test]
    fn a_sum_not_of_the_loaded_word_or_not_capped_is_not_the_count() {
        let mut other = HOME_END;
        other[2] = 0x8B15_0268; // add x8, x19, x21
        assert_eq!(saturation_at(&other), None);
        let mut higher = HOME_END;
        higher[4] = 0x9A89_2113; // csel x19, x8, x9, hs
        assert_eq!(saturation_at(&higher), None);
        let mut uncapped = HOME_END;
        uncapped[1] = 0x5280_0009; // mov w9, #0
        assert_eq!(saturation_at(&uncapped), None);
    }
}

#[cfg(all(test, desktop_locators))]
mod x86_tests {
    use super::saturation_x86;

    /// Stable 2.0.101989's Home badge, from the second tally call to the message requests call.
    const HOME_BADGE: [u8; 31] = [
        0x48, 0x8b, 0x5c, 0x24, 0x30, // mov rbx, [rsp + 0x30]
        0x48, 0x03, 0x5c, 0x24, 0x70, // add rbx, [rsp + 0x70]
        0xb8, 0xff, 0xff, 0xff, 0xff, // mov eax, 0xffffffff
        0x48, 0x39, 0xc3, // cmp rbx, rax
        0x48, 0x0f, 0x43, 0xd8, // cmovae rbx, rax
        0x48, 0x89, 0xf9, // mov rcx, rdi
        0x48, 0x89, 0xf2, // mov rdx, rsi
        0xe8, 0xec, 0x5b, // call (cut)
    ];

    #[test]
    fn the_saturating_sum_of_two_stack_words_answers_zero() {
        let (site, zero) = saturation_x86(&HOME_BADGE, 0x1000).unwrap();
        assert_eq!(site, 0x1000 + 18);
        // xor ebx, ebx; nop; nop
        assert_eq!(zero, [0x31, 0xdb, 0x90, 0x90]);
    }

    #[test]
    fn a_sum_whose_flags_are_read_after_is_left_alone() {
        let mut code = HOME_BADGE[..22].to_vec();
        // jb +0: reads the carry the cmp set.
        code.extend([0x72, 0x00]);
        assert_eq!(saturation_x86(&code, 0x1000), None);
    }

    #[test]
    fn a_high_register_gets_a_rex_xor() {
        let code = [
            0x4c, 0x8b, 0x44, 0x24, 0x30, // mov r8, [rsp + 0x30]
            0x4c, 0x03, 0x44, 0x24, 0x70, // add r8, [rsp + 0x70]
            0xb9, 0xff, 0xff, 0xff, 0xff, // mov ecx, 0xffffffff
            0x49, 0x39, 0xc8, // cmp r8, rcx
            0x4c, 0x0f, 0x43, 0xc1, // cmovae r8, rcx
            0xc3, // ret
        ];
        let (_, zero) = saturation_x86(&code, 0).unwrap();
        // xor r8d, r8d; nop
        assert_eq!(zero, [0x45, 0x31, 0xc0, 0x90]);
    }
}

#[cfg(all(test, desktop_locators))]
mod reach_tests {
    use super::{PENDING_TAB, relationship_counts};
    use crate::{
        Found,
        image::{Format, Segment, test_eh_frame},
        index::{Index, Isa, test_image},
    };

    const TEXT: usize = test_image::BASE;
    /// Each made-up function starts at a multiple of this.
    const STEP: usize = 0x80;
    const LABEL: usize = 0x8000;
    const EH: usize = 0xA000;

    /// What [`relationship_counts`] finds in a made-up Linux image: function 0 loads the tab's
    /// label, each of `1..=up` calls the one before it, and the last, the page, also calls a
    /// function that calls the tally.
    fn found(up: usize) -> (Found<Vec<usize>>, usize) {
        let at = |index: usize| TEXT + STEP * index;
        let (reader, tally) = (up + 1, up + 2);
        let mut code = vec![0xCC_u8; STEP * (up + 3)];
        let mut put = |index: usize, body: &[u8]| {
            code[STEP * index..][..body.len()].copy_from_slice(body);
        };
        let rel = |next: usize, to: usize| (to as i32 - next as i32).to_le_bytes();
        let call = |body: &mut Vec<u8>, index: usize, to: usize| {
            let next = at(index) + body.len() + 5;
            body.push(0xE8);
            body.extend(rel(next, at(to)));
        };
        // lea rdi, [label]; ret
        let mut body = vec![0x48, 0x8D, 0x3D];
        body.extend(rel(at(0) + 7, LABEL));
        body.push(0xC3);
        put(0, &body);
        for index in 1..=up {
            let mut body = Vec::new();
            call(&mut body, index, index - 1);
            if index == up {
                call(&mut body, index, reader);
            }
            body.push(0xC3);
            put(index, &body);
        }
        let mut body = Vec::new();
        call(&mut body, reader, tally);
        body.push(0xC3);
        put(reader, &body);
        // Eight `mov [rdi + 8 * n], rax`, then the switch on the type less 1:
        // cmp ecx, 3; ja end; lea rdx, [table]; movsxd rcx, [rdx + rcx * 4]; end: ret
        let mut body = Vec::new();
        for word in 0..8 {
            body.extend([0x48, 0x89, 0x47, 8 * word]);
        }
        body.extend([0x83, 0xF9, 0x03, 0x77, 0x0B, 0x48, 0x8D, 0x15, 0, 0, 0, 0]);
        body.extend([0x48, 0x63, 0x0C, 0x8A, 0xC3]);
        put(tally, &body);

        let funcs = (0..up + 3)
            .map(|index| (at(index), at(index) + STEP, None))
            .collect::<Vec<_>>();
        let mut image = test_image::image(Format::Elf, code);
        for (addr, bytes) in [
            (LABEL, PENDING_TAB.to_vec()),
            (EH, test_eh_frame(EH, &funcs)),
        ] {
            image.segments.push(Segment {
                addr,
                bytes: bytes.into(),
                executable: false,
                writable: false,
            });
        }
        image.eh_frame_hdr = Some(EH);
        let ix = Index::new(&image, Isa::X86_64 { win64: false });
        (relationship_counts(&ix), at(tally))
    }

    #[test]
    fn the_tally_is_reached_from_a_page_up_to_four_calls_above_its_label() {
        for up in 1..=4 {
            let (counts, tally) = found(up);
            assert_eq!(counts, Ok(vec![tally]), "{up} calls up");
        }
    }

    #[test]
    fn a_page_further_up_is_a_miss_that_says_so() {
        let (counts, _) = found(5);
        assert!(counts.unwrap_err().contains("no relationship tally"));
    }
}
