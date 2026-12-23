//! The buttons on the chat's own media players (Discord 2.0.x): VoiceDownload's download button
//! on a voice message's player (P.16) and PictureInPicture's button on a video's player (P.83),
//! on the view-render wrap of 2.3.10.
//!
//! **Where.** Media probe v11 (recon `probes/p15-p16-media/`, Development 2.0.100825) found both
//! players as GPUI views: `discord_desktop_chat::voice_messages::player::VoiceMessageView`
//! ([`View::VoiceMessage`]) and
//! `discord_desktop_features_ui::features_ui::discord_video_player::DiscordVideoPlayer`
//! ([`View::VideoPlayer`]). Their renders are found from those type names
//! (`phoecord_sigs::locate::views::VIEW_TYPES`), on any 2.0.x build that keeps them. From
//! 2.0.101652 on the video player is a component, no view (#1154): its own render,
//! `(out, player, window, cx)`, is found through the closures of GPUI's component path
//! (`phoecord_sigs::locate::video_player`) and wrapped the same way. Its `player` is the frame
//! copy the render consumes: the link is looked for **before** the render runs
//! ([`ViewHook::before`]), kept for that call, and the button drawn after it.
//!
//! **Which file.** Neither view's layout is known, so the file's link is looked for among the
//! view's own words and, through pointers, up to two levels down ([`LinkFinder`]): a string on
//! Discord's attachment hosts that is a voice message's `.ogg` ([`Kind::Voice`]) or a video
//! ([`Kind::Video`]). Avatars are found the same way (`hooks::avatar::find_link_in`). Every read
//! goes through [`Memory`], which fails instead of faulting. The path to the first link found is
//! kept per kind and tried first on every later draw, so the search runs again only where that
//! path holds no link; a view whose search found nothing is not searched again for a while.
//!
//! **Drawing.** After the client's render, while the render's `out` holds an element, it becomes
//! a root `div` holding it, with the button pinned at its top right ([`Builders::compose`]); a video's
//! at its top left, as the client's own download button comes up at the right.
//!
//! **A click** runs what the surface was given ([`Action`]): on Windows the loader opens a voice
//! message's link in the browser, which saves the file (as Vencord's plugin does on the desktop),
//! and plays a video in PictureInPicture's window (`crate::video_window`). The client's player is
//! not paused and its position is not read.
//!
//! The video's button takes the **press** instead, where the client's mouse-down listeners are
//! located ([`Press`]): blocking the pointer under it did not keep a click from starting the
//! client's player in the chat (seen on Stable 2.0.101989), so a left press on the button runs
//! the action and goes no further. Elsewhere it takes the click, as the voice button does.
//!
//! **Not run on Phoenix** (2.5.1): the views' renders, the links' places and the buttons' look
//! want a live run on Stable.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::account_profile::{BUBBLE, EMPTY, EVENT_BUTTON, Hovered, LEFT, LISTENER, VTable};
use crate::hooks::element::{
    Accessor, Block, Builders, Child, Click, Composed, ElementError, Hover, Placement,
    holds_element, intern,
};
use crate::hooks::guard::LogFn;
use crate::hooks::style::{Edges, Hsla, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The click keys of the buttons: past the other surfaces' bases.
pub const MEDIA_KEYS: usize = crate::hooks::click::ROUTED_KEYS + (15 << 20);
/// How many links the buttons drawn keep at once; an older one's key then means a newer link.
pub const SLOTS: usize = 512;

/// Where Discord serves attachments.
const HOSTS: &[&str] = &[
    "https://cdn.discordapp.com/attachments/",
    "https://media.discordapp.net/attachments/",
];
/// The shortest and longest link taken.
const LINK_MIN: usize = 48;
const LINK_MAX: usize = 1024;
/// The bytes of the view searched, and of what a pointer of it (then of that) points at.
const ROOT_BYTES: usize = 0x400;
/// The bytes of a video player searched first: the whole component (0x660 on Stable
/// 2.0.101989, which its render closures copy). Where they cannot all be read, [`ROOT_BYTES`].
const PLAYER_BYTES: usize = 0x660;
const NESTED_BYTES: usize = 0x100;
const DEEP_BYTES: usize = 0x80;
/// The most memory reads one search makes.
const READS: usize = 2048;
/// How many views whose search found nothing are remembered (then forgotten all at once).
const MISSES: usize = 1024;
/// How long a view whose search found nothing is not searched again. The video player's render
/// gets its component at a frame slot, the same address for every player: a miss must not stay.
const MISS_FOR: Duration = Duration::from_secs(2);

/// What a button is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// VoiceDownload's button on a voice message's player.
    Voice,
    /// PictureInPicture's button on a video's player.
    Video,
}

impl Kind {
    pub fn view(self) -> View {
        match self {
            Kind::Voice => View::VoiceMessage,
            Kind::Video => View::VideoPlayer,
        }
    }

    /// The button's text.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Voice => "⬇",
            Kind::Video => "⧉",
        }
    }

    /// The plugin whose button it is.
    pub fn plugin(self) -> &'static str {
        match self {
            Kind::Voice => phoecord_plugins::voice_download::PLUGIN_ID,
            Kind::Video => phoecord_plugins::picture_in_picture::PLUGIN_ID,
        }
    }

    fn index(self) -> usize {
        match self {
            Kind::Voice => 0,
            Kind::Video => 1,
        }
    }
}

/// Whether `url` is a file of `kind` on Discord's attachment hosts: a voice message's `.ogg`
/// (Discord names them `voice-message.ogg`), or a video file.
pub fn wanted(kind: Kind, url: &str) -> bool {
    if !(LINK_MIN..=LINK_MAX).contains(&url.len()) || !HOSTS.iter().any(|h| url.starts_with(h)) {
        return false;
    }
    if url
        .chars()
        .any(|c| c.is_control() || matches!(c, ' ' | '"' | '\'' | '<' | '>' | '\\' | '`'))
    {
        return false;
    }
    let path = url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match kind {
        Kind::Voice => path.ends_with(".ogg"),
        Kind::Video => [".mp4", ".webm", ".mov", ".m4v"]
            .iter()
            .any(|ext| path.ends_with(ext)),
    }
}

/// Where a link was found, from the view: the pointers followed (the offset of each in what the
/// one before points at), then the offset of the string's two words, and how to read them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkPath {
    hops: [usize; 2],
    depth: usize,
    at: usize,
    form: Form,
}

/// How a string's two words hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    /// `(pointer, length)`: a `&str`, or a `String`'s last two words.
    PtrLen,
    /// `(length, pointer)`.
    LenPtr,
    /// `(pointer, length)` of an `Arc<str>`: the bytes 16 on.
    ArcPtrLen,
}

const FORMS: [Form; 3] = [Form::PtrLen, Form::LenPtr, Form::ArcPtrLen];

/// Reads through `mem`, counting the reads, and refuses past [`READS`].
struct Budget<'a> {
    mem: &'a dyn Memory,
    left: usize,
}

impl Budget<'_> {
    fn read(&mut self, at: usize, buf: &mut [u8]) -> bool {
        if self.left == 0 {
            return false;
        }
        self.left -= 1;
        self.mem.read(at, buf)
    }

    fn words(&mut self, at: usize, bytes: usize) -> Option<Vec<usize>> {
        let mut buf = vec![0u8; bytes];
        self.read(at, &mut buf).then(|| {
            buf.as_chunks::<8>()
                .0
                .iter()
                .map(|w| u64::from_le_bytes(*w) as usize)
                .collect()
        })
    }

    /// The link of `kind` the two words `(a, b)` hold in `form`, if they hold one.
    fn link(&mut self, kind: Kind, a: usize, b: usize, form: Form) -> Option<String> {
        let (ptr, len) = match form {
            Form::PtrLen => (a, b),
            Form::LenPtr => (b, a),
            Form::ArcPtrLen => (a.checked_add(16)?, b),
        };
        if !(LINK_MIN..=LINK_MAX).contains(&len) || !pointer(ptr) {
            return None;
        }
        let mut head = [0u8; 8];
        if !self.read(ptr, &mut head) || &head != b"https://" {
            return None;
        }
        let mut bytes = vec![0u8; len];
        if !self.read(ptr, &mut bytes) {
            return None;
        }
        String::from_utf8(bytes)
            .ok()
            .filter(|url| wanted(kind, url))
    }
}

/// Whether `word` may point at the heap: aligned, above the first pages, in user space.
fn pointer(word: usize) -> bool {
    (0x1_0000..0x8000_0000_0000).contains(&word)
}

/// Finds the link a view of a kind draws, learning where its views keep it.
#[derive(Default)]
pub struct LinkFinder {
    learned: Mutex<[Option<LinkPath>; 2]>,
    misses: Mutex<HashMap<(Kind, usize), Instant>>,
}

impl LinkFinder {
    pub fn new() -> LinkFinder {
        LinkFinder::default()
    }

    /// The link the view at `view` (a view of `kind`) draws.
    pub fn find(&self, mem: &dyn Memory, kind: Kind, view: usize) -> Option<String> {
        let learned = self.learned.lock().unwrap_or_else(PoisonError::into_inner)[kind.index()];
        if let Some(path) = learned
            && let Some(url) = follow(mem, kind, view, path)
        {
            return Some(url);
        }
        {
            let misses = self.misses.lock().unwrap_or_else(PoisonError::into_inner);
            if misses
                .get(&(kind, view))
                .is_some_and(|at| at.elapsed() < MISS_FOR)
            {
                return None;
            }
        }
        match search(mem, kind, view) {
            Some((url, path)) => {
                self.learned.lock().unwrap_or_else(PoisonError::into_inner)[kind.index()] =
                    Some(path);
                Some(url)
            }
            None => {
                let mut misses = self.misses.lock().unwrap_or_else(PoisonError::into_inner);
                if misses.len() >= MISSES {
                    misses.clear();
                }
                misses.insert((kind, view), Instant::now());
                None
            }
        }
    }

    /// Where the links of `kind` were found, once one was.
    pub fn learned(&self, kind: Kind) -> Option<LinkPath> {
        self.learned.lock().unwrap_or_else(PoisonError::into_inner)[kind.index()]
    }
}

/// The link at `path` from the view at `view`.
fn follow(mem: &dyn Memory, kind: Kind, view: usize, path: LinkPath) -> Option<String> {
    let mut budget = Budget { mem, left: 8 };
    let mut at = view;
    for hop in &path.hops[..path.depth] {
        at = mem.word(at.checked_add(*hop)?)?;
        if !pointer(at) {
            return None;
        }
    }
    let words = budget.words(at.checked_add(path.at)?, 16)?;
    budget.link(kind, words[0], words[1], path.form)
}

/// The first link of `kind` among the view's words, then through its pointers, two levels down.
fn search(mem: &dyn Memory, kind: Kind, view: usize) -> Option<(String, LinkPath)> {
    let mut budget = Budget { mem, left: READS };
    let root = match kind {
        Kind::Video => budget.words(view, PLAYER_BYTES),
        Kind::Voice => None,
    }
    .or_else(|| budget.words(view, ROOT_BYTES))?;
    let scan = |budget: &mut Budget<'_>, words: &[usize], hops: [usize; 2], depth: usize| {
        for i in 0..words.len().saturating_sub(1) {
            for form in FORMS {
                if let Some(url) = budget.link(kind, words[i], words[i + 1], form) {
                    return Some((
                        url,
                        LinkPath {
                            hops,
                            depth,
                            at: i * 8,
                            form,
                        },
                    ));
                }
            }
        }
        None
    };
    if let Some(found) = scan(&mut budget, &root, [0, 0], 0) {
        return Some(found);
    }
    let mut nested = Vec::new();
    for (i, &word) in root.iter().enumerate() {
        if !pointer(word) || word % 8 != 0 {
            continue;
        }
        let Some(words) = budget.words(word, NESTED_BYTES) else {
            continue;
        };
        if let Some(found) = scan(&mut budget, &words, [i * 8, 0], 1) {
            return Some(found);
        }
        nested.push((i * 8, words));
    }
    for (first, words) in nested {
        for (j, &word) in words.iter().enumerate() {
            if !pointer(word) || word % 8 != 0 {
                continue;
            }
            let Some(deep) = budget.words(word, DEEP_BYTES) else {
                continue;
            };
            if let Some(found) = scan(&mut budget, &deep, [first, j * 8], 2) {
                return Some(found);
            }
        }
        if budget.left == 0 {
            break;
        }
    }
    None
}

/// The links of the buttons drawn, by key: a ring of [`SLOTS`].
#[derive(Default)]
pub struct Links {
    inner: Mutex<LinkRing>,
}

#[derive(Default)]
struct LinkRing {
    list: Vec<(Kind, String)>,
    slots: HashMap<(Kind, String), usize>,
    next: usize,
}

impl Links {
    pub fn new() -> Links {
        Links::default()
    }

    /// The slot of `url`: its old one, or the next of the ring.
    pub fn slot(&self, kind: Kind, url: &str) -> usize {
        let mut ring = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&slot) = ring.slots.get(&(kind, url.to_owned())) {
            return slot;
        }
        let slot = ring.next;
        ring.next = (slot + 1) % SLOTS;
        let entry = (kind, url.to_owned());
        if slot < ring.list.len() {
            let old = std::mem::replace(&mut ring.list[slot], entry.clone());
            ring.slots.remove(&old);
        } else {
            ring.list.push(entry.clone());
        }
        ring.slots.insert(entry, slot);
        slot
    }

    /// What the button of `slot` is for.
    pub fn get(&self, slot: usize) -> Option<(Kind, String)> {
        let ring = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        ring.list.get(slot).cloned()
    }
}

/// What a click does with a link.
pub type Action = Arc<dyn Fn(Kind, &str) + Send + Sync>;

/// The links and what a click does, shared by the surface and the click route.
pub struct MediaClicks {
    links: Links,
    action: Action,
    press: OnceLock<Press>,
}

/// What taking a press needs of the client.
#[derive(Clone, Copy)]
pub struct Press {
    /// `Hitbox::is_hovered`.
    pub hovered: Hovered,
    /// A `Div`'s interactivity.
    pub interactivity: Accessor,
    /// The client's `__rust_alloc`.
    pub alloc: unsafe extern "C-unwind" fn(usize, usize) -> usize,
    /// `Interactivity` offset of the mouse-down listeners.
    pub listeners: usize,
    /// `App` offset of `propagate_event`.
    pub propagate_event: usize,
}

/// The listener's data is only its slot, so the rest is here: one surface per process.
static PRESSED: OnceLock<Arc<MediaClicks>> = OnceLock::new();

/// # Safety
/// The client calls this through [`VTABLE`] only, with its own arguments to a mouse-down
/// listener, on its UI thread.
unsafe extern "C-unwind" fn on_press(
    data: usize,
    event: usize,
    phase: u8,
    hitbox: usize,
    window: usize,
    app: usize,
) {
    // Nothing may unwind into the client's event dispatch.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if let Some(clicks) = PRESSED.get() {
            // SAFETY: forwarded from the client's call.
            unsafe { clicks.pressed(data - 1, event, phase, hitbox, window, app) };
        }
    }));
}

/// A closure of nothing but its slot (the data word, never read through): the client frees
/// nothing.
static VTABLE: VTable = VTable {
    drop_in_place: 0,
    size: 0,
    align: 1,
    call_once: on_press,
    call_mut: on_press,
    call: on_press,
};

impl MediaClicks {
    pub fn new(action: Action) -> Arc<MediaClicks> {
        Arc::new(MediaClicks {
            links: Links::new(),
            action,
            press: OnceLock::new(),
        })
    }

    /// Lets the video's button take presses. Set once, before the first draw.
    ///
    /// # Safety
    /// `press`'s functions and offsets must be the client's own.
    pub unsafe fn take_presses(self: &Arc<Self>, press: Press) {
        if PRESSED.set(self.clone()).is_ok() {
            let _ = self.press.set(press);
        }
    }

    /// Gives the `Div` at `div` the press listener of `slot`; `false`, leaving it as it was, when
    /// it has one already or the client has no memory.
    ///
    /// # Safety
    /// `div` must be a `Div` `div()` has just made, on the client's UI thread.
    unsafe fn listen(press: &Press, div: usize, slot: usize) -> bool {
        // SAFETY: the caller's contract and `take_presses`'. The list is inside the
        // interactivity; an empty one owns nothing, and the buffer is the client's allocation of
        // one listener, which it frees.
        unsafe {
            let list = ((press.interactivity)(div) + press.listeners) as *mut [usize; 3];
            if list.read() != EMPTY {
                return false;
            }
            let buffer = (press.alloc)(LISTENER, 8) as *mut [usize; 2];
            if buffer.is_null() {
                return false;
            }
            buffer.write([slot + 1, (&raw const VTABLE) as usize]);
            list.write([1, buffer as usize, 1]);
        }
        true
    }

    /// A left press on the button of `slot`: stopped from going further, then the action.
    ///
    /// # Safety
    /// The arguments must be a mouse-down listener's.
    unsafe fn pressed(
        &self,
        slot: usize,
        event: usize,
        phase: u8,
        hitbox: usize,
        window: usize,
        app: usize,
    ) {
        let Some(press) = self.press.get() else {
            return;
        };
        if phase != BUBBLE || event == 0 {
            return;
        }
        // SAFETY: `event` is the client's `&MouseDownEvent`; `hovered` gets the listener's own
        // hitbox and window.
        let ours = unsafe {
            (event as *const u8).add(EVENT_BUTTON).read() == LEFT && (press.hovered)(hitbox, window)
        };
        if !ours {
            return;
        }
        // SAFETY: `propagate_event` is a `bool` of the listener's `App`.
        unsafe { ((app + press.propagate_event) as *mut u8).write(0) };
        self.press(slot);
    }

    /// Runs the click of `slot` (a key less [`MEDIA_KEYS`]).
    pub fn press(&self, slot: usize) {
        if let Some((kind, url)) = self.links.get(slot) {
            (self.action)(kind, &url);
        }
    }

    /// Sends the clicks of [`MEDIA_KEYS`] here; `false` when they cannot be routed.
    pub fn route(self: &Arc<Self>) -> bool {
        let clicks = self.clone();
        crate::hooks::click::route(MEDIA_KEYS, move |slot, _app| clicks.press(slot))
    }
}

/// The button on one kind of player.
pub struct MediaButton<M: Memory + Send + Sync + 'static> {
    kind: Kind,
    memory: M,
    builders: Builders,
    finder: Arc<LinkFinder>,
    clicks: Arc<MediaClicks>,
    log: LogFn,
    off: AtomicBool,
    found_once: AtomicBool,
    /// The link found before each render still running, innermost last.
    pending: Mutex<Vec<Option<String>>>,
}

impl<M: Memory + Send + Sync + 'static> MediaButton<M> {
    fn turn_off(&self, why: &str) {
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!(
                "media buttons: {} off ({why})",
                self.kind.plugin()
            ));
        }
    }

    /// # Safety
    /// As [`add`], right after the render wrote `out`.
    unsafe fn draw(&self, out: usize, url: &str) -> Result<bool, ElementError> {
        let slot = self.clicks.links.slot(self.kind, url);
        let Some(id) = intern(&format!("phoecord-media-{slot}")) else {
            return Ok(false);
        };
        let button = Block {
            style: Style {
                padding: Some(Edges {
                    top: 2.0,
                    right: 6.0,
                    bottom: 2.0,
                    left: 6.0,
                }),
                radius: Some(4.0),
                background: Some(Hsla::rgb(0x00_0000, 0.6)),
                text_color: Some(Hsla::rgb(0xff_ffff, 1.0)),
                // Else the click starts the client's player under the button too.
                blocks_hits: true,
                ..Style::default()
            },
            click: Some(Click {
                id,
                key: MEDIA_KEYS + slot,
            }),
            children: &[Child::Text(self.kind.label())],
            hover: Hover::Lift {
                group: id,
                until: 0.8,
            },
            ..Block::default()
        };
        let mut listening = false;
        let mut pressed = None;
        if self.kind == Kind::Video
            && let Some(press) = self.clicks.press.get()
        {
            let mut held = Block {
                id: Some(id),
                click: None,
                ..button
            };
            held.style.pointer = true;
            // SAFETY: forwarded from the caller's contract; the listener is written into the
            // `div` just made.
            let built = unsafe {
                self.builders.block_with(&held, |div| {
                    listening = MediaClicks::listen(press, div, slot);
                })?
            };
            pressed = listening.then_some(built);
        }
        let button = match pressed {
            Some(built) => built,
            None => {
                // SAFETY: forwarded from the caller's contract.
                let built = unsafe { self.builders.block(&button)? };
                if !built.clickable {
                    return Ok(false);
                }
                built
            }
        };
        let pinned = [button.element];
        let composed = Composed {
            pinned: Some((
                &pinned,
                Placement {
                    top: 6.0,
                    right: 6.0,
                    from_bottom: false,
                    // The client puts its own "Download" at a video's top right on hover, over ours.
                    from_left: self.kind == Kind::Video,
                },
            )),
            // The chat's video player is as tall as its frame, in parts of it: in a root without
            // a height it had none, and the frame stayed black under the button.
            fill: self.kind == Kind::Video,
            ..Composed::default()
        };
        // SAFETY: forwarded from the caller's contract; the button is used here only.
        unsafe { self.builders.compose(&self.memory, out, &composed) }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for MediaButton<M> {
    /// Looks for the link while the player is whole: a component's render consumes it.
    fn before(&self, call: &RenderCall) {
        let url = if self.off.load(Ordering::Acquire) {
            None
        } else {
            self.finder.find(&self.memory, self.kind, call.state)
        };
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(url);
    }

    fn after(&self, call: &RenderCall) {
        let url = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .flatten();
        if self.off.load(Ordering::Acquire) || !holds_element(&self.memory, call.out) {
            return;
        }
        let Some(url) = url else {
            return;
        };
        if !self.found_once.swap(true, Ordering::AcqRel) {
            (self.log)(&format!(
                "media buttons: {} found its first link ({:?})",
                self.kind.plugin(),
                self.finder.learned(self.kind)
            ));
        }
        // SAFETY: what `add` requires, right after the render wrote `out`.
        match unsafe { self.draw(call.out, &url) } {
            Ok(_) => {}
            Err(ElementError::NoText) => self.turn_off("no text element"),
            Err(ElementError::Unreadable) => self.turn_off("the player cannot be read"),
            Err(ElementError::NotAnElement) => self.turn_off("the player is not an element"),
        }
    }
}

/// Registers the button of each kind in `kinds` on its player's view.
///
/// # Safety
/// `builders` must be the client's own functions (with the text, style, layout and click
/// functions), and the hooks may run only around the players' renders, on the thread that draws
/// them, with the [`RenderCall`] of that call.
pub unsafe fn add<M: Memory + Clone + Send + Sync + 'static>(
    hooks: &mut ViewHooks,
    kinds: &[Kind],
    memory: M,
    builders: Builders,
    clicks: Arc<MediaClicks>,
    log: LogFn,
) {
    let finder = Arc::new(LinkFinder::new());
    for &kind in kinds {
        hooks.add(
            kind.view(),
            MediaButton {
                kind,
                memory: memory.clone(),
                builders,
                finder: finder.clone(),
                clicks: clicks.clone(),
                log: log.clone(),
                off: AtomicBool::new(false),
                found_once: AtomicBool::new(false),
                pending: Mutex::new(Vec::new()),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VOICE: &str =
        "https://cdn.discordapp.com/attachments/1/2/voice-message.ogg?ex=1&is=2&hm=3";
    const VIDEO: &str = "https://media.discordapp.net/attachments/1/2/clip.MP4?ex=1";

    /// Memory of a few blocks, each at its address.
    #[derive(Default)]
    struct Blocks(Vec<(usize, Vec<u8>)>);

    impl Blocks {
        fn put(&mut self, at: usize, bytes: Vec<u8>) {
            self.0.push((at, bytes));
        }

        fn words(&mut self, at: usize, words: &[usize]) {
            self.put(at, words.iter().flat_map(|w| w.to_le_bytes()).collect());
        }
    }

    impl Memory for Blocks {
        fn read(&self, at: usize, out: &mut [u8]) -> bool {
            self.0.iter().any(|(start, bytes)| {
                let Some(from) = at.checked_sub(*start) else {
                    return false;
                };
                let Some(src) = bytes.get(from..from + out.len()) else {
                    return false;
                };
                out.copy_from_slice(src);
                true
            })
        }
    }

    const VIEW: usize = 0x10_0000;
    const INNER: usize = 0x20_0000;
    const DEEP: usize = 0x30_0000;
    const TEXT: usize = 0x40_0000;

    fn view_words(words: &[(usize, usize)]) -> Vec<usize> {
        let mut all = vec![7usize; ROOT_BYTES / 8];
        for &(i, w) in words {
            all[i] = w;
        }
        all
    }

    #[test]
    fn links_are_attachments_of_their_kind() {
        assert!(wanted(Kind::Voice, VOICE));
        assert!(wanted(Kind::Video, VIDEO));
        assert!(!wanted(Kind::Video, VOICE));
        assert!(!wanted(Kind::Voice, VIDEO));
        assert!(!wanted(
            Kind::Voice,
            "https://example.com/attachments/1/2/voice-message.ogg?long-enough-to-pass"
        ));
        assert!(!wanted(
            Kind::Video,
            "https://cdn.discordapp.com/attachments/1/2/a b.mp4?long-enough"
        ));
    }

    #[test]
    fn a_link_in_the_view_is_found_and_its_place_kept() {
        let mut mem = Blocks::default();
        mem.put(TEXT, VOICE.as_bytes().to_vec());
        // A `String` as (capacity, pointer, length) at word 5.
        mem.words(VIEW, &view_words(&[(5, 99), (6, TEXT), (7, VOICE.len())]));
        let finder = LinkFinder::new();
        assert_eq!(finder.find(&mem, Kind::Voice, VIEW).as_deref(), Some(VOICE));
        let path = finder.learned(Kind::Voice).unwrap();
        assert_eq!((path.depth, path.at, path.form), (0, 6 * 8, Form::PtrLen));
        assert_eq!(finder.learned(Kind::Video), None);
    }

    #[test]
    fn a_link_two_pointers_down_is_found_and_followed_after() {
        let mut mem = Blocks::default();
        // An `Arc<str>`: two counts, then the bytes.
        let mut arc = vec![1u8; 16];
        arc.extend_from_slice(VIDEO.as_bytes());
        mem.put(TEXT, arc);
        mem.words(VIEW, &view_words(&[(3, INNER)]));
        let mut inner = vec![0usize; NESTED_BYTES / 8];
        inner[2] = DEEP;
        mem.words(INNER, &inner);
        let mut deep = vec![0usize; DEEP_BYTES / 8];
        deep[4] = TEXT;
        deep[5] = VIDEO.len();
        mem.words(DEEP, &deep);
        let finder = LinkFinder::new();
        assert_eq!(finder.find(&mem, Kind::Video, VIEW).as_deref(), Some(VIDEO));
        let path = finder.learned(Kind::Video).unwrap();
        assert_eq!(path.hops, [3 * 8, 2 * 8]);
        assert_eq!(
            (path.depth, path.at, path.form),
            (2, 4 * 8, Form::ArcPtrLen)
        );
        assert_eq!(
            follow(&mem, Kind::Video, VIEW, path).as_deref(),
            Some(VIDEO)
        );
    }

    /// 2.0.101652+: the player is a 0x660-byte component, its link past the view's first 0x400.
    #[test]
    fn a_link_late_in_a_video_player_component_is_found() {
        let mut mem = Blocks::default();
        mem.put(TEXT, VIDEO.as_bytes().to_vec());
        let mut player = vec![7usize; PLAYER_BYTES / 8];
        player[0x500 / 8] = TEXT;
        player[0x500 / 8 + 1] = VIDEO.len();
        mem.words(VIEW, &player);
        let finder = LinkFinder::new();
        assert_eq!(finder.find(&mem, Kind::Video, VIEW).as_deref(), Some(VIDEO));
        let path = finder.learned(Kind::Video).unwrap();
        assert_eq!((path.depth, path.at, path.form), (0, 0x500, Form::PtrLen));
    }

    #[test]
    fn a_view_with_no_link_is_not_searched_again() {
        let mut mem = Blocks::default();
        mem.words(VIEW, &view_words(&[]));
        let finder = LinkFinder::new();
        assert_eq!(finder.find(&mem, Kind::Voice, VIEW), None);
        assert!(
            finder
                .misses
                .lock()
                .unwrap()
                .contains_key(&(Kind::Voice, VIEW))
        );
        assert_eq!(finder.find(&mem, Kind::Voice, VIEW), None);
    }

    #[test]
    fn slots_are_kept_per_link_and_reused_in_a_ring() {
        let links = Links::new();
        let a = links.slot(Kind::Voice, VOICE);
        assert_eq!(links.slot(Kind::Voice, VOICE), a);
        let b = links.slot(Kind::Video, VIDEO);
        assert_ne!(a, b);
        assert_eq!(links.get(b), Some((Kind::Video, VIDEO.to_owned())));
        for i in 0..SLOTS {
            links.slot(Kind::Voice, &format!("{VOICE}{i}"));
        }
        assert_ne!(links.get(a), Some((Kind::Voice, VOICE.to_owned())));
        assert!(links.get(SLOTS).is_none());
    }

    #[test]
    fn a_click_runs_the_action_with_its_link() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let clicks = MediaClicks::new(Arc::new(move |kind, url: &str| {
            got.lock().unwrap().push((kind, url.to_owned()));
        }));
        let slot = clicks.links.slot(Kind::Video, VIDEO);
        clicks.press(slot);
        clicks.press(slot + 1);
        assert_eq!(*seen.lock().unwrap(), [(Kind::Video, VIDEO.to_owned())]);
    }

    #[test]
    fn a_left_press_on_the_button_runs_the_action_and_goes_no_further() {
        unsafe extern "C-unwind" fn hovered(hitbox: usize, _: usize) -> bool {
            hitbox == 1
        }
        unsafe extern "C-unwind" fn accessor(div: usize) -> usize {
            div
        }
        unsafe extern "C-unwind" fn alloc(_: usize, _: usize) -> usize {
            0
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let got = seen.clone();
        let clicks = MediaClicks::new(Arc::new(move |_, url: &str| {
            got.lock().unwrap().push(url.to_owned());
        }));
        assert!(
            clicks
                .press
                .set(Press {
                    hovered,
                    interactivity: accessor,
                    alloc,
                    listeners: 0,
                    propagate_event: 3,
                })
                .is_ok()
        );
        let slot = clicks.links.slot(Kind::Video, VIDEO);
        let mut event = [0u8; 32];
        let mut app = [1u8; 8];
        let mut send = |button: u8, phase: u8, hitbox: usize| {
            event[EVENT_BUTTON] = button;
            app = [1; 8];
            let (e, a) = (event.as_ptr() as usize, app.as_mut_ptr() as usize);
            // SAFETY: the event and the app are the test's own buffers.
            unsafe { clicks.pressed(slot, e, phase, hitbox, 0, a) };
            app[3]
        };
        // Another button, the capture phase, the pointer elsewhere: the press goes on.
        assert_eq!(send(LEFT + 1, BUBBLE, 1), 1);
        assert_eq!(send(LEFT, BUBBLE + 1, 1), 1);
        assert_eq!(send(LEFT, BUBBLE, 2), 1);
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(send(LEFT, BUBBLE, 1), 0);
        assert_eq!(*seen.lock().unwrap(), [VIDEO.to_owned()]);
    }

    /// On Stable 2.0.101989 the client lays the player out in one of two ways, and the root it is
    /// put in is the same for both. `size_full` in a `size_full` frame: the root passes the
    /// frame's height on. A size in pixels in a frame without a height: all of nothing is the
    /// content's height, the player's own. A voice message's player has a height of its own.
    #[test]
    fn the_video_player_keeps_the_height_of_its_frame() {
        use crate::hooks::element::{CHILDREN, stand_in};
        for (kind, url, height) in [
            (Kind::Video, VIDEO, (2, 1.0)),
            (Kind::Voice, VOICE, (0xffff_fffe, 0.0)),
        ] {
            let mut out = [0x11u64, 0x22, 0x33, 0];
            let at = (&raw mut out) as usize;
            let mut memory = Blocks::default();
            memory.words(at, &out.map(|w| w as usize));
            let button = MediaButton {
                kind,
                memory,
                builders: stand_in::BUILDERS,
                finder: Arc::new(LinkFinder::new()),
                clicks: MediaClicks::new(Arc::new(|_, _: &str| {})),
                log: Arc::new(|_: &str| {}),
                off: AtomicBool::new(false),
                found_once: AtomicBool::new(false),
                pending: Mutex::new(Vec::new()),
            };
            stand_in::take();
            stand_in::take_looks();
            // SAFETY: the builders are the stand-ins and `out` is four writable words.
            assert_eq!(unsafe { button.draw(at, url) }, Ok(true));
            let holds_player = stand_in::take()
                .into_iter()
                .find_map(|c| match c {
                    stand_in::Call::Push {
                        children,
                        child: [0x11, 0x22, 0x33, 0],
                    } => Some(children - CHILDREN),
                    _ => None,
                })
                .expect("the player is put into the root");
            let root = stand_in::take_looks()
                .into_iter()
                .rfind(|l| l.div == holds_player)
                .expect("the root's look");
            assert_eq!(root.layout.width, (2, 1.0));
            assert_eq!(root.layout.height, height, "{kind:?}");
        }
    }

    #[test]
    fn the_keys_are_their_own() {
        for other in [
            crate::hooks::role_button::ROLE_KEYS,
            crate::hooks::role_dots::DOT_KEYS,
            crate::hooks::spotify_player::SPOTIFY_KEYS,
            crate::hooks::profile::PROFILE_KEYS,
        ] {
            assert_ne!(MEDIA_KEYS, other);
        }
    }
}
