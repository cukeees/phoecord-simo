//! The timers `phoenix.ui.disableCallIdle` turns off.
//!
//! They are the 3-minute solo DM call disconnect in `ops/calls.rs` and the
//! guild AFK move and disconnect in `ops-voice/src/guild_afk_timeout.rs`.
//! Each is an async block that sleeps and then acts, so the runtime hooks its
//! `Future::poll` and answers `Poll::Ready(())`. Windows outlines the AFK
//! blocks' bodies into a function the poll calls, Linux inlines them.

use crate::{
    Found,
    index::{Func, Index, Isa},
    locate::{CodePatch, http::vtable_slots},
};

/// The guild AFK timer's two `Future::poll`s.
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct GuildAfk {
    pub move_poll: usize,
    pub disconnect_poll: usize,
}

/// The solo DM call timer's `Future::poll`, which passes
/// `"call_idle_disconnect"` as the reason it leaves the call.
pub fn dm_idle(ix: &Index<'_>) -> Found<usize> {
    poll_of(
        ix,
        ix.literal(b"call_idle_disconnect")
            .one("call idle disconnect")?,
    )
}

pub fn guild_afk(ix: &Index<'_>) -> Found<GuildAfk> {
    let traced = ix.tracing("libdiscord_ops_voice::guild_afk_timeout");
    let traced_with = |marker: &[u8], what| ix.literal(marker).and(&traced).one(what);
    Ok(GuildAfk {
        move_poll: poll_of(ix, traced_with(b"afk move", "guild AFK move")?)?,
        disconnect_poll: poll_of(ix, traced_with(b"afk disconnect", "guild AFK disconnect")?)?,
    })
}

/// `func` when a future's vtable holds it as `poll`, else its one caller.
fn poll_of(ix: &Index<'_>, func: Func<'_>) -> Found<usize> {
    let is_poll = |start| !vtable_slots(ix.image, start, 1..=0x1_0000).is_empty();
    if is_poll(func.start) {
        return Ok(func.start);
    }
    let caller = func.callers().one(&format!("caller of {func:?}"))?;
    if is_poll(caller.start) {
        Ok(caller.start)
    } else {
        Err(format!(
            "neither {func:?} nor its caller {caller:?} is a Future::poll"
        ))
    }
}

/// `xor eax, eax; ret; nop`: `Poll::Ready(())` is a zero return, so a `poll` that starts with this
/// ends its future at once without acting. Four bytes, so the writer stores them in one go.
#[cfg(desktop_locators)]
const READY_X86: [u8; 4] = [0x31, 0xC0, 0xC3, 0x90];
/// `mov w0, #0; ret`: the arm64 stand-in. `Poll::Ready(())` is a zero return, so a `poll` whose
/// entry is this ends its future at once without acting.
const READY_ARM64: [u8; 8] = [0x00, 0x00, 0x80, 0x52, 0xC0, 0x03, 0x5F, 0xD6];

/// The patch that makes the `Future::poll` at `poll` answer `Poll::Ready(())` at its entry.
fn ready_at(ix: &Index<'_>, poll: usize) -> Found<CodePatch> {
    match ix.isa {
        #[cfg(desktop_locators)]
        Isa::X86_64 { .. } => CodePatch::at(ix, poll, &READY_X86),
        Isa::Aarch64 => CodePatch::at(ix, poll, &READY_ARM64),
        Isa::Thumb2 => Err("Desktop Phoenix has no Thumb-2 build".into()),
    }
}

/// The solo DM call timer ([`dm_idle`]) made to end at once.
pub fn dm_idle_patch(ix: &Index<'_>) -> Found<CodePatch> {
    ready_at(ix, dm_idle(ix)?)
}

/// The guild AFK move and disconnect timers ([`guild_afk`]) made to end at once, in that order.
pub fn guild_afk_patches(ix: &Index<'_>) -> Found<[CodePatch; 2]> {
    let found = guild_afk(ix)?;
    Ok([
        ready_at(ix, found.move_poll)?,
        ready_at(ix, found.disconnect_poll)?,
    ])
}
