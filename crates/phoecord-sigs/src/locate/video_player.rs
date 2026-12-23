//! The chat's video player on Discord 2.0.101652+ (#1154), where `DiscordVideoPlayer` is no view.
//!
//! Up to 2.0.100825 the player was a GPUI view, found from its type name like the others
//! (`views::VIEW_TYPES`, `video_player_render`). Since then it is a component (`RenderOnce`): an
//! element GPUI lays out through its component path, whose layout function loads
//! `type_name::<DiscordVideoPlayer>()` for the element's global id and hands GPUI the vtables of
//! the closures that render it. Each of those closures (8 bytes: a pointer to the component's
//! cell) takes the component out of its cell, copies it into its frame and calls the component's
//! own render with that copy, `fn(out: *mut AnyElement, player: *mut DiscordVideoPlayer, window,
//! cx) -> out`, then hands the element on. That render is what this finds: it has the shape of a
//! view's render, so the view wrap (`video_player_render`) goes on it as it went on the view's.
//!
//! Windows Stable 2.0.101989: the layout path `0x1498b8d71` loads the name and two closure
//! vtables (`0x15730f470` → `0x1497c4ed0`, `0x157324440` → `0x1497d9f30`); both call the render
//! `0x149892549` with a 0x660-byte copy of the player (a third, `RefCell`-cell closure
//! `0x1497aef40` calls it too). The render is told from the copy's `memcpy` (its length an
//! immediate), the element's hand-over (no frame slot for the return) and the panic (an address)
//! by its arguments: a frame slot for the return and one for the player.

use crate::{
    Found,
    index::{
        Index, Op,
        flow::{self, Val},
    },
    only,
};

/// `type_name::<DiscordVideoPlayer>()`.
pub const PLAYER: &str =
    "discord_desktop_features_ui::features_ui::discord_video_player::DiscordVideoPlayer";

/// The largest a render closure is (0x81 bytes on Stable 2.0.101989).
const SMALL: usize = 0x100;

/// The component render closures of the player: the `call_mut` of each 8-byte closure vtable a
/// function loading [`PLAYER`] loads, when it is a small function of its own.
pub fn render_closures(ix: &Index<'_>) -> Found<Vec<usize>> {
    let image = ix.image;
    let mut closures = Vec::new();
    // 2.0.x pools names without a NUL: a longer name sharing this one's start loads the same
    // bytes, so the closures' shape is the check.
    for hit in ix.text(PLAYER.as_bytes()) {
        for (site, _) in ix.loads_of(hit..hit + 1) {
            let Some(func) = ix.function(site) else {
                continue;
            };
            for vtable in func.loads() {
                let read = |at: usize| image.read_usize(vtable.checked_add(at)?);
                let (Some(size), Some(align), Some(call_mut)) = (read(8), read(16), read(32))
                else {
                    continue;
                };
                if size != 8 || align != 8 {
                    continue;
                }
                if ix
                    .func(call_mut)
                    .is_ok_and(|f| f.start == call_mut && f.size() < SMALL)
                {
                    closures.push(call_mut);
                }
            }
        }
    }
    closures.sort_unstable();
    closures.dedup();
    if closures.is_empty() {
        return Err(format!("no component render closure loads {PLAYER}"));
    }
    Ok(closures)
}

/// The player's own render, `fn(out, player, window, cx) -> out`: the one function every render
/// closure calls with frame slots for both the return and the player, and no length.
pub fn video_player_render(ix: &Index<'_>) -> Found<usize> {
    let (Some(slot), Some(player), Some(third)) =
        (ix.isa.slot(), ix.isa.slot_arg(0), ix.isa.arg(2))
    else {
        return Err("no argument registers".to_owned());
    };
    let closures = render_closures(ix)?;
    let mut renders = Vec::new();
    for &closure in &closures {
        let steps = ix.func(closure)?.steps();
        flow::walk(ix.isa, &steps, |_, step, regs| {
            let Op::Call(callee) = step.op else {
                return;
            };
            let held = |reg: u8| regs[usize::from(reg)];
            if matches!(held(slot), Val::Stack(_))
                && matches!(held(player), Val::Stack(_))
                && !matches!(held(third), Val::Imm(_))
            {
                renders.push(callee);
            }
        });
    }
    only(
        renders,
        &format!("the video player's render (closures {closures:x?})"),
    )
}
