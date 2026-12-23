//! SpotifyControls' card on the account panel (task 2.3.17; Vencord: SpotifyControls): after
//! `PanelView`'s render, while a Spotify track plays, a card with its cover, title, artists and
//! a progress bar between the two times, as the topmost item of the account panel's stack: in
//! the layout above the user panel stack ([`Builders::above_stack_begin`]), the `div` that holds
//! the activity card, the voice panel and the account panel, so it takes its own room and covers
//! nothing. It is drawn from the stack's wrapper hook ([`crate::hooks::user_stack`], as the call
//! time is), not from `PanelView`'s root: that root is as large as the window with the panel
//! placed at its bottom left, so a wrapper made there put the card at the top of the window, in
//! the height of one line (#780, 2026-12-13). `PanelView`'s render only asks for the next frame.
//!
//! The track comes from the plugin's note (`phoecord_plugins::spotify_controls`), read through
//! [`NowPlaying`]. Title and artists are text elements whose strings the client never frees, so
//! they go through [`intern`] (bounded; a track costs its two strings once). The times are the
//! call timer's fixed pieces, and the bar is two blocks of a computed width: nothing else is
//! made per second. It asks for a frame every second like the timer, so the bar moves while a
//! track plays and the requests stop when it ends.
//!
//! **Two looks** ([`Look`], the setting `look`): Vencord's player, drawn here, and PhoeCord's own
//! smaller card (`compact`).
//!
//! **Layout** (as Vencord's): the cover and the title and artists on top, each line cut to the
//! card's width with an ellipsis so a long title never moves anything, then the buttons row, then
//! the progress bar between the times.
//!
//! **Buttons**: shuffle, previous, play or pause, next and repeat, as clickable blocks in a row
//! under the names ([`BUTTONS`], keys from [`SPOTIFY_KEYS`], routed by the loader to the plugin's
//! `UiEvent::PlayerAction`). Without the click functions the card has no buttons. **Not run on
//! Phoenix** (2.5.1): where the card lands, the cover, the buttons and that the frames keep
//! coming.

use crate::hooks::abi::Memory;
use crate::hooks::account::PANEL_WIDTH;
use crate::hooks::element::{
    Block, Builders, Child, ChildrenLayout, Click, Hover, Placement, intern,
};
use crate::hooks::frames::{Frames, has_come, now_ms};
use crate::hooks::guard::LogFn;
use crate::hooks::style::{Align, Border, Direction, Edges, Hsla, Justify, Length, Style};
use crate::hooks::user_stack::StackTop;
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use crate::ui::spotify_player::{
    CARD_ID, Colours, Look, clock, colours, ellipsize, filled, joined, margins,
};
use phoecord_plugins::spotify_controls::{Links, Modes, Repeat};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

mod compact;

/// The click keys of the player's buttons: past the chat bar's and the avatars'.
pub const SPOTIFY_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (6 << 20);

/// The buttons, left to right: what the plugin is told (`UiEvent::PlayerAction`), the glyph,
/// the element id of the block and the client's bundled icon. Drawn is the action's own icon
/// ([`crate::ui::spotify_icons`]); the client's stands in where that is not served, and the glyph
/// where neither can be built. The toggle's
/// is a pause, and [`PLAY`] while the track is paused.
pub const BUTTONS: [(&str, &str, &str, &str); 5] = [
    (
        "shuffle",
        "🔀",
        "spotify-shuffle",
        "icons/ArrowsLeftRight.svg",
    ),
    (
        "previous",
        "⏮",
        "spotify-previous",
        "icons/DoubleChevronSmallLeft.svg",
    ),
    ("toggle", "⏯", "spotify-toggle", "icons/Pause.svg"),
    (
        "next",
        "⏭",
        "spotify-next",
        "icons/DoubleChevronSmallRight.svg",
    ),
    ("repeat", "🔁", "spotify-repeat", "icons/Refresh.svg"),
];

/// The toggle's icon and the client's nearest while the track is paused.
const PLAY: (&str, &str) = ("play", "icons/Play.svg");

/// The icon of repeat while it repeats the one track.
const REPEAT_ONE: &str = "single";

/// The side of a button, and of its icon: Vencord draws shuffle and repeat a little smaller.
const BUTTON: f32 = 32.0;
fn icon_side(action: &str) -> f32 {
    match action {
        "shuffle" | "repeat" => 22.0,
        _ => 24.0,
    }
}

/// How many places along the bar a click can take the track to. The client says where in the
/// window a click was, not where on the bar, so the bar is this many blocks side by side, each
/// with a key of its own after the buttons'.
const SEEK_STEPS: usize = 60;

/// The key of the cover (less [`SPOTIFY_KEYS`]), after the bar's.
const COVER_KEY: usize = BUTTONS.len() + SEEK_STEPS;
const COVER_ID: &str = "phoecord-spotify-cover";
/// The enlarged cover, which is there while the cover is small too ([`StackTop::build_card`]).
const LARGE_COVER_ID: &str = "phoecord-spotify-cover-large";

/// The keys of the names (less [`SPOTIFY_KEYS`]), after the cover's: each opens its page in
/// Spotify, every artist of its own.
const TITLE_KEY: usize = COVER_KEY + 1;
const ALBUM_KEY: usize = COVER_KEY + 2;
const ARTIST_KEYS: usize = COVER_KEY + 3;

/// What a click on `key` (less [`SPOTIFY_KEYS`]) opens in Spotify: its kind and ID; `None` for the
/// other keys and for a name Spotify has no page of.
pub fn link(key: usize, links: &Links) -> Option<(&'static str, &str)> {
    let (kind, id) = match key {
        TITLE_KEY => ("track", &links.track),
        ALBUM_KEY => ("album", &links.album),
        _ => {
            let artist = links.artists.get(key.checked_sub(ARTIST_KEYS)?)?;
            ("artist", &artist.1)
        }
    };
    Some((kind, id.as_deref()?))
}

/// A piece of a line, with its key where it is a link.
type Part<T> = (T, Option<usize>);

/// The parts `of` a line `width` pixels wide. Cut, the line ends in `…` in the part that is cut.
fn parts(line: &str, of: Vec<Part<&str>>, width: f32, size: f32) -> Vec<Part<String>> {
    let shown = ellipsize(line, width, size);
    if shown == line {
        return of.into_iter().map(|(s, key)| (s.into(), key)).collect();
    }
    let mut left = shown.strip_suffix('…').unwrap_or(&shown);
    let mut out = Vec::new();
    for (text, key) in of {
        match left.strip_prefix(text) {
            Some(rest) if !rest.is_empty() => {
                out.push((text.to_string(), key));
                left = rest;
            }
            _ => {
                out.push((format!("{left}…"), key));
                break;
            }
        }
    }
    out
}

/// The artists' line in its parts: each name and what is between them; whole and no link when the
/// names with IDs are not the ones the line shows.
fn artist_parts<'a>(line: &'a str, links: &'a Links) -> Vec<Part<&'a str>> {
    let names: Vec<&str> = links
        .artists
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    if names.is_empty() || names.join(", ") != line {
        return vec![(line, None)];
    }
    let mut out = Vec::new();
    for (i, (name, id)) in links.artists.iter().enumerate() {
        if i > 0 {
            out.push((", ", None));
        }
        out.push((name.as_str(), id.is_some().then_some(ARTIST_KEYS + i)));
    }
    out
}

/// The cover is as wide as the card and the names are away, until the client is closed.
static ENLARGED: AtomicBool = AtomicBool::new(false);

/// A click on `key` (less [`SPOTIFY_KEYS`]) that is the card's own: on the cover, which it enlarges
/// or makes small again. Whether it was one.
pub fn enlarge(key: usize) -> bool {
    if key != COVER_KEY {
        return false;
    }
    ENLARGED.fetch_xor(true, Ordering::AcqRel);
    true
}

/// What a click on `key` (less [`SPOTIFY_KEYS`]) tells the plugin, in a track `length_ms` long:
/// a button's action, or `seek:` and the milliseconds to go to.
pub fn action(key: usize, length_ms: Option<u64>) -> Option<String> {
    if let Some((action, ..)) = BUTTONS.get(key) {
        return Some((*action).to_string());
    }
    let step = key - BUTTONS.len();
    if step >= SEEK_STEPS {
        return None;
    }
    let to = length_ms?.saturating_mul(step as u64) / SEEK_STEPS as u64;
    Some(format!("seek:{to}"))
}

/// The element IDs (element rules, docs/element-rules.md): the card, the track's name, its
/// artists, the row of buttons (each has its own, [`BUTTONS`]), the row with the times, and the
/// progress bar with what is played of it. A theme's rule wins over the looks written here; the
/// names are left off where the client's click functions are not located.
const TITLE_ID: &str = "phoecord-spotify-title";
const ARTIST_ID: &str = "phoecord-spotify-artist";
const ALBUM_ID: &str = "phoecord-spotify-album";
const BUTTONS_ID: &str = "phoecord-spotify-buttons";
const TIMES_ID: &str = "phoecord-spotify-times";
const TRACK_ID: &str = "phoecord-spotify-track";
const PROGRESS_ID: &str = "phoecord-spotify-progress";

/// `id` where the rules engine reads it: of the loader's strings it takes only the interned ones
/// for a name (`element::interned_at`). As it is where no more strings are kept.
fn themed(id: &'static str) -> &'static str {
    intern(id).unwrap_or(id)
}

/// What is playing, as the card draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playing {
    /// Which card is drawn.
    pub look: Look,
    pub title: String,
    pub artists: String,
    pub album: Option<String>,
    pub cover: Option<String>,
    pub links: Links,
    pub paused: bool,
    pub modes: Modes,
    /// How far into the track, and how long it is, in whole seconds.
    pub position: u64,
    pub length: u64,
    /// The milliseconds into the current second, for the next frame's timing.
    pub subsec_ms: u32,
}

/// The track playing now; `None` when none is.
pub trait NowPlaying: Send + Sync + 'static {
    fn playing(&self) -> Option<Playing>;
}

impl<F: Fn() -> Option<Playing> + Send + Sync + 'static> NowPlaying for F {
    fn playing(&self) -> Option<Playing> {
        self()
    }
}

/// The surface.
pub struct SpotifyPlayerHook<M, N> {
    memory: M,
    builders: Builders,
    frames: Option<Frames>,
    now: N,
    log: LogFn,
    off: AtomicBool,
    unasked: AtomicBool,
    /// When the next frame is due ([`now_ms`]); 0 when none is pending.
    due: AtomicU32,
    /// The client image's base, to tell the wrapped element's vtable as an RVA in the log.
    base: usize,
    /// The card went into the stack during the render that is running: the milliseconds into the
    /// track's current second at that time, plus one; 0 when it did not.
    drawn: AtomicU32,
    /// The height of the card (`f32` bits) in the stack `begin` was last given; 0 without one.
    taken: AtomicU32,
    /// The panel's width (`f32` bits) when the card was last built.
    panel: AtomicU32,
    told: AtomicBool,
    layout: std::sync::OnceLock<Option<ChildrenLayout>>,
    slot_told: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static, N: NowPlaying> SpotifyPlayerHook<M, N> {
    /// # Safety
    /// `builders` (with text, styling and layout) and `frames` must be the client's own
    /// functions, and the hook registered only on `PanelView`'s render in that client.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        frames: Option<Frames>,
        now: N,
        log: LogFn,
    ) -> SpotifyPlayerHook<M, N> {
        SpotifyPlayerHook {
            memory,
            builders,
            frames,
            now,
            log,
            off: AtomicBool::new(false),
            unasked: AtomicBool::new(false),
            due: AtomicU32::new(0),
            base: 0,
            drawn: AtomicU32::new(0),
            taken: AtomicU32::new(0),
            panel: AtomicU32::new(PANEL_WIDTH.to_bits()),
            told: AtomicBool::new(false),
            layout: std::sync::OnceLock::new(),
            slot_told: AtomicBool::new(false),
        }
    }

    /// The client image's base, for the log's RVAs.
    #[must_use]
    pub fn with_base(mut self, base: usize) -> Self {
        self.base = base;
        self
    }

    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("spotify player: off ({why})"));
        }
    }
}

/// Why no card is built when the string store has no room for a title.
const STRINGS_FULL: &str = "the interned strings are full";

// The measures are Vencord's (`spotifyStyles.css`, and a screenshot of its player at 100 %).
const PADDING: f32 = 12.0;
const COVER: f32 = 43.0;
/// Between the cover and the names.
const COVER_GAP: f32 = 11.0;
const BAR_HEIGHT: f32 = 4.0;
/// The round handle at the end of what is played.
const KNOB: f32 = 16.0;

/// How wide a line of text may be in a panel `panel` pixels wide with a card `margins` pixels
/// narrower: what the card has inside the border and the padding, less the cover beside the names.
fn names_width(panel: f32, margins: f32, has_cover: bool) -> f32 {
    let cover = if has_cover { COVER + COVER_GAP } else { 0.0 };
    (inner_width(panel, margins) - cover).max(0.0)
}

/// What such a card has inside the border and the padding.
fn inner_width(panel: f32, margins: f32) -> f32 {
    (panel - margins - 2.0 - 2.0 * PADDING).max(0.0)
}

/// The side of the enlarged cover in such a card: all of its width. `None` while it is small.
fn enlarged(panel: f32, playing: &Playing) -> Option<f32> {
    large_side(panel).filter(|_| {
        playing.look == Look::Vencord && ENLARGED.load(Ordering::Acquire) && playing.cover.is_some()
    })
}

/// The side a click enlarges the cover to; `None` in a card too narrow for it.
fn large_side(panel: f32) -> Option<f32> {
    Some(inner_width(panel, margins()).floor()).filter(|&side| side > COVER)
}

/// The box of a line of the names, tall enough for the tails of its letters, and how far apart
/// the lines start: the boxes overlap.
const LINE: f32 = 20.0;
const TITLE_STEP: f32 = 19.0;
const SMALL_STEP: f32 = 16.0;
const TITLE_SIZE: f32 = 14.0;
/// The artists, the album and the times.
const SMALL_SIZE: f32 = 12.0;
/// The width of one character of a time.
const DIGIT: f32 = 7.0;

/// The card's rows have fixed heights, so the card's is known and the room in the stack is
/// exactly it: the cover and the names, the bar, the times, the buttons.
const INFO_ROW: f32 = 48.0;
const BAR_ROW: f32 = 14.0;
const TIMES_ROW: f32 = 16.0;
/// Above the bar's row, and above the buttons'.
const BAR_GAP: f32 = 14.0;
const BUTTONS_GAP: f32 = 3.0;
/// The card's height: border, padding and the rows with what is between them.
const CARD_HEIGHT: f32 =
    2.0 + 2.0 * PADDING + INFO_ROW + BAR_GAP + BAR_ROW + TIMES_ROW + BUTTONS_GAP + BUTTON;

/// The height of the first row: the cover and the names, or the cover `enlarged` to that side, as
/// far from the bar as the small one is.
fn info_row(enlarged: Option<f32>) -> f32 {
    enlarged.map_or(INFO_ROW, |side| side + (INFO_ROW - COVER) / 2.0)
}
/// The stack's own gap between its panels, as measured on a screenshot (2026-12-13, owner): the
/// card ended 12 px above the voice panel with a room of the card and 8 more, so the stack puts
/// about 4 between its children itself, and the gap of the voice and account panels is as small.
const STACK_GAP: f32 = 4.0;
/// The room's own height: the card exactly, the stack's gap below it (between the room and the
/// voice panel) is the stack's, so the card is as far from the voice panel as the panels are from
/// each other.
fn room_height(enlarged: Option<f32>) -> f32 {
    CARD_HEIGHT - INFO_ROW + info_row(enlarged)
}
/// The same for the card of this `look`.
fn height_of(look: Look, enlarged: Option<f32>) -> f32 {
    match look {
        Look::Vencord => room_height(enlarged),
        Look::Phoecord => compact::HEIGHT,
    }
}
/// The card sits on the stack's top left edge, as wide as the stack.
const CARD_AT: Placement = Placement {
    top: 0.0,
    right: 0.0,
    from_bottom: false,
    from_left: true,
};

/// The corners of the card and of Discord's panels.
const RADIUS: f32 = 8.0;
/// How far the joint reaches over the panel below: its border and its rounded corners.
const JOINT: f32 = 1.0 + RADIUS;

/// The joint's place, over the card's bottom border (see [`SpotifyPlayerHook::joint`]).
fn joint_at(height: f32) -> Placement {
    Placement {
        top: height - 1.0,
        ..CARD_AT
    }
}

/// `height` is the room's ([`room_height`]): what is outside the card is not drawn. Joined to the
/// panel below, its bottom is square.
fn card_style(colours: &Colours, height: f32) -> Style {
    Style {
        flex: Some(Direction::Column),
        height: Some(Length::Px(height)),
        min_width: Some(Length::Px(0.0)),
        padding: Some(Edges::all(PADDING)),
        background: Some(Hsla::rgb(colours.background, 1.0)),
        border: Some(Border {
            width: 1.0,
            color: Hsla::rgb(colours.border, 1.0),
        }),
        radius: Some(RADIUS),
        clip: true,
        blocks_hits: true,
        ..Style::default()
    }
}

/// [`card_style`] of a card joined to the panel below it.
fn joined_style(colours: &Colours, height: f32) -> Style {
    Style {
        border: Some(Border {
            width: 1.0,
            color: Hsla::rgb(colours.side(), 1.0),
        }),
        corners: Some([RADIUS, RADIUS, 0.0, 0.0]),
        ..card_style(colours, height)
    }
}

fn row_style(gap: f32) -> Style {
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        gap: Some(gap),
        ..Style::default()
    }
}

/// One line of the names: a fixed height and clipped, so it never wraps or widens its column.
fn line_style(size: f32, step: f32, weight: f32, color: u32) -> Style {
    Style {
        flex: Some(Direction::Row),
        height: Some(Length::Px(LINE)),
        shrink: Some(0.0),
        margin: Some(Edges {
            bottom: step - LINE,
            ..Edges::all(0.0)
        }),
        clip: true,
        text_weight: Some(weight),
        text_size: Some(size),
        text_color: Some(Hsla::rgb(color, 1.0)),
        ..Style::default()
    }
}

fn bar_style(width: Length, color: u32) -> Style {
    Style {
        width: Some(width),
        height: Some(Length::Px(BAR_HEIGHT)),
        background: Some(Hsla::rgb(color, 1.0)),
        radius: Some(BAR_HEIGHT / 2.0),
        ..Style::default()
    }
}

impl<M: Memory + Send + Sync + 'static, N: NowPlaying> ViewHook for SpotifyPlayerHook<M, N> {
    /// The card itself is put in by the stack's wrapper, inside this render; this only asks for
    /// the next second's frame when it was.
    fn after(&self, call: &RenderCall) {
        let drawn = self.drawn.swap(0, Ordering::AcqRel);
        if drawn != 0 && !self.off.load(Ordering::Acquire) {
            self.ask_for_next_second(call, drawn - 1);
        }
    }
}

/// The same hook shared with the stack's wrapper ([`crate::hooks::user_stack::set_top`]) and
/// `PanelView`'s render.
impl<M: Memory + Send + Sync + 'static, N: NowPlaying> ViewHook
    for std::sync::Arc<SpotifyPlayerHook<M, N>>
{
    fn after(&self, call: &RenderCall) {
        (**self).after(call);
    }
}

impl<M: Memory + Send + Sync + 'static, N: NowPlaying> StackTop for SpotifyPlayerHook<M, N> {
    unsafe fn begin(&self, stack: usize) {
        self.taken.store(0, Ordering::Release);
        if self.off.load(Ordering::Acquire) {
            return;
        }
        let Some(playing) = self.now.playing() else {
            return;
        };
        // Checked before anything is built.
        if stack == 0 || !stack.is_multiple_of(8) || self.memory.word(stack).is_none() {
            self.turn_off("the panel stack is not a div");
            return;
        }
        // SAFETY: `new`'s contract: the functions are the client's own, and this runs from the
        // wrapper of the user panel render, before its last call, on the UI thread, with `stack`
        // that render's live `Div`. Each element built here is used once.
        let placed = unsafe { self.place(stack, &playing) };
        match placed {
            Ok(height) => {
                self.taken.store(height.to_bits(), Ordering::Release);
                self.drawn.store(playing.subsec_ms + 1, Ordering::Release);
            }
            // No room for a new title: no card for this track, the next may have been kept.
            Err(why) if why == STRINGS_FULL => {}
            Err(why) => self.turn_off(&why),
        }
    }

    fn room(&self) -> f32 {
        // What `begin` will add: the room, when a track plays and the card is not off.
        if self.off.load(Ordering::Acquire) {
            return 0.0;
        }
        let panel = f32::from_bits(self.panel.load(Ordering::Acquire));
        self.now.playing().map_or(0.0, |playing| {
            height_of(playing.look, enlarged(panel, &playing)) + STACK_GAP
        })
    }

    fn taken(&self) -> f32 {
        let height = f32::from_bits(self.taken.load(Ordering::Acquire));
        if height > 0.0 {
            height + STACK_GAP
        } else {
            0.0
        }
    }

    unsafe fn end(&self, slot: usize) {
        if self.slot_told.swap(true, Ordering::AcqRel) || self.drawn.load(Ordering::Acquire) == 0 {
            return;
        }
        let words: Vec<String> = (0..6)
            .map(|i| match self.memory.word(slot + 8 * i) {
                Some(w) if w >= self.base && w - self.base < 0x4000_0000 => {
                    format!("{w:#x} (rva {:#x})", w - self.base)
                }
                Some(w) => format!("{w:#x}"),
                None => "unreadable".into(),
            })
            .collect();
        (self.log)(&format!(
            "spotify player: the stack wrapper returned [{}]",
            words.join(", ")
        ));
    }
}

impl<M: Memory + Send + Sync + 'static, N: NowPlaying> SpotifyPlayerHook<M, N> {
    /// Puts the room for the card first in the stack's children, and the card over it, pinned
    /// to the stack's top left edge: the room is in the flow, so the stack grows by it, and the
    /// card, pinned after the client's children, is painted over whatever background they have
    /// (as the call time is). Returns the card's height.
    ///
    /// # Safety
    /// As [`StackTop::begin`].
    unsafe fn place(&self, stack: usize, playing: &Playing) -> Result<f32, String> {
        let b = &self.builders;
        // SAFETY: the caller's contract.
        let panel = unsafe { b.width_of(&self.memory, stack) }.unwrap_or(PANEL_WIDTH);
        self.panel.store(panel.to_bits(), Ordering::Release);
        let large = enlarged(panel, playing);
        // SAFETY: the caller's contract.
        let (card, room) = unsafe {
            match playing.look {
                Look::Vencord => self.build_card(playing, panel, large)?,
                Look::Phoecord => self.build_compact(playing, panel)?,
            }
        };
        // How the client keeps children, found from its own push, once.
        let layout = self.layout.get_or_init(|| {
            // SAFETY: as above; the probe's `Div` is of this render's frame.
            let found = unsafe { b.probe_children(&self.memory) };
            match &found {
                Ok(layout) => (self.log)(&format!("spotify player: children layout {layout:?}")),
                Err(why) => {
                    (self.log)(&format!("spotify player: children layout not found: {why}"))
                }
            }
            found.ok()
        });
        let Some(layout) = layout else {
            return Err("the layout of a div's children was not found".into());
        };
        // SAFETY: as above.
        match unsafe { b.push_first(&self.memory, layout, stack, room) } {
            Ok(true) => {}
            Ok(false) => {
                // SAFETY: as above.
                let style = unsafe { b.describe_div(&self.memory, stack) }.unwrap_or_default();
                let seen = b.explain_children(&self.memory, stack, Some(layout), self.base);
                return Err(format!(
                    "the stack's children are not as expected: {seen}; stack style: {style}"
                ));
            }
            Err(e) => return Err(format!("no room made at the top of the stack: {e:?}")),
        }
        // SAFETY: as above.
        match unsafe { b.pin_into_wide(stack, &[card], CARD_AT) } {
            Ok(true) => {}
            Ok(false) => return Err("the card cannot be pinned onto the stack".into()),
            Err(e) => return Err(format!("the card was not pinned onto the stack: {e:?}")),
        }
        if playing.look == Look::Vencord && joined() {
            // SAFETY: as above.
            let pinned = unsafe {
                let joint = self.joint(&colours(Look::Vencord))?;
                b.pin_into_wide(stack, &[joint], joint_at(room_height(large)))
            };
            if !matches!(pinned, Ok(true)) {
                return Err("the card was not joined to the panel below".into());
            }
        }
        if !self.told.swap(true, Ordering::AcqRel) {
            // SAFETY: as above.
            let style = unsafe { b.describe_div(&self.memory, stack) }.unwrap_or_default();
            (self.log)(&format!(
                "spotify player: room made first in the panel stack and the card pinned on it; stack style: {style}"
            ));
        }
        Ok(height_of(playing.look, large))
    }

    /// What makes the card and the panel below one box: a line across, and under it a strip of the
    /// card's colour over the panel's upper border and round corners. It takes no hits, so the
    /// panel's own reach it.
    ///
    /// # Safety
    /// As [`StackTop::begin`].
    unsafe fn joint(&self, colours: &Colours) -> Result<Child, String> {
        let block = |style: Style, children: &[Child]| {
            // SAFETY: the caller's contract.
            match unsafe {
                self.builders.block(&Block {
                    style,
                    children,
                    ..Block::default()
                })
            } {
                Ok(built) if built.styled => Ok(built.element),
                Ok(_) => Err("the style layout is not in this client".to_string()),
                Err(e) => Err(format!("nothing added: {e:?}")),
            }
        };
        let filled = |height: f32, color: u32| Style {
            height: Some(Length::Px(height)),
            shrink: Some(0.0),
            background: Some(Hsla::rgb(color, 1.0)),
            ..Style::default()
        };
        let line = block(filled(1.0, colours.border), &[])?;
        let strip = block(filled(JOINT, colours.background), &[])?;
        block(
            Style {
                flex: Some(Direction::Column),
                padding: Some(Edges::xy(1.0, 0.0)),
                ..filled(1.0 + JOINT, colours.side())
            },
            &[line, strip],
        )
    }

    /// The card for `playing` in a panel `panel` pixels wide, its cover `large` or small, and the
    /// empty room that holds its place in the stack, both built (not yet put anywhere) as elements.
    ///
    /// # Safety
    /// As [`StackTop::begin`].
    unsafe fn build_card(
        &self,
        playing: &Playing,
        panel: f32,
        large: Option<f32>,
    ) -> Result<(Child, Child), String> {
        let b = &self.builders;
        let colours = colours(Look::Vencord);
        let named = |id: Option<&'static str>, style: Style, children: &[Child]| {
            // SAFETY: the caller's contract.
            match unsafe {
                b.block(&Block {
                    style,
                    children,
                    id: id.map(themed),
                    ..Block::default()
                })
            } {
                Ok(built) if built.styled => Ok(built.element),
                Ok(_) => Err("the style layout is not in this client".into()),
                Err(e) => Err(format!("nothing added: {e:?}")),
            }
        };
        let block = |style: Style, children: &[Child]| named(None, style, children);
        let text = |s: &str| intern(s).map(Child::Text);

        let has_cover = playing.cover.is_some();
        let names_width = names_width(panel, margins(), has_cover);
        let mut lines = Vec::new();
        let links = &playing.links;
        for (id, line, size, step, weight) in [
            (
                TITLE_ID,
                Some(&playing.title),
                TITLE_SIZE,
                TITLE_STEP,
                600.0,
            ),
            (
                ARTIST_ID,
                Some(&playing.artists),
                SMALL_SIZE,
                SMALL_STEP,
                400.0,
            ),
            (
                ALBUM_ID,
                playing.album.as_ref(),
                SMALL_SIZE,
                SMALL_STEP,
                400.0,
            ),
        ] {
            let Some(line) = line.filter(|line| !line.is_empty()) else {
                continue;
            };
            let of = match id {
                TITLE_ID => vec![(line.as_str(), links.track.is_some().then_some(TITLE_KEY))],
                ALBUM_ID => vec![(line.as_str(), links.album.is_some().then_some(ALBUM_KEY))],
                _ => artist_parts(line, links),
            };
            let mut children = Vec::new();
            for (part, key) in parts(line, of, names_width, size) {
                let t = text(&part).ok_or_else(|| STRINGS_FULL.to_string())?;
                children.push(match key.filter(|_| b.clicks.is_some()) {
                    // SAFETY: the caller's contract.
                    Some(key) => unsafe { self.linked(t, key, size, colours.text) }?,
                    None => t,
                });
            }
            lines.push(named(
                Some(id),
                line_style(size, step, weight, colours.text),
                &children,
            )?);
        }
        let names = block(
            Style {
                flex: Some(Direction::Column),
                justify: Some(Justify::Center),
                height: Some(Length::Px(INFO_ROW)),
                grow: Some(1.0),
                min_width: Some(Length::Px(0.0)),
                ..Style::default()
            },
            &lines,
        )?;

        let mut top = Vec::new();
        let side = large.unwrap_or(COVER);
        let mut pictures = Vec::new();
        if let Some(cover) = &playing.cover {
            // The client makes a picture as large as it is drawn, and stretches the small one for
            // seconds until the large one is made. So the large one is always there, with an
            // element ID of its own, behind the small one.
            if let Some(whole) = large_side(panel)
                // SAFETY: the caller's contract.
                && let Some(image) = unsafe { b.image(cover, whole, whole) }
            {
                pictures.push(named(
                    Some(LARGE_COVER_ID),
                    Style {
                        inset: Some([Some(0.0), None, None, Some(0.0)]),
                        width: Some(Length::Px(whole)),
                        height: Some(Length::Px(whole)),
                        ..Style::default()
                    },
                    &[image],
                )?);
            }
            // SAFETY: the caller's contract.
            if large.is_none()
                && let Some(image) = unsafe { b.image(cover, COVER, COVER) }
            {
                // Until the small one is loaded no corner of the large one shows.
                pictures.push(block(
                    Style {
                        inset: Some([Some(0.0); 4]),
                        background: Some(Hsla::rgb(colours.background, 1.0)),
                        ..Style::default()
                    },
                    &[image],
                )?);
            }
        }
        if !pictures.is_empty() {
            // Rounded a little, as Vencord's.
            // SAFETY: the caller's contract.
            let cover = unsafe {
                b.block(&Block {
                    style: Style {
                        width: Some(Length::Px(side)),
                        height: Some(Length::Px(side)),
                        shrink: Some(0.0),
                        radius: Some(3.0),
                        clip: true,
                        pointer: b.clicks.is_some(),
                        ..Style::default()
                    },
                    click: b.clicks.is_some().then(|| Click {
                        id: themed(COVER_ID),
                        key: SPOTIFY_KEYS + COVER_KEY,
                    }),
                    children: &pictures,
                    ..Block::default()
                })
            }
            .map_err(|e| format!("nothing added: {e:?}"))?;
            top.push(cover.element);
        }
        // The large cover has the row to itself, at its top.
        let top = if large.is_some() {
            block(
                Style {
                    height: Some(Length::Px(info_row(large))),
                    ..Style::default()
                },
                &top,
            )?
        } else {
            top.push(names);
            block(
                Style {
                    height: Some(Length::Px(INFO_ROW)),
                    ..row_style(COVER_GAP)
                },
                &top,
            )?
        };

        let mut rows = vec![top];
        // SAFETY: the caller's contract.
        rows.push(unsafe { self.build_bar(playing, &colours)? });

        let time = |secs: u64| {
            let mut cells = Vec::new();
            for character in clock(secs) {
                cells.push(block(
                    Style {
                        width: Some(Length::Px(DIGIT)),
                        justify: Some(Justify::Center),
                        ..row_style(0.0)
                    },
                    &[Child::Text(character)],
                )?);
            }
            block(
                Style {
                    shrink: Some(0.0),
                    ..row_style(0.0)
                },
                &cells,
            )
        };
        let between = block(
            Style {
                grow: Some(1.0),
                ..Style::default()
            },
            &[],
        )?;
        rows.push(named(
            Some(TIMES_ID),
            Style {
                text_size: Some(SMALL_SIZE),
                text_weight: Some(500.0),
                text_color: Some(Hsla::rgb(colours.quiet, 1.0)),
                height: Some(Length::Px(TIMES_ROW)),
                ..row_style(0.0)
            },
            &[time(playing.position)?, between, time(playing.length)?],
        )?);

        if b.clicks.is_some() {
            let mut buttons = Vec::new();
            for (i, (action, glyph, id, icon)) in BUTTONS.iter().enumerate() {
                let side = icon_side(action);
                let (name, icon) = match *action {
                    "toggle" if playing.paused => PLAY,
                    "repeat" if playing.modes.repeat == Repeat::One => (REPEAT_ONE, *icon),
                    action => (action, *icon),
                };
                let on = match *action {
                    "shuffle" => playing.modes.shuffle,
                    "repeat" => playing.modes.repeat != Repeat::Off,
                    _ => false,
                };
                let own = |color| {
                    let url = crate::ui::spotify_icons::url(name, color)?;
                    // SAFETY: the caller's contract.
                    unsafe { b.own_icon(&url, side) }
                };
                let child = own(colours.icon)
                    // SAFETY: the caller's contract.
                    .or_else(|| unsafe { b.icon(icon, side, colours.icon) })
                    .unwrap_or(Child::Text(glyph));
                // Under the pointer the icon has the text's colour: one more on top of it.
                let bright: Vec<Child> = own(colours.text).into_iter().collect();
                let group = themed(id);
                // What the pointer lights up, over the icon.
                // SAFETY: the caller's contract.
                let lit = unsafe {
                    b.block(&Block {
                        style: Style {
                            inset: Some([Some(0.0); 4]),
                            // On, the button's own tenth of green makes this a fifth.
                            background: Some(if on {
                                Hsla::rgb(colours.on, 1.0 / 9.0)
                            } else {
                                Hsla::rgb(colours.text, 0.1)
                            }),
                            radius: Some(8.0),
                            justify: Some(Justify::Center),
                            ..row_style(0.0)
                        },
                        children: &bright,
                        hover: Hover::Reveal { group, until: 0.0 },
                        ..Block::default()
                    })
                }
                .ok()
                // Without the hover it would be lit for good.
                .filter(|lit| lit.hovers)
                .map(|lit| lit.element);
                let children: Vec<Child> = [child].into_iter().chain(lit).collect();
                // SAFETY: the caller's contract.
                let built = unsafe {
                    b.block(&Block {
                        style: Style {
                            width: Some(Length::Px(BUTTON)),
                            height: Some(Length::Px(BUTTON)),
                            justify: Some(Justify::Center),
                            shrink: Some(0.0),
                            background: on.then(|| Hsla::rgb(colours.on, 0.1)),
                            radius: Some(8.0),
                            pointer: true,
                            text_size: Some(16.0),
                            text_color: Some(Hsla::rgb(colours.text, 1.0)),
                            ..row_style(0.0)
                        },
                        click: Some(Click {
                            id: group,
                            key: SPOTIFY_KEYS + i,
                        }),
                        hover: Hover::Group(group),
                        children: &children,
                        ..Block::default()
                    })
                }
                .map_err(|e| format!("nothing added: {e:?}"))?;
                buttons.push(built.element);
            }
            rows.push(named(
                Some(BUTTONS_ID),
                Style {
                    justify: Some(Justify::Center),
                    height: Some(Length::Px(BUTTON)),
                    margin: Some(Edges {
                        top: BUTTONS_GAP,
                        ..Edges::all(0.0)
                    }),
                    ..row_style(4.0)
                },
                &buttons,
            )?);
        }

        let card = named(
            Some(CARD_ID),
            if joined() {
                joined_style(&colours, room_height(large))
            } else {
                card_style(&colours, room_height(large))
            },
            &rows,
        )?;
        let room = block(
            Style {
                height: Some(Length::Px(room_height(large))),
                shrink: Some(0.0),
                ..Style::default()
            },
            &[],
        )?;
        Ok((card, room))
    }

    /// The name `text`, `size` pixels a letter, which opens its page in Spotify and is underlined
    /// under the pointer, as Vencord's.
    ///
    /// # Safety
    /// As [`StackTop::begin`].
    unsafe fn linked(
        &self,
        text: Child,
        key: usize,
        size: f32,
        color: u32,
    ) -> Result<Child, String> {
        let b = &self.builders;
        let id = intern(&format!("phoecord-spotify-link-{}", key - TITLE_KEY))
            .ok_or_else(|| STRINGS_FULL.to_string())?;
        // Two pixels under the letters' feet, measured on a screenshot (2026-12-23).
        let foot = if size > SMALL_SIZE { 2.0 } else { 5.0 };
        // SAFETY: the caller's contract.
        let line = unsafe {
            b.block(&Block {
                style: Style {
                    inset: Some([None, Some(0.0), Some(foot), Some(0.0)]),
                    height: Some(Length::Px(1.0)),
                    background: Some(Hsla::rgb(color, 1.0)),
                    ..Style::default()
                },
                hover: Hover::Reveal {
                    group: id,
                    until: 0.0,
                },
                ..Block::default()
            })
        }
        .ok()
        // Without the hover it would be there for good.
        .filter(|line| line.hovers)
        .map(|line| line.element);
        let children: Vec<Child> = [text].into_iter().chain(line).collect();
        // SAFETY: the caller's contract.
        unsafe {
            b.block(&Block {
                style: Style {
                    height: Some(Length::Px(LINE)),
                    shrink: Some(0.0),
                    pointer: true,
                    ..Style::default()
                },
                click: Some(Click {
                    id,
                    key: SPOTIFY_KEYS + key,
                }),
                hover: Hover::Group(id),
                children: &children,
                ..Block::default()
            })
        }
        .map(|built| built.element)
        .map_err(|e| format!("nothing added: {e:?}"))
    }

    /// The bar with what is played of it, the handle at its end and, where clicks are found, the
    /// [`SEEK_STEPS`] blocks over it that take the track to their place.
    ///
    /// # Safety
    /// As [`StackTop::begin`].
    unsafe fn build_bar(&self, playing: &Playing, colours: &Colours) -> Result<Child, String> {
        let b = &self.builders;
        let built =
            |id: Option<&'static str>, style: Style, click: Option<Click>, children: &[Child]| {
                // SAFETY: the caller's contract.
                unsafe {
                    b.block(&Block {
                        style,
                        click,
                        children,
                        id: id.map(themed),
                        ..Block::default()
                    })
                }
                .map(|built| built.element)
                .map_err(|e| format!("nothing added: {e:?}"))
            };
        let knob = built(
            None,
            Style {
                inset: Some([
                    Some((BAR_HEIGHT - KNOB) / 2.0),
                    Some(-KNOB / 2.0),
                    None,
                    None,
                ]),
                width: Some(Length::Px(KNOB)),
                height: Some(Length::Px(KNOB)),
                background: Some(Hsla::rgb(0xff_ff_ff, 1.0)),
                border: Some(Border {
                    width: 1.0,
                    color: Hsla::rgb(colours.track, 0.5),
                }),
                radius: Some(KNOB / 2.0),
                ..Style::default()
            },
            None,
            &[],
        )?;
        let fill = built(
            Some(PROGRESS_ID),
            bar_style(
                Length::Fraction(filled(playing.position, playing.length, 1.0)),
                colours.fill,
            ),
            None,
            &[knob],
        )?;
        let track = built(
            Some(TRACK_ID),
            Style {
                grow: Some(1.0),
                min_width: Some(Length::Px(0.0)),
                ..bar_style(Length::Auto, colours.track)
            },
            None,
            &[fill],
        )?;
        let mut parts = vec![track];
        if b.clicks.is_some() {
            let mut steps = Vec::with_capacity(SEEK_STEPS);
            for step in 0..SEEK_STEPS {
                let Some(id) = intern(&format!("phoecord-spotify-seek-{step}")) else {
                    break;
                };
                steps.push(built(
                    None,
                    Style {
                        grow: Some(1.0),
                        height: Some(Length::Px(BAR_ROW)),
                        pointer: true,
                        ..Style::default()
                    },
                    Some(Click {
                        id,
                        key: SPOTIFY_KEYS + BUTTONS.len() + step,
                    }),
                    &[],
                )?);
            }
            // All of them or none: a part of them would take the track to wrong places.
            if steps.len() == SEEK_STEPS {
                parts.push(built(
                    None,
                    Style {
                        inset: Some([Some(0.0); 4]),
                        ..row_style(0.0)
                    },
                    None,
                    &steps,
                )?);
            }
        }
        built(
            None,
            Style {
                height: Some(Length::Px(BAR_ROW)),
                margin: Some(Edges {
                    top: BAR_GAP,
                    ..Edges::all(0.0)
                }),
                ..row_style(0.0)
            },
            None,
            &parts,
        )
    }

    /// Asks for this view to be rendered at the next whole second of the track, unless a request
    /// made earlier has not come due yet (renders for other reasons must not pile requests up).
    fn ask_for_next_second(&self, call: &RenderCall, subsec_ms: u32) {
        let Some(frames) = &self.frames else {
            return;
        };
        let now = now_ms();
        let due = self.due.load(Ordering::Acquire);
        if due != 0 && !has_come(now, due) {
            return;
        }
        let wait = Duration::from_millis(1000 - u64::from(subsec_ms.min(999)));
        // 0 means "none pending", so a deadline that lands on it is moved by a millisecond.
        let deadline = now.wrapping_add(wait.as_millis() as u32).max(1);
        // SAFETY: the window and context of the render that is running now.
        match unsafe { frames.request_in(&self.memory, call.window, call.cx, wait) } {
            Ok(()) => self.due.store(deadline, Ordering::Release),
            Err(e) => {
                if !self.unasked.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!("spotify player: no next frame ({e:?})"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::found::View;
    use crate::hooks::element::{interned_at, stand_in};
    use std::sync::{Arc, Mutex};

    #[test]
    fn a_name_is_cut_to_the_card_the_theme_leaves() {
        // Without a theme's margins, as before they were read.
        assert_eq!(names_width(PANEL_WIDTH, 0.0, false), 333.0);
        assert_eq!(names_width(PANEL_WIDTH, 0.0, true), 279.0);
        assert_eq!(names_width(PANEL_WIDTH, 94.0, true), 185.0);
        assert_eq!(names_width(PANEL_WIDTH, 1000.0, true), 0.0);
        // A wider sidebar has room for more of the name.
        assert_eq!(names_width(406.0, 0.0, true), 326.0);
        let title = "x".repeat(40);
        let wide = ellipsize(&title, names_width(PANEL_WIDTH, 0.0, true), TITLE_SIZE);
        let narrow = ellipsize(&title, names_width(PANEL_WIDTH, 94.0, true), TITLE_SIZE);
        assert!(narrow.ends_with('…') && narrow.chars().count() < wide.chars().count());
    }

    /// Reads the test's own memory: the stand-in `Div`s and elements are real allocations here.
    struct Local;

    impl Memory for Local {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            if addr == 0 {
                return false;
            }
            // SAFETY: the tests only pass addresses of live stand-in `Div`s and arrays.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }

    fn playing() -> Playing {
        Playing {
            look: Look::Vencord,
            title: "A song".into(),
            artists: "Someone".into(),
            album: Some("An album".into()),
            cover: None,
            links: Links::default(),
            paused: false,
            modes: Modes::default(),
            position: 62,
            length: 200,
            subsec_ms: 250,
        }
    }

    fn hook(
        builders: Builders,
        now: Option<Playing>,
    ) -> (
        SpotifyPlayerHook<Local, impl NowPlaying>,
        Arc<Mutex<Vec<String>>>,
    ) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| sink.lock().unwrap().push(line.into()));
        // SAFETY: the builders are the stand-ins; nothing is registered in a client.
        let hook =
            unsafe { SpotifyPlayerHook::new(Local, builders, None, move || now.clone(), log) };
        (hook, lines)
    }

    /// A stand-in `Div` (what the user panel render's last call is given).
    fn stack() -> Box<[u64; 0x90 / 8]> {
        let mut div = Box::new([0u64; 0x90 / 8]);
        let location = [0u64; 4];
        // SAFETY: the stand-in `div` fills the slot and reads the location's line.
        unsafe { (stand_in::STORING.div)(div.as_mut_ptr() as usize, location.as_ptr() as usize) };
        div
    }

    fn texts() -> Vec<String> {
        stand_in::take()
            .into_iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_playing_track_gets_room_first_in_the_stack_and_its_card_pinned_on_it() {
        let mut stack = stack();
        let at = stack.as_mut_ptr() as usize;
        let (h, lines) = hook(stand_in::STORING, Some(playing()));
        stand_in::take();
        // SAFETY: the stand-in builders over a stand-in stack.
        unsafe { h.begin(at) };
        let drawn = texts();
        assert!(drawn.iter().any(|t| t == "A song"), "{drawn:?}");
        assert!(drawn.iter().any(|t| t == "Someone"), "{drawn:?}");
        assert_eq!(drawn.concat(), "A songSomeoneAn album01:0203:20🔀⏮⏯⏭🔁");
        // The room is first among the stack's children, the pinned card and its joint after it.
        let (ptr, len) = (stack[9] as *const [u64; 4], stack[10] as usize);
        assert_eq!(len, 3, "{:?}", lines.lock().unwrap());
        // SAFETY: the stand-in push keeps `len` elements at `ptr`.
        let first = unsafe { ptr.read() };
        assert_ne!(first, [0; 4]);
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].contains("children layout"), "{lines:?}");
        assert!(lines[1].contains("room made first"), "{lines:?}");
        assert!(lines[1].contains("stack style"), "{lines:?}");
    }

    #[test]
    fn phoecords_own_look_is_the_smaller_card_and_takes_its_own_room() {
        let mut stack = stack();
        let own = Playing {
            look: Look::Phoecord,
            ..playing()
        };
        let (h, lines) = hook(stand_in::STORING, Some(own));
        stand_in::take();
        assert_eq!(h.room(), compact::HEIGHT + STACK_GAP);
        // SAFETY: the stand-in builders over a stand-in stack.
        unsafe { h.begin(stack.as_mut_ptr() as usize) };
        // No album, the buttons above the times.
        assert_eq!(texts().concat(), "A songSomeone🔀⏮⏯⏭🔁1:023:20");
        assert_eq!(h.taken(), h.room(), "{:?}", lines.lock().unwrap());
        assert!(compact::HEIGHT < room_height(None));
        // The room and the card: that look is not joined to the panel below.
        assert_eq!(stack[10], 2);
    }

    #[test]
    fn a_joined_card_is_square_at_the_panel_and_its_line_lies_on_its_last_row() {
        let height = room_height(None);
        let card = joined_style(&Colours::DEFAULT, height);
        assert_eq!(card.corners, Some([8.0, 8.0, 0.0, 0.0]));
        assert_eq!(card.height, Some(Length::Px(height)), "no taller");
        assert!((joint_at(height).top + 1.0 - height).abs() < f32::EPSILON);
        // The sides are the panel's; under a light theme there is one border for all.
        assert_ne!(Colours::DEFAULT.side(), Colours::DEFAULT.border);
        let light = Colours {
            border: 0x00dd_dddd,
            ..Colours::DEFAULT
        };
        assert_eq!(light.side(), light.border);
    }

    #[test]
    fn the_render_asks_for_a_frame_only_when_the_card_went_in() {
        let mut stack = stack();
        let (h, _) = hook(stand_in::STORING, Some(playing()));
        let call = RenderCall {
            view: View::AccountPanel,
            out: 0,
            state: 0x10,
            window: 0x20,
            cx: 0x40,
        };
        // No frame functions in the test: nothing to ask, but the mark is read and cleared.
        h.after(&call);
        assert_eq!(h.drawn.load(Ordering::Acquire), 0);
        // SAFETY: as above.
        unsafe {
            h.begin(stack.as_mut_ptr() as usize);
            assert_eq!(h.drawn.load(Ordering::Acquire), 251);
        }
        h.after(&call);
        assert_eq!(h.drawn.load(Ordering::Acquire), 0);
    }

    #[test]
    fn the_buttons_are_drawn_when_clicks_are_there_and_key_to_their_actions() {
        let mut stack = stack();
        let (h, _) = hook(stand_in::STORING, Some(playing()));
        stand_in::take();
        // SAFETY: as above.
        unsafe { h.begin(stack.as_mut_ptr() as usize) };
        let drawn = texts();
        for (_, glyph, _, _) in BUTTONS {
            assert!(drawn.iter().any(|t| t == glyph), "{glyph}: {drawn:?}");
        }
        assert_eq!(
            BUTTONS.map(|b| b.0),
            ["shuffle", "previous", "toggle", "next", "repeat"]
        );
        // No click functions, no buttons; the card itself stays.
        let none = Builders {
            clicks: None,
            ..stand_in::STORING
        };
        let mut stack = self::stack();
        let (h, _) = hook(none, Some(playing()));
        stand_in::take();
        // SAFETY: as above.
        unsafe { h.begin(stack.as_mut_ptr() as usize) };
        let drawn = texts();
        assert!(drawn.iter().any(|t| t == "A song"));
        assert!(!drawn.iter().any(|t| t == "⏯"), "{drawn:?}");
    }

    #[test]
    fn a_click_is_a_button_or_a_place_in_the_track() {
        for (key, (name, ..)) in BUTTONS.iter().enumerate() {
            assert_eq!(action(key, None).as_deref(), Some(*name));
        }
        let first = BUTTONS.len();
        let at = |key| action(key, Some(120_000));
        assert_eq!(at(first).as_deref(), Some("seek:0"));
        assert_eq!(at(first + 30).as_deref(), Some("seek:60000"));
        assert_eq!(at(first + SEEK_STEPS - 1).as_deref(), Some("seek:118000"));
        assert_eq!(at(first + SEEK_STEPS), None);
        assert_eq!(action(first, None), None, "nothing plays any more");
    }

    #[test]
    fn a_click_on_the_cover_makes_it_as_wide_as_the_card_and_small_again() {
        let with = Playing {
            cover: Some("https://i.scdn.co/image/ab67616d".into()),
            ..playing()
        };
        assert_eq!(action(COVER_KEY, Some(120_000)), None, "not the plugin's");
        assert_eq!(enlarged(408.0, &with), None);
        assert!((room_height(None) - CARD_HEIGHT).abs() < f32::EPSILON);
        assert!(!enlarge(COVER_KEY - 1) && enlarge(COVER_KEY));
        // 408 less the border and the padding.
        let large = enlarged(408.0, &with);
        let none = enlarged(408.0, &playing());
        assert!(enlarge(COVER_KEY));
        assert_eq!((large, none), (Some(382.0), None));
        // Small again, it is made at the same size, so that the next click has it ready.
        assert_eq!((large_side(408.0), large_side(60.0)), (large, None));
        assert!((room_height(large) - (CARD_HEIGHT + 382.0 - 45.5)).abs() < 0.01);
        // The card grows with its room: it cut the cover, the bar and the buttons off.
        let card = card_style(&Colours::DEFAULT, room_height(large));
        assert!(matches!(card.height, Some(Length::Px(h)) if h > 382.0 + BUTTON));
        assert_eq!(enlarged(408.0, &with), None);
    }

    #[test]
    fn the_names_open_their_pages() {
        let some = |s: &str| Some(s.to_string());
        let links = Links {
            track: some("T1"),
            album: None,
            artists: vec![("Tyler, The".into(), some("R1")), ("B".into(), None)],
        };
        assert_eq!(link(TITLE_KEY, &links), Some(("track", "T1")));
        assert_eq!(link(ALBUM_KEY, &links), None);
        assert_eq!(link(ARTIST_KEYS, &links), Some(("artist", "R1")));
        for key in [0, COVER_KEY, ARTIST_KEYS + 1, ARTIST_KEYS + 2] {
            assert_eq!(link(key, &links), None, "{key}");
            assert_eq!(action(TITLE_KEY + key, Some(1)), None);
        }
        let line = "Tyler, The, B";
        let of = artist_parts(line, &links);
        assert_eq!(
            of,
            [("Tyler, The", Some(ARTIST_KEYS)), (", ", None), ("B", None)]
        );
        let texts = |width| {
            let cut = parts(line, of.clone(), width, SMALL_SIZE);
            cut.into_iter().map(|(s, _)| s).collect::<Vec<_>>()
        };
        assert_eq!(texts(300.0), ["Tyler, The", ", ", "B"]);
        // However it is cut, it reads as the cut line does.
        for width in 1..80 {
            let width = width as f32;
            assert_eq!(texts(width).concat(), ellipsize(line, width, SMALL_SIZE));
        }
        assert_eq!(artist_parts("Others", &links), [("Others", None)]);
    }

    #[test]
    fn linked_names_are_drawn_like_plain_ones() {
        let with = Playing {
            links: Links {
                track: Some("T1".into()),
                album: Some("A1".into()),
                artists: vec![("Someone".into(), Some("R1".into()))],
            },
            ..playing()
        };
        let mut stack = stack();
        let (h, _) = hook(stand_in::STORING, Some(with));
        stand_in::take();
        // SAFETY: the stand-in builders over a stand-in stack.
        unsafe { h.begin(stack.as_mut_ptr() as usize) };
        assert!(texts().concat().starts_with("A songSomeoneAn album"));
    }

    #[test]
    fn a_track_without_an_album_has_two_lines() {
        let mut stack = stack();
        let single = Playing {
            album: None,
            ..playing()
        };
        let (h, _) = hook(stand_in::STORING, Some(single));
        stand_in::take();
        // SAFETY: as above.
        unsafe { h.begin(stack.as_mut_ptr() as usize) };
        assert!(texts().concat().starts_with("A songSomeone01:02"));
    }

    #[test]
    fn with_nothing_playing_nothing_is_built() {
        let mut stack = stack();
        let (h, lines) = hook(stand_in::STORING, None);
        stand_in::take();
        // SAFETY: as above.
        unsafe { h.begin(stack.as_mut_ptr() as usize) };
        assert_eq!(h.drawn.load(Ordering::Acquire), 0);
        assert!(stand_in::take().is_empty());
        assert!(lines.lock().unwrap().is_empty());
    }

    #[test]
    fn without_the_style_layout_nothing_is_drawn_and_it_says_so_once() {
        let mut stack = stack();
        let plain = Builders {
            layout: false,
            ..stand_in::STORING
        };
        let (h, lines) = hook(plain, Some(playing()));
        // SAFETY: as above.
        unsafe {
            h.begin(stack.as_mut_ptr() as usize);
            h.begin(stack.as_mut_ptr() as usize);
        }
        assert_eq!(lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_stack_that_is_no_div_turns_the_surface_off_before_building() {
        let (h, lines) = hook(stand_in::STORING, Some(playing()));
        stand_in::take();
        // SAFETY: nothing is read at address 0 and 4.
        unsafe {
            h.begin(0);
            h.begin(4);
        }
        assert!(stand_in::take().is_empty());
        assert_eq!(lines.lock().unwrap().len(), 1);
    }

    #[test]
    fn children_that_are_not_as_expected_turn_it_off_with_nothing_pinned() {
        let mut stack = stack();
        stack[8] = 9;
        stack[9] = 0x1000;
        stack[10] = 1_000_000;
        let (h, lines) = hook(stand_in::STORING, Some(playing()));
        stand_in::take();
        // SAFETY: as above.
        unsafe { h.begin(stack.as_mut_ptr() as usize) };
        assert_eq!(h.drawn.load(Ordering::Acquire), 0);
        assert_eq!(lines.lock().unwrap().len(), 2);
        let at = stack.as_ptr() as usize + crate::hooks::element::CHILDREN;
        assert!(
            !stand_in::take()
                .iter()
                .any(|c| matches!(c, stand_in::Call::Push { children, .. } if *children == at)),
            "nothing is pushed onto the stack"
        );
    }

    /// The rules engine passes over a name of the loader's own image that is not interned.
    #[test]
    fn the_cards_element_ids_are_ones_the_rules_engine_reads() {
        for id in [CARD_ID, PROGRESS_ID]
            .into_iter()
            .chain(BUTTONS.map(|b| b.2))
        {
            let kept = themed(id);
            assert_eq!(kept, id);
            assert!(interned_at(kept.as_ptr() as usize, kept.len()), "{id}");
        }
    }

    /// What a theme's rules name: each its own ID, and in the documentation's table.
    #[test]
    fn the_cards_element_ids_are_distinct_and_documented() {
        let docs = include_str!("../../../../docs/element-rules.md");
        let mut ids = vec![
            CARD_ID,
            COVER_ID,
            LARGE_COVER_ID,
            TITLE_ID,
            ARTIST_ID,
            ALBUM_ID,
            BUTTONS_ID,
            TIMES_ID,
            TRACK_ID,
            PROGRESS_ID,
        ];
        ids.extend(BUTTONS.map(|b| b.2));
        for id in &ids {
            assert!(docs.contains(&format!("`#{id}`")), "{id}");
        }
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 10 + BUTTONS.len());
    }

    #[test]
    fn what_the_wrapper_returned_is_logged_once() {
        let mut stack = stack();
        let slot = [0x1000u64, 0x22, 0x1234, 0x5, 0, 0];
        let at = (&raw const slot) as usize;
        let (mut h, lines) = hook(stand_in::STORING, Some(playing()));
        h.base = 0x1000;
        // SAFETY: as above; the slot is readable for six words.
        unsafe {
            h.begin(stack.as_mut_ptr() as usize);
            h.end(at);
            h.end(at);
        }
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[2].contains("0x1234 (rva 0x234)"), "{lines:?}");
    }
}
