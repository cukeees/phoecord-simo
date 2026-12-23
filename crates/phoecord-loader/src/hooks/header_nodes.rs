//! The author's name in a message's header on Discord 2.0.x, where the header is a tree of the
//! client's UI nodes built while `MessageRow` renders, not a GPUI element the row hook can find
//! a name leaf in ([`super::header_name`]): IrcColors' colour (P.35), UserMessagesPronouns'
//! pronouns (P.10) and the header marks (UserVoiceShow's speaker, MessageLatency's clock).
//!
//! On Stable 2.0.101321 the row's element holds no name when its render returns: the header is
//! made of nodes (`DisplayName` under a `leyline::gpui_backend::Claimed` in the element ID dump of
//! 2026-12-16, next to the role icon and the time) that become elements only when the client lays
//! the row out. The row hook's element walk then found nothing ("a row with pronouns had no name
//! to put them after", live 2026-12-16), and IrcColors coloured nothing.
//!
//! So this is the way (the locators are `phoecord_sigs::locate::header`; third-party code, EUPL-1.2: see LICENSES/):
//!
//! - the name's colour: the name producer takes it as its fourth argument, an `Option<Hsla>` by
//!   pointer ([`NameColor`]); a detour on the producer passes a pointer to IrcColors' colour
//!   instead, for the message the row is rendering;
//! - what goes after the name: each header row adds the name with one `child_node(row, name)`
//!   call (`call rel32`, one per display mode); that call is pointed at a detour which makes it,
//!   then appends PhoeCord's text nodes to the row it returns, with the client's own node
//!   functions, as the member list's marks are ([`super::member_nodes`], live since 2026-12-10).
//!
//! Nothing is wrapped, moved or written into an element: the client builds its nodes and lays
//! them out itself, so nothing here can hand GPUI an element it never prepaints (the
//! `must call prepaint before paint` crash of 2026-12-16, RUNBOOK §2a).
//!
//! Which message: the function that builds a message's header and body (sigs' `body_colors`,
//! `hooks::body_tint`'s target) says which one it builds ([`building`], [`message_at`]), with
//! the author its row's message was read with ([`note_row`], [`read_row`], sigs'
//! `message_author`; Stable 2.0.101321's builder is not handed a `Message`). The row hook
//! ([`super::row_ui`]) still says which one it renders ([`enter`] before the client's render,
//! [`leave`] after), as the reference mod row detour does, on that thread; the innermost frame is used.
//!
//! Live on Stable 2.0.101321 (2026-12-16) IrcColors coloured no name, in DMs too, and logged
//! nothing: the colour was asked of the loader's names model by message id, which knows only the
//! authors of gateway messages (`MESSAGE_CREATE`), as the REST histories are streamed past the
//! loader there (`http_poll: not read in-process`). Every message loaded from a channel's history
//! had no known author, so no colour. The author is now read off the row's message, and the model
//! is only a fallback. A header built with no frame on its thread gets nothing, and is
//! logged once; so are the first colour applied and the first message left without one.

use super::abi::Memory;
use crate::ui::context_menu::plausible_snowflake;
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// The name calls or the producers are hooked: the row hook leaves the header to this module.
static ON: AtomicBool = AtomicBool::new(false);

/// The hooks are in ([`prepare`] succeeded and the set was installed).
pub fn set_on() {
    ON.store(true, Ordering::Release);
}

/// Whether the header is decorated here, not by the row hook's element walk.
pub fn on() -> bool {
    ON.load(Ordering::Acquire)
}

/// The longest text a node holds inline: what is appended is cut to it.
pub const INLINE: usize = 23;

/// Discord's muted text, `0xRRGGBBAA`: the pronouns' colour.
pub const MUTED: u32 = 0x949B_A4FF;

/// The 24 bytes of the client's node text (a `SmolStr` held inline: its length, then the bytes),
/// which owns nothing, so the client's drop of it frees nothing. Text longer than [`INLINE`]
/// bytes is cut at a character boundary.
pub fn inline_text(text: &str) -> [u8; 24] {
    let mut end = text.len().min(INLINE);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut raw = [0u8; 24];
    raw[0] = end as u8;
    raw[1..=end].copy_from_slice(&text.as_bytes()[..end]);
    raw
}

/// One text after the name, in `color` (`0xRRGGBBAA`) or the header's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub color: Option<u32>,
    /// UserMessagesPronouns' pronouns.
    pub pronouns: bool,
}

/// What one message's header gets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decor {
    /// IrcColors' colour for the name, `0xRRGGBB`.
    pub tint: Option<u32>,
    /// The client's own name colour (a role colour) wins where it has one: IrcColors'
    /// `applyColorOnlyToUsersWithoutColor`.
    pub keep_client_color: bool,
    /// What goes after the name, in order.
    pub pieces: Vec<Piece>,
    /// The author the colour is for, for the log.
    pub author: Option<u64>,
}

/// The message a header is built for, as known on this thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Message {
    /// Its id (`0`: not known, which gets nothing).
    pub id: u64,
    /// Its author's user id, read off the row's message ([`read_row`]).
    pub author: Option<u64>,
    /// Its server (`Some(None)`: a DM), read off the row's message.
    pub guild: Option<Option<u64>>,
    /// What was read on the way to the author, for the log; `None`: its row was not read.
    pub trace: Option<Trace>,
}

/// The words [`read_row`] read, for the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    /// The row (`MessageRow::render`'s state).
    pub row: usize,
    /// The row's message `Rc` pointer.
    pub rc: usize,
    /// The `Message` in that allocation.
    pub message: usize,
    /// The author's `Rc<User>` pointer read off the message.
    pub author_rc: usize,
    /// The word read as the user's id (`0`: nothing read).
    pub user_word: u64,
    /// The server's `Option` tag.
    pub guild_tag: u64,
}

impl std::fmt::Display for Trace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "row {:#x} rc {:#x} message {:#x} author rc {:#x} user word {:#x} guild tag {:#x}",
            self.row, self.rc, self.message, self.author_rc, self.user_word, self.guild_tag
        )
    }
}

/// Where messages are read, all offsets: from sigs' `body_colors` (the header builder's
/// argument), `message_row` (the row) and `message_author` (the `Message`).
///
/// The header builder's first argument is not a `Message` (Stable 2.0.101321): only its id sits
/// where a `Message` past an `Rc`'s counts would keep it (`+0x1f8`); at `+0x1e0` it holds the
/// author's name, an `Arc<str>`. The author is read off the row's `Rc<Message>` instead, the path
/// The reference mod serializes a message from, and kept by message id for the builder ([`message_at`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageLayout {
    /// The message id in the header builder's first argument.
    pub build_id: usize,
    /// The row's message `Rc` pointer, in the row.
    pub row_rc: usize,
    /// The `Message` in the `Rc` allocation.
    pub row_value: usize,
    /// In `Message`: its id.
    pub message_id: usize,
    /// In `Message`: an `Option<u64>`, a word tag (`1` for `Some`), then the id.
    pub guild_id: usize,
    /// In `Message`: the author's `Rc<User>` pointer.
    pub author: usize,
    /// The `User` in the author's allocation.
    pub user: usize,
    /// In `User`: its id.
    pub user_id: usize,
}

/// Reads the message of the row at `row` as `layout` says; `None` when the row holds no message
/// whose id is a snowflake. An author or server that does not read as one is left unknown (the
/// words read are in [`Message::trace`]).
pub fn read_row(memory: &impl Memory, row: usize, layout: &MessageLayout) -> Option<Message> {
    let rc = memory
        .word(row.checked_add(layout.row_rc)?)
        .filter(|&rc| rc != 0)?;
    let message = rc.checked_add(layout.row_value)?;
    let id = memory.word(message.checked_add(layout.message_id)?)? as u64;
    if !plausible_snowflake(id) {
        return None;
    }
    let author_rc = memory
        .word(message.checked_add(layout.author)?)
        .unwrap_or(0);
    let user_word = (author_rc != 0)
        .then(|| {
            memory.word(
                author_rc
                    .checked_add(layout.user)?
                    .checked_add(layout.user_id)?,
            )
        })
        .flatten()
        .unwrap_or(0) as u64;
    let author = Some(user_word).filter(|&user| plausible_snowflake(user));
    let guild_at = message.checked_add(layout.guild_id)?;
    let guild_tag = memory.word(guild_at).map_or(u64::MAX, |t| t as u64);
    let guild = match guild_tag {
        0 => Some(None),
        1 => memory
            .word(guild_at.checked_add(8)?)
            .map(|g| g as u64)
            .filter(|&g| plausible_snowflake(g))
            .map(Some),
        _ => None,
    };
    Some(Message {
        id,
        author,
        guild,
        trace: Some(Trace {
            row,
            rc,
            message,
            author_rc,
            user_word,
            guild_tag,
        }),
    })
}

/// Where messages are read; unset where sigs missed a layout.
static LAYOUT: OnceLock<MessageLayout> = OnceLock::new();

/// Lets [`note_row`] and [`message_at`] read messages.
pub fn set_message_layout(layout: MessageLayout) {
    let _ = LAYOUT.set(layout);
}

/// The most rows' messages kept for the header builder.
const KEPT: usize = 4096;

/// The messages rows last rendered, by id.
static ROWS: std::sync::Mutex<Option<std::collections::HashMap<u64, Message>>> =
    std::sync::Mutex::new(None);

fn keep(message: Message) {
    let mut rows = ROWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let rows = rows.get_or_insert_with(std::collections::HashMap::new);
    if rows.len() >= KEPT && !rows.contains_key(&message.id) {
        rows.clear();
    }
    rows.insert(message.id, message);
}

fn kept(id: u64) -> Option<Message> {
    ROWS.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()?
        .get(&id)
        .copied()
}

/// The message of the row at `row` (a `MessageRow::render` about to run), read and kept for
/// the header builder, where the header hooks are in and the layout was found.
pub fn note_row(memory: &impl Memory, row: usize) -> Option<Message> {
    if !on() {
        return None;
    }
    note_with(memory, row, LAYOUT.get()?)
}

fn note_with(memory: &impl Memory, row: usize, layout: &MessageLayout) -> Option<Message> {
    let message = read_row(memory, row, layout)?;
    keep(message);
    Some(message)
}

/// The message the header builder's first argument `arg` builds, read with `memory`, where the
/// header hooks are in and the layout was found: its id, with the author its row was read with
/// ([`note_row`]) when its row rendered before. What [`building`] is given.
pub fn message_at(memory: &impl Memory, arg: usize) -> Option<Message> {
    if !on() {
        return None;
    }
    built_with(memory, arg, LAYOUT.get()?)
}

fn built_with(memory: &impl Memory, arg: usize, layout: &MessageLayout) -> Option<Message> {
    let id = memory.word(arg.checked_add(layout.build_id)?)? as u64;
    if !plausible_snowflake(id) {
        return None;
    }
    Some(kept(id).unwrap_or(Message {
        id,
        ..Message::default()
    }))
}

/// Pieces with the pronouns went after a name in this run (by any frame).
static PRONOUNS_PLACED: AtomicBool = AtomicBool::new(false);

/// Whether the pronouns went after a name in this run: the row hook then draws no line for
/// them under a message.
pub fn pronouns_placed() -> bool {
    PRONOUNS_PLACED.load(Ordering::Relaxed)
}

impl Decor {
    pub fn is_empty(&self) -> bool {
        self.tint.is_none() && self.pieces.is_empty()
    }
}

/// The pieces after the name: the marks (`text`, `0xRRGGBB`) each after a space, then
/// "• pronouns" in the muted colour, as the GPUI header had them.
pub fn pieces<'a>(
    marks: impl IntoIterator<Item = (&'a str, u32)>,
    pronouns: Option<&str>,
) -> Vec<Piece> {
    let mut out: Vec<Piece> = marks
        .into_iter()
        .filter(|(text, _)| !text.trim().is_empty())
        .map(|(text, rgb)| Piece {
            text: format!(" {text}"),
            color: Some(((rgb & 0x00FF_FFFF) << 8) | 0xFF),
            pronouns: false,
        })
        .collect();
    if let Some(p) = pronouns.map(str::trim).filter(|p| !p.is_empty()) {
        out.push(Piece {
            text: format!(" • {p}"),
            color: Some(MUTED),
            pronouns: true,
        });
    }
    out
}

/// `Some(Hsla)` as the name producers take the name's colour: a `u32` tag (`1`), then the
/// colour as four `f32`s.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NameColor {
    pub tag: u32,
    pub hsla: [f32; 4],
}

impl NameColor {
    /// `0xRRGGBB`, opaque.
    pub fn rgb(rgb: u32) -> NameColor {
        let c = super::style::Hsla::rgb(rgb, 1.0);
        NameColor {
            tag: 1,
            hsla: [c.h, c.s, c.l, c.a],
        }
    }
}

/// What a row's render did to its header, once the render returned ([`leave`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Done {
    /// The message.
    pub id: u64,
    /// Pieces went after the name.
    pub appended: bool,
    /// The pronouns were among them.
    pub pronouns: bool,
    /// The name was given IrcColors' colour.
    pub tinted: bool,
    /// A header added the author's name: the message has a header (not one under another of
    /// its author's).
    pub named: bool,
}

/// The most messages [`header_of`] keeps; past it the record starts again.
const HEADERS: usize = 4096;

/// Whether each message built so far had a header ([`Done::named`]), by id: the header may be
/// built outside its row's render ([`building`]), so the row asks here too.
static HEADERS_SEEN: std::sync::Mutex<Option<std::collections::HashMap<u64, bool>>> =
    std::sync::Mutex::new(None);

fn note_header(id: u64, named: bool) {
    if id == 0 {
        return;
    }
    let mut seen = HEADERS_SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let seen = seen.get_or_insert_with(Default::default);
    if seen.len() >= HEADERS && !seen.contains_key(&id) {
        seen.clear();
    }
    seen.insert(id, named);
}

/// Whether message `id` has a header, as its last build said: `Some(true)` when a header added
/// its author's name, `Some(false)` when it was built without one (a message under another of
/// its author's), `None` when no build of it was seen (or the name calls are not hooked).
pub fn header_of(id: u64) -> Option<bool> {
    HEADERS_SEEN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .and_then(|seen| seen.get(&id).copied())
}

/// A header added the author's name, in the innermost frame on this thread (the name calls'
/// detour, whatever it appends).
pub fn note_named() {
    let id = FRAMES.with(|f| {
        f.borrow_mut().last_mut().map(|frame| {
            frame.done.named = true;
            frame.done.id
        })
    });
    if let Some(id) = id {
        note_header(id, true);
    }
}

/// The row rendering, or the message being built, on this thread.
struct Frame {
    done: Done,
    message: Message,
    /// Asked for at the first header call of the render.
    decor: Option<Decor>,
}

thread_local! {
    /// The rows rendering on this thread, innermost last.
    static FRAMES: RefCell<Vec<Frame>> = const { RefCell::new(Vec::new()) };
}

/// The row of message `id` starts rendering on this thread (`0`: a row whose message is not
/// known, which gets nothing).
pub fn enter(id: u64) {
    enter_message(Message {
        id,
        ..Message::default()
    });
}

/// Message `message` starts being built (or rendered) on this thread.
pub fn enter_message(message: Message) {
    FRAMES.with(|f| {
        f.borrow_mut().push(Frame {
            done: Done {
                id: message.id,
                ..Done::default()
            },
            message,
            decor: None,
        })
    });
}

/// The row that [`enter`] started has rendered: what its header got (`None` without one).
pub fn leave() -> Option<Done> {
    FRAMES
        .with(|f| f.borrow_mut().pop())
        .map(|frame| frame.done)
}

/// Ends the frame [`enter_message`] started for a build, handing what its header got to the
/// frame around it when that is the same message's row render (so the row hook still learns it).
fn leave_build() {
    FRAMES.with(|f| {
        let mut frames = f.borrow_mut();
        let Some(done) = frames.pop().map(|frame| frame.done) else {
            return;
        };
        if let Some(outer) = frames.last_mut().filter(|outer| outer.done.id == done.id) {
            outer.done.appended |= done.appended;
            outer.done.pronouns |= done.pronouns;
            outer.done.tinted |= done.tinted;
            outer.done.named |= done.named;
        }
        drop(frames);
        // A build says whether the message has a header, either way: its name calls are made in
        // it or not at all.
        note_header(done.id, done.named);
    });
}

/// Runs `build` (the client's header and body builder, building `message`) inside a frame of
/// its own; the frame ends even if `build` unwinds.
pub fn building<R>(message: Message, build: impl FnOnce() -> R) -> R {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            leave_build();
        }
    }
    enter_message(message);
    let _end = End;
    build()
}

/// The message the innermost row on this thread renders, if known.
pub fn rendering() -> Option<u64> {
    current().map(|message| message.id)
}

/// The message the innermost frame on this thread is for, if its id is known.
pub fn current() -> Option<Message> {
    FRAMES.with(|f| {
        f.borrow()
            .last()
            .map(|frame| frame.message)
            .filter(|message| message.id != 0)
    })
}

/// The innermost frame's decor, asked of `decorate` once per frame; `None` with no frame.
fn with_decor<R>(
    decorate: &dyn Fn(&Message) -> Decor,
    f: impl FnOnce(&mut Done, &mut Decor) -> R,
) -> Option<R> {
    let message = current()?;
    // Asked outside the borrow: the plugins' models take their own locks.
    let fresh = FRAMES.with(|frames| {
        frames
            .borrow()
            .last()
            .is_some_and(|frame| frame.decor.is_none())
    });
    let asked = fresh.then(|| decorate(&message));
    FRAMES.with(|frames| {
        let mut frames = frames.borrow_mut();
        let frame = frames.last_mut()?;
        if let Some(asked) = asked {
            frame.decor = Some(asked);
        }
        let Frame { done, decor, .. } = frame;
        Some(f(done, decor.get_or_insert_with(Decor::default)))
    })
}

/// What [`name_color`] did with one name, for the log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    /// No message frame on this thread.
    NoFrame,
    /// The client's colour kept: `author` (if known) gets none.
    Kept {
        message: u64,
        author: Option<u64>,
        trace: Option<Trace>,
    },
    /// IrcColors' colour given.
    Tinted {
        message: u64,
        author: Option<u64>,
        rgb: u32,
        trace: Option<Trace>,
    },
}

/// The colour the name producer is given in place of `color` for the message of the innermost
/// frame on this thread: IrcColors' colour (into `slot`, which outlives the call) or `color` as
/// it was. `client_colored`: the client gives the name a colour of its own (`color`'s tag set).
pub fn name_color(
    decorate: &dyn Fn(&Message) -> Decor,
    color: *const NameColor,
    client_colored: bool,
    slot: &mut NameColor,
) -> (*const NameColor, Named) {
    let trace = current().and_then(|message| message.trace);
    let named = with_decor(decorate, |done, decor| {
        let tint = decor
            .tint
            .filter(|_| !(decor.keep_client_color && client_colored));
        match tint {
            Some(rgb) => {
                done.tinted = true;
                Named::Tinted {
                    message: done.id,
                    author: decor.author,
                    rgb,
                    trace,
                }
            }
            None => Named::Kept {
                message: done.id,
                author: decor.author,
                trace,
            },
        }
    })
    .unwrap_or(Named::NoFrame);
    match named {
        Named::Tinted { rgb, .. } => {
            *slot = NameColor::rgb(rgb);
            (slot, named)
        }
        _ => (color, named),
    }
}

/// The pieces to append after the name now: the innermost row's, the first time its header adds
/// the name (a second name call in the same render, another header, gets none). Empty with no row
/// rendering.
pub fn take_pieces(decorate: &dyn Fn(&Message) -> Decor) -> Vec<Piece> {
    with_decor(decorate, |done, decor| {
        if done.appended || decor.pieces.is_empty() {
            return Vec::new();
        }
        done.appended = true;
        done.pronouns = decor.pieces.iter().any(|p| p.pronouns);
        if done.pronouns {
            PRONOUNS_PLACED.store(true, Ordering::Relaxed);
        }
        std::mem::take(&mut decor.pieces)
    })
    .unwrap_or_default()
}

/// `child_node(node, child) -> node`.
pub type ChildNodeFn = unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void;
/// `node_new() -> node`.
pub type NodeNewFn = unsafe extern "C" fn() -> *mut c_void;
/// `text_color(node, rgba) -> node`.
pub type TextColorFn = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
/// `push_text(node, &SmolStr) -> node`, moving the 24 bytes in.
pub type PushTextFn = unsafe extern "C" fn(*mut c_void, *const [u8; 24]) -> *mut c_void;

/// The client's node functions the pieces are drawn with.
#[derive(Clone, Copy, Debug)]
pub struct NodeFns {
    pub child_node: ChildNodeFn,
    pub node_new: NodeNewFn,
    pub text_color: TextColorFn,
    pub push_text: PushTextFn,
}

/// Appends `pieces` to `row` as text nodes; returns the row's handle (null when the client gave
/// none back, which ends the appending).
///
/// # Safety
/// `fns` must be the client's node functions (or stand-ins with their contract), `row` a live
/// node handle, and the call on the thread building the header, while it builds it.
pub unsafe fn append(fns: &NodeFns, mut row: *mut c_void, pieces: &[Piece]) -> *mut c_void {
    for piece in pieces {
        let text = inline_text(&piece.text);
        // SAFETY: the caller's contract; each call takes a live handle and returns one, and
        // `push_text` moves 24 bytes of an inline text that owns nothing.
        unsafe {
            let mut node = (fns.node_new)();
            if node.is_null() {
                break;
            }
            if let Some(rgba) = piece.color {
                node = (fns.text_color)(node, rgba);
                if node.is_null() {
                    break;
                }
            }
            node = (fns.push_text)(node, &raw const text);
            if node.is_null() {
                break;
            }
            let next = (fns.child_node)(row, node);
            if next.is_null() {
                return next;
            }
            row = next;
        }
    }
    row
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub use install::{Decorate, Found, prepare};

#[cfg(all(windows, target_arch = "x86_64"))]
mod install {
    use super::{
        ChildNodeFn, Decor, Message, NameColor, Named, NodeFns, append, name_color, take_pieces,
    };
    use crate::hook::{HookError, HookSet};
    use crate::hooks::guard::{Breaker, LogFn};
    use std::ffi::c_void;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

    /// What a message's header gets, from its id.
    pub type Decorate = Box<dyn Fn(&Message) -> Decor + Send + Sync>;

    /// The located functions, as absolute addresses.
    #[derive(Clone, Debug)]
    pub struct Found {
        /// The `call rel32`s of `child_node` adding the name.
        pub sites: Vec<usize>,
        pub child_node: usize,
        /// `node_new`, `text_color`, `push_text`; `None`: no pieces, only the colour.
        pub text: Option<[usize; 3]>,
        /// The name producers taking the colour.
        pub producers: Vec<usize>,
    }

    /// The most name calls and producers hooked.
    const SITES: usize = 3;

    /// The producer up to its colour, then the rest of its registers and the stack words its
    /// callers pass, all forwarded untouched: four registers and ten stack words on Windows x64.
    type ProducerFn = unsafe extern "C" fn(
        usize,
        usize,
        usize,
        *const NameColor,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
        usize,
    ) -> *mut c_void;

    struct State {
        child_node: ChildNodeFn,
        fns: Option<NodeFns>,
        decorate: Decorate,
        log: LogFn,
        breaker: Breaker,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static PRODUCERS: [AtomicUsize; SITES] = [const { AtomicUsize::new(0) }; SITES];
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    const LOG_APPENDED: u32 = 1;
    const LOG_TINTED: u32 = 2;
    const LOG_NO_ROW: u32 = 4;
    const LOG_PRODUCER_NO_FRAME: u32 = 8;
    const LOG_KEPT: u32 = 16;

    fn once(state: &State, bit: u32, line: impl FnOnce() -> String) {
        if LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            (state.log)(&line());
        }
    }

    /// Prepares the producers' detours in `set` (the caller installs the set) and points every
    /// name call at [`name_detour`]: (name calls pointed, producers prepared).
    ///
    /// # Safety
    /// Every address must be from `phoecord_sigs::table::views::header_nodes` on this image: the
    /// `call rel32`s of `child_node`, the client's node functions with the signatures above, and
    /// the name producers whose fourth argument is the name's colour by pointer.
    pub unsafe fn prepare(
        set: &mut HookSet,
        found: &Found,
        decorate: Decorate,
        log: LogFn,
    ) -> Result<(usize, usize), HookError> {
        if found.sites.len() > SITES || found.producers.len() > SITES {
            return Err(HookError::Detour(format!(
                "{} name calls, {} producers: more than the hook has detours for",
                found.sites.len(),
                found.producers.len()
            )));
        }
        // SAFETY: the caller's contract for each address and signature.
        let state = unsafe {
            State {
                child_node: std::mem::transmute::<usize, ChildNodeFn>(found.child_node),
                fns: found.text.map(|[node_new, text_color, push_text]| NodeFns {
                    child_node: std::mem::transmute::<usize, ChildNodeFn>(found.child_node),
                    node_new: std::mem::transmute::<usize, super::NodeNewFn>(node_new),
                    text_color: std::mem::transmute::<usize, super::TextColorFn>(text_color),
                    push_text: std::mem::transmute::<usize, super::PushTextFn>(push_text),
                }),
                decorate,
                log,
                breaker: Breaker::new("header_nodes"),
            }
        };
        if STATE.set(state).is_err() {
            return Err(HookError::Detour("header nodes already prepared".into()));
        }
        // The producers first: a call pointed elsewhere cannot be taken back here.
        let detours: [usize; SITES] = [
            producer_detour::<0> as *const () as usize,
            producer_detour::<1> as *const () as usize,
            producer_detour::<2> as *const () as usize,
        ];
        let mut producers = 0;
        for ((&producer, detour), original) in found.producers.iter().zip(detours).zip(&PRODUCERS) {
            // SAFETY: the caller's contract: a name producer; the detour forwards every argument
            // register and the stack words its callers pass.
            let hook = unsafe { set.add(producer as *const (), detour as *const ()) }?;
            original.store(hook.original() as usize, Ordering::Release);
            producers += 1;
        }
        let mut pointed = 0;
        if found.text.is_some() {
            for &site in &found.sites {
                // SAFETY: a `call rel32` of the two-argument `child_node` (caller's contract);
                // the detour calls `child_node` itself with both arguments.
                let old = unsafe {
                    crate::hooks::context_menu::redirect_call(
                        site,
                        name_detour as *const () as usize,
                    )
                }?;
                if old != found.child_node {
                    return Err(HookError::Detour(format!(
                        "{site:#x} called {old:#x}, not child_node"
                    )));
                }
                pointed += 1;
            }
        }
        Ok((pointed, producers))
    }

    /// Adds the name to the header row, then the pieces of the message the row renders.
    unsafe extern "C" fn name_detour(row: *mut c_void, name: *mut c_void) -> *mut c_void {
        let Some(state) = STATE.get() else {
            return row;
        };
        // SAFETY: forwards `child_node`'s own arguments.
        let row = unsafe { (state.child_node)(row, name) };
        // The message has a header (MessageLogger's `editStyle = "above"` asks).
        super::note_named();
        let Some(fns) = state.fns else {
            return row;
        };
        if row.is_null() {
            return row;
        }
        state.breaker.guard(
            &state.log,
            || row,
            || {
                if super::current().is_none() {
                    once(state, LOG_NO_ROW, || {
                        "message header: a name was added with no message row rendering on its thread; nothing goes after it (send this line)".to_owned()
                    });
                    return row;
                }
                let pieces = take_pieces(&*state.decorate);
                if pieces.is_empty() {
                    return row;
                }
                once(state, LOG_APPENDED, || {
                    format!(
                        "message header: first marks after the author's name ({} piece(s), pronouns {})",
                        pieces.len(),
                        pieces.iter().any(|p| p.pronouns)
                    )
                });
                // SAFETY: the client's node functions, on the thread building the header while
                // it builds it; `row` is the handle `child_node` just gave back.
                unsafe { append(&fns, row, &pieces) }
            },
        )
    }

    #[allow(clippy::too_many_arguments)]
    unsafe extern "C" fn producer_detour<const P: usize>(
        a0: usize,
        a1: usize,
        a2: usize,
        color: *const NameColor,
        a4: usize,
        a5: usize,
        s0: usize,
        s1: usize,
        s2: usize,
        s3: usize,
        s4: usize,
        s5: usize,
        s6: usize,
        s7: usize,
    ) -> *mut c_void {
        // SAFETY: stored before the hook was enabled, so it is the trampoline.
        let original: ProducerFn =
            unsafe { std::mem::transmute(PRODUCERS[P].load(Ordering::Acquire)) };
        let Some(state) = STATE.get() else {
            // SAFETY: the producer's own arguments, unchanged.
            return unsafe { original(a0, a1, a2, color, a4, a5, s0, s1, s2, s3, s4, s5, s6, s7) };
        };
        // Lives until the producer returns: it reads the colour during the call.
        let mut slot = NameColor {
            tag: 0,
            hsla: [0.0; 4],
        };
        // SAFETY: the producer reads the same tag byte first (`cmp byte [arg3], 0`): the
        // client's `Option<Hsla>` for the name, live for the call.
        let client_colored = !color.is_null() && unsafe { color.cast::<u8>().read() } != 0;
        let (given, named) = state.breaker.guard(
            &state.log,
            || (color, Named::NoFrame),
            || name_color(&*state.decorate, color, client_colored, &mut slot),
        );
        let who = |author: Option<u64>| author.map_or("not known".to_owned(), |a| a.to_string());
        let read = |trace: Option<super::Trace>| {
            trace.map_or(
                "its row was not read before the header was built".to_owned(),
                |t| t.to_string(),
            )
        };
        match named {
            Named::Tinted {
                message,
                author,
                rgb,
                trace,
            } => once(state, LOG_TINTED, || {
                format!(
                    "message header: IrcColors: first name coloured (message {message}, user {}, #{rgb:06x}{}; read: {})",
                    who(author),
                    if client_colored {
                        ", over the client's colour"
                    } else {
                        ""
                    },
                    read(trace)
                )
            }),
            Named::Kept {
                message,
                author,
                trace,
            } => once(state, LOG_KEPT, || {
                format!(
                    "message header: IrcColors: first name left in the client's colour (message {message}, user {}, client colour {client_colored}; read: {}; producer args {a0:#x} {a1:#x} {a2:#x}; send this line if names stay plain)",
                    who(author),
                    read(trace)
                )
            }),
            Named::NoFrame => once(state, LOG_PRODUCER_NO_FRAME, || {
                "message header: IrcColors: a name was made with no message known on its thread; it keeps the client's colour (send this line)".to_owned()
            }),
        }
        // SAFETY: the producer's own arguments, the colour swapped for one of the same layout
        // that outlives the call.
        unsafe { original(a0, a1, a2, given, a4, a5, s0, s1, s2, s3, s4, s5, s6, s7) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn node_text_is_inline_and_cut_at_a_character() {
        let t = inline_text(" • he/him");
        assert_eq!(usize::from(t[0]), " • he/him".len());
        assert_eq!(&t[1..=" • he/him".len()], " • he/him".as_bytes());
        let long = inline_text(&"👑".repeat(6));
        assert_eq!(long[0], 20);
        assert!(std::str::from_utf8(&long[1..21]).is_ok());
    }

    #[test]
    fn marks_go_first_then_the_pronouns_muted() {
        let p = pieces([("🔊", 0x23A55A), ("", 0x123456)], Some(" he/him "));
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].text, " 🔊");
        assert_eq!(p[0].color, Some(0x23A5_5AFF));
        assert!(!p[0].pronouns);
        assert_eq!(p[1].text, " • he/him");
        assert_eq!(p[1].color, Some(MUTED));
        assert!(p[1].pronouns);
        assert!(pieces([], Some("  ")).is_empty());
    }

    #[test]
    fn the_name_colour_is_an_option_hsla_with_its_tag() {
        assert_eq!(std::mem::size_of::<NameColor>(), 20);
        let red = NameColor::rgb(0xFF0000);
        assert_eq!(red.tag, 1);
        assert_eq!(red.hsla, [0.0, 1.0, 0.5, 1.0]);
    }

    fn decor(message: &Message) -> Decor {
        match message.id {
            7 => Decor {
                tint: Some(0x00FF00),
                pieces: pieces([("⏱", 0xFFFFFF)], Some("she/her")),
                ..Decor::default()
            },
            8 => Decor {
                tint: Some(0x0000FF),
                ..Decor::default()
            },
            // The author as read off the message, with the client's role colour kept.
            9 => Decor {
                tint: message.author.map(|a| a as u32 & 0xFF_FFFF),
                keep_client_color: true,
                author: message.author,
                ..Decor::default()
            },
            _ => Decor::default(),
        }
    }

    /// A row with no known message, or none rendering, gets nothing; the colour stays the
    /// client's.
    #[test]
    fn nothing_without_a_row_rendering() {
        let client = NameColor::rgb(0x123456);
        let mut slot = NameColor::rgb(0);
        let (given, named) = name_color(&decor, &client, true, &mut slot);
        assert!(std::ptr::eq(given, &client));
        assert_eq!(named, Named::NoFrame);
        assert!(take_pieces(&decor).is_empty());
        enter(0);
        assert!(std::ptr::eq(
            name_color(&decor, &client, true, &mut slot).0,
            &client
        ));
        assert!(take_pieces(&decor).is_empty());
        assert_eq!(leave(), Some(Done::default()));
        assert_eq!(leave(), None);
    }

    /// One render: the colour is swapped, the pieces are given once (a second name call in the
    /// same render gets none), and the row hook learns both after the render.
    #[test]
    fn a_render_colours_the_name_and_appends_once() {
        let asked = RefCell::new(0);
        let decorate = |message: &Message| {
            *asked.borrow_mut() += 1;
            decor(message)
        };
        let client = NameColor::rgb(0x123456);
        let mut slot = NameColor::rgb(0);
        enter(7);
        let (given, named) = name_color(&decorate, &client, true, &mut slot);
        assert!(std::ptr::eq(given, &slot));
        assert_eq!(
            named,
            Named::Tinted {
                message: 7,
                author: None,
                rgb: 0x00FF00,
                trace: None
            }
        );
        assert_eq!(slot, NameColor::rgb(0x00FF00));
        let first = take_pieces(&decorate);
        assert_eq!(first.len(), 2);
        assert!(pronouns_placed());
        assert!(take_pieces(&decorate).is_empty());
        // The plugins were asked once for the whole render.
        assert_eq!(*asked.borrow(), 1);
        assert_eq!(
            leave(),
            Some(Done {
                id: 7,
                appended: true,
                pronouns: true,
                tinted: true,
                named: false
            })
        );
    }

    /// MessageLogger's `editStyle = "above"` asks whether a message has a header: a build that
    /// added the author's name says yes, a build without a name call says no (a message under
    /// another of its author's), and a message never built is not known. The row render around
    /// a build learns it too.
    #[test]
    fn a_build_says_whether_its_message_has_a_header() {
        const WITH: u64 = 0x5eed_0001;
        const WITHOUT: u64 = 0x5eed_0002;
        assert_eq!(header_of(WITH), None);
        enter(WITH);
        let message = Message {
            id: WITH,
            ..Message::default()
        };
        building(message, note_named);
        assert!(leave().is_some_and(|done| done.named));
        assert_eq!(header_of(WITH), Some(true));
        let message = Message {
            id: WITHOUT,
            ..Message::default()
        };
        building(message, || ());
        assert_eq!(header_of(WITHOUT), Some(false));
        // A later build of the same message without its header (now grouped) says so.
        building(
            Message {
                id: WITH,
                ..Message::default()
            },
            || (),
        );
        assert_eq!(header_of(WITH), Some(false));
        // A name call with no frame on the thread notes nothing.
        note_named();
        assert_eq!(header_of(0), None);
    }

    /// A row rendered inside another (a reply's preview) has its own frame; the outer one
    /// continues after it.
    #[test]
    fn rows_nest() {
        enter(7);
        enter(8);
        let client = NameColor::rgb(0x123456);
        let mut slot = NameColor::rgb(0);
        name_color(&decor, &client, false, &mut slot);
        assert_eq!(slot, NameColor::rgb(0x0000FF));
        assert!(take_pieces(&decor).is_empty());
        assert_eq!(
            leave().map(|d| (d.id, d.tinted, d.appended)),
            Some((8, true, false))
        );
        assert_eq!(rendering(), Some(7));
        assert_eq!(take_pieces(&decor).len(), 2);
        assert_eq!(leave().map(|d| d.id), Some(7));
    }

    const ID: u64 = 1_581_718_965_431_050_363;
    const USER: u64 = 1_219_803_151_180_370_021;
    const GUILD: u64 = 1_351_985_038_102_630_413;

    /// A build of the header (Stable 2.0.101321's builder runs where no row render is around
    /// it, or inside one) gets the author read off its message; its frame ends with the build
    /// and hands what it did to the same message's row frame around it.
    #[test]
    fn a_build_frame_carries_the_author_and_ends_with_the_build() {
        let client = NameColor::rgb(0x123456);
        let mut slot = NameColor::rgb(0);
        let message = Message {
            id: 9,
            author: Some(USER),
            guild: Some(None),
            trace: None,
        };
        // No row around it: the build's own frame is enough.
        let named = building(message, || {
            assert_eq!(current(), Some(message));
            name_color(&decor, &client, false, &mut slot).1
        });
        assert_eq!(
            named,
            Named::Tinted {
                message: 9,
                author: Some(USER),
                rgb: USER as u32 & 0xFF_FFFF,
                trace: None
            }
        );
        assert_eq!(current(), None);
        // The client's role colour wins where IrcColors is told to keep it.
        let (given, named) = building(message, || name_color(&decor, &client, true, &mut slot));
        assert!(std::ptr::eq(given, &client));
        assert_eq!(
            named,
            Named::Kept {
                message: 9,
                author: Some(USER),
                trace: None
            }
        );
        // Inside the same message's row render, the row learns the colour.
        enter(9);
        building(message, || name_color(&decor, &client, false, &mut slot));
        assert_eq!(leave().map(|d| d.tinted), Some(true));
        // The frame ends when the build unwinds.
        let unwound = std::panic::catch_unwind(|| building(message, || panic!("client")));
        assert!(unwound.is_err());
        assert_eq!(current(), None);
    }

    /// Memory as `(address, word)` pairs.
    struct Words(Vec<(usize, u64)>);

    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let Some(&(_, word)) = self.0.iter().find(|(at, _)| *at == addr) else {
                return false;
            };
            if buf.len() != 8 {
                return false;
            }
            buf.copy_from_slice(&word.to_le_bytes());
            true
        }
    }

    /// Stable 2.0.101321's layouts: the builder's argument keeps the id at `+0x1f8`, the row
    /// its `Rc<Message>` at `+0x7b8`, the message 0x10 into it.
    const LAYOUT_101321: MessageLayout = MessageLayout {
        build_id: 0x1f8,
        row_rc: 0x7b8,
        row_value: 0x10,
        message_id: 0x1e8,
        guild_id: 0,
        author: 0x1d0,
        user: 0x10,
        user_id: 0x28,
    };

    #[test]
    fn the_rows_message_is_read_with_its_author_and_server() {
        let row = 0x1000;
        let rc = 0x5000;
        let msg = rc + 0x10;
        let user = 0x9000;
        let dm = Words(vec![
            (row + 0x7b8, rc as u64),
            (msg + 0x1e8, ID),
            (msg, 0),
            (msg + 0x1d0, user as u64),
            (user + 0x38, USER),
        ]);
        let read = read_row(&dm, row, &LAYOUT_101321).unwrap();
        assert_eq!(
            (read.id, read.author, read.guild),
            (ID, Some(USER), Some(None))
        );
        assert_eq!(
            read.trace,
            Some(Trace {
                row,
                rc,
                message: msg,
                author_rc: user,
                user_word: USER,
                guild_tag: 0
            })
        );
        let server = Words(vec![
            (row + 0x7b8, rc as u64),
            (msg + 0x1e8, ID),
            (msg, 1),
            (msg + 8, GUILD),
            (msg + 0x1d0, user as u64),
            (user + 0x38, USER),
        ]);
        assert_eq!(
            read_row(&server, row, &LAYOUT_101321).map(|m| m.guild),
            Some(Some(Some(GUILD)))
        );
        // No author pointer, an odd tag: those are left unknown, with what was read.
        let bare = Words(vec![
            (row + 0x7b8, rc as u64),
            (msg + 0x1e8, ID),
            (msg, 7),
            (msg + 0x1d0, 0),
        ]);
        let read = read_row(&bare, row, &LAYOUT_101321).unwrap();
        assert_eq!((read.author, read.guild), (None, None));
        assert_eq!(read.trace.map(|t| (t.author_rc, t.guild_tag)), Some((0, 7)));
        // Not a message: nothing.
        let other = Words(vec![(row + 0x7b8, rc as u64), (msg + 0x1e8, 42)]);
        assert_eq!(read_row(&other, row, &LAYOUT_101321), None);
        assert_eq!(read_row(&Words(vec![]), row, &LAYOUT_101321), None);
    }

    /// The builder's argument gives only the id: the author comes from the row read for it.
    #[test]
    fn the_builder_gets_the_author_its_row_was_read_with() {
        let row = 0x1000;
        let rc = 0x5000;
        let user = 0x9000;
        let arg = 0x3000;
        let id = ID + 1;
        let memory = Words(vec![
            (row + 0x7b8, rc as u64),
            (rc + 0x10 + 0x1e8, id),
            (rc + 0x10, 0),
            (rc + 0x10 + 0x1d0, user as u64),
            (user + 0x38, USER),
            (arg + 0x1f8, id),
        ]);
        let layout = &LAYOUT_101321;
        assert_eq!(
            built_with(&memory, arg, layout).map(|m| m.author),
            Some(None)
        );
        assert_eq!(
            note_with(&memory, row, layout).map(|m| m.author),
            Some(Some(USER))
        );
        let built = built_with(&memory, arg, layout).unwrap();
        assert_eq!((built.id, built.author), (id, Some(USER)));
        assert!(built.trace.is_some());
        assert_eq!(
            built_with(&Words(vec![(arg + 0x1f8, 3)]), arg, layout),
            None
        );
    }

    thread_local! {
        /// What the stand-in node functions were asked: (call, node, text or colour).
        static CALLS: RefCell<Vec<(&'static str, usize, String)>> = const { RefCell::new(Vec::new()) };
        static NEXT: std::cell::Cell<usize> = const { std::cell::Cell::new(0x100) };
    }

    fn note(call: &'static str, node: usize, what: String) {
        CALLS.with(|c| c.borrow_mut().push((call, node, what)));
    }

    unsafe extern "C" fn child_node(row: *mut c_void, child: *mut c_void) -> *mut c_void {
        note("child", row as usize, format!("{:#x}", child as usize));
        // The builder hands the row back as a new handle.
        (row as usize + 1) as *mut c_void
    }
    unsafe extern "C" fn node_new() -> *mut c_void {
        let n = NEXT.with(|n| {
            let v = n.get();
            n.set(v + 0x100);
            v
        });
        note("new", n, String::new());
        n as *mut c_void
    }
    unsafe extern "C" fn text_color(node: *mut c_void, rgba: u32) -> *mut c_void {
        note("color", node as usize, format!("{rgba:08x}"));
        node
    }
    unsafe extern "C" fn push_text(node: *mut c_void, text: *const [u8; 24]) -> *mut c_void {
        // SAFETY: the 24 bytes `append` passes.
        let raw = unsafe { *text };
        let len = usize::from(raw[0]);
        note(
            "text",
            node as usize,
            String::from_utf8_lossy(&raw[1..=len]).into_owned(),
        );
        node
    }

    /// The pieces go after the name as the client's own text nodes, each added to the handle
    /// the last add gave back.
    #[test]
    fn pieces_are_appended_as_the_clients_text_nodes() {
        CALLS.with(|c| c.borrow_mut().clear());
        let fns = NodeFns {
            child_node,
            node_new,
            text_color,
            push_text,
        };
        let p = pieces([("⏱", 0xFFFFFF)], Some("she/her"));
        // SAFETY: stand-ins with the client's contract.
        let row = unsafe { append(&fns, 0x10 as *mut c_void, &p) };
        assert_eq!(row as usize, 0x12);
        let calls = CALLS.with(|c| c.borrow().clone());
        let seen: Vec<(&str, usize, &str)> =
            calls.iter().map(|(c, n, w)| (*c, *n, w.as_str())).collect();
        let first = seen[0].1;
        let second = seen[4].1;
        assert_eq!(
            seen,
            vec![
                ("new", first, ""),
                ("color", first, "ffffffff"),
                ("text", first, " ⏱"),
                ("child", 0x10, &format!("{first:#x}")[..]),
                ("new", second, ""),
                ("color", second, "949ba4ff"),
                ("text", second, " • she/her"),
                ("child", 0x11, &format!("{second:#x}")[..]),
            ]
        );
    }
}
