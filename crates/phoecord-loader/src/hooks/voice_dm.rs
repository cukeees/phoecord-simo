//! UserVoiceShow in the DM list (P.82), on the view-render wrap of 2.3.10: after `DmRowView`'s
//! render, the speaker of [`crate::hooks::voice_row`] is pinned over the one-to-one DM of someone
//! in voice, as Vencord's UserVoiceShow badges the DM list.
//!
//! The row's channel id and element are the ones PinDMs' pin reads ([`crate::hooks::lists`],
//! 2.3.19, seen live on 0.1.0.2208). On 0.1.0.2498 the element's place was read live (2.4.21) and
//! the channel id's was not: an id that names no known DM draws nothing. Pinned at the row's
//! bottom-right, under the pin's place, so both can show. Not run on Phoenix (2.5.1).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Composed, Placement};
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::lists::{DM_ELEMENT, dm_row_channel};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::hooks::voice_row::InVoice;
use crate::ui::kit::{Node, Size, Tone};

/// At the row's bottom-right, clear of the close button the client shows on hover.
const AT: Placement = Placement {
    top: 2.0,
    right: 28.0,
    from_bottom: true,
    from_left: false,
};

/// The DM-list surface.
pub struct VoiceDmHook<M> {
    memory: M,
    builders: Builders,
    in_voice: InVoice,
}

impl<M: Memory + Send + Sync + 'static> VoiceDmHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `DmRowView`'s render, on the thread that drew it,
    /// with the [`RenderCall`] of that render.
    pub unsafe fn new(memory: M, builders: Builders, in_voice: InVoice) -> Self {
        VoiceDmHook {
            memory,
            builders,
            in_voice,
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for VoiceDmHook<M> {
    fn after(&self, call: &RenderCall) {
        let Some(channel) = dm_row_channel(&self.memory, call.state) else {
            return;
        };
        let Some((glyph, color)) = (self.in_voice)(channel) else {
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
        let Some(out) = call.out.checked_add(DM_ELEMENT) else {
            return;
        };
        // SAFETY: as above. A refusal leaves the row as the client drew it.
        let _ = unsafe { self.builders.compose(&self.memory, out, &composed) };
    }
}

/// Registers the surface on [`View::DmRow`].
///
/// # Safety
/// As [`VoiceDmHook::new`].
pub unsafe fn add<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    in_voice: InVoice,
) {
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { VoiceDmHook::new(memory, builders, in_voice) };
    hooks.add(View::DmRow, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use crate::ui::lists::DM_ROW_CHANNEL;
    use std::collections::HashMap;

    const STATE: usize = 0x4000;
    const SPEAKING: u64 = 1_315_719_335_662_190_733;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
    const WORDS: usize = DM_ELEMENT / 8;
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

    fn run(channel: u64) -> ([u64; 4], Vec<stand_in::Call>) {
        let mut out = [0u64; WORDS + 4];
        out[WORDS..].copy_from_slice(&ORIGINAL);
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + DM_ROW_CHANNEL, channel);
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe {
            VoiceDmHook::new(
                words,
                stand_in::BUILDERS,
                Box::new(|c| (c == SPEAKING).then_some((ICON, 0))),
            )
        };
        hook.after(&RenderCall {
            view: View::DmRow,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        });
        (out[WORDS..].try_into().unwrap(), stand_in::take())
    }

    #[test]
    fn it_registers_on_the_dm_row_only() {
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
        assert_eq!(hooks.views(), [View::DmRow]);
    }

    #[test]
    fn the_dm_of_someone_in_voice_gets_the_icon() {
        let (out, calls) = run(SPEAKING);
        assert_ne!(out, ORIGINAL, "the row was composed");
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Text { text, .. } if text == ICON))
        );
    }

    #[test]
    fn another_dm_is_left_alone() {
        let (out, calls) = run(SPEAKING + 1);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
    }
}
