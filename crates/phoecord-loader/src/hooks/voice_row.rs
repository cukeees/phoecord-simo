//! UserVoiceShow on the member list (2.4.27), on the view-render wrap of 2.3.10: after
//! `MemberRowView`'s render, a speaker icon is pinned over the row of everyone the plugin saw in a
//! voice channel (`phoecord_plugins::user_voice_show::shared_voice`), as Vencord's UserVoiceShow
//! badges members in voice.
//!
//! The user is read from the member row as PlatformIndicators and the name marks do
//! ([`member_user`]). Pinned at the row's bottom-right, left of the name marks, so the row's
//! layout does not move. The icon is a text glyph. Not run on Phoenix (2.5.1).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Composed, Placement};
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::member_row::member_user;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::kit::{Node, Size, Tone};

/// At the row's bottom-right, clear of the name marks (a few glyphs wide) at its very corner.
const AT: Placement = Placement {
    top: 2.0,
    right: 32.0,
    from_bottom: true,
    from_left: false,
};

/// The icon of a user in voice (its glyph and colour), or none.
pub type InVoice = Box<dyn Fn(u64) -> Option<(&'static str, u32)> + Send + Sync>;

/// The member-list surface.
pub struct VoiceRowHook<M> {
    memory: M,
    builders: Builders,
    in_voice: InVoice,
}

impl<M: Memory + Send + Sync + 'static> VoiceRowHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `MemberRowView`'s render, on the thread that drew
    /// it, with the [`RenderCall`] of that render.
    pub unsafe fn new(memory: M, builders: Builders, in_voice: InVoice) -> Self {
        VoiceRowHook {
            memory,
            builders,
            in_voice,
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for VoiceRowHook<M> {
    fn after(&self, call: &RenderCall) {
        let Some(user) = member_user(&self.memory, call.state) else {
            return;
        };
        let Some((glyph, color)) = (self.in_voice)(user) else {
            return;
        };
        let kit = KitDraw {
            builders: &self.builders,
            // Nothing here is clickable; keep it clear of the routed ranges.
            key_base: 0,
        };
        // SAFETY: what `new` requires of the builders and of when this runs.
        let Some(pinned) =
            (unsafe { kit.draw(&Node::text(glyph, Tone::Rgb(color), Size::Caption)) })
        else {
            return;
        };
        let children = [pinned];
        let composed = Composed {
            pinned: Some((&children, AT)),
            ..Composed::default()
        };
        let Some(out) = call
            .out
            .checked_add(crate::hooks::view_layout::current().member_element)
        else {
            return;
        };
        // SAFETY: as above. A refusal leaves the row as the client drew it.
        let _ = unsafe { self.builders.compose(&self.memory, out, &composed) };
    }
}

/// Registers the surface on [`View::MemberRow`].
///
/// # Safety
/// As [`VoiceRowHook::new`].
pub unsafe fn add<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    in_voice: InVoice,
) {
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { VoiceRowHook::new(memory, builders, in_voice) };
    hooks.add(View::MemberRow, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use crate::hooks::member_row::MEMBER_ELEMENT;
    use std::collections::HashMap;

    const STATE: usize = 0x4000;
    const SPEAKER: u64 = 1_315_719_335_662_190_733;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
    const WORDS: usize = MEMBER_ELEMENT / 8;
    const ICON: &str = "\u{1F50A}";

    #[derive(Default)]
    struct Words(HashMap<usize, u64>);
    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.chunks_mut(8).enumerate().all(|(i, chunk)| {
                self.0.get(&(addr + i * 8)).is_some_and(|w| {
                    chunk.copy_from_slice(&w.to_le_bytes()[..chunk.len()]);
                    true
                })
            })
        }
    }

    fn run(id: u64) -> ([u64; 4], Vec<stand_in::Call>) {
        let mut out = [0u64; WORDS + 4];
        out[WORDS..].copy_from_slice(&ORIGINAL);
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words
            .0
            .insert(STATE + crate::hooks::view_layout::current().member_user, id);
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe {
            VoiceRowHook::new(
                words,
                stand_in::BUILDERS,
                Box::new(|u| (u == SPEAKER).then_some((ICON, 0))),
            )
        };
        hook.after(&RenderCall {
            view: View::MemberRow,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        });
        (out[WORDS..].try_into().unwrap(), stand_in::take())
    }

    #[test]
    fn it_registers_on_the_member_row_only() {
        let mut hooks = ViewHooks::new();
        // SAFETY: stand-in builders, nothing runs the hook.
        unsafe {
            add(
                &mut hooks,
                Words::default(),
                stand_in::BUILDERS,
                Box::new(|_| Some((ICON, 0))),
            )
        };
        assert_eq!(hooks.views(), [View::MemberRow]);
    }

    #[test]
    fn a_member_in_voice_gets_the_icon() {
        let (out, calls) = run(SPEAKER);
        assert_ne!(out, ORIGINAL, "the row was composed");
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Text { text, .. } if text == ICON))
        );
    }

    #[test]
    fn a_member_not_in_voice_is_left_alone() {
        let (out, calls) = run(SPEAKER + 1);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
    }
}
