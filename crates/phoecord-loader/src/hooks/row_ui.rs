//! MessageLogger's and Translate's message row (task 2.4.9), on the view-render wrap of 2.3.10:
//! after `RowView`'s render the row is composed as [`crate::ui::row_ui::plan`] says
//! ([`Builders::compose`]): the client's element in red or under a red tint painted over the
//! whole row (so the client's own row background, its hover grey, cannot hide it), or folded
//! away; MessageLogger's earlier versions right under the message's content, its body in the row,
//! or right above it with `editStyle = "above"` (else first under the row); what goes under the message (the translation, the other
//! plugins' lines) in the message text's column ([`RowSettings::text_column`]), drawn with the
//! UI kit ([`super::kit_draw`]); an optional Translate action in its native hover strip.
//!
//! While something on the row is still moving, the hook asks the client for one more frame of
//! that row ([`Frames::request`]). A click ([`RowClicks`]) reports a key from [`ROW_KEYS`] up; it
//! acts (dismisses, opens, translates) and notifies the row's view, whose entity the last draw
//! of that message noted, so the change shows at once.
//!
//! UserMessagesPronouns' pronouns go after the author's name in the header (P.10,
//! [`super::header_name`]): once that worked in this run, the muted line under the message is
//! not drawn; until then (a build whose header is not found) it stays.
//!
//! ShikiCodeblocks' colours go into the client's own code block (P.9, [`super::code_block`]); a
//! block whose text is not found keeps the card under the message.
//!
//! This replaces the 2.3.4 marks and the unstyled translation lines (`super::message_row`) when
//! the style functions are found: without them PhoeCord cannot colour, hide or pin anything, and
//! the loader keeps the older hooks. Not run on Phoenix (2.5.1).

use super::abi::Memory;
use super::code_block;
use super::element::{Builders, Child, Composed, Placement};
use super::frames::{self, Frames};
use super::header_name::{self, Image};
use super::header_nodes;
use super::kit_draw::KitDraw;
use super::message_body;
use super::message_row::row_message;
use super::pending_redraw::PendingRedraws;
use super::style::{Hsla, Style};
use super::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::found::View;
use crate::log::Logger;
use crate::ui::actions::Actions;
use crate::ui::clock;
use crate::ui::kit::{Node, Size, Tone};
use crate::ui::motion::Motions;
use crate::ui::row_extras::{self, Extras};
use crate::ui::row_ui::{self, Ctx, ROW_GROUP, Row, RowAction, RowSettings, RowState};
use phoecord_i18n::Localizer;
use phoecord_plugins::anti_rickroll::Rickroll;
use phoecord_plugins::fake_nitro_view::Transformed;
use phoecord_plugins::header_marks::HeaderMark;
use phoecord_plugins::message_logger::Mark;
use phoecord_plugins::shiki_codeblocks::{Block as CodeBlock, Look, highlight};
use phoecord_plugins::timezone_db::{self, Clock};
use phoecord_plugins::translate::MessageTranslation;
use phoecord_plugins::user_messages_pronouns::Header;
use phoecord_plugins::who_reacted::Shown;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The click keys of the message rows: [`crate::hooks::click::ROUTED_KEYS`] and up.
pub const ROW_KEYS: usize = crate::hooks::click::ROUTED_KEYS;

/// Where the remove-deleted button sits over the row: at its bottom-right, on the message's last
/// line. Not from the top: a row's top can hold a date divider or the channel's opening header,
/// and a button placed from there floated over them (seen live on 0.1.0.2208, 2026-12-03).
pub const BUTTON_AT: Placement = Placement {
    top: 2.0,
    right: 16.0,
    from_bottom: true,
    from_left: false,
};

/// The most messages whose view entity is kept for their clicks.
const ENTITIES: usize = 512;

/// What the plugins keep about a message.
pub trait RowSource: Send + Sync + 'static {
    fn mark(&self, id: u64) -> Option<Mark>;
    fn translation(&self, id: u64) -> Option<MessageTranslation>;
    fn channel(&self, id: u64) -> Option<u64>;
    /// Its links FakeNitro draws as emoji or stickers.
    fn fake_nitro(&self, _id: u64) -> Option<Transformed> {
        None
    }
    /// Its rickroll link, as AntiRickroll found it.
    fn rickroll(&self, _id: u64) -> Option<Rickroll> {
        None
    }
    /// RoleColorEverywhere's colour for the text of the message (P.57).
    fn role_color(&self, _id: u64) -> Option<u32> {
        None
    }
    /// IrcColors' colour for the author's name in the header (P.35), with the names the author
    /// may be shown under.
    fn name_color(&self, _id: u64) -> Option<(u32, Vec<String>)> {
        None
    }
    /// IrcColors' colour for the author's name in a header built of nodes (2.0.x,
    /// [`header_nodes`]), for the message as the header's builder knows it: its author read off
    /// the message where that worked.
    fn header_color(&self, message: &header_nodes::Message) -> HeaderColor {
        HeaderColor {
            tint: self.name_color(message.id).map(|(rgb, _)| rgb),
            ..HeaderColor::default()
        }
    }
    /// What the message-row plugins of task 2.4.13 keep about it, `now_ms` being now in
    /// milliseconds since the Unix epoch.
    fn extras(&self, _id: u64, _now_ms: i64) -> Extras {
        Extras::default()
    }
    /// What UserMessagesPronouns puts after the author's name in the header (P.10).
    fn header(&self, _id: u64) -> Option<Header> {
        None
    }
    /// The marks after the author's name: UserVoiceShow's speaker, MessageLatency's clock, then
    /// TimezoneDB's local time.
    fn marks(&self, _id: u64) -> Vec<HeaderMark> {
        Vec::new()
    }
}

pub use phoecord_plugins::show_timeout_duration::Timeout;

type RemoteTimeouts = Box<dyn Fn(u64) -> Option<Timeout> + Send + Sync>;

/// What the proxy knows of a message author's timeout.
static REMOTE_TIMEOUTS: OnceLock<RemoteTimeouts> = OnceLock::new();

pub fn set_remote_timeouts(timeouts: RemoteTimeouts) {
    let _ = REMOTE_TIMEOUTS.set(timeouts);
}

/// What the proxy's plugins know of a drawn message on a proxy launch, asked by id. Each is read
/// only where this process's own copy of the plugin has nothing, so nothing is drawn twice.
pub struct RemoteMarks {
    /// AntiRickroll: the message's channel, and whether one of the user's own filters matched.
    pub rickroll: Box<dyn Fn(u64) -> Option<(u64, bool)> + Send + Sync>,
    /// TimezoneDB: the author's clock.
    pub zone: Box<dyn Fn(u64) -> Option<Clock> + Send + Sync>,
    /// WhoReacted: the reactions with who reacted.
    pub reactions: Box<dyn Fn(u64) -> Option<Vec<Shown>> + Send + Sync>,
}

static REMOTE_MARKS: OnceLock<RemoteMarks> = OnceLock::new();

pub fn set_remote_marks(marks: RemoteMarks) {
    let _ = REMOTE_MARKS.set(marks);
}

/// Rows to draw again, when, and whether the new data was already there when queued (else the
/// row only has to look again later): an answer of the proxy came after its row was drawn.
static REDRAW: Mutex<Vec<(u64, Instant, bool)>> = Mutex::new(Vec::new());
const REDRAW_MAX: usize = 256;

/// Has `message`'s row drawn again at the first frame after `at` ([`repaint_marked`]).
pub fn redraw_at(message: u64, at: Instant) {
    queue_redraw(message, at, at <= Instant::now());
}

fn queue_redraw(message: u64, at: Instant, landed: bool) {
    let mut queue = REDRAW.lock().unwrap_or_else(PoisonError::into_inner);
    if !queue.contains(&(message, at, landed)) {
        if queue.len() >= REDRAW_MAX {
            queue.remove(0);
        }
        queue.push((message, at, landed));
    }
}

/// The queued rows whose time has come: those with new data, and those that only look again,
/// each once.
fn take_redraws(now: Instant) -> (Vec<u64>, Vec<u64>) {
    let (mut landed, mut later) = (Vec::new(), Vec::new());
    REDRAW
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&(id, at, new_data)| {
            if at <= now {
                let due = if new_data { &mut landed } else { &mut later };
                if !due.contains(&id) {
                    due.push(id);
                }
            }
            at > now
        });
    later.retain(|id| !landed.contains(id));
    (landed, later)
}

/// The built-in plugins of this process, with the header marks switched on at start.
#[derive(Clone, Copy, Debug)]
pub struct Plugins {
    /// `user_voice_show` is on, with `showInMessages`.
    pub voice: bool,
    /// `message_latency` or `timezone_db` is on (both put a clock after the name).
    pub latency: bool,
    /// `role_color_everywhere` is on with `colorChatMessages`.
    pub role_colors: bool,
    /// `irc_colors` is on.
    pub irc_colors: bool,
    /// `edit_users` is on.
    pub edit_users: bool,
}

impl Plugins {
    /// The colour EditUsers gives `user`'s name, and whether it goes over a role's.
    fn edited_color(&self, user: u64) -> Option<(u32, bool)> {
        if !self.edit_users {
            return None;
        }
        phoecord_plugins::edit_users::shared_edits().color(user)
    }
}

impl RowSource for Plugins {
    fn mark(&self, id: u64) -> Option<Mark> {
        phoecord_plugins::message_logger::shared_marks().get(id)
    }

    fn translation(&self, id: u64) -> Option<MessageTranslation> {
        phoecord_plugins::translate::shared_translations().get(id)
    }

    fn channel(&self, id: u64) -> Option<u64> {
        phoecord_plugins::translate::shared_translations().channel_of(id)
    }

    fn fake_nitro(&self, id: u64) -> Option<Transformed> {
        phoecord_plugins::fake_nitro_view::shared_view().message(id)
    }

    fn rickroll(&self, id: u64) -> Option<Rickroll> {
        phoecord_plugins::anti_rickroll::rickroll_of(id).or_else(|| {
            let (channel, custom) = (REMOTE_MARKS.get()?.rickroll)(id)?;
            Some(Rickroll {
                channel,
                // The row does not show the link; the window the proxy opens does.
                url: String::new(),
                custom,
            })
        })
    }

    fn role_color(&self, id: u64) -> Option<u32> {
        if !self.role_colors {
            return None;
        }
        let base = crate::hooks::theme::live_text_default().unwrap_or(0xdbdee1);
        phoecord_plugins::role_color_everywhere::message_color(
            &phoecord_plugins::names::shared_names(),
            phoecord_plugins::role_color_everywhere::shared_options().options(),
            id,
            base,
            false,
        )
    }

    fn name_color(&self, id: u64) -> Option<(u32, Vec<String>)> {
        if !self.irc_colors && !self.edit_users {
            return None;
        }
        let names = phoecord_plugins::names::shared_names();
        let (guild, author) = names.author_of(id)?;
        let edited = self.edited_color(author).filter(|&(_, over_role)| {
            over_role
                || phoecord_plugins::role_colors::member_color(&names, guild, author).is_none()
        });
        let color = match edited {
            Some((color, _)) => color,
            None if self.irc_colors => phoecord_plugins::irc_colors::message_color(
                &names,
                phoecord_plugins::irc_colors::shared_options().options(),
                id,
            )?,
            None => return None,
        };
        let who = names.who(guild, author)?;
        let mut shown: Vec<String> = Vec::new();
        for name in [
            who.nick.as_deref(),
            who.user.global_name.as_deref(),
            Some(who.user.username.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            if !name.is_empty() && !shown.iter().any(|n| n == name) {
                shown.push(name.to_owned());
            }
        }
        Some((color, shown))
    }

    /// The author read off the message wins; the names model (gateway messages only on 2.0.x,
    /// where the REST histories pass the loader by) is the fallback. A server not known is a DM
    /// unless IrcColors colours DMs only. Whether a role colour is kept is the client's colour's
    /// own say ([`HeaderColor::keep_client_color`]), not the model's.
    fn header_color(&self, message: &header_nodes::Message) -> HeaderColor {
        use phoecord_plugins::irc_colors;
        if !self.irc_colors && !self.edit_users {
            return HeaderColor::default();
        }
        let names = phoecord_plugins::names::shared_names();
        let known = names.author_of(message.id);
        let Some(author) = message.author.or(known.map(|(_, author)| author)) else {
            return HeaderColor::default();
        };
        // The colour given to this one user (EditUsers) goes before everyone's.
        if let Some((color, over_role)) = self.edited_color(author) {
            return HeaderColor {
                tint: Some(color),
                keep_client_color: !over_role,
                author: Some(author),
            };
        }
        if !self.irc_colors {
            return HeaderColor::default();
        }
        let options = irc_colors::shared_options().options();
        let guild = message.guild.or(known.map(|(guild, _)| guild));
        let asked = irc_colors::Options {
            only_without_color: false,
            ..options
        };
        let tint = match guild {
            Some(guild) => irc_colors::user_color(&names, asked, guild, author),
            None if options.only_in_dms => None,
            None => irc_colors::user_color(&names, asked, None, author),
        };
        HeaderColor {
            tint,
            keep_client_color: options.only_without_color,
            author: Some(author),
        }
    }

    fn extras(&self, id: u64, now_ms: i64) -> Extras {
        Extras {
            reply: phoecord_plugins::reply_timestamp::shared_replies().get(id),
            timeout: phoecord_plugins::show_timeout_duration::shared_timeouts()
                .of_message(id, now_ms)
                .or_else(|| {
                    let remote = REMOTE_TIMEOUTS.get()?(id)?;
                    (remote.until_ms > now_ms).then_some(remote)
                }),
            pronouns: phoecord_plugins::user_messages_pronouns::shared_pronouns().of_message(id),
            code: phoecord_plugins::shiki_codeblocks::shared_code().of_message(id),
            links: phoecord_plugins::message_link_embeds::shared_previews().of_message(id),
            // On Linux the cached button has its own proxy-backed renderer. Even
            // if that optional hook misses, never repeat the emoji below the row.
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            reactions: None,
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            reactions: phoecord_plugins::who_reacted::shared_reactors()
                .show(id)
                .or_else(|| (REMOTE_MARKS.get()?.reactions)(id).map(|shown| (shown, false))),
            receipt: phoecord_plugins::read_receipts::shared_receipts().of_message(id),
        }
    }

    fn header(&self, id: u64) -> Option<Header> {
        let mut header =
            phoecord_plugins::user_messages_pronouns::shared_pronouns().header_of(id)?;
        // The name model, when a name plugin keeps it, knows nicknames the history did not carry.
        let guild = (header.guild != 0).then_some(header.guild);
        if let Some(who) = phoecord_plugins::names::shared_names().who(guild, header.author) {
            let shown = who.shown().to_string();
            if !shown.is_empty() && !header.names.contains(&shown) {
                header.names.insert(0, shown);
            }
        }
        Some(header)
    }

    fn marks(&self, id: u64) -> Vec<HeaderMark> {
        let voice = self
            .voice
            .then(|| phoecord_plugins::user_voice_show::shared_voice().of_message(id));
        let clock = self
            .latency
            .then(|| phoecord_plugins::message_latency::shared_clocks().of_message(id));
        // Empty unless TimezoneDB is on and has noted the message, here or in the proxy.
        let zone = self.latency.then(|| {
            timezone_db::shared_zones().of_message(id).or_else(|| {
                let zone = (REMOTE_MARKS.get()?.zone)(id)?;
                let mark =
                    timezone_db::offset_mark(zone.offset_min?, zone.h24, clock::now() * 1000)?;
                Some(HeaderMark {
                    names: Vec::new(),
                    mark,
                })
            })
        });
        [voice, clock, zone]
            .into_iter()
            .flatten()
            .flatten()
            .collect()
    }
}

/// IrcColors' or EditUsers' colour for a header's name ([`RowSource::header_color`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeaderColor {
    /// `0xRRGGBB`.
    pub tint: Option<u32>,
    /// The client's own colour for the name (a role colour) wins where it has one.
    pub keep_client_color: bool,
    /// The author it is for.
    pub author: Option<u64>,
}

/// EditUsers' settings as `config` has them, for the hooks put in at start: the plugin's own copy in
/// this process keeps them up to date from its first event on.
pub fn start_edits(config: &phoecord_transport::config::Config) {
    let id = phoecord_plugins::edit_users::PLUGIN_ID;
    if !config.is_enabled(id) {
        return;
    }
    let users = config
        .plugins
        .get(id)
        .and_then(|table| table.get(phoecord_plugins::edit_users::SETTING))
        .and_then(|users| serde_json::to_value(users).ok())
        .map(phoecord_core::Val::from_json);
    phoecord_plugins::edit_users::shared_edits().start_with(users.as_ref());
}

/// What `message`'s header gets on a build whose headers are UI nodes ([`header_nodes`]):
/// IrcColors' colour for the name, then the header marks and the pronouns after it.
pub fn header_decor<S: RowSource>(
    source: &S,
    message: &header_nodes::Message,
) -> header_nodes::Decor {
    let id = message.id;
    let header = source.header(id);
    let marks = source.marks(id);
    let color = source.header_color(message);
    header_nodes::Decor {
        tint: color.tint,
        keep_client_color: color.keep_client_color,
        pieces: header_nodes::pieces(
            marks.iter().map(|m| (m.mark.text.as_str(), m.mark.color)),
            header.as_ref().map(|h| h.pronouns.as_str()),
        ),
        author: color.author,
    }
}

/// The client's image, for [`header_name::find`]; set once the row hook is installed.
static IMAGE: OnceLock<Image> = OnceLock::new();
/// The pronouns were put after a name in this run: the line under the message is not drawn.
static HEADER_WORKS: AtomicBool = AtomicBool::new(false);
/// What was logged about the header: bit 0 a placement, bit 1 a miss, bit 2 a refusal.
static HEADER_LOGGED: AtomicU8 = AtomicU8::new(0);

/// What was logged about code blocks: bit 0 a placement, bit 1 a miss, bit 2 a refusal.
static CODE_LOGGED: AtomicU8 = AtomicU8::new(0);

/// What was logged about MessageLogger's earlier versions: bit 0 above the text, bit 1 the text
/// not found, bit 2 a refusal.
static EDITS_LOGGED: AtomicU8 = AtomicU8::new(0);
/// What was logged about the message's body (2.0.x, [`message_body`]), a bit per line.
static BODY_LOGGED: AtomicU8 = AtomicU8::new(0);

/// Where the client's image is, so the header's elements can be told by their vtables.
pub fn set_image(base: usize, len: usize) {
    let _ = IMAGE.set(Image { base, len });
}

/// Logs `line` once for `bit`.
fn header_log(bit: u8, line: impl FnOnce() -> String) {
    // Tests do not write to the user's log.
    if !cfg!(test) && HEADER_LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        crate::log::Logger::from_env().log(&line());
    }
}

/// Logs `line` once for `bit`, about MessageLogger's earlier versions.
fn edits_log(bit: u8, line: impl FnOnce() -> String) {
    // Tests do not write to the user's log.
    if !cfg!(test) && EDITS_LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        crate::log::Logger::from_env().log(&line());
    }
}

/// Logs `line` once for `bit`, about the message's body.
fn body_log(bit: u8, line: impl FnOnce() -> String) {
    // Tests do not write to the user's log.
    if !cfg!(test) && BODY_LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        crate::log::Logger::from_env().log(&line());
    }
}

/// Logs `line` once for `bit`, about code blocks.
fn code_log(bit: u8, line: impl FnOnce() -> String) {
    // Tests do not write to the user's log.
    if !cfg!(test) && CODE_LOGGED.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
        crate::log::Logger::from_env().log(&line());
    }
}

/// The shared state of the hook that was added last ([`add`]): what [`repaint_marked`] finds a
/// message's view entity in.
static LIVE: OnceLock<Arc<Shared>> = OnceLock::new();
/// The client's frame functions, kept for clicks outside a row draw (the hover bar, P.96).
static ROW_FRAMES: OnceLock<Frames> = OnceLock::new();

/// Messages whose translation was just asked for, with the time it was asked ([`frames::now_ms`]):
/// until their translation arrives the window is refreshed now and then, so the row draws
/// "Translating…" (pulse included) and then the answer within a frame or two.
static PENDING_WAKE: std::sync::Mutex<Vec<(u64, u32, bool)>> = std::sync::Mutex::new(Vec::new());
/// When [`wake_on_frame`] last refreshed the window.
static WAKE_REFRESHED: AtomicU32 = AtomicU32::new(0);
/// How long to keep refreshing while waiting for a translation.
const WAKE_LIMIT_MS: u32 = 20_000;
/// How often [`wake_on_frame`] refreshes the window while a translation is on its way.
const WAKE_EVERY_MS: u32 = 80;

/// Once a frame (watch chain), on the client's UI thread with its own window: refreshes the
/// window while a click of [`wake_row`] waits for its translation, and once more when it lands
/// (`take_dirty` is drained by [`repaint_marked`], which runs first).
///
/// # Safety
/// On the client's UI thread, outside a draw, with the client's live window.
pub unsafe fn wake_on_frame(window: usize) {
    use phoecord_plugins::translate::MessageTranslation;
    // A timeout's countdown on a row with no view of its own ([`Ticks`]).
    let tick = LIVE
        .get()
        .is_some_and(|shared| shared.lock().ticks.due(Instant::now()));
    if tick && window_shown() {
        crate::hooks::element_rules::refresh::want_frame();
    }
    let now = frames::now_ms();
    let mut pending = match PENDING_WAKE.try_lock() {
        Ok(pending) => pending,
        Err(_) => return,
    };
    if pending.is_empty() {
        return;
    }
    let model = phoecord_plugins::translate::shared_translations();
    let mut waiting = false;
    let mut landed = false;
    pending.retain(|&(id, asked, dismiss)| {
        let expired = frames::has_come(now, asked.wrapping_add(WAKE_LIMIT_MS));
        if expired {
            return false;
        }
        if dismiss {
            let visible = model.offers(phoecord_plugins::translate::MENU_DISMISS, id);
            waiting |= visible;
            landed |= !visible;
            return visible;
        }
        match model.get(id) {
            Some(MessageTranslation::Translating) | None => {
                waiting = true;
                true
            }
            Some(_) => {
                landed = true;
                false
            }
        }
    });
    // Refresh can call back into the UI, so do not hold the wake queue lock.
    drop(pending);
    if !waiting && !landed {
        return;
    }
    let last = WAKE_REFRESHED.load(Ordering::Relaxed);
    let due = landed || last == 0 || frames::has_come(now, last.wrapping_add(WAKE_EVERY_MS));
    if due {
        // SAFETY: the caller's contract: the client's live window, outside a draw.
        if unsafe { crate::hooks::element_rules::refresh::refresh_window(window) } {
            WAKE_REFRESHED.store(now, Ordering::Relaxed);
        }
    }
}

/// Marks the row of `message` dirty and asks for a frame once the translation has had time to
/// start (P.96): a click in the client's hover bar runs outside the row's draw, so without
/// this its "Translating…" and its pulse are not drawn until the next natural frame.
///
/// `clicked` is the window the client gave a listener that is not one of [`crate::hooks::click`]'s
/// (a menu item's), `0` for one that is.
///
/// # Safety
/// On the client's UI thread with its own `app` and live `clicked`, outside a draw.
pub unsafe fn wake_row(clicked: usize, app: usize, message: u64, dismiss: bool) -> bool {
    if let Ok(mut pending) = PENDING_WAKE.lock() {
        pending.retain(|&(id, ..)| id != message);
        if pending.len() < 32 {
            pending.push((message, frames::now_ms(), dismiss));
        }
    }
    // A native menu runs outside the plugin click router. Use its own
    // window synchronously and never retain the pointer for future frames.
    let live_window = match clicked {
        0 => crate::hooks::click::window_or(0),
        clicked => clicked,
    };
    if live_window != 0 {
        // SAFETY: a click runs on the client's UI thread, outside a draw.
        unsafe { crate::hooks::element_rules::refresh::refresh_window(live_window) };
    }
    // The row's view entity is not always readable: the window refresh above is the fallback.
    let Some(shared) = LIVE.get() else {
        return false;
    };
    let (entity, window) = {
        let inner = shared.lock();
        let window = match live_window {
            0 => inner.window,
            live => live,
        };
        (inner.entities.get(&message).copied(), window)
    };
    let Some(entity) = entity else {
        return false;
    };
    // SAFETY: the caller's contract; `entity` is an id the client gave this hook's renders.
    let notified = unsafe { frames::notify(app, entity) };
    if let Some(frames) = ROW_FRAMES.get() {
        // SAFETY: on the UI thread, `window` the clicked one, live now; the delayed asks
        // redraw the row while Translate's answer is on its way (a few frames each, not a frame
        // per millisecond: each is a callback per frame until its time comes).
        for delay in [0, 150, 400, 1000, 2500, 5000, 9000] {
            let result = if delay == 0 {
                unsafe { frames.request_entity(&crate::hooks::ProcessMemory, window, entity) }
            } else {
                unsafe {
                    frames.request_entity_in(
                        &crate::hooks::ProcessMemory,
                        window,
                        entity,
                        Duration::from_millis(delay),
                    )
                }
            };
            if result.is_err() {
                break;
            }
        }
    }
    notified
}

/// Asks the client to draw again the rows of the messages whose marks a push just made deleted
/// or edited ([`super::logger_marks::take_dirty`]), so a deletion is red within a frame instead
/// of after `MessageLogger`'s delayed bare update (which stays as the fallback), and the rows of
/// translations, pictures and other answers that landed. A message whose row was never drawn
/// is skipped: it draws with its mark when it scrolls in. A row drawn lately with no view entity
/// (on 2.0.x the row is an element, not a view) has the whole window refreshed once, for new
/// data and for at most [`TRIES`] "look again"s until new data comes. Returns how many views
/// were asked.
///
/// # Safety
/// On the client's UI thread with its own `app`, outside a draw (a frame callback).
pub unsafe fn repaint_marked(app: usize) -> usize {
    let mut changed = super::logger_marks::take_dirty();
    changed.extend(super::translations::take_dirty());
    changed.extend(phoecord_plugins::read_receipts::shared_receipts().take_dirty());
    let (landed, later) = take_redraws(Instant::now());
    changed.extend(landed);
    let Some(shared) = LIVE.get() else {
        return 0;
    };
    if changed.is_empty() && later.is_empty() {
        return 0;
    }
    let Repaint {
        entities,
        window,
        again,
    } = shared.lock().repaint_plan(&changed, &later, Instant::now());
    if window {
        crate::hooks::element_rules::refresh::want_frame();
    }
    for (message, at) in again {
        queue_redraw(message, at, false);
    }
    let repaints = REPAINTS.fetch_add(1, Ordering::Relaxed);
    if repaints < 20 {
        Logger::from_env().log(&format!(
            "message rows: repaint: {} marked, {} with an entity{}",
            changed.len() + later.len(),
            entities.len(),
            if window { ", the window refreshed" } else { "" }
        ));
    }
    for &entity in &entities {
        // SAFETY: the caller's contract; ids the client gave this hook's renders.
        unsafe { frames::notify(app, entity) };
    }
    entities.len()
}

static REPAINTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static ENTITY_LOGGED: AtomicBool = AtomicBool::new(false);
static NO_ENTITY_LOGGED: AtomicBool = AtomicBool::new(false);

/// What the draws and the clicks share.
pub struct Shared {
    inner: Mutex<Inner>,
}

struct Inner {
    motions: Motions,
    actions: Actions<RowAction>,
    state: RowState,
    entities: HashMap<u64, u64>,
    order: VecDeque<u64>,
    /// The messages of the rows drawn last, with or without an entity, the latest last: those
    /// taken to be on screen.
    drawn: VecDeque<u64>,
    /// The "look again"s spent on a drawn row without an entity, and when the next may be.
    retries: HashMap<u64, (usize, Instant)>,
    ticks: Ticks,
    /// The window of the last row drawn: a click asks it for a frame (0 before any).
    window: usize,
}

impl Shared {
    /// `frames`: the client can be asked for frames (else nothing moves).
    pub fn new(frames: bool) -> Arc<Shared> {
        Arc::new(Shared {
            inner: Mutex::new(Inner {
                motions: Motions::new(frames),
                actions: Actions::default(),
                state: RowState::default(),
                entities: HashMap::new(),
                order: VecDeque::new(),
                drawn: VecDeque::new(),
                retries: HashMap::new(),
                ticks: Ticks::default(),
                window: 0,
            }),
        })
    }

    /// For a row no frame can be asked for ([`Motions::end_entrances_at_once`]).
    pub fn end_entrances_at_once(&self) {
        self.lock().motions.end_entrances_at_once();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What [`Inner::repaint_plan`] found to do.
#[derive(Debug, Default, PartialEq)]
struct Repaint {
    /// Views to notify.
    entities: Vec<u64>,
    /// Refresh the window: a row without an entity needs it.
    window: bool,
    /// "Look again"s that came too soon, and when to take them.
    again: Vec<(u64, Instant)>,
}

/// The countdown of a row without a view: one window refresh each time its text changes (every
/// second at most), while the row goes on being drawn.
#[derive(Default)]
struct Ticks {
    drawn: Option<Instant>,
    due: Option<Instant>,
    refreshed: Option<Instant>,
}

/// How long after its last draw a countdown's row is taken to be on screen.
const LINGER: Duration = Duration::from_secs(2);

impl Ticks {
    /// A row with a countdown was drawn; its text changes `to_next` from `now`.
    fn drawn(&mut self, now: Instant, to_next: Duration) {
        self.drawn = Some(now);
        self.due = Some(now + to_next);
    }

    /// Whether the window is to be refreshed now. Asked once per draw of the row: a row that
    /// left the screen, or whose timeout ended, is not drawn and asks for nothing more.
    fn due(&mut self, now: Instant) -> bool {
        let on_screen = self
            .drawn
            .is_some_and(|at| now.saturating_duration_since(at) <= LINGER);
        let soon = self
            .refreshed
            .is_some_and(|at| now.saturating_duration_since(at) < Duration::from_secs(1));
        if !on_screen || soon || self.due.is_none_or(|due| now < due) {
            return false;
        }
        self.due = None;
        self.refreshed = Some(now);
        true
    }
}

/// Whether a window of the client is visible and not minimized.
#[cfg(windows)]
fn window_shown() -> bool {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowThreadProcessId, IsIconic,
        IsWindowVisible, WS_EX_TOOLWINDOW,
    };
    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> i32 {
        let mut pid = 0;
        // SAFETY: plain Win32 calls on a handle `EnumWindows` gave; `found` is the `bool`
        // `window_shown` passed.
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == GetCurrentProcessId()
                && IsWindowVisible(hwnd) != 0
                && IsIconic(hwnd) == 0
                && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
            {
                *(found as *mut bool) = true;
                return 0;
            }
        }
        1
    }
    let mut found = false;
    // SAFETY: `visit` only uses its `LPARAM` as the `bool` that outlives this call.
    unsafe { EnumWindows(Some(visit), &mut found as *mut bool as LPARAM) };
    found
}

/// Not told on this system, so no countdown ticks by itself there.
#[cfg(not(windows))]
fn window_shown() -> bool {
    false
}

/// The rows drawn last that count as on screen.
const LATELY: usize = 128;
/// The window refreshes a row's "look again"s may make until new data comes.
const TRIES: usize = 5;
/// The pause after each of them but the last.
const PAUSES: [Duration; TRIES - 1] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];

impl Inner {
    fn note_drawn(&mut self, message: u64) {
        if let Some(at) = self.drawn.iter().position(|&id| id == message) {
            self.drawn.remove(at);
        }
        self.drawn.push_back(message);
        if self.drawn.len() > LATELY
            && let Some(old) = self.drawn.pop_front()
        {
            self.retries.remove(&old);
        }
    }

    /// What to do for `changed` (new data) and `later` (look again). A row with an entity is
    /// notified. A row without one that was drawn lately refreshes the window: for new data at
    /// once, for a "look again" [`TRIES`] times with growing pauses until new data comes, so
    /// rows that ask again and again do not keep an idle window drawing.
    fn repaint_plan(&mut self, changed: &[u64], later: &[u64], now: Instant) -> Repaint {
        let mut out = Repaint::default();
        for id in changed {
            self.retries.remove(id);
            match self.entities.get(id) {
                Some(&entity) => out.entities.push(entity),
                None => out.window |= self.drawn.contains(id),
            }
        }
        for &id in later {
            if let Some(&entity) = self.entities.get(&id) {
                out.entities.push(entity);
                continue;
            }
            if !self.drawn.contains(&id) {
                continue;
            }
            let (used, ready) = self.retries.get(&id).copied().unwrap_or((0, now));
            if used >= TRIES {
                continue;
            }
            if now < ready {
                out.again.push((id, ready));
                continue;
            }
            let pause = PAUSES.get(used).copied().unwrap_or_default();
            self.retries.insert(id, (used + 1, now + pause));
            out.window = true;
        }
        out
    }

    fn note_entity(&mut self, message: u64, entity: u64) {
        if self.entities.insert(message, entity).is_none() {
            self.order.push_back(message);
            if self.order.len() > ENTITIES
                && let Some(old) = self.order.pop_front()
            {
                self.entities.remove(&old);
            }
        }
    }
}

/// The hook on [`View::MessageRow`].
pub struct RowUiHook<M, S> {
    memory: M,
    builders: Builders,
    frames: Option<Frames>,
    strings: Localizer,
    settings: RowSettings,
    source: S,
    shared: Arc<Shared>,
    /// The rows with a countdown that are to be drawn at the next second.
    counting: PendingRedraws,
}

impl<M: Memory + Send + Sync + 'static, S: RowSource> RowUiHook<M, S> {
    /// # Safety
    /// `builders` and `frames` must be the client's own functions (or stand-ins with their
    /// effects), and the hook's `after` may run only right after `RowView`'s render, on the
    /// thread that drew it, with the [`RenderCall`] of that render.
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        frames: Option<Frames>,
        strings: Localizer,
        settings: RowSettings,
        source: S,
        shared: Arc<Shared>,
    ) -> Self {
        RowUiHook {
            memory,
            builders,
            frames,
            strings,
            settings,
            source,
            shared,
            counting: PendingRedraws::new(),
        }
    }
}

impl<M: Memory + Send + Sync + 'static, S: RowSource> RowUiHook<M, S> {
    /// Puts the marks and "• pronouns" after the author's name in `id`'s header, in the element
    /// at `out`, and gives the name IrcColors' colour; whether the pronouns went in.
    fn place_header(&self, id: u64, out: usize) -> bool {
        let header = self.source.header(id);
        let marks = self.source.marks(id);
        let tint = self.source.name_color(id);
        if header.is_none() && marks.is_empty() && tint.is_none() {
            return false;
        }
        let Some(&image) = IMAGE.get() else {
            return false;
        };
        let mut names: Vec<&str> = Vec::new();
        for name in marks
            .iter()
            .flat_map(|m| &m.names)
            .chain(header.iter().flat_map(|h| &h.names))
            .chain(tint.iter().flat_map(|(_, names)| names))
        {
            if !names.contains(&name.as_str()) {
                names.push(name);
            }
        }
        let pronouns = header.as_ref().map(|h| h.pronouns.clone());
        let Some(found) = header_name::find(&self.memory, image, out, &names) else {
            header_log(2, || {
                "message rows: pronouns: a row with pronouns had no name to put them after (a message under another of its author's, or a header drawn otherwise)"
                    .into()
            });
            return false;
        };
        let kit = KitDraw {
            builders: &self.builders,
            key_base: ROW_KEYS,
        };
        let nodes: Vec<Node> = marks
            .iter()
            .map(|m| Node::text(m.mark.text.clone(), Tone::Rgb(m.mark.color), Size::Small))
            .chain(
                pronouns
                    .iter()
                    .map(|p| Node::text(format!("• {p}"), Tone::Muted, Size::Small)),
            )
            .collect();
        // SAFETY: what `new` requires of the builders and of when this runs; `found` was found
        // in the element this render just made, and each drawn child is used once.
        let color = tint.as_ref().map(|(rgb, _)| Hsla::rgb(*rgb, 1.0));
        let placed = unsafe {
            let children: Vec<Child> = nodes.iter().filter_map(|node| kit.draw(node)).collect();
            (!children.is_empty() || color.is_some()).then(|| {
                header_name::place_tinted(&self.builders, &self.memory, found, &children, color)
            })
        };
        if placed.as_ref().is_some_and(|p| matches!(p, Ok(true))) && color.is_some() {
            header_log(16, || {
                "message rows: header: the author's name coloured (IrcColors)".into()
            });
        }
        match placed {
            Some(Ok(true)) => {
                if pronouns.is_some() {
                    HEADER_WORKS.store(true, Ordering::Relaxed);
                }
                header_log(1, || {
                    format!(
                        "message rows: header: after the name (depth {}, parent vt+{:#x} @{:#x}, string +{:#x})",
                        found.depth, found.parent_rva, found.offset, found.at
                    )
                });
                pronouns.is_some()
            }
            Some(Ok(false)) | None => {
                header_log(4, || {
                    "message rows: pronouns: the name was found, but no row could be styled".into()
                });
                false
            }
            Some(Err(e)) => {
                header_log(4, || format!("message rows: pronouns: not placed ({e:?})"));
                false
            }
        }
    }

    /// On 2.0.x the message's content is the row's body, which its own closures draw after the
    /// row's render ([`message_body`]): there the red text goes into the body's own `Div`s and
    /// the earlier versions above it. Asks the body for them when it is found in the row (the
    /// earlier versions are then taken out of `plan`); else the row keeps both, as before. The
    /// red wrapper around the row stays either way, for a body its closures do not draw (a
    /// cached one). Whether the body was asked.
    fn ask_body(&self, id: u64, out: usize, plan: &mut row_ui::RowPlan) -> bool {
        let text = plan
            .around
            .and_then(|a| a.text)
            .and_then(|t| t.rgb())
            .map(|rgb| Hsla::rgb(rgb, 1.0));
        if text.is_none() && plan.edits.is_none() && !plan.deleted {
            message_body::withdraw(id);
            return false;
        }
        let Some(layout) = message_body::layout() else {
            body_log(8, || {
                "message rows: body: no body hook (its closures are not wrapped); red text and earlier versions on the row as before"
                    .into()
            });
            return false;
        };
        let Some(&image) = IMAGE.get() else {
            body_log(16, || {
                "message rows: body: the client's image is not known; red text and earlier versions on the row as before"
                    .into()
            });
            return false;
        };
        let Some(found) = message_body::find_in_row(&self.memory, image, out, layout) else {
            message_body::withdraw(id);
            body_log(2, || {
                "message rows: body: the message's body was not found in its row; red text and earlier versions as before"
                    .into()
            });
            return false;
        };
        let Some(key) = message_body::key(&self.memory, found.lowered, layout.len) else {
            message_body::withdraw(id);
            body_log(32, || {
                "message rows: body: found in the row, but its value could not be read (or is empty); red text and earlier versions on the row as before"
                    .into()
            });
            return false;
        };
        let ask = message_body::Ask {
            message: id,
            text,
            edits: plan.edits.take(),
            content: plan.content.clone(),
            indent: plan.indent,
            media: plan.deleted,
        };
        let dropped = message_body::ask(key, ask);
        body_log(1, || {
            format!(
                "message rows: body: found in the row (depth {}); red text and earlier versions go to the body's render",
                found.depth
            )
        });
        if dropped > 0 {
            body_log(4, || {
                format!(
                    "message rows: body: {dropped} asked bodies were not drawn after their row (a cached body?)"
                )
            });
        }
        true
    }

    /// MessageLogger's earlier versions right under the message's content, as in 1.0.4, or right
    /// above it (`above`, `editStyle = "above"`, Vencord's place), and Translate's card right under
    /// the message's content: the body's view element (in a slot its parent owns, in the row's own
    /// element, which the list measures, so the row grows by them) goes into a column with them,
    /// moved into the text's column ([`header_name::place_around`]). Never into the body itself
    /// (laid out later, it grew over the header, live on 2.0.101321, 2026-12-13) and never into a
    /// reply's quoted preview (its author's name or text drew them there, over the header: Luna,
    /// live on 1.0.6). Returns whichever node could not be placed there; else they go under the
    /// row.
    fn place_by_body(
        &self,
        out: usize,
        edits: Option<Node>,
        translation: Option<Node>,
        indent: f32,
        above: bool,
    ) -> (Option<Node>, Option<Node>) {
        self.place_by_body_with(
            out,
            edits,
            translation,
            indent,
            above,
            message_body::layout(),
        )
    }

    fn place_by_body_with(
        &self,
        out: usize,
        edits: Option<Node>,
        translation: Option<Node>,
        indent: f32,
        above: bool,
        layout: Option<message_body::Layout>,
    ) -> (Option<Node>, Option<Node>) {
        if edits.is_none() && translation.is_none() {
            return (None, None);
        }
        let (Some(&image), Some(layout)) = (IMAGE.get(), layout) else {
            return (edits, translation);
        };
        if self.builders.styling.is_none() {
            return (edits, translation);
        }
        let Some(body) = message_body::find_slot_in_row(&self.memory, image, out, layout) else {
            if edits.is_some() {
                edits_log(8, || {
                    "message rows: edits: the message's body is not in a slot of the row's own; the earlier versions go under the row"
                        .into()
                });
            }
            return (edits, translation);
        };
        let kit = KitDraw {
            builders: &self.builders,
            key_base: ROW_KEYS,
        };
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut placed_edits = false;
        let mut placed_translation = false;
        if let Some(node) = edits.as_ref() {
            // SAFETY: what `new` requires of the builders and of when this runs.
            if let Some(child) = unsafe { self.indented(&kit, node, indent) } {
                if above {
                    before.push(child);
                } else {
                    after.push(child);
                }
                placed_edits = true;
            }
        }
        if let Some(node) = translation.as_ref() {
            // SAFETY: what `new` requires of the builders and of when this runs.
            if let Some(child) = unsafe { self.indented(&kit, node, indent) } {
                after.push(child);
                placed_translation = true;
            }
        }
        if before.is_empty() && after.is_empty() {
            return (edits, translation);
        }
        // SAFETY: what `new` requires of the builders and of when this runs; `body` was found in
        // the element this render just made, in a slot its parent owns, and each drawn child is
        // used once.
        let placed = unsafe {
            header_name::place_around(&self.builders, &self.memory, body, &before, &after)
        };
        match placed {
            Ok(true) => {
                if placed_edits {
                    edits_log(if above { 32 } else { 16 }, || {
                        format!(
                            "message rows: edits: {} (the body at depth {}, parent vt+{:#x} @{:#x})",
                            if above {
                                "above the message's text (editStyle above, a message without a header: its body is its text)"
                            } else {
                                "under the message's content"
                            },
                            body.depth,
                            body.parent_rva,
                            body.offset
                        )
                    });
                }
                (
                    edits.filter(|_| !placed_edits),
                    translation.filter(|_| !placed_translation),
                )
            }
            Ok(false) => (edits, translation),
            Err(e) => {
                if placed_edits {
                    edits_log(4, || format!("message rows: edits: not placed ({e:?})"));
                }
                (edits, translation)
            }
        }
    }

    /// `node` drawn in a column moved `indent` pixels right (the message text's column).
    ///
    /// # Safety
    /// As [`KitDraw::draw`].
    unsafe fn indented(&self, kit: &KitDraw<'_>, node: &Node, indent: f32) -> Option<Child> {
        // SAFETY: forwarded.
        let child = unsafe { kit.draw(node) }?;
        if indent <= 0.0 {
            return Some(child);
        }
        let children = [child];
        let block = super::element::Block {
            style: super::element::indented(indent),
            children: &children,
            ..super::element::Block::default()
        };
        // SAFETY: forwarded; the drawn child is moved into the column once.
        match unsafe { self.builders.block(&block) } {
            Ok(built) => Some(built.element),
            Err(_) => None,
        }
    }

    /// ShikiCodeblocks' colours in the client's own code blocks, in the element at `out` (P.9);
    /// the blocks left for the card under the message.
    fn place_code(
        &self,
        out: usize,
        code: (Vec<CodeBlock>, Look),
    ) -> Option<(Vec<CodeBlock>, Look)> {
        let Some(&image) = IMAGE.get() else {
            return Some(code);
        };
        let (blocks, look) = code;
        let mut left = Vec::new();
        for block in blocks {
            let lines = highlight(&block.lang, &block.code);
            if !code_block::coloured(&lines) {
                continue;
            }
            let texts = code_block::texts(&block.code);
            let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
            let found = (lines.len() <= code_block::MAX_LINES_IN_BLOCK)
                .then(|| {
                    header_name::find_text(&self.memory, image, out, &texts, code_block::MAX_CODE)
                })
                .flatten();
            let Some(found) = found else {
                code_log(2, || {
                    "message rows: code: a code block's text was not found in its row; the card under the message is drawn"
                        .into()
                });
                left.push(block);
                continue;
            };
            // SAFETY: what `new` requires of the builders and of when this runs; `found` was
            // found in the element this render just made, and the drawn lines are used once.
            let placed = unsafe {
                code_block::draw(&self.builders, &lines, &look.palette)
                    .and_then(|with| code_block::replace(&self.builders, &self.memory, found, with))
            };
            match placed {
                Ok(true) => code_log(1, || {
                    format!(
                        "message rows: code: coloured in the client's block (depth {}, parent vt+{:#x} @{:#x}, string +{:#x})",
                        found.depth, found.parent_rva, found.offset, found.at
                    )
                }),
                Ok(false) => {
                    code_log(4, || {
                        "message rows: code: the block was found, but nothing could be styled"
                            .into()
                    });
                    left.push(block);
                }
                Err(e) => {
                    code_log(4, || format!("message rows: code: not placed ({e:?})"));
                    left.push(block);
                }
            }
        }
        (!left.is_empty()).then_some((left, look))
    }
}

/// `editStyle = "above"`: whether the earlier versions go right above the message's body (its
/// text, for a message without a header), from whether its build added the author's name
/// ([`header_nodes::header_of`]). With a header, or when that is not known, they go under the
/// content: on 2.0.x the body holds the header too, and above it they went over the name.
fn above_over_body(header: Option<bool>) -> bool {
    header == Some(false)
}

/// The wrapper's style for [`row_ui::Around`]'s text colour; `None` without one (the overlay
/// style needs no wrapper: its tint is [`tint`]).
fn around_style(around: row_ui::Around) -> Option<Style> {
    let text = around.text.and_then(|t| t.rgb())?;
    Some(Style {
        text_color: Some(Hsla::rgb(text, 1.0)),
        ..Style::default()
    })
}

/// How much red covers a deleted message's content, pictures included: the only red over them
/// (no picture is wrapped where the client keeps it, [`super::media_tint`]).
const COVER_ALPHA: f32 = 0.25;

/// The layer over a deleted row's content ([`Composed::cover`]): only in the overlay style
/// (`deleteStyle = "overlay"`, the plan's [`row_ui::Around`] has a wash). In the text style the
/// row gets no red layer, only its text in red: a cover there drew the overlay all the same
/// (1.2.0 to 1.3.6, a user on Stable with "Text (red text)" picked).
fn cover(plan: &row_ui::RowPlan) -> Option<Hsla> {
    let overlay = plan.around.is_some_and(|a| a.wash.is_some());
    (plan.deleted && !plan.hide && overlay).then(|| Hsla::rgb(super::media_tint::RED, COVER_ALPHA))
}

/// The tint painted over the row for [`row_ui::Around`]'s wash ([`Composed::tint`]).
fn tint(around: row_ui::Around) -> Option<Hsla> {
    let (tone, a) = around.wash?;
    Some(Hsla::rgb(tone.rgb()?, a))
}

impl<M: Memory + Send + Sync + 'static, S: RowSource> ViewHook for RowUiHook<M, S> {
    fn before(&self, call: &RenderCall) {
        // On 2.0.x the header is built of nodes during this render: its hooks ask which message
        // the row is ([`header_nodes`]).
        // The row's message is read here too (its author for IrcColors), and kept for the
        // header builder, which may run after this render ([`header_nodes::message_at`]).
        match header_nodes::note_row(&self.memory, call.state) {
            Some(message) => header_nodes::enter_message(message),
            None => header_nodes::enter(row_message(&self.memory, call.state).unwrap_or(0)),
        }
    }

    fn after(&self, call: &RenderCall) {
        let header = header_nodes::leave();
        let Some(id) = row_message(&self.memory, call.state) else {
            return;
        };
        let mark = self.source.mark(id);
        let translation = self.source.translation(id);
        let ready = matches!(translation, Some(MessageTranslation::Translated { .. }));
        if ready {
            static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            log_once(&SEEN, "translate: message row received translated text");
        }
        // Only its pictures are drawn: nothing without the client's image element.
        let fake = (self.builders.images.is_some())
            .then(|| self.source.fake_nitro(id))
            .flatten();
        let rickroll = self.source.rickroll(id);
        let role_color = self.source.role_color(id);
        // Before the time is read: a second that turns in between is drawn at once, not skipped.
        let next_second = Duration::from_millis(u64::from(1000 - clock::subsec_ms()));
        let now_ms = clock::now() * 1000;
        let mut extras = self.source.extras(id, now_ms);
        // The pronouns go after the name in the header; once that worked, a row whose header
        // is not found (a message under another of the same author) gets no line either, as in
        // Vencord.
        let placed = if header_nodes::on() {
            // The header's nodes got the pronouns during the render, if anything did: its
            // elements are not made yet, so they are not walked. Where the header is built
            // outside the render (its own frame, [`header_nodes::building`]), that it worked once
            // is all the row can know.
            header.is_some_and(|done| done.id == id && done.pronouns)
                || header_nodes::pronouns_placed()
        } else {
            self.place_header(id, call.out)
        };
        if placed {
            HEADER_WORKS.store(true, Ordering::Relaxed);
        }
        if extras.pronouns.is_some() && (placed || HEADER_WORKS.load(Ordering::Relaxed)) {
            extras.pronouns = None;
        }
        extras.code = extras
            .code
            .take()
            .and_then(|code| self.place_code(call.out, code));
        let channel = self
            .source
            .channel(id)
            .or_else(|| mark.as_ref().map(|m| m.channel_id).filter(|&c| c != 0));
        if let Some(channel) = channel {
            LAST_CHANNEL.store(channel, Ordering::Relaxed);
        }
        let now = Instant::now();
        // The 2.0.x row (the one with a text column) is an element, not a view: its `cx` is
        // the app, which holds no entity id.
        let view = super::message_row::text_column() == 0.0;
        let (mut plan, moving) = {
            let mut inner = self.shared.lock();
            inner.note_drawn(id);
            match view
                .then(|| {
                    frames::entity_of(&self.memory, call.cx)
                        .or_else(|| frames::entity_of(&self.memory, call.window))
                })
                .flatten()
            {
                Some(entity) => {
                    if inner.entities.get(&id) != Some(&entity) {
                        log_once(&ENTITY_LOGGED, "message rows: entity recorded");
                    }
                    inner.note_entity(id, entity);
                }
                None => {
                    log_once(&NO_ENTITY_LOGGED, "message rows: no entity for row");
                }
            }
            if call.window != 0 {
                inner.window = call.window;
            }
            let Inner {
                motions,
                actions,
                state,
                ..
            } = &mut *inner;
            let time = |iso: &str| clock::local_short(iso);
            let mut ctx = Ctx {
                motions,
                actions,
                now,
                tr: &self.strings,
                time: &time,
                clickable: self.builders.clicks.is_some(),
            };
            let row = Row {
                id,
                mark: mark.as_ref(),
                translation: translation.as_ref(),
                channel,
                fake: fake.as_ref(),
                rickroll: rickroll.as_ref(),
                role_color,
            };
            let mut plan = row_ui::plan(&row, &self.settings, state, &mut ctx);
            if !extras.is_empty() {
                let tr = &self.strings;
                row_extras::add(
                    &extras,
                    tr,
                    now,
                    now_ms,
                    &clock::local_offset_at,
                    ctx.motions,
                    &mut plan,
                );
            }
            (plan, motions.moving(now))
        };
        if plan.is_empty() {
            message_body::withdraw(id);
            return;
        }
        // The earlier versions stay with the row, whose element the list measures: put into the
        // body (which the closures lay out later) they grew it over the header instead (live on
        // 2.0.101321, 2026-12-13).
        let edits = plan.edits.take();
        let native = matches!(
            translation,
            Some(MessageTranslation::Translated { native: true, .. })
        );
        let translation = plan.translation.take();
        let has_result = ready && translation.is_some();
        // A deleted message's pictures are under the row's cover ([`Composed::cover`], pushed
        // into PhoeCord's own root below): none is wrapped where the client keeps it. A picture
        // wrapped in its slot here crashed the client ("must call prepaint before paint",
        // Stable 2.0.101321, loader 1.1.1, 2026-12-16; [`super::media_tint`]). Read only: the
        // first deleted row with pictures is logged.
        if plan.deleted
            && !plan.hide
            && let Some(&image) = IMAGE.get()
        {
            // Said once by `media_tint` itself; tests do not write to the log.
            let log = |line: &str| {
                if !cfg!(test) {
                    crate::log::Logger::from_env().log(line);
                }
            };
            super::media_tint::note_in(&self.builders, &self.memory, image, call.out, "row", &log);
            // A GIF or a video plays in a player of its own, over the cover: said once.
            if let Some(mark) = &mark {
                super::media_tint::note_animated(&mark.current.content, &log);
            }
        }
        // `editStyle = "above"` (Vencord's place, right above the text, under the header). On
        // 2.0.x the body's element is the whole message, header and text, and its text is made
        // of the client's own nodes inside it, out of reach when the body's closure returns
        // ("the message's text was not found in its body", Stable 2.0.101652, 2026-12-18). Above
        // the body they went over the author's name; put into the body above its content, with
        // an invisible room kept above the body for them, they still went over the name and the
        // room stayed an empty gap (1.3.7, live 2026-12-18). So the row places them itself, as
        // `below` does, and never over a header: right above the body for a message without one
        // (under another of its author's), whose body is its text; under its content otherwise.
        let above = plan.edits_above && above_over_body(header_nodes::header_of(id));
        if plan.edits_above && !above && edits.is_some() {
            edits_log(64, || {
                format!(
                    "message rows: edits: editStyle above, but the row has a header ({}): its text is built inside the body, out of reach on 2.0.x; the earlier versions go under the content, never over the author's name",
                    match header_nodes::header_of(id) {
                        Some(true) => "its build added the author's name",
                        _ =>
                            "not known: no build of it was seen, or the header's name calls are not hooked",
                    }
                )
            });
        }
        self.ask_body(id, call.out, &mut plan);
        let kit = KitDraw {
            builders: &self.builders,
            key_base: ROW_KEYS,
        };
        // Under the message's content (or above its body), else first under the row (in the
        // text's column, as the lines below are): never above the row. When `plan.hide` hides the
        // client's element, keep the translation in `below` so it is not discarded with the body.
        let (edits, translation) = if plan.hide && self.builders.styling.is_some() {
            (edits, translation)
        } else {
            self.place_by_body(call.out, edits, translation, plan.indent, above)
        };
        // SAFETY (each draw): what `new` requires of the builders and of when this runs.
        let below: Vec<Child> = edits
            .iter()
            .chain(&translation)
            .chain(&plan.below)
            .filter_map(|node| unsafe { kit.draw(node) })
            .collect();
        let pinned: Vec<Child> = plan
            .pinned
            .iter()
            .filter_map(|node| unsafe { kit.draw(node) })
            .collect();
        let composed = Composed {
            around: plan.around.and_then(around_style),
            tint: plan.around.and_then(tint),
            cover: cover(&plan),
            indent: plan.indent,
            hide: plan.hide,
            group: (!pinned.is_empty() || plan.reveals).then_some(ROW_GROUP),
            above: &[],
            below: &below,
            pinned: (!pinned.is_empty()).then_some((&pinned[..], BUTTON_AT)),
            fill: false,
        };
        // SAFETY: as above. A refusal leaves the row as the client drew it.
        let composed = unsafe { self.builders.compose(&self.memory, call.out, &composed) };
        if has_result {
            if native {
                static MARK: AtomicBool = AtomicBool::new(false);
                log_once(&MARK, "translate: native caption planned");
            }
            static PLACED: AtomicBool = AtomicBool::new(false);
            static FALLBACK: AtomicBool = AtomicBool::new(false);
            static MISSED: AtomicBool = AtomicBool::new(false);
            if translation.is_none() {
                log_once(&PLACED, "translate: result inserted after body");
            } else if matches!(composed, Ok(true))
                && below.len() == usize::from(edits.is_some()) + 1 + plan.below.len()
            {
                log_once(&FALLBACK, "translate: result composed below row");
            } else {
                log_once(&MISSED, "translate: result placement unconfirmed");
            }
        }
        // `view`: a frame can be asked for this row's `cx`.
        if moving
            && view
            && let Some(frames) = self.frames
        {
            // SAFETY: the client's own functions, with this render's window and context.
            let _ = unsafe { frames.request(&self.memory, call.window, call.cx) };
        } else if plan.counts && !view {
            self.shared.lock().ticks.drawn(now, next_second);
        } else if plan.counts
            && let Some(frames) = &self.frames
        {
            // SAFETY: as above.
            let _ = unsafe {
                self.counting
                    .request_in(frames, &self.memory, call.window, call.cx, next_second)
            };
        }
    }
}

/// The channel of the last message row drawn, which is the open one: the list draws only what
/// shows. `0` before any.
static LAST_CHANNEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The open channel as the rows last saw it, for a menu that does not carry one.
pub fn last_channel() -> Option<u64> {
    Some(LAST_CHANNEL.load(Ordering::Relaxed)).filter(|&c| c != 0)
}

static NOTIFY_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static FRAME_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Logs `line` the first time only.
fn log_once(flag: &std::sync::atomic::AtomicBool, line: &str) {
    if !flag.swap(true, Ordering::Relaxed) {
        crate::log::Logger::from_env().log(line);
    }
}

/// What a row's click does.
pub struct RowClicks {
    shared: Arc<Shared>,
    /// Delivers the "Translate" menu entry's click for a message (channel, message); called on
    /// the UI thread, so it must hand the work to another thread.
    translate: Box<dyn Fn(u64, u64) + Send + Sync>,
    dismiss: Box<dyn Fn(u64) + Send + Sync>,
    /// Opens AntiRickroll's window for a message (channel, message); called on the UI thread,
    /// so it must hand the work to another thread.
    rickroll: Box<dyn Fn(u64, u64) + Send + Sync>,
    /// Takes a kept deleted message away (channel, message; P.101); called on the UI thread, so
    /// it must hand the work to another thread.
    remove_deleted: Box<dyn Fn(u64, u64) + Send + Sync>,
    /// What asks the window for a frame after the notify, so a click shows at once.
    frames: Option<Frames>,
}

impl RowClicks {
    pub fn new(
        shared: Arc<Shared>,
        translate: impl Fn(u64, u64) + Send + Sync + 'static,
        dismiss: impl Fn(u64) + Send + Sync + 'static,
    ) -> RowClicks {
        RowClicks {
            shared,
            translate: Box::new(translate),
            dismiss: Box::new(dismiss),
            rickroll: Box::new(|_, _| {}),
            remove_deleted: Box::new(|_, _| {}),
            frames: None,
        }
    }

    /// A click also asks the window for a frame, not only marks the view dirty.
    pub fn with_frames(mut self, frames: Option<Frames>) -> RowClicks {
        self.frames = frames;
        self
    }

    /// The window to ask for a frame: the clicked one, else that of the last row drawn.
    fn window(&self) -> usize {
        crate::hooks::click::window_or(self.shared.lock().window)
    }

    /// Where the "Details" link under a rickroll goes (channel, message).
    pub fn with_rickroll(mut self, open: impl Fn(u64, u64) + Send + Sync + 'static) -> RowClicks {
        self.rickroll = Box::new(open);
        self
    }

    /// Where the hover button on a kept deleted message goes (channel, message; P.101).
    pub fn with_remove_deleted(
        mut self,
        remove: impl Fn(u64, u64) + Send + Sync + 'static,
    ) -> RowClicks {
        self.remove_deleted = Box::new(remove);
        self
    }

    /// The click of `key` (less [`ROW_KEYS`]). Returns the view entity to notify, if the message
    /// was drawn.
    pub fn press(&self, key: usize) -> Option<u64> {
        self.press_waking(key)?.0
    }

    /// [`Self::press`], with the message whose translation the click asked for (`false`) or
    /// dismissed (`true`): its answer comes after the click's own frame ([`wake_row`]).
    #[allow(clippy::type_complexity)]
    fn press_waking(&self, key: usize) -> Option<(Option<u64>, Option<(u64, bool)>)> {
        let (action, entity) = {
            let mut inner = self.shared.lock();
            #[cfg(native_hooks)]
            let action = if key >= super::toolbar::KEY_BASE {
                super::toolbar::action(key)?
            } else {
                inner.actions.get(key).cloned()?
            };
            #[cfg(not(native_hooks))]
            let action = inner.actions.get(key).cloned()?;
            match action {
                RowAction::History(id) => inner.state.toggle_history(id),
                RowAction::Reveal(id) => inner.state.toggle_revealed(id),
                RowAction::Dismiss(id) => inner.motions.forget("tr", id),
                RowAction::Translate { .. }
                | RowAction::Rickroll { .. }
                | RowAction::RemoveDeleted { .. }
                | RowAction::CopyTranslation { .. } => {}
            }
            let id = match action {
                RowAction::History(id) | RowAction::Reveal(id) | RowAction::Dismiss(id) => id,
                RowAction::Translate { message, .. }
                | RowAction::Rickroll { message, .. }
                | RowAction::RemoveDeleted { message, .. }
                | RowAction::CopyTranslation { message, .. } => message,
            };
            (action, inner.entities.get(&id).copied())
        };
        let wake = match action {
            RowAction::Translate { message, .. } => Some((message, false)),
            RowAction::Dismiss(id) => Some((id, true)),
            _ => None,
        };
        match action {
            RowAction::Dismiss(id) => {
                static DISMISS: AtomicBool = AtomicBool::new(false);
                log_once(&DISMISS, "translate: row dismiss clicked");
                (self.dismiss)(id)
            }
            RowAction::Translate { message, channel } => {
                static QUICK: AtomicBool = AtomicBool::new(false);
                log_once(&QUICK, "translate: row translate clicked");
                (self.translate)(channel, message)
            }
            RowAction::Rickroll { message, channel } => (self.rickroll)(channel, message),
            RowAction::RemoveDeleted { message, channel } => {
                (self.remove_deleted)(channel, message)
            }
            RowAction::CopyTranslation { text, .. } => {
                crate::ui::clipboard::copy_later(&text);
            }
            RowAction::History(_) | RowAction::Reveal(_) => {}
        }
        Some((entity, wake))
    }

    /// Routes the row keys' clicks here: each acts, then notifies the row's view.
    pub fn route(self) -> bool {
        crate::hooks::click::route(ROW_KEYS, move |key, app| {
            let Some((entity, wake)) = self.press_waking(key) else {
                return;
            };
            if let Some((message, dismiss)) = wake {
                // The proxy answers after this click's frame: without the later frames the
                // translation stayed undrawn until the next mouse move.
                // SAFETY: a click runs on the UI thread with the client's own app, outside a
                // draw.
                unsafe { wake_row(0, app, message, dismiss) };
                return;
            }
            if let Some(entity) = entity {
                // SAFETY: a click runs on the UI thread with the client's own app, outside a
                // draw.
                let notified = unsafe { frames::notify(app, entity) };
                if !notified {
                    log_once(&NOTIFY_LOGGED, "message rows: click: no notify function");
                }
                // A notify only marks the view dirty: on 2.0.x the window drew it at the next
                // mouse move. Ask for the next frame too.
                if let Some(frames) = self.frames {
                    let window = self.window();
                    // SAFETY: the client's own functions; a click runs on the UI thread, and
                    // `window` is the clicked one, live while its handler runs.
                    let pushed = unsafe {
                        frames.request_entity(&crate::hooks::ProcessMemory, window, entity)
                    };
                    if let Err(e) = pushed {
                        log_once(
                            &FRAME_LOGGED,
                            &format!("message rows: click: no frame ({e:?})"),
                        );
                    }
                }
            } else {
                // A row without a view (2.0.x) has nothing to notify: the next frame draws it.
                crate::hooks::element_rules::refresh::want_frame();
            }
        })
    }
}

/// Registers the row on [`View::MessageRow`].
///
/// # Safety
/// As [`RowUiHook::new`].
#[allow(clippy::too_many_arguments)]
pub unsafe fn add<M: Memory + Send + Sync + 'static, S: RowSource>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    frames: Option<Frames>,
    strings: Localizer,
    settings: RowSettings,
    source: S,
    shared: Arc<Shared>,
) {
    #[cfg(native_hooks)]
    if settings.translate_button
        && builders.clicks.is_some()
        && builders.layout
        && builders.styling.is_some()
    {
        super::toolbar::provide(builders);
    }
    let _ = LIVE.set(shared.clone());
    if let Some(frames) = frames {
        let _ = ROW_FRAMES.set(frames);
        static WAKE_TASK: OnceLock<()> = OnceLock::new();
        WAKE_TASK.get_or_init(|| {
            crate::hooks::frames::add_task(|_app, window| {
                // SAFETY: the watch chain runs on the client's UI thread, after a frame, with
                // its own window.
                unsafe { wake_on_frame(window) }
            });
        });
    }
    // SAFETY: forwarded from the caller's contract.
    let hook =
        unsafe { RowUiHook::new(memory, builders, frames, strings, settings, source, shared) };
    hooks.add(View::MessageRow, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::stand_in;
    use crate::hooks::message_row::ROW_MESSAGE_ID;

    const STATE: usize = 0x5000;
    const CX: usize = 0x6000;
    const ID: u64 = 1_576_002_719_922_262_037;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];

    #[derive(Default)]
    struct Words(HashMap<usize, u64>);

    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.chunks_mut(8).enumerate().all(|(i, chunk)| {
                self.0.get(&(addr + i * 8)).is_some_and(|word| {
                    chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
                    true
                })
            })
        }
    }

    struct Fixed(Option<Mark>, Option<MessageTranslation>, Option<u64>);
    impl RowSource for Fixed {
        fn mark(&self, id: u64) -> Option<Mark> {
            self.0.clone().filter(|_| id == ID)
        }
        fn translation(&self, id: u64) -> Option<MessageTranslation> {
            self.1.clone().filter(|_| id == ID)
        }
        fn channel(&self, id: u64) -> Option<u64> {
            self.2.filter(|_| id == ID)
        }
    }

    fn run(source: Fixed, shared: &Arc<Shared>) -> [u64; 4] {
        run_with(source, shared, RowSettings::default())
    }

    fn run_with(source: Fixed, shared: &Arc<Shared>, settings: RowSettings) -> [u64; 4] {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + ROW_MESSAGE_ID, ID);
        words.0.insert(CX + 8, (5u64 << 32) | 42);
        for (i, word) in ORIGINAL.into_iter().enumerate() {
            words.0.insert(at + i * 8, word);
        }
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test; no frames.
        let hook = unsafe {
            RowUiHook::new(
                words,
                stand_in::BUILDERS,
                None,
                Localizer::new("en"),
                settings,
                source,
                shared.clone(),
            )
        };
        hook.after(&RenderCall {
            view: View::MessageRow,
            out: at,
            state: STATE,
            window: 0,
            cx: CX,
        });
        out
    }

    fn written(calls: &[stand_in::Call]) -> Vec<String> {
        calls
            .iter()
            .filter_map(|call| match call {
                stand_in::Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// ShowTimeoutDuration's countdown: one request a row until the next second, however often
    /// the row is rendered, and none while the text is hidden.
    #[test]
    fn a_countdown_asks_for_the_next_second_once_per_row() {
        use crate::hooks::frames::tests::{Direct, frames, setup};
        struct TimedOut(bool);
        impl RowSource for TimedOut {
            fn mark(&self, _: u64) -> Option<Mark> {
                None
            }
            fn translation(&self, _: u64) -> Option<MessageTranslation> {
                None
            }
            fn channel(&self, _: u64) -> Option<u64> {
                None
            }
            fn extras(&self, _: u64, now_ms: i64) -> Extras {
                Extras {
                    timeout: Some(Timeout {
                        until_ms: now_ms + 60_000,
                        hover_only: self.0,
                    }),
                    ..Extras::default()
                }
            }
        }
        /// The row's words, and the window's list where it really is.
        struct Both(Words);
        impl Memory for Both {
            fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
                self.0.read(addr, buf) || (addr >= 0x1_0000 && Direct.read(addr, buf))
            }
        }
        // Not across a second, where a new request is right.
        while clock::subsec_ms() > 500 {
            std::thread::sleep(Duration::from_millis(50));
        }
        for (hover_only, asked) in [(false, 2), (true, 0)] {
            let (window, list, _items) = setup();
            let mut words = Words::default();
            words.0.insert(STATE + ROW_MESSAGE_ID, ID);
            words.0.insert(CX + 8, (5u64 << 32) | 42);
            words.0.insert(CX + 0x108, (5u64 << 32) | 43);
            // SAFETY: the stand-ins over buffers of this test.
            let hook = unsafe {
                RowUiHook::new(
                    Both(words),
                    stand_in::BUILDERS,
                    Some(frames()),
                    Localizer::new("en"),
                    RowSettings::default(),
                    TimedOut(hover_only),
                    Shared::new(true),
                )
            };
            for _ in 0..10 {
                for cx in [CX, CX + 0x100] {
                    let mut out = ORIGINAL;
                    hook.after(&RenderCall {
                        view: View::MessageRow,
                        out: (&raw mut out) as usize,
                        state: STATE,
                        window: window.0.as_ptr() as usize,
                        cx,
                    });
                    assert_ne!(out, ORIGINAL, "the text is drawn");
                }
            }
            assert_eq!(list.len, asked, "hover_only: {hover_only}");
        }
    }

    #[test]
    fn a_row_with_nothing_logged_or_translated_is_left_alone() {
        let shared = Shared::new(false);
        assert_eq!(run(Fixed(None, None, None), &shared), ORIGINAL);
        assert!(stand_in::take().is_empty());
    }

    /// Vencord's look (the owner's ruling on 2.0.101321, 2026-12-13): a deleted message keeps
    /// its place under a red tint painted over the row, with no "Deleted" line; the earlier
    /// versions of an edited one, where its text is not found in the row, go first under it, in
    /// the text column.
    #[test]
    fn a_deleted_row_is_tinted_over_and_edits_start_in_the_text_column() {
        use phoecord_plugins::message_logger::{Change, Version};
        let shared = Shared::new(false);
        let deleted = Mark {
            deleted: true,
            deleted_at: Some(1_796_207_460_000),
            channel_id: 9,
            ..Mark::default()
        };
        stand_in::take_raw();
        let out = run(Fixed(Some(deleted), None, None), &shared);
        assert_ne!(out, ORIGINAL);
        let text = written(&stand_in::take());
        assert!(
            text.iter().all(|t| !t.contains("Deleted")),
            "no line under it: {text:?}"
        );
        let tinted = stand_in::take_raw()
            .iter()
            .filter_map(|(style, _)| crate::hooks::style::stand_in::background_alpha(style))
            .any(|a| (a - row_ui::WASH).abs() < 1e-6);
        assert!(
            tinted,
            "a layer at Vencord's 15% (nothing moves without frames)"
        );
        let edited = Mark {
            channel_id: 9,
            changes: vec![Change {
                text: "helo".into(),
                removed: false,
                at: 1_796_205_600_000,
            }],
            current: Version {
                content: "hello".into(),
                at: None,
            },
            ..Mark::default()
        };
        let settings = RowSettings {
            text_column: 72.0,
            ..RowSettings::default()
        };
        run_with(Fixed(Some(edited), None, None), &shared, settings);
        assert_eq!(written(&stand_in::take())[0], "helo (edited)");
        assert!(
            stand_in::take_raw()
                .iter()
                .any(|(style, _)| crate::hooks::style::stand_in::padding_left(style) == Some(72.0)),
            "the lines start in the text column"
        );
    }

    /// `editStyle = "above"`: right above the body only for a message whose build added no
    /// author's name (no header: its body is its text); with a header, or not known, under the
    /// content, never over the name.
    #[test]
    fn above_goes_over_the_body_only_without_a_header() {
        assert!(above_over_body(Some(false)));
        assert!(!above_over_body(Some(true)));
        assert!(!above_over_body(None));
    }

    /// "Text (red text)" picked: a deleted row gets no red layer at all, neither the overlay's
    /// tint nor the cover (which drew the overlay in the text style, 1.2.0 to 1.3.6).
    #[test]
    fn only_the_overlay_style_covers_a_deleted_row() {
        let plan = |around| row_ui::RowPlan {
            around: Some(around),
            deleted: true,
            ..row_ui::RowPlan::default()
        };
        let text = plan(row_ui::Around {
            text: Some(row_ui::DELETED_RED),
            wash: None,
        });
        assert!(cover(&text).is_none(), "no cover in the text style");
        assert!(
            text.around.and_then(tint).is_none(),
            "no tint in the text style"
        );
        let overlay = plan(row_ui::Around {
            text: None,
            wash: Some((row_ui::DELETED_RED, row_ui::WASH)),
        });
        assert_eq!(cover(&overlay).map(|c| c.a), Some(COVER_ALPHA));
        let folded = row_ui::RowPlan {
            hide: true,
            ..overlay
        };
        assert!(cover(&folded).is_none(), "a folded row is not covered");
    }

    #[test]
    fn the_overlay_is_a_tint_and_the_text_style_a_wrapper() {
        let overlay = row_ui::Around {
            text: None,
            wash: Some((row_ui::DELETED_RED, row_ui::WASH)),
        };
        assert!(around_style(overlay).is_none(), "no wrapper behind the row");
        assert_eq!(tint(overlay).map(|c| c.a), Some(row_ui::WASH));
        let text = row_ui::Around {
            text: Some(row_ui::DELETED_RED),
            wash: None,
        };
        assert!(around_style(text).and_then(|s| s.text_color).is_some());
        assert!(tint(text).is_none());
    }

    #[test]
    fn a_translated_row_gets_its_quote_and_a_dismiss_that_notifies_the_row() {
        let shared = Shared::new(false);
        let shown = MessageTranslation::Translated {
            native: false,
            text: "Hello".into(),
            source_language: "French".into(),
        };
        let out = run(Fixed(None, Some(shown), Some(9)), &shared);
        assert_ne!(out, ORIGINAL);
        assert_eq!(
            written(&stand_in::take()),
            ["Hello", "Translated from French", "Copy", "Dismiss"]
        );
        let dismissed = Arc::new(Mutex::new(Vec::new()));
        let seen = dismissed.clone();
        let clicks = RowClicks::new(
            shared.clone(),
            |_, _| panic!("not a translate click"),
            move |id| seen.lock().unwrap().push(id),
        );
        let key = shared.lock().actions.key(&RowAction::Dismiss(ID));
        assert_eq!(clicks.press(key), Some((5u64 << 32) | 42));
        assert_eq!(*dismissed.lock().unwrap(), [ID]);
    }

    /// Memory of this test: the words of `Words`, and real buffers read as they are.
    struct Mixed {
        words: Words,
        buffers: Vec<(usize, usize)>,
    }

    impl Memory for Mixed {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            let inside = self
                .buffers
                .iter()
                .any(|&(at, len)| addr >= at && addr + buf.len() <= at + len);
            if !inside {
                return self.words.read(addr, buf);
            }
            // SAFETY: the range lies inside one of this test's live buffers.
            unsafe {
                std::ptr::copy_nonoverlapping(addr as *const u8, buf.as_mut_ptr(), buf.len())
            };
            true
        }
    }

    struct Pronounced;
    impl RowSource for Pronounced {
        fn mark(&self, _: u64) -> Option<Mark> {
            None
        }
        fn translation(&self, _: u64) -> Option<MessageTranslation> {
            None
        }
        fn channel(&self, _: u64) -> Option<u64> {
            None
        }
        fn extras(&self, _: u64, _: i64) -> Extras {
            Extras {
                pronouns: Some("he/him".into()),
                ..Extras::default()
            }
        }
        fn header(&self, id: u64) -> Option<Header> {
            (id == ID).then(|| Header {
                pronouns: "he/him".into(),
                guild: 1,
                author: 7,
                names: vec!["Bobby".into()],
            })
        }
    }

    /// The image of these tests: one vtable each for a `div` and a text leaf, as `[drop, size,
    /// align]`. One for all of them, since [`set_image`] keeps the first it is given.
    static TEST_IMAGE: [u64; 16] = {
        let mut image = [0u64; 16];
        image[1] = 0x108;
        image[2] = 8;
        image[9] = 0x40;
        image[10] = 8;
        image
    };

    /// Sets [`TEST_IMAGE`] as the client's image; the vtables of a `div` and of a text leaf.
    fn test_image() -> (u64, u64) {
        let base = TEST_IMAGE.as_ptr() as usize;
        set_image(base, 16 * 8);
        (base as u64, base as u64 + 0x40)
    }

    #[test]
    fn pronouns_go_after_the_name_and_the_line_under_is_left_out() {
        let base = TEST_IMAGE.as_ptr() as usize;
        let (div_vt, leaf_vt) = test_image();
        // The row: a root `div` whose second inline child is the name's leaf.
        let mut leaf = [0u64; 8];
        let name = b"Bobby";
        let mut s = [0u8; 24];
        s[0] = name.len() as u8;
        s[1..6].copy_from_slice(name);
        for (i, w) in s.chunks(8).enumerate() {
            leaf[2 + i] = u64::from_le_bytes(w.try_into().unwrap());
        }
        let mut root = vec![0u64; 0x108 / 8];
        let leaf_words = [0x77, leaf.as_ptr() as u64, leaf_vt, 0];
        root[0xe0 / 8..0xe0 / 8 + 4].copy_from_slice(&leaf_words);
        let mut out = [0x77, root.as_ptr() as u64, div_vt, 0];
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + ROW_MESSAGE_ID, ID);
        let memory = Mixed {
            words,
            buffers: vec![
                (base, 16 * 8),
                (leaf.as_ptr() as usize, 8 * 8),
                (root.as_ptr() as usize, 0x108),
                (at, 32),
            ],
        };
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test; no frames.
        let hook = unsafe {
            RowUiHook::new(
                memory,
                stand_in::BUILDERS.with_styling(stand_in::STYLING),
                None,
                Localizer::new("en"),
                RowSettings::default(),
                Pronounced,
                Shared::new(false),
            )
        };
        hook.after(&RenderCall {
            view: View::MessageRow,
            out: at,
            state: STATE,
            window: 0,
            cx: CX,
        });
        let calls = stand_in::take();
        assert_eq!(written(&calls), ["• he/him"]);
        // The leaf went into a new `div`, which took its slot.
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Push { child, .. } if *child == leaf_words))
        );
        assert_ne!(root[0xe0 / 8..0xe0 / 8 + 4], leaf_words);
        // Nothing else to draw: the row itself is left as it was.
        assert_eq!(out, [0x77, root.as_ptr() as u64, div_vt, 0]);
        assert!(HEADER_WORKS.load(Ordering::Relaxed));
    }

    /// The crash of 2026-12-16 ("must call prepaint before paint"): a deleted row's pictures
    /// are never moved out of the slots the client keeps them in. The red over them is the
    /// cover, a layer in PhoeCord's own root made when the row's render returns, and the
    /// client's element goes into that root whole.
    #[test]
    fn a_deleted_rows_pictures_stay_in_their_slots_under_the_cover() {
        let base = TEST_IMAGE.as_ptr() as usize;
        let (div_vt, leaf_vt) = test_image();
        // The row: a root `div` holding an element (a picture, or a video's poster) inline at
        // `+0xe0`, as the walk would find one.
        let picture = [0u64; 8];
        let mut root = vec![0u64; 0x108 / 8];
        let picture_words = [0x77, picture.as_ptr() as u64, leaf_vt, 0];
        root[0xe0 / 8..0xe0 / 8 + 4].copy_from_slice(&picture_words);
        let row = [0x77, root.as_ptr() as u64, div_vt, 0];
        let mut out = row;
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + ROW_MESSAGE_ID, ID);
        let memory = Mixed {
            words,
            buffers: vec![
                (base, 16 * 8),
                (picture.as_ptr() as usize, 8 * 8),
                (root.as_ptr() as usize, 0x108),
                (at, 32),
            ],
        };
        let deleted = Mark {
            deleted: true,
            deleted_at: Some(1_796_207_460_000),
            channel_id: 9,
            ..Mark::default()
        };
        stand_in::take();
        stand_in::take_raw();
        // SAFETY: the stand-in builders over buffers of this test; no frames.
        let hook = unsafe {
            RowUiHook::new(
                memory,
                stand_in::BUILDERS.with_styling(stand_in::STYLING),
                None,
                Localizer::new("en"),
                RowSettings::default(),
                Fixed(Some(deleted), None, None),
                Shared::new(false),
            )
        };
        hook.after(&RenderCall {
            view: View::MessageRow,
            out: at,
            state: STATE,
            window: 0,
            cx: CX,
        });
        let calls = stand_in::take();
        assert_eq!(
            root[0xe0 / 8..0xe0 / 8 + 4],
            picture_words,
            "the picture's slot is untouched"
        );
        assert!(
            !calls.iter().any(
                |c| matches!(c, stand_in::Call::Push { child, .. } if *child == picture_words)
            ),
            "the picture is pushed into nothing of PhoeCord's"
        );
        // The client's element went whole into PhoeCord's root, with the cover over it.
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Push { child, .. } if *child == row))
        );
        assert_ne!(out, row);
        let covered = stand_in::take_raw()
            .iter()
            .filter_map(|(style, _)| crate::hooks::style::stand_in::background_alpha(style))
            .any(|a| (a - COVER_ALPHA).abs() < 1e-6);
        assert!(covered, "the red cover is in the root");
    }

    struct Tinted;
    impl RowSource for Tinted {
        fn mark(&self, _: u64) -> Option<Mark> {
            None
        }
        fn translation(&self, _: u64) -> Option<MessageTranslation> {
            None
        }
        fn channel(&self, _: u64) -> Option<u64> {
            None
        }
        fn name_color(&self, id: u64) -> Option<(u32, Vec<String>)> {
            (id == ID).then(|| (0xff6666, vec!["Bobby".into()]))
        }
    }

    #[test]
    fn an_irc_colour_alone_moves_the_name_into_a_div_of_its_own() {
        let base = TEST_IMAGE.as_ptr() as usize;
        let (div_vt, leaf_vt) = test_image();
        let mut leaf = [0u64; 8];
        let name = b"Bobby";
        let mut s = [0u8; 24];
        s[0] = name.len() as u8;
        s[1..6].copy_from_slice(name);
        for (i, w) in s.chunks(8).enumerate() {
            leaf[2 + i] = u64::from_le_bytes(w.try_into().unwrap());
        }
        let mut root = vec![0u64; 0x108 / 8];
        let leaf_words = [0x77, leaf.as_ptr() as u64, leaf_vt, 0];
        root[0xe0 / 8..0xe0 / 8 + 4].copy_from_slice(&leaf_words);
        let mut out = [0x77, root.as_ptr() as u64, div_vt, 0];
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + ROW_MESSAGE_ID, ID);
        let memory = Mixed {
            words,
            buffers: vec![
                (base, 16 * 8),
                (leaf.as_ptr() as usize, 8 * 8),
                (root.as_ptr() as usize, 0x108),
                (at, 32),
            ],
        };
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test; no frames.
        let hook = unsafe {
            RowUiHook::new(
                memory,
                stand_in::BUILDERS.with_styling(stand_in::STYLING),
                None,
                Localizer::new("en"),
                RowSettings::default(),
                Tinted,
                Shared::new(false),
            )
        };
        hook.after(&RenderCall {
            view: View::MessageRow,
            out: at,
            state: STATE,
            window: 0,
            cx: CX,
        });
        let calls = stand_in::take();
        // Nothing is written after the name; the name alone went into the coloured `div`.
        assert!(written(&calls).is_empty());
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Push { child, .. } if *child == leaf_words))
        );
        assert_ne!(root[0xe0 / 8..0xe0 / 8 + 4], leaf_words);
    }

    #[test]
    fn a_late_answer_draws_its_row_again_once_and_not_before_its_time() {
        let now = Instant::now();
        let later = now + Duration::from_secs(60);
        for (id, at) in [(71, now), (71, now), (72, later), (71, later)] {
            redraw_at(id, at);
        }
        // (new data, look again)
        let due = |at| {
            let (mut landed, mut again) = take_redraws(at);
            landed.retain(|id| [71, 72].contains(id));
            again.retain(|id| [71, 72].contains(id));
            (landed, again)
        };
        assert_eq!(due(now), (vec![71], vec![]));
        assert_eq!(due(now), (vec![], vec![]));
        assert_eq!(due(later), (vec![], vec![72, 71]));
        for id in 0..2 * REDRAW_MAX as u64 {
            redraw_at(1_000 + id, later);
        }
        assert!(REDRAW.lock().unwrap().len() <= REDRAW_MAX);
        take_redraws(later);
    }

    #[test]
    fn a_drawn_row_without_an_entity_refreshes_the_window_for_new_data() {
        let shared = Shared::new(false);
        let mut inner = shared.lock();
        let now = Instant::now();
        inner.note_drawn(1);
        inner.note_drawn(2);
        inner.note_entity(2, 22);
        let done = inner.repaint_plan(&[2], &[], now);
        assert_eq!((done.entities, done.window), (vec![22], false));
        assert!(inner.repaint_plan(&[1], &[], now).window);
        assert_eq!(inner.repaint_plan(&[3], &[3], now), Repaint::default());
        // Rows drawn since push the oldest off the screen; a row drawn again stays.
        inner.note_drawn(1);
        for id in 10..10 + LATELY as u64 - 1 {
            inner.note_drawn(id);
        }
        assert_eq!(inner.drawn.len(), LATELY);
        assert!(inner.repaint_plan(&[1], &[], now).window);
        inner.note_drawn(9);
        assert!(!inner.repaint_plan(&[1], &[], now).window);
    }

    #[test]
    fn a_rows_look_again_is_taken_five_times_with_growing_pauses() {
        let shared = Shared::new(false);
        let mut inner = shared.lock();
        inner.note_drawn(1);
        let start = Instant::now();
        // Asked every second for two minutes, as a row that stays pending would.
        let refreshed: Vec<u64> = (0..120)
            .filter(|&s| {
                inner
                    .repaint_plan(&[], &[1], start + Duration::from_secs(s))
                    .window
            })
            .collect();
        assert_eq!(refreshed, [0, 2, 7, 17, 47]);
        // Too soon: asked again when the pause is over, not dropped.
        inner.retries.clear();
        inner.repaint_plan(&[], &[1], start);
        let soon = inner.repaint_plan(&[], &[1], start + Duration::from_secs(1));
        assert_eq!(soon.again, [(1, start + Duration::from_secs(2))]);
        // New data starts over.
        inner.retries.insert(1, (TRIES, start));
        assert!(!inner.repaint_plan(&[], &[1], start).window);
        inner.repaint_plan(&[1], &[], start);
        assert!(inner.repaint_plan(&[], &[1], start).window);
    }

    #[test]
    fn a_countdown_refreshes_once_a_second_only_while_its_row_is_drawn() {
        let mut ticks = Ticks::default();
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        assert!(!ticks.due(start), "no row drawn");
        ticks.drawn(start, Duration::from_millis(400));
        assert!(!ticks.due(ms(399)));
        assert!(ticks.due(ms(400)));
        assert!(
            !ticks.due(ms(5_000)),
            "not drawn since: off the screen or over"
        );
        ticks.drawn(ms(400), Duration::from_millis(10));
        assert!(!ticks.due(ms(500)), "at most one a second");
        assert!(ticks.due(ms(1_400)));
        ticks.drawn(ms(1_400), Duration::from_secs(1));
        assert!(!ticks.due(ms(4_000)), "drawn too long ago");
    }

    /// On 2.0.x the header is built of nodes during the row's render: the render says which
    /// message it is before the client's code runs, and the header gets IrcColors' colour and
    /// the pronouns of that message only.
    #[test]
    fn a_rows_render_names_its_message_to_the_header_nodes() {
        let mut words = Words::default();
        words.0.insert(STATE + ROW_MESSAGE_ID, ID);
        // SAFETY: the stand-in builders; `before` only reads the row's message id.
        let hook = unsafe {
            RowUiHook::new(
                words,
                stand_in::BUILDERS,
                None,
                Localizer::new("en"),
                RowSettings::default(),
                Pronounced,
                Shared::new(false),
            )
        };
        let call = RenderCall {
            view: View::MessageRow,
            out: 0,
            state: STATE,
            window: 0,
            cx: CX,
        };
        hook.before(&call);
        assert_eq!(header_nodes::rendering(), Some(ID));
        let pieces = header_nodes::take_pieces(&|m| header_decor(&Pronounced, m));
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].text, " • he/him");
        let done = header_nodes::leave().unwrap();
        assert_eq!((done.id, done.pronouns), (ID, true));
        assert_eq!(header_nodes::rendering(), None);
        // IrcColors' colour, nothing after the name; another message gets nothing.
        let of = |id| header_nodes::Message {
            id,
            ..header_nodes::Message::default()
        };
        let tinted = header_decor(&Tinted, &of(ID));
        assert_eq!(tinted.tint, Some(0xff6666));
        assert!(tinted.pieces.is_empty());
        assert!(header_decor(&Tinted, &of(ID + 1)).is_empty());
        // A row whose message is not read gets a frame that asks nothing.
        let unknown = RenderCall {
            state: STATE + 0x1000,
            ..call
        };
        hook.before(&unknown);
        assert_eq!(header_nodes::rendering(), None);
        assert_eq!(header_nodes::leave().map(|d| d.id), Some(0));
    }

    struct Coded;
    impl RowSource for Coded {
        fn mark(&self, _: u64) -> Option<Mark> {
            None
        }
        fn translation(&self, _: u64) -> Option<MessageTranslation> {
            None
        }
        fn channel(&self, _: u64) -> Option<u64> {
            None
        }
        fn extras(&self, _: u64, _: i64) -> Extras {
            Extras {
                code: Some((
                    vec![CodeBlock {
                        lang: "rust".into(),
                        code: "let a = 1;\n".into(),
                    }],
                    Look::default(),
                )),
                ..Extras::default()
            }
        }
    }

    #[test]
    fn a_code_block_is_coloured_in_the_clients_block_and_no_card_is_drawn() {
        let base = TEST_IMAGE.as_ptr() as usize;
        let (div_vt, leaf_vt) = test_image();
        // The block's leaf holds the code without its last line break.
        let mut leaf = [0u64; 8];
        let code = b"let a = 1;";
        let mut s = [0u8; 24];
        s[0] = code.len() as u8;
        s[1..1 + code.len()].copy_from_slice(code);
        for (i, w) in s.chunks(8).enumerate() {
            leaf[2 + i] = u64::from_le_bytes(w.try_into().unwrap());
        }
        let mut root = vec![0u64; 0x108 / 8];
        let leaf_words = [0x77, leaf.as_ptr() as u64, leaf_vt, 0];
        root[0xe0 / 8..0xe0 / 8 + 4].copy_from_slice(&leaf_words);
        let mut out = [0x77, root.as_ptr() as u64, div_vt, 0];
        let at = (&raw mut out) as usize;
        let mut words = Words::default();
        words.0.insert(STATE + ROW_MESSAGE_ID, ID);
        let memory = Mixed {
            words,
            buffers: vec![
                (base, 16 * 8),
                (leaf.as_ptr() as usize, 8 * 8),
                (root.as_ptr() as usize, 0x108),
                (at, 32),
            ],
        };
        stand_in::take();
        // SAFETY: the stand-in builders over buffers of this test; no frames.
        let hook = unsafe {
            RowUiHook::new(
                memory,
                stand_in::BUILDERS.with_styling(stand_in::STYLING),
                None,
                Localizer::new("en"),
                RowSettings::default(),
                Coded,
                Shared::new(false),
            )
        };
        hook.after(&RenderCall {
            view: View::MessageRow,
            out: at,
            state: STATE,
            window: 0,
            cx: CX,
        });
        let calls = stand_in::take();
        let text = written(&calls);
        assert!(text.contains(&"let".to_string()), "{text:?}");
        assert!(
            !text.contains(&"rust".to_string()),
            "no card with its language"
        );
        // The client's leaf went into a new `div`, and the slot now holds PhoeCord's column.
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Push { child, .. } if *child == leaf_words))
        );
        assert_ne!(root[0xe0 / 8..0xe0 / 8 + 4], leaf_words);
        // No card: the row itself is left as it was.
        assert_eq!(out, [0x77, root.as_ptr() as u64, div_vt, 0]);
    }

    #[test]
    fn a_history_click_opens_the_history_for_the_next_draw() {
        let shared = Shared::new(false);
        let clicks = RowClicks::new(shared.clone(), |_, _| (), |_| ());
        let key = shared.lock().actions.key(&RowAction::History(ID));
        assert_eq!(clicks.press(key), None, "never drawn: nothing to notify");
        assert!(shared.lock().state.open_history_contains(ID));
        assert_eq!(clicks.press(usize::MAX), None);
    }

    #[test]
    fn a_click_on_a_drawn_row_gives_its_entity_and_the_window_to_ask() {
        let shared = Shared::new(false);
        let clicks = RowClicks::new(shared.clone(), |_, _| (), |_| ());
        let key = shared.lock().actions.key(&RowAction::History(ID));
        {
            let mut inner = shared.lock();
            inner.note_entity(ID, 5 << 32 | 3);
            inner.window = 0x1234;
        }
        assert_eq!(clicks.press(key), Some(5 << 32 | 3));
        assert_eq!(clicks.window(), 0x1234);
    }

    /// The window of the last row drawn may be closed by the time a row in another is clicked:
    /// the frame is asked of the clicked one.
    #[cfg(native_hooks)]
    #[test]
    fn a_click_asks_the_window_it_was_made_in() {
        use crate::hooks::frames::tests::{frames, kept_window};
        let (last_drawn, last_drawn_asked) = kept_window();
        let (clicked, clicked_asked) = kept_window();
        let shared = Shared::new(false);
        let key = shared.lock().actions.key(&RowAction::History(ID));
        {
            let mut inner = shared.lock();
            inner.note_entity(ID, 5 << 32 | 3);
            inner.window = last_drawn;
        }
        let clicks = RowClicks::new(shared, |_, _| (), |_| ()).with_frames(Some(frames()));
        assert!(clicks.route());
        crate::hooks::click::stand_in::press(ROW_KEYS + key, clicked, 0xA9);
        assert_eq!((clicked_asked(), last_drawn_asked()), (1, 0));
    }

    /// P.8: the "Details" link under a rickroll opens AntiRickroll's window for that message.
    #[test]
    fn a_rickroll_details_click_goes_to_the_plugin() {
        let shared = Shared::new(false);
        let opened = Arc::new(Mutex::new(Vec::new()));
        let seen = opened.clone();
        let clicks = RowClicks::new(
            shared.clone(),
            |_, _| panic!("not a translate click"),
            |_| panic!("not a dismiss click"),
        )
        .with_rickroll(move |channel, message| seen.lock().unwrap().push((channel, message)));
        let key = shared.lock().actions.key(&RowAction::Rickroll {
            message: ID,
            channel: 9,
        });
        clicks.press(key);
        assert_eq!(*opened.lock().unwrap(), [(9, ID)]);
    }

    #[test]
    fn translation_and_edits_are_placed_directly_around_the_message_body_slot() {
        let base = TEST_IMAGE.as_ptr() as usize;
        let (div_vt, body_vt) = test_image();
        let layout = message_body::Layout {
            name: base + 0x50,
            name_len: 0x34,
            len: 0x10,
        };
        let mut body_data = [0u64; 8];
        body_data[layout.len / 8] = layout.name as u64;
        body_data[layout.len / 8 + 1] = layout.name_len as u64;
        let body_words = [0x77, body_data.as_ptr() as u64, body_vt, 0];

        let mut root = vec![0u64; 0x108 / 8];
        root[0xe0 / 8..0xe0 / 8 + 4].copy_from_slice(&body_words);
        let original_out = [0x77, root.as_ptr() as u64, div_vt, 0];
        let mut out = original_out;
        let at = (&raw mut out) as usize;

        let memory = Mixed {
            words: Words::default(),
            buffers: vec![
                (base, 16 * 8),
                (body_data.as_ptr() as usize, 8 * 8),
                (root.as_ptr() as usize, 0x108),
                (at, 32),
            ],
        };
        let hook = unsafe {
            RowUiHook::new(
                memory,
                stand_in::BUILDERS.with_styling(stand_in::STYLING),
                None,
                Localizer::new("en"),
                RowSettings::default(),
                Fixed(None, None, None),
                Shared::new(false),
            )
        };
        let shared = Shared::new(false);
        let mut inner = shared.lock();
        let Inner {
            motions, actions, ..
        } = &mut *inner;
        let tr = Localizer::new("en");
        let now = Instant::now();
        let time = |_: &str| None;
        let mut ctx = Ctx {
            motions,
            actions,
            now,
            tr: &tr,
            time: &time,
            clickable: true,
        };
        let shown = MessageTranslation::Translated {
            native: false,
            text: "Hello".into(),
            source_language: "Portuguese".into(),
        };
        let plan = row_ui::plan(
            &row_ui::Row {
                id: ID,
                mark: None,
                translation: Some(&shown),
                channel: Some(9),
                fake: None,
                rickroll: None,
                role_color: None,
            },
            &RowSettings {
                text_column: 72.0,
                ..RowSettings::default()
            },
            &RowState::default(),
            &mut ctx,
        );
        drop(inner);

        stand_in::take();
        stand_in::take_raw();
        let edits = Some(Node::text("helo (edited)", Tone::Muted, Size::Body));
        let (left_edits, left_tr) =
            hook.place_by_body_with(at, edits, plan.translation, 72.0, true, Some(layout));
        assert!(left_edits.is_none());
        assert!(left_tr.is_none());

        let calls = stand_in::take();
        let texts = written(&calls);
        assert_eq!(
            texts,
            [
                "helo (edited)",
                "Hello",
                "Translated from Portuguese",
                "Copy",
                "Dismiss"
            ]
        );
        // The body's slot now points at the wrapper column containing [edits, body, translation].
        assert_ne!(root[0xe0 / 8..0xe0 / 8 + 4], body_words);
        assert!(
            calls
                .iter()
                .any(|c| matches!(c, stand_in::Call::Push { child, .. } if *child == body_words))
        );
        // The outer row element itself was not replaced.
        assert_eq!(out, original_out);
        // Both children were indented into the text column.
        assert!(
            stand_in::take_raw()
                .iter()
                .filter(
                    |(style, _)| crate::hooks::style::stand_in::padding_left(style) == Some(72.0)
                )
                .count()
                >= 2
        );
    }

    #[test]
    fn a_colour_given_to_one_user_goes_before_everyones() {
        use phoecord_plugins::edit_users::{SETTING, shared_edits};
        const PLAIN: u64 = 900_000_000_000_000_101;
        const OVER: u64 = 900_000_000_000_000_102;
        const OTHER: u64 = 900_000_000_000_000_103;
        let mut config = phoecord_transport::config::Config::default();
        let line = |id: u64, over: bool| {
            format!(r#"{{"id":"{id}","color":"123456","overrideRoleColor":{over}}}"#)
        };
        let users = vec![line(PLAIN, false), line(OVER, true)];
        config
            .set_plugin_setting("edit_users", SETTING, users.into())
            .unwrap();
        start_edits(&config);
        assert_eq!(shared_edits().color(PLAIN), None, "off: nothing is read");
        config.set_enabled("edit_users", true).unwrap();
        start_edits(&config);
        let color = |edit_users: bool, irc_colors: bool, author: u64| {
            let plugins = Plugins {
                voice: false,
                latency: false,
                role_colors: false,
                irc_colors,
                edit_users,
            };
            plugins.header_color(&header_nodes::Message {
                id: 5,
                author: Some(author),
                guild: Some(Some(6)),
                ..Default::default()
            })
        };
        let plain = color(true, true, PLAIN);
        assert_eq!(
            (plain.tint, plain.keep_client_color),
            (Some(0x12_3456), true)
        );
        let over = color(true, false, OVER);
        assert_eq!(
            (over.tint, over.keep_client_color),
            (Some(0x12_3456), false)
        );
        assert_eq!(color(true, false, OTHER), HeaderColor::default());
        assert!(color(true, true, OTHER).tint.is_some(), "IrcColors' own");
        assert_eq!(color(false, false, OVER), HeaderColor::default());
    }
}
