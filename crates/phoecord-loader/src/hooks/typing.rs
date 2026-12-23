//! TypingTweaks' typing line (task 2.3.15), on the view-render wrap of 2.3.10: after
//! `chat::typing::TypingIndicator`'s render, the client's "… is typing" is replaced with the line
//! the plugin builds: each typer's avatar and name in their role colour.
//!
//! Who types is read from the view itself (render's self, [`RenderCall::state`]): a `Vec` of
//! typers at [`TYPERS`] (capacity, pointer, length), each [`TYPER_SIZE`] bytes with the user id at
//! [`TYPER_USER`], and the server as an `Option<u64>` at [`GUILD`]. Read on 0.1.0.2208 from the
//! 2.3.15 probe's dumps of the view while one and then two people typed (private recon note
//! `re-2-3-15-chat-bar-2026-12-05.md`). On 0.1.0.2498 the three leading fields sit 0x230 further
//! (`view_layout`): read from the render's prologue, not live yet. Anything that does not read as that layout leaves the
//! client's line alone, and so does a typer the names model has never seen.
//!
//! Needs the style functions (to hide the client's line) and the text function; the avatars need
//! the image functions and are left out without them.
//!
//! Windows Stable 2.0.101321, read from the render's code (2026-12-11, not live): the render's
//! self keeps the channel at +0x240, the server tag at +0x248 (compared with 2 first, as on 2208),
//! the id at +0x250 and the typers' `Vec` at +0x258 (pointer +0x260, length +0x268), each typer
//! 0x18 bytes (the clone loop steps 0x18) with the user id at +0x10; the output is the same four
//! words at its start. That is 2208's layout moved by 0x230 (`typing_shift`, decoded from the
//! code), so this module's reads hold there. Each reason the hook draws nothing is written once
//! to `loader.log` (`typing line: not drawn, …`).

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Composed, holds_element};
use crate::hooks::frames::{self, has_come, now_ms};
use crate::hooks::kit_draw::KitDraw;
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::context_menu::plausible_user_id;
use crate::ui::kit::{Node, Size, Surface, Tone};
use phoecord_plugins::typing_tweaks::Part;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// The channel the indicator is for, a `u64` (QuickReply's keys, [`shown_channel`]).
pub const CHANNEL: usize = 0x10;
/// `Option<u64>` of the channel's server: the tag (`1` = some) here, the id a word later.
pub const GUILD: usize = 0x18;
/// The typers' `Vec`: capacity, pointer, length.
pub const TYPERS: usize = 0x28;
/// One typer's size in that `Vec`.
pub const TYPER_SIZE: usize = 0x18;
/// Where a typer keeps its user id.
pub const TYPER_USER: usize = 0x10;
/// More than this many typers is not read: not the layout this hook knows.
const MOST: usize = 64;
/// Where the element may sit in what the render leaves in `out`: at its start, as most views,
/// or a few words in, as the member row.
const ELEMENT_AT: [usize; 2] = [0, 0x40];
/// The avatars' side, in px.
const AVATAR: f32 = 12.0;

/// Who types, read from the view at `view`: the server (`None` in a DM) and the typers' ids.
/// `None` when the words there are not that layout.
pub fn typers(memory: &impl Memory, view: usize) -> Option<(Option<u64>, Vec<u64>)> {
    let shift = crate::hooks::view_layout::current().typing_shift;
    let (guild_at, typers_at) = (GUILD + shift, TYPERS + shift);
    let guild = match memory.word(view.checked_add(guild_at)?)? {
        0 => None,
        1 => Some(memory.word(view + guild_at + 8)? as u64).filter(|&g| plausible_user_id(g)),
        _ => return None,
    };
    let ptr = memory.word(view + typers_at + 8)?;
    let len = memory.word(view + typers_at + 16)?;
    let cap = memory.word(view + typers_at)?;
    if len > cap || len > MOST {
        return None;
    }
    let mut ids = Vec::with_capacity(len);
    for i in 0..len {
        let id = memory.word(ptr.checked_add(i * TYPER_SIZE + TYPER_USER)?)? as u64;
        if !plausible_user_id(id) {
            return None;
        }
        ids.push(id);
    }
    Some((guild, ids))
}

/// What the words where the typers should be say, for the log when [`typers`] refuses them: the
/// server tag, the `Vec`'s capacity, pointer and length.
pub fn describe(memory: &impl Memory, view: usize) -> String {
    let shift = crate::hooks::view_layout::current().typing_shift;
    let word = |at: usize| {
        view.checked_add(at + shift)
            .and_then(|at| memory.word(at))
            .map_or("unreadable".to_string(), |w| format!("{w:#x}"))
    };
    format!(
        "shift {shift:#x}: server tag {}, typers cap {} ptr {} len {}",
        word(GUILD),
        word(TYPERS),
        word(TYPERS + 8),
        word(TYPERS + 16)
    )
}

/// The channel the typing indicator was last drawn for: the one Phoenix shows, as the indicator
/// sits under every channel's chat input. `0` until one is drawn.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// The channel Phoenix showed last; `None` before any. It is not cleared when a page without a
/// chat (settings, the friends list) opens.
pub fn shown_channel() -> Option<u64> {
    let id = SHOWN.load(Ordering::Relaxed);
    (id != 0).then_some(id)
}

/// The channel of the indicator at `view`; `None` when it does not look like a channel id.
pub fn channel_of(memory: &impl Memory, view: usize) -> Option<u64> {
    let shift = crate::hooks::view_layout::current().typing_shift;
    let id = memory.word(view.checked_add(CHANNEL + shift)?)? as u64;
    plausible_user_id(id).then_some(id)
}

/// Keeps the channel of each drawn indicator for [`shown_channel`].
pub struct ChannelTracker<M>(pub M);

impl<M: Memory + Send + Sync + 'static> ViewHook for ChannelTracker<M> {
    fn before(&self, call: &RenderCall) {
        if let Some(id) = channel_of(&self.0, call.state) {
            SHOWN.store(id, Ordering::Relaxed);
        }
    }
}

/// Registers the tracker on [`View::Typing`].
pub fn track<M: Memory + Send + Sync + 'static>(hooks: &mut ViewHooks, memory: M) {
    hooks.add(View::Typing, ChannelTracker(memory));
}

/// How long each of the three dots stays lit, in ms (Discord's own dots step about this fast).
pub const STEP_MS: u32 = 300;
/// The dots' side.
const DOT: f32 = 3.0;

/// Which dot is lit at `now`.
pub fn lit_at(now: u32) -> u32 {
    now / STEP_MS % 3
}

/// A dot that is none of the three: no dot lit, as NoTypingAnimation's still dots (P.40).
pub const NONE_LIT: u32 = 3;

/// Whether TypingTweaks and NoTypingAnimation were on at start.
static TWEAKS: AtomicBool = AtomicBool::new(false);
static STILL: AtomicBool = AtomicBool::new(false);

/// Sets which of TypingTweaks and NoTypingAnimation (P.40) the line follows, once at start.
pub fn set_switches(tweaks: bool, still: bool) {
    TWEAKS.store(tweaks, Ordering::Relaxed);
    STILL.store(still, Ordering::Relaxed);
}

/// Whether the typing dots stand still (NoTypingAnimation, P.40): in the chat's line and on the
/// channel rows.
pub fn still() -> bool {
    STILL.load(Ordering::Relaxed)
}

/// The dot lit at `now`: [`lit_at`], or [`NONE_LIT`] while the dots stand still.
pub fn lit_now(now: u32) -> u32 {
    if still() { NONE_LIT } else { lit_at(now) }
}

/// The line as kit nodes, in this order on one row centred across its height: Discord's three
/// dots (`lit` bright), then each typer's avatar (only when `images`) and name, and the plugin's
/// words, all at the 11 px of the client's own small typing text. The dots are ours: the client's own element
/// is one piece (dots and words), so it cannot be kept without its words.
pub fn row(parts: &[Part], images: bool, lit: u32) -> Node {
    let dots = (0..3)
        .map(|i| Node::dot(if i == lit { Tone::Text } else { Tone::Muted }, DOT))
        .collect();
    let mut children = Vec::with_capacity(parts.len() + 1);
    children.push(Node::row(2.0, dots));
    for part in parts {
        match part {
            Part::Person {
                name,
                color,
                avatar,
            } => {
                let tone = color.map_or(Tone::Text, Tone::Rgb);
                let name = Node::text(name.clone(), tone, Size::Caption);
                children.push(match (images, avatar) {
                    (true, Some(url)) => {
                        Node::row(4.0, vec![Node::image(url.clone(), AVATAR, AVATAR), name])
                    }
                    _ => name,
                });
            }
            Part::Text(text) => children.push(Node::text(text.clone(), Tone::Muted, Size::Caption)),
        }
    }
    Node::row(4.0, children).surface(Surface::TypingLine)
}

/// The typing view's entity and when it was last drawn, for the dots' ticker.
static VIEW: AtomicU64 = AtomicU64::new(0);
static DRAWN_AT: AtomicU32 = AtomicU32::new(0);
static LIT: AtomicU32 = AtomicU32::new(0);

/// The ticker's step: renders the line again when the lit dot has moved on and the line is
/// still being drawn.
pub fn tick(app: usize, now: u32) {
    let entity = VIEW.load(Ordering::Acquire);
    let at = DRAWN_AT.load(Ordering::Acquire);
    if still() || entity == 0 || at == 0 || has_come(now, at.wrapping_add(STEP_MS * 3)) {
        return;
    }
    let lit = lit_at(now);
    if LIT.swap(lit, Ordering::AcqRel) != lit {
        // SAFETY: called by the frame callback, outside a draw, with the client's `&mut App`
        // and the entity of a render.
        unsafe { frames::notify(app, entity) };
    }
}

/// Where the hook says why it drew nothing: each distinct line once, at most [`SAID_MOST`] in all,
/// so a frame loop does not fill `loader.log`.
pub struct Said {
    say: Box<dyn Fn(&str) + Send + Sync>,
    seen: Mutex<HashSet<String>>,
}

/// The most lines [`Said`] writes.
const SAID_MOST: usize = 24;

impl Said {
    pub fn new(say: impl Fn(&str) + Send + Sync + 'static) -> Said {
        Said {
            say: Box::new(say),
            seen: Mutex::default(),
        }
    }

    /// Writes `line` unless it was written before or the limit is reached.
    pub fn once(&self, line: String) {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() < SAID_MOST && seen.insert(line.clone()) {
            (self.say)(&format!("typing line: {line}"));
        }
    }
}

/// The typing-line surface.
pub struct TypingHook<M, L> {
    memory: M,
    builders: Builders,
    images: bool,
    line: L,
    said: Said,
}

impl<M, L> TypingHook<M, L>
where
    M: Memory + Send + Sync + 'static,
    L: Fn(Option<u64>, &[u64]) -> Option<Vec<Part>> + Send + Sync + 'static,
{
    /// `images`: the builders carry the image functions.
    ///
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `TypingIndicator`'s render, on the thread that drew
    /// it, with the [`RenderCall`] of that render.
    pub unsafe fn new(memory: M, builders: Builders, images: bool, line: L) -> Self {
        TypingHook {
            memory,
            builders,
            images,
            line,
            said: Said::new(|_| {}),
        }
    }

    /// Where the hook says why it drew nothing (the loader's log).
    #[must_use]
    pub fn saying(mut self, say: impl Fn(&str) + Send + Sync + 'static) -> Self {
        self.said = Said::new(say);
        self
    }
}

impl<M, L> ViewHook for TypingHook<M, L>
where
    M: Memory + Send + Sync + 'static,
    L: Fn(Option<u64>, &[u64]) -> Option<Vec<Part>> + Send + Sync + 'static,
{
    fn after(&self, call: &RenderCall) {
        let Some((guild, ids)) = typers(&self.memory, call.state) else {
            self.said.once(format!(
                "not drawn, the view is not the layout read ({})",
                describe(&self.memory, call.state)
            ));
            return;
        };
        if ids.is_empty() {
            return;
        }
        let Some(parts) = (self.line)(guild, &ids) else {
            self.said.once(format!(
                "not drawn, {} typing in {} and the plugin has no line (a typer its names model has never seen, or the plugin is off): {}",
                ids.len(),
                guild.map_or("a DM".to_string(), |g| format!("server {g}")),
                ids.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")
            ));
            return;
        };
        let Some(out) = ELEMENT_AT
            .iter()
            .filter_map(|at| call.out.checked_add(*at))
            .find(|&at| holds_element(&self.memory, at))
        else {
            self.said.once(format!(
                "not drawn, no element in the render's output at {:#x}",
                call.out
            ));
            return;
        };
        let kit = KitDraw {
            builders: &self.builders,
            // Nothing in the line is clickable.
            key_base: 0,
        };
        // SAFETY: what `new` requires of the builders and of when this runs.
        let Some(drawn) = (unsafe { kit.draw(&row(&parts, self.images, lit_now(now_ms()))) })
        else {
            self.said
                .once("not drawn, the client refused the line's elements".into());
            return;
        };
        let below = [drawn];
        let composed = Composed {
            hide: true,
            below: &below,
            ..Composed::default()
        };
        // SAFETY: as above. A refusal leaves the client's line.
        match unsafe { self.builders.compose(&self.memory, out, &composed) } {
            Ok(true) => {}
            Ok(false) => {
                self.said
                    .once("not drawn, nothing of the line could be composed".into());
                return;
            }
            Err(e) => {
                self.said.once(format!(
                    "not drawn, the client's line could not be replaced ({e:?})"
                ));
                return;
            }
        }
        // Still dots need no ticker.
        if !still()
            && let Some(entity) = frames::entity_of(&self.memory, call.cx)
        {
            VIEW.store(entity, Ordering::Release);
            DRAWN_AT.store(now_ms().max(1), Ordering::Release);
            // SAFETY: the window of the render that is running now, on the UI thread.
            unsafe { crate::hooks::typing_row::ensure_ticker(call.window) };
        }
        self.said.once(format!(
            "drew {} typer(s) in {}",
            ids.len(),
            guild.map_or("a DM".to_string(), |_| "a server".to_string())
        ));
    }
}

/// What the built-in `typing_tweaks` makes of `typers`; with only `no_typing_animation` on
/// (P.40), the client's own line, plain.
pub fn plugin_line(guild: Option<u64>, typers: &[u64]) -> Option<Vec<Part>> {
    let names = phoecord_plugins::names::shared_names();
    if TWEAKS.load(Ordering::Relaxed) {
        phoecord_plugins::typing_tweaks::shared_typing().line(&names, guild, typers)
    } else {
        phoecord_plugins::no_typing_animation::shared_still().line(&names, guild, typers)
    }
}

/// Registers the surface on [`View::Typing`].
///
/// # Safety
/// As [`TypingHook::new`].
pub unsafe fn add<M, L>(hooks: &mut ViewHooks, memory: M, builders: Builders, images: bool, line: L)
where
    M: Memory + Send + Sync + 'static,
    L: Fn(Option<u64>, &[u64]) -> Option<Vec<Part>> + Send + Sync + 'static,
{
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { TypingHook::new(memory, builders, images, line) }
        .saying(|line| crate::log::Logger::from_env().log(line));
    hooks.add(View::Typing, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use std::collections::HashMap;

    const STATE: usize = 0x4000;
    const LIST: usize = 0x9000;
    const G: u64 = 1_324_239_354_154_975_252;
    const ANN: u64 = 168_290_535_847_493_632;
    const BOB: u64 = 336_081_411_050_045_440;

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

    fn view(guild: Option<u64>, ids: &[u64]) -> Words {
        let mut w = Words::default();
        match guild {
            Some(g) => {
                w.0.insert(STATE + GUILD, 1);
                w.0.insert(STATE + GUILD + 8, g);
            }
            None => {
                w.0.insert(STATE + GUILD, 0);
            }
        }
        w.0.insert(STATE + TYPERS, ids.len() as u64);
        w.0.insert(
            STATE + TYPERS + 8,
            if ids.is_empty() { 8 } else { LIST as u64 },
        );
        w.0.insert(STATE + TYPERS + 16, ids.len() as u64);
        for (i, id) in ids.iter().enumerate() {
            w.0.insert(LIST + i * TYPER_SIZE + TYPER_USER, *id);
        }
        w
    }

    #[test]
    fn the_typers_are_read_from_the_view() {
        assert_eq!(
            typers(&view(Some(G), &[ANN, BOB]), STATE),
            Some((Some(G), vec![ANN, BOB]))
        );
        assert_eq!(typers(&view(None, &[ANN]), STATE), Some((None, vec![ANN])));
        assert_eq!(typers(&view(Some(G), &[]), STATE), Some((Some(G), vec![])));
    }

    #[test]
    fn words_that_are_not_the_layout_are_refused() {
        let mut bad_tag = view(Some(G), &[ANN]);
        bad_tag.0.insert(STATE + GUILD, 7);
        assert_eq!(typers(&bad_tag, STATE), None);
        let mut long = view(Some(G), &[ANN]);
        long.0.insert(STATE + TYPERS + 16, 2);
        assert_eq!(typers(&long, STATE), None, "length over capacity");
        let mut small = view(Some(G), &[ANN]);
        small.0.insert(LIST + TYPER_USER, 42);
        assert_eq!(typers(&small, STATE), None, "not a user id");
        assert_eq!(typers(&Words::default(), STATE), None);
    }

    fn person(name: &str, color: Option<u32>) -> Part {
        Part::Person {
            name: name.into(),
            color,
            avatar: Some("https://cdn.discordapp.com/embed/avatars/1.png".into()),
        }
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

    fn run(
        words: Words,
        line: fn(Option<u64>, &[u64]) -> Option<Vec<Part>>,
    ) -> ([u64; 4], Vec<stand_in::Call>) {
        const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mut words = words;
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe { TypingHook::new(words, stand_in::BUILDERS, false, line) };
        hook.after(&RenderCall {
            view: View::Typing,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        });
        (out, stand_in::take())
    }

    fn two(guild: Option<u64>, ids: &[u64]) -> Option<Vec<Part>> {
        (guild == Some(G) && ids == [ANN, BOB]).then(|| {
            vec![
                person("Annie", Some(0xFF0000)),
                Part::Text(" and ".into()),
                person("Bob", None),
                Part::Text(" are typing…".into()),
            ]
        })
    }

    #[test]
    fn the_clients_line_is_replaced_with_the_plugins() {
        let (out, calls) = run(view(Some(G), &[ANN, BOB]), two);
        assert_ne!(out, [0x11, 0x22, 0x33, 0], "the line was composed");
        assert_eq!(texts(&calls), ["Annie", " and ", "Bob", " are typing…"]);
    }

    fn images(node: &Node) -> usize {
        match node {
            Node::Image { .. } => 1,
            Node::Box(b) => b.children.iter().map(images).sum(),
            _ => 0,
        }
    }

    /// The node's shape: B(row), D(ot), I(mage), T(ext).
    fn shape(node: &Node) -> String {
        match node {
            Node::Image { .. } => "I".into(),
            Node::Text { text, .. } => format!("T({text})"),
            Node::Icon { .. } => "?".into(),
            Node::Box(b) => match b.surface {
                Surface::Dot { .. } => "D".into(),
                _ => format!(
                    "[{}]",
                    b.children.iter().map(shape).collect::<Vec<_>>().join(" ")
                ),
            },
        }
    }

    #[test]
    fn the_line_is_dots_then_avatar_name_and_words_on_one_centred_row() {
        let parts = [
            person("Annie", Some(0xFF0000)),
            Part::Text(" and ".into()),
            person("Bob", None),
            Part::Text(" are typing…".into()),
        ];
        let line = row(&parts, true, 1);
        assert_eq!(
            shape(&line),
            "[[D D D] [I T(Annie)] T( and ) [I T(Bob)] T( are typing…)]"
        );
        let b = line.boxed().unwrap();
        assert_eq!(b.surface, Surface::TypingLine);
        assert_eq!(b.axis, crate::ui::kit::Axis::Row);
        // The surface centres across the row and keeps one fixed line no taller than the client's own.
        let style = crate::hooks::kit_draw::boxed_style(b);
        assert_eq!(style.align, Some(crate::hooks::style::Align::Center));
        assert_eq!(
            style.height,
            Some(crate::hooks::style::Length::Px(crate::ui::kit::TYPING_LINE))
        );
        assert_eq!(
            style.padding, None,
            "no room above: the client's slot is all there is"
        );
        assert_eq!(style.max_height, style.height);
        // The avatar and its name are one centred row; every word is the client's 11 px.
        let person = b.children[1].boxed().unwrap();
        assert_eq!(
            crate::hooks::kit_draw::boxed_style(person).align,
            Some(crate::hooks::style::Align::Center)
        );
        let Node::Text { size, tone, .. } = &person.children[1] else {
            panic!("name");
        };
        assert_eq!((*size, *tone), (Size::Caption, Tone::Rgb(0xFF0000)));
        // Without avatars: dots, then the bare name.
        assert_eq!(shape(&row(&parts[..1], false, 0)), "[[D D D] T(Annie)]");
    }

    #[test]
    fn the_lit_dot_moves_every_step() {
        let lit = |n: Node| {
            let dots = n.boxed().unwrap().children[0].boxed().unwrap().clone();
            dots.children
                .iter()
                .map(|d| match d.boxed().unwrap().surface {
                    Surface::Dot { tone, .. } => tone == Tone::Text,
                    _ => false,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(lit(row(&[], false, 0)), [true, false, false]);
        assert_eq!(lit(row(&[], false, lit_at(STEP_MS))), [false, true, false]);
        assert_eq!(lit_at(STEP_MS * 3), 0);
        // NoTypingAnimation (P.40): still dots light none.
        assert_eq!(lit(row(&[], false, NONE_LIT)), [false, false, false]);
    }

    #[test]
    fn no_line_from_the_plugin_leaves_the_client_alone() {
        let (out, calls) = run(view(Some(G), &[ANN]), two);
        assert_eq!(out, [0x11, 0x22, 0x33, 0]);
        assert!(calls.is_empty());
    }

    #[test]
    fn avatars_are_drawn_only_with_the_image_functions() {
        let parts = [person("Annie", None)];
        let with = row(&parts, true, 0);
        let without = row(&parts, false, 0);
        assert_eq!(without.texts(), ["Annie"]);
        assert_eq!(with.texts(), ["Annie"]);
        assert_eq!(images(&with), 1);
        assert_eq!(images(&without), 0);
    }

    #[test]
    fn the_tracker_keeps_the_channel_drawn_last() {
        let mut w = view(Some(G), &[]);
        w.0.insert(STATE + CHANNEL, 1_324_239_354_708_754_475);
        assert_eq!(channel_of(&w, STATE), Some(1_324_239_354_708_754_475));
        ChannelTracker(w).before(&RenderCall {
            view: View::Typing,
            out: 0,
            state: STATE,
            window: 0,
            cx: 0,
        });
        assert_eq!(shown_channel(), Some(1_324_239_354_708_754_475));
        assert_eq!(channel_of(&Words::default(), STATE), None);
        let mut hooks = ViewHooks::new();
        track(&mut hooks, Words::default());
        assert_eq!(hooks.views(), [View::Typing]);
    }

    fn says(words: Words, line: fn(Option<u64>, &[u64]) -> Option<Vec<Part>>) -> Vec<String> {
        let log = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let mut words = words;
        for (i, w) in out.into_iter().enumerate() {
            words.0.insert(at + i * 8, w);
        }
        stand_in::take();
        let sink = log.clone();
        // SAFETY: the stand-in builders over buffers of this test.
        let hook = unsafe { TypingHook::new(words, stand_in::BUILDERS, false, line) }
            .saying(move |l| sink.lock().unwrap().push(l.to_string()));
        let call = RenderCall {
            view: View::Typing,
            out: at,
            state: STATE,
            window: 0,
            cx: 0,
        };
        // A frame loop: the same reason is written once.
        hook.after(&call);
        hook.after(&call);
        stand_in::take();
        log.lock().unwrap().clone()
    }

    #[test]
    fn the_log_says_why_nothing_is_drawn_once() {
        let unseen = says(view(None, &[ANN]), |_, _| None);
        assert_eq!(unseen.len(), 1, "{unseen:?}");
        assert!(
            unseen[0].starts_with("typing line: not drawn, 1 typing in a DM"),
            "{unseen:?}"
        );
        assert!(unseen[0].contains(&ANN.to_string()));
        let lost = says(Words::default(), two);
        assert_eq!(lost.len(), 1, "{lost:?}");
        assert!(lost[0].contains("not the layout read"), "{lost:?}");
        assert!(lost[0].contains("unreadable"), "{lost:?}");
        let drawn = says(view(Some(G), &[ANN, BOB]), two);
        assert_eq!(drawn.len(), 1, "{drawn:?}");
        assert!(drawn[0].contains("drew 2 typer(s)"), "{drawn:?}");
    }

    #[test]
    fn nobody_typing_says_nothing() {
        assert!(says(view(Some(G), &[]), two).is_empty());
    }

    #[test]
    fn the_log_is_capped() {
        let said = Said::new({
            let n = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = n.clone();
            move |_| {
                seen.fetch_add(1, Ordering::Relaxed);
            }
        });
        for i in 0..100 {
            said.once(format!("reason {i}"));
        }
        assert_eq!(said.seen.lock().unwrap().len(), SAID_MOST);
    }

    #[test]
    fn it_registers_on_the_typing_indicator_only() {
        let mut hooks = ViewHooks::new();
        // SAFETY: stand-in builders, nothing runs the hook.
        unsafe { add(&mut hooks, Words::default(), stand_in::BUILDERS, false, two) };
        assert_eq!(hooks.views(), [View::Typing]);
    }
}
