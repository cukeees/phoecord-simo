//! MemberCount's counts in the server list's tooltip (P.81): under the tooltip's line, a green dot
//! and the people online, then a grey ring and all the members, . The digit
//! grouping and its per-language separators are third-party code (EUPL-1.2): see LICENSES/.
//!
//! On the view-render wrap of the tooltip's render ([`View::ServerTooltip`], found structurally
//! as `server_tooltip_render`: `fn(out: &mut Option<AnyElement>, &self, window, cx) -> out`, which
//! draws what is under the tooltip's line: who is in the server's voice channels and streams, or
//! nothing). `self` keeps the server's id at the offset `phoecord_sigs::locate::server_tooltip`
//! found, and an id that is no snowflake draws nothing. Where the render left an element the
//! counts are put below it; where it left none (a first word of 0) they take its place.
//!
//! The counts come from a callback ([`CountsOf`]): the plugin's own in an in-process launch, and
//! on a proxy launch also what the proxy answers to `members.get`, which has the exact counts
//! from Discord. The callback never blocks: an unknown server draws nothing until it is known.
//!
//! The text glyphs `●` and `○` stand for the reference mod two vector icons, which need the client's
//! image functions. Not run on Phoenix (2.5.1).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Composed, holds_nothing};
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::kit::{Node, Size, Tone};
use phoecord_plugins::member_count::Counts;

/// Where the counts come from, by server id.
pub type CountsOf = Box<dyn Fn(u64) -> Option<Counts> + Send + Sync>;

/// Discord's green for people online, and the grey of the total.
const ONLINE: u32 = 0x23A55A;
const OFFLINE: u32 = 0x80848E;
/// Smaller than this is no server id.
const MIN_SNOWFLAKE: u64 = 1 << 32;
const NBSP: char = '\u{a0}';

/// The thousands separator of a language, `,` where the table has none (the reference mod table).
pub fn separator(language: &str) -> char {
    const TABLE: [(&str, char); 23] = [
        ("fr", NBSP),
        ("cs", NBSP),
        ("fi", NBSP),
        ("hu", NBSP),
        ("no", NBSP),
        ("pl", NBSP),
        ("ru", NBSP),
        ("sv", NBSP),
        ("uk", NBSP),
        ("bg", NBSP),
        ("da", '.'),
        ("de", '.'),
        ("el", '.'),
        ("es", '.'),
        ("hr", '.'),
        ("id", '.'),
        ("it", '.'),
        ("lt", '.'),
        ("nl", '.'),
        ("pt", '.'),
        ("ro", '.'),
        ("tr", '.'),
        ("vi", '.'),
    ];
    let language = language.split(['-', '_']).next().unwrap_or("");
    TABLE
        .iter()
        .find(|(key, _)| *key == language)
        .map_or(',', |(_, separator)| *separator)
}

/// `n` in groups of three digits.
pub fn grouped(n: u64, separator: char) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(digit);
    }
    out
}

/// The row under the tooltip's line; `None` while the total is not known (the reference mod draws nothing
/// then either).
pub fn row(counts: Counts, separator: char) -> Option<Node> {
    let members = counts.members?;
    let part = |glyph: &'static str, n: u64, color: u32| {
        Node::row(
            4.0,
            vec![
                Node::text(glyph, Tone::Rgb(color), Size::Body),
                Node::text(grouped(n, separator), Tone::Rgb(color), Size::Body),
            ],
        )
    };
    let mut parts = Vec::new();
    if let Some(online) = counts.online {
        parts.push(part("\u{25CF}", online, ONLINE));
    }
    parts.push(part("\u{25CB}", members, OFFLINE));
    Some(Node::row(12.0, parts))
}

/// The counts on the server list's tooltip.
pub struct ServerTooltipHook<M> {
    memory: M,
    builders: Builders,
    /// Where `self` keeps the server's id.
    guild: isize,
    counts: CountsOf,
    separator: char,
}

impl<M: Memory + Send + Sync + 'static> ServerTooltipHook<M> {
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), `guild`
    /// the offset the locator found, and the hook's `after` may run only right after the
    /// tooltip's render, on the thread that drew it, with the [`RenderCall`] of that render.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        guild: isize,
        counts: CountsOf,
        separator: char,
    ) -> Self {
        ServerTooltipHook {
            memory,
            builders,
            guild,
            counts,
            separator,
        }
    }

    /// The server the tooltip is for.
    fn server(&self, state: usize) -> Option<u64> {
        let at = state.checked_add_signed(self.guild)?;
        self.memory
            .word(at)
            .map(|w| w as u64)
            .filter(|&id| id >= MIN_SNOWFLAKE)
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for ServerTooltipHook<M> {
    fn after(&self, call: &RenderCall) {
        let Some(guild) = self.server(call.state) else {
            return;
        };
        let Some(node) = (self.counts)(guild).and_then(|c| row(c, self.separator)) else {
            return;
        };
        let kit = KitDraw {
            builders: &self.builders,
            // Nothing here is clickable; keep it clear of the routed ranges.
            key_base: 0,
        };
        // SAFETY: what `new` requires of the builders and of when this runs.
        let Some(child) = (unsafe { kit.draw(&node) }) else {
            return;
        };
        let children = [child];
        // SAFETY: as above. A refusal leaves the tooltip as the client drew it.
        let _ = unsafe {
            if holds_nothing(&self.memory, call.out) {
                self.builders.beside(&self.memory, call.out, &children, 0.0)
            } else {
                self.builders.compose(
                    &self.memory,
                    call.out,
                    &Composed {
                        below: &children,
                        ..Composed::default()
                    },
                )
            }
        };
    }
}

/// Registers the counts on [`View::ServerTooltip`].
///
/// # Safety
/// As [`ServerTooltipHook::new`].
pub unsafe fn add<M: Memory + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    guild: isize,
    counts: CountsOf,
    separator: char,
) {
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { ServerTooltipHook::new(memory, builders, guild, counts, separator) };
    hooks.add(View::ServerTooltip, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use std::collections::HashMap;

    const STATE: usize = 0x4000;
    const FIELD: isize = 0x28;
    const SERVER: u64 = 1_315_719_335_662_190_733;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];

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

    fn counts(members: Option<u64>, online: Option<u64>) -> CountsOf {
        Box::new(move |guild| (guild == SERVER).then_some(Counts { members, online }))
    }

    fn run(guild: u64, source: CountsOf, original: [u64; 4]) -> ([u64; 4], Vec<stand_in::Call>) {
        let mut out = original;
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE.wrapping_add_signed(FIELD), guild);
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe { ServerTooltipHook::new(words, stand_in::BUILDERS, FIELD, source, ',') };
        hook.after(&RenderCall {
            view: View::ServerTooltip,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        });
        (out, stand_in::take())
    }

    fn texts(calls: &[stand_in::Call]) -> Vec<String> {
        calls
            .iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn digits_are_grouped_by_threes_with_the_languages_separator() {
        assert_eq!(grouped(0, ','), "0");
        assert_eq!(grouped(999, ','), "999");
        assert_eq!(grouped(1000, ','), "1,000");
        assert_eq!(grouped(1_234_567, '.'), "1.234.567");
        assert_eq!(separator("en"), ',');
        assert_eq!(separator("ru"), NBSP);
        assert_eq!(separator("de-DE"), '.');
        assert_eq!(separator(""), ',');
    }

    #[test]
    fn the_row_shows_online_then_total_and_needs_the_total() {
        let both = row(
            Counts {
                members: Some(12_345),
                online: Some(678),
            },
            ',',
        )
        .unwrap();
        let Node::Box(b) = &both else { panic!() };
        assert_eq!(b.children.len(), 2);
        let only = row(
            Counts {
                members: Some(5),
                online: None,
            },
            ',',
        )
        .unwrap();
        let Node::Box(b) = &only else { panic!() };
        assert_eq!(b.children.len(), 1);
        assert!(
            row(
                Counts {
                    members: None,
                    online: Some(3)
                },
                ','
            )
            .is_none()
        );
    }

    #[test]
    fn it_registers_on_the_server_tooltip_only() {
        let mut hooks = ViewHooks::new();
        // SAFETY: stand-in builders, nothing runs the hook.
        unsafe {
            add(
                &mut hooks,
                Words::default(),
                stand_in::BUILDERS,
                FIELD,
                counts(Some(1), None),
                ',',
            )
        };
        assert_eq!(hooks.views(), [View::ServerTooltip]);
    }

    #[test]
    fn a_tooltip_with_voice_gets_the_counts_below_it() {
        let (out, calls) = run(SERVER, counts(Some(1500), Some(40)), ORIGINAL);
        assert_ne!(out, ORIGINAL, "the element was composed");
        let texts = texts(&calls);
        for want in ["1,500", "40", "\u{25CF}", "\u{25CB}"] {
            assert!(texts.iter().any(|t| t == want), "{want} in {texts:?}");
        }
    }

    #[test]
    fn a_tooltip_without_an_element_gets_the_counts_alone() {
        let (out, calls) = run(SERVER, counts(Some(7), None), [0, 0, 0, 0]);
        assert_ne!(out, [0, 0, 0, 0], "the counts took the empty place");
        assert!(texts(&calls).iter().any(|t| t == "7"));
    }

    #[test]
    fn an_unknown_or_unreadable_server_is_left_alone() {
        let (out, calls) = run(SERVER + 1, counts(Some(1), None), ORIGINAL);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
        // Not a snowflake: the field holds something else.
        let (out, calls) = run(42, counts(Some(1), None), ORIGINAL);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
        // The total is not known yet.
        let (out, calls) = run(SERVER, counts(None, Some(3)), ORIGINAL);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
    }
}
