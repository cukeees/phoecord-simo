//! PlatformIndicators on the member list (task 2.4.9), on the view-render wrap of 2.3.10: after
//! `MemberRowView`'s render, a small platform pill (a status dot and the platform glyph) is pinned
//! over the row for each platform the member is online on, as Vencord's PlatformIndicators shows
//! next to names.
//!
//! The member's user id is read from the view at [`MEMBER_USER_ID`] (`MemberRowView::render` self
//! +0x80, confirmed live on 0.1.0.2208 against the row's own avatar URL, private recon note
//! `ken-static-2.4.9-frames-2026-12-02.md`). A value that is not a user id, or a member with no
//! presence, leaves the row untouched. Pinned top-right so it does not move the row's layout.
//! The render leaves the row's element at [`MEMBER_ELEMENT`] in its output, not at its start.
//!
//! Needs the style functions (to pin and colour); without them nothing is drawn. The icons are
//! text glyphs, not the client's platform images. Not run on Phoenix (2.5.1).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Composed, Placement};
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::context_menu::plausible_user_id;
use crate::ui::kit::{Axis, Node, Surface, Tone};
use phoecord_plugins::platform_indicators::{Indicator, Platform, Status};

/// Where `MemberRowView` (render's self, [`RenderCall::state`]) keeps the member's user id, a
/// `u64`. Confirmed live on 0.1.0.2208 (the row's avatar URL carried the same id).
/// 0.1.0.2208's; 0.1.0.2498 keeps it at `+0x88` (`view_layout`, read live 2026-12-07).
pub const MEMBER_USER_ID: usize = 0x80;

/// Where the element sits in what `MemberRowView`'s render leaves in `out`: not at `+0` (that is
/// not an element) but at `+0x40` (Nanda's and jinjer's 2.3.13 names probe runs on 0.1.0.2208,
/// private recon #9).
/// 0.1.0.2208's; on 0.1.0.2498 the element is at the start of the output (`view_layout`).
pub const MEMBER_ELEMENT: usize = 0x40;

/// Pinned at the row's top-right, clear of the name and the member-list scrollbar.
const AT: Placement = Placement {
    top: 2.0,
    right: 8.0,
    from_bottom: false,
    from_left: false,
};

/// The member's user id at `view`; `None` when it does not look like one.
pub fn member_user(memory: &impl Memory, view: usize) -> Option<u64> {
    member_user_at(
        memory,
        view,
        crate::hooks::view_layout::current().member_user,
    )
}

/// [`member_user`] with the id's offset given (the build's own, `view_layout`).
pub fn member_user_at(memory: &impl Memory, view: usize, at: usize) -> Option<u64> {
    let id = memory.word(view.checked_add(at)?)? as u64;
    plausible_user_id(id).then_some(id)
}

fn status_tone(status: Status) -> Tone {
    match status {
        Status::Online => Tone::Success,
        Status::Idle => Tone::Warning,
        Status::DoNotDisturb => Tone::Danger,
    }
}

/// The glyph drawn for a platform (shared with `member_nodes` on 2.0.x).
pub fn platform_glyph(platform: Platform) -> &'static str {
    glyph(platform)
}

/// The client's bundled icon for a platform (gray vectors, as Vencord's; issue from the users'
/// chat, 2026-12-14). The glyph is drawn where the icon cannot be built.
pub fn platform_icon(platform: Platform) -> &'static str {
    match platform {
        Platform::Desktop => "icons/Screen.svg",
        Platform::Mobile => "icons/MobilePhone.svg",
        Platform::Web => "icons/GlobeEarth.svg",
        Platform::Embedded => "icons/GameController.svg",
        Platform::Vr => "icons/VrHeadset.svg",
    }
}

fn glyph(platform: Platform) -> &'static str {
    match platform {
        Platform::Desktop => "🖥",
        Platform::Mobile => "📱",
        Platform::Web => "🌐",
        Platform::Embedded => "🎮",
        Platform::Vr => "🥽",
    }
}

/// The indicators as a row of small pills (newest-style: a dot of the status colour and the
/// platform glyph).
pub fn pills(indicators: &[Indicator]) -> Node {
    let pills = indicators
        .iter()
        .map(|ind| {
            let tone = status_tone(ind.status);
            Node::row(
                3.0,
                vec![Node::Icon {
                    path: platform_icon(ind.platform),
                    size: 12.0,
                    color: tone.rgb().unwrap_or(0x949BA4),
                    text: glyph(ind.platform).to_owned(),
                }],
            )
            .surface(Surface::Pill(tone))
        })
        .collect();
    Node::stack(Axis::Row, 4.0, pills)
}

/// The member-list surface.
pub struct MemberRowHook<M, P> {
    memory: M,
    builders: Builders,
    presences: P,
}

impl<M, P> MemberRowHook<M, P>
where
    M: Memory + Send + Sync + 'static,
    P: Fn(u64) -> Vec<Indicator> + Send + Sync + 'static,
{
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `MemberRowView`'s render, on the thread that drew
    /// it, with the [`RenderCall`] of that render.
    pub unsafe fn new(memory: M, builders: Builders, presences: P) -> Self {
        MemberRowHook {
            memory,
            builders,
            presences,
        }
    }
}

impl<M, P> ViewHook for MemberRowHook<M, P>
where
    M: Memory + Send + Sync + 'static,
    P: Fn(u64) -> Vec<Indicator> + Send + Sync + 'static,
{
    fn after(&self, call: &RenderCall) {
        let Some(id) = member_user(&self.memory, call.state) else {
            return;
        };
        let indicators = (self.presences)(id);
        if indicators.is_empty() {
            return;
        }
        let kit = KitDraw {
            builders: &self.builders,
            // The member list has no clickable accessory; keep it clear of the routed ranges.
            key_base: 0,
        };
        // SAFETY: what `new` requires of the builders and of when this runs.
        let Some(pinned) = (unsafe { kit.draw(&pills(&indicators)) }) else {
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

/// What the built-in `platform_indicators` knows.
pub fn presence(id: u64) -> Vec<Indicator> {
    phoecord_plugins::platform_indicators::shared_presences().indicators(id)
}

/// Registers the surface on [`View::MemberRow`].
///
/// # Safety
/// As [`MemberRowHook::new`].
pub unsafe fn add<M, P>(hooks: &mut ViewHooks, memory: M, builders: Builders, presences: P)
where
    M: Memory + Send + Sync + 'static,
    P: Fn(u64) -> Vec<Indicator> + Send + Sync + 'static,
{
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { MemberRowHook::new(memory, builders, presences) };
    hooks.add(View::MemberRow, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use std::collections::HashMap;

    const STATE: usize = 0x4000;
    const ID: u64 = 1_315_719_335_662_190_733;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
    /// What the render leaves in `out`: eight words, then the element.
    const WORDS: usize = MEMBER_ELEMENT / 8;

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

    fn two_platforms(id: u64) -> Vec<Indicator> {
        if id != ID {
            return Vec::new();
        }
        vec![
            Indicator {
                platform: Platform::Desktop,
                status: Status::Online,
            },
            Indicator {
                platform: Platform::Mobile,
                status: Status::Idle,
            },
        ]
    }

    fn run(
        presences: fn(u64) -> Vec<Indicator>,
        id: u64,
    ) -> (usize, [u64; 4], Vec<stand_in::Call>) {
        // Not an element in the head words: a hook composing at `+0` would be refused.
        let mut out = [0u64; WORDS + 4];
        out[WORDS..].copy_from_slice(&ORIGINAL);
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + MEMBER_USER_ID, id);
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe { MemberRowHook::new(words, stand_in::BUILDERS, presences) };
        hook.after(&RenderCall {
            view: View::MemberRow,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        });
        assert_eq!(
            out[..WORDS],
            [0u64; WORDS],
            "the words before the element stay"
        );
        let element: [u64; 4] = out[WORDS..].try_into().unwrap();
        (at + MEMBER_ELEMENT, element, stand_in::take())
    }

    fn glyphs(calls: &[stand_in::Call]) -> Vec<String> {
        calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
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
                two_platforms,
            )
        };
        assert_eq!(hooks.views(), [View::MemberRow]);
    }

    #[test]
    fn the_user_id_is_read_only_when_it_looks_like_one() {
        let mut words = Words::default();
        words.0.insert(STATE + MEMBER_USER_ID, ID);
        assert_eq!(member_user(&words, STATE), Some(ID));
        // An account from 2016 (before 2.3.15 it was refused as "not a snowflake").
        let mut old = Words::default();
        old.0
            .insert(STATE + MEMBER_USER_ID, 168_290_535_847_493_632);
        assert_eq!(member_user(&old, STATE), Some(168_290_535_847_493_632));
        let mut small = Words::default();
        small.0.insert(STATE + MEMBER_USER_ID, 42);
        assert_eq!(member_user(&small, STATE), None);
        assert_eq!(member_user(&Words::default(), STATE), None);
        // 0.1.0.2498 keeps the id 8 bytes further in; the 2208 offset reads another word there.
        let layout = crate::hooks::view_layout::LAYOUT_2498;
        let mut moved = Words::default();
        moved.0.insert(STATE + layout.member_user, ID);
        assert_eq!(member_user_at(&moved, STATE, layout.member_user), Some(ID));
        assert_eq!(member_user_at(&moved, STATE, MEMBER_USER_ID), None);
    }

    #[test]
    fn a_member_with_presence_gets_a_platform_pill_each() {
        let (_, out, calls) = run(two_platforms, ID);
        assert_ne!(out, ORIGINAL, "the row was composed");
        assert_eq!(glyphs(&calls), ["🖥", "📱"]);
    }

    #[test]
    fn a_member_with_no_presence_is_left_alone() {
        let (_, out, calls) = run(two_platforms, 1_000_000_000_000_000_000 + 1);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
    }
}
