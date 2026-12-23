//! MessageLogger: deleted messages stay on screen in red and edited messages keep their earlier
//! versions under them, as the reference mod `message-logger` does.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! Built on top of PhoeCord's earlier MessageLogger (adapted from the v0 implementation and Vencord's, Copyright
//! (c) Vendicated and contributors, GPL-3.0-or-later).
//!
//! # What it does (the reference mod behaviour)
//!
//! * A deleted message stays where it was: in red, with "Deleted · 12:34" under it. Its deletion
//!   never reaches the client (the reference mod drops `MESSAGE_DELETE`). A message you deleted yourself,
//!   which Phoenix takes off the screen before Discord confirms, comes back when the deletion
//!   arrives.
//! * An edited message keeps each earlier text under it, "old text · edited 12:34", oldest first,
//!   at most [`CHANGES_LIMIT`]; red too when the message was then deleted.
//! * An attachment an edit took off stays on the message, with "Removed a.png · 12:34" in its
//!   history (`keepAttachments`).
//! * A deleted message is put back into the history the client loads later (a closed channel, a
//!   restart with `keepAcrossRestarts`), at its place.
//! * The message menu has "Remove Deleted Message" (on a deleted message: takes it off the screen
//!   and out of the log) and "Clear Message Logs" (on any message it kept something of: after a
//!   confirmation, forgets everything, the saved history too).
//! * `keepAcrossRestarts` saves what it kept, per account, in the plugin's `kv.json` and loads it
//!   when that account signs in; `daysToKeep` days (0: until newer history pushes it out).
//! * The ignore settings apply to what is already kept as well: a message they now skip is shown
//!   plainly, and shown again when the setting is undone.
//!
//! Where it is drawn: in a launch where the loader's message row hook runs in the same process
//! ([`Marks::show_in_rows`]) the row draws the red text and the lines from [`Mark`], and the
//! message's text is left alone. Elsewhere (the proxy transport) the lines are written into the
//! message's text as Discord markup (`-# Deleted · <t:…:t>`), since nothing else reaches the
//! screen; red cannot be written into text. The client's editor starts from that text, so when
//! the user saves an edit of such a message the plugin takes its own lines off the `PATCH`
//! (`strip_edit`): the history is never sent to Discord.
//!
//! Note: the reference mod reads a message deleted before it saw it from Phoenix's own message
//! store (SQLite) and names mentions in the history from it; PhoeCord has no access to that store,
//! so such a deletion goes through (the log says why). The reference mod has no `messages.jsonl`: PhoeCord
//! keeps `write_log` and `phoecord log`. That file holds at most [`LOG_MAX`] bytes, the oldest lines
//! going first, and "Clear Message Logs" deletes it.
//!
//! Settings (`[plugins.message_logger]`), the reference mod keys, each also read under its earlier
//! PhoeCord or Vencord name when the new one is not set: `deleteStyle` (`off`, `overlay` or `text`; `off` keeps no deleted message, the others keep
//! it in that style; the earlier `keepDeleted` / `logDeletes` switch still counts, when
//! `deleteStyle` is unset, with false as `off`),
//! `editHistory` (`off`, `link`, `below` or `above`; when unset the earlier `keepEdits` /
//! `show_edits` switch, true, and the loader's `inlineEdits` / `editStyle` decide), `keepAttachments` (`logDeletedAttachments`, true),
//! `ignoreBots` (`ignore_bots`, true), `ignoreSelf` (`ignore_self`, false: your own deletions and
//! edits are kept), `ignoreUsers`, `ignoreChannels`, `ignoreGuilds` (ids separated by commas or
//! spaces), `keepAcrossRestarts` (false), `daysToKeep` (30); PhoeCord's own `cache_size` (5000
//! messages remembered before an edit or deletion) and `write_log` (true). Ephemeral messages are
//! never kept.

use phoecord_core::route::message_route_channel;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, LOCAL_DELETE_EVENT, Manifest, MenuEntry, MenuKind, Modal,
    ModalButton, ModalItem, Plugin, TIMER_EVENT, UiEvent, Val, Verdict,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// File name inside the plugin's data folder.
pub const LOG_FILE: &str = "messages.jsonl";
/// The reference mod red (`#F23F43`), as ARGB.
pub const RED: u32 = 0xFFF2_3F43;
/// Earlier versions kept per message.
pub const CHANGES_LIMIT: usize = 50;
/// Messages with a deletion or history kept.
const LOGGED_LIMIT: usize = 8192;
const DEFAULT_CACHE: usize = 5000;
const MIN_CACHE: usize = 100;
/// Saved rows per account and their size.
const SAVED_LIMIT: usize = 512;
const SAVED_CHARS: usize = 1_000_000;
const DAY_MS: u64 = 86_400_000;
/// The kv key of an account's saved history, and of the list of accounts that have one.
const SAVED: &str = "history:";
const SAVED_ACCOUNTS: &str = "history_accounts";
/// Saving waits this long so a burst of deletions writes `kv.json` once.
const SAVE_DELAY_MS: u64 = 2000;
const SAVE_TAG: &str = "save";
/// The timer that sends the bare updates of kept deletions ([`redraw_update`]).
const REDRAW_TAG: &str = "redraw";
/// How long after a kept deletion its bare update goes: after the loader's rows have the mark
/// (pushed over the proxy's pipe, apart from the gateway), so the row drawn again has it. Sent
/// with the deletion, the update could reach the client first, and the row was drawn again
/// without the mark and then never again (live on Linux 2.0.101321, 2026-12-15).
const REDRAW_DELAY_MS: u64 = 500;
/// A timer that has not fired this long after it was set never will: it came due while the plugin
/// was switched off. It is then set again; else what waits for it would wait, and pile up, for good.
const TIMER_LOST: Duration = Duration::from_secs(30);

fn timer_waits(set: Option<Instant>) -> bool {
    set.is_some_and(|at| at.elapsed() < TIMER_LOST)
}

/// The flag of a message only you see.
const EPHEMERAL: i64 = 1 << 6;
/// The flag of an interaction's "App is thinking..." placeholder: the answer replaces it.
const LOADING: i64 = 1 << 7;
/// The reference mod "Remove Deleted Message" and "Clear Message Logs".
pub const MENU_REMOVE_DELETED: &str = "remove_deleted_message";
/// P.101, as Vencord's "Clear Deleted Messages" in a user's menu: every kept deleted message of
/// that user in the channel the menu was opened from (all channels when it names none).
pub const MENU_CLEAR_DELETED: &str = "clear_deleted_messages";
/// The plugin's id, for the loader's hover button on a deleted row.
pub const PLUGIN_ID: &str = "message_logger";
pub const MENU_CLEAR_LOGS: &str = "clear_message_logs";
/// The confirmation of "Clear Message Logs".
const CONFIRM: &str = "clear_logs";
const CONFIRM_CLEAR: &str = "clear";
const CONFIRM_CANCEL: &str = "cancel";

/// What a message's own JSON carries that a kept copy never needs:
/// `member` would put stale roles back, the rest is never drawn from a kept copy.
const UNUSED_FIELDS: [&str; 10] = [
    "member",
    "reactions",
    "interaction",
    "interaction_metadata",
    "components",
    "resolved",
    "thread",
    "application",
    "activity",
    "call",
];
const UNUSED_AUTHOR_FIELDS: [&str; 5] = [
    "avatar_decoration_data",
    "collectibles",
    "clan",
    "primary_guild",
    "display_name_styles",
];

/// One earlier state of a message: its text before an edit, or the names of
/// the attachments an edit took off (`removed`), and when, in Unix milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub text: String,
    pub removed: bool,
    pub at: u64,
}

/// One state of a message's text, for the 2.3.4 row: the text and when it changed (ISO 8601).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Version {
    pub content: String,
    pub at: Option<String>,
}

/// An attachment an edit took off a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub id: u64,
    pub filename: String,
    pub url: String,
    pub content_type: Option<String>,
}

/// What the row of a message shows: deleted (red, "Deleted · time") and its history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    pub deleted: bool,
    /// When the deletion arrived, Unix milliseconds.
    pub deleted_at: Option<u64>,
    pub channel_id: u64,
    /// When the message was posted (ISO 8601).
    pub posted_at: Option<String>,
    /// The history lines, oldest first; empty with `keepEdits` off.
    pub changes: Vec<Change>,
    /// The text versions of `changes` (no attachment lines), for the older row.
    pub history: Vec<Version>,
    /// What it says now, or said when it was deleted.
    pub current: Version,
    /// Attachments edits took off (they stay on the message).
    pub removed_attachments: Vec<Attachment>,
    /// The names the author's header may show (server nickname, display name, username), for
    /// the row to put the earlier versions under the header.
    pub names: Vec<String>,
}

impl Mark {
    /// Whether the message had states before the oldest one logged.
    pub fn has_unlogged_versions(&self) -> bool {
        let oldest = self.history.first().unwrap_or(&self.current);
        self.posted_at.is_some() && oldest.at != self.posted_at
    }
}

/// A message kept with a deletion or a history.
#[derive(Clone, Debug)]
struct Logged {
    /// The message as it is now (or was when deleted), fields a copy never needs left out.
    msg: Val,
    changes: Vec<Change>,
    removed: Vec<Attachment>,
    deleted_at: Option<u64>,
}

impl Logged {
    fn new(msg: Val) -> Logged {
        Logged {
            msg,
            changes: Vec::new(),
            removed: Vec::new(),
            deleted_at: None,
        }
    }

    fn channel(&self) -> u64 {
        self.msg.id_at(&["channel_id"]).unwrap_or(0)
    }

    fn has_history(&self) -> bool {
        self.deleted_at.is_some() || !self.changes.is_empty()
    }

    fn last_at(&self) -> u64 {
        self.changes
            .iter()
            .map(|c| c.at)
            .chain(self.deleted_at)
            .max()
            .unwrap_or(0)
    }
}

struct CacheEntry {
    msg: Val,
    tick: u64,
}

/// A least-recently-used map of messages by id.
#[derive(Default)]
struct Lru {
    cap: usize,
    tick: u64,
    items: HashMap<u64, CacheEntry>,
    order: BTreeMap<u64, u64>,
}

impl Lru {
    fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
        self.evict();
    }

    fn evict(&mut self) {
        while self.items.len() > self.cap.max(1) {
            let Some((_, id)) = self.order.pop_first() else {
                break;
            };
            self.items.remove(&id);
        }
    }

    fn put(&mut self, id: u64, msg: Val) {
        self.tick += 1;
        if let Some(e) = self.items.get_mut(&id) {
            self.order.remove(&e.tick);
            e.tick = self.tick;
            e.msg = msg;
            self.order.insert(self.tick, id);
            return;
        }
        self.order.insert(self.tick, id);
        self.items.insert(
            id,
            CacheEntry {
                msg,
                tick: self.tick,
            },
        );
        self.evict();
    }

    fn get(&self, id: u64) -> Option<&Val> {
        self.items.get(&id).map(|e| &e.msg)
    }

    fn pop(&mut self, id: u64) -> Option<Val> {
        let e = self.items.remove(&id)?;
        self.order.remove(&e.tick);
        Some(e.msg)
    }
}

/// Direct messages and group chats (no `guild_id`) and servers' messages each get their own
/// least-recently-used map, so a busy server cannot push a DM's messages out of the cache before
/// they are deleted.
#[derive(Default)]
struct Cache {
    cap: usize,
    dm: Lru,
    guild: Lru,
}

impl Cache {
    fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
        self.dm.set_cap(cap);
        self.guild.set_cap(cap);
    }

    fn put(&mut self, id: u64, msg: Val) {
        // An update that leaves `guild_id` out of a server message must not move it to the DMs.
        if msg.get("guild_id").is_some() {
            self.dm.pop(id);
            self.guild.put(id, msg);
        } else if self.guild.items.contains_key(&id) {
            self.guild.put(id, msg);
        } else {
            self.dm.put(id, msg);
        }
    }

    fn get(&self, id: u64) -> Option<&Val> {
        self.guild.get(id).or_else(|| self.dm.get(id))
    }

    fn pop(&mut self, id: u64) -> Option<Val> {
        self.guild.pop(id).or_else(|| self.dm.pop(id))
    }
}

#[derive(Default)]
struct MarkMap {
    items: HashMap<u64, Mark>,
    /// The ids in `items`, the one set longest ago first.
    order: VecDeque<u64>,
    /// Who wrote them, for the entry in their menu ([`Marks::deleted_from`]).
    authors: HashMap<u64, u64>,
}

/// The deleted and edited messages by id, for a UI that marks their rows, as the settings show
/// them (a message the ignore settings skip has no mark).
#[derive(Default)]
pub struct Marks {
    map: Mutex<MarkMap>,
    /// How many UIs show the marks (the row hook in this process, or each loader subscribed to
    /// them over the proxy's pipe), so the messages' text need not.
    in_rows: AtomicUsize,
    /// How many clients keep your own deleted message on screen themselves (a loader whose
    /// pending-delete hook is in, the reference mod `pending_delete`): there the deletion of your own
    /// message is dropped like any other, never brought back as a new message.
    keeps_own: AtomicUsize,
    /// How many of those clients say which of your deletions they kept
    /// ([`Marks::note_client_kept`]); while one does, a deletion it did not report was taken off
    /// by the client after all (Shift+click on the trash button skips the pending delete the
    /// loader's hook keeps), so it is brought back like one the client removed.
    kept_reports: AtomicUsize,
    /// Your messages a client said it kept on screen, newest last.
    client_kept: Mutex<VecDeque<u64>>,
    /// The newest messages seen in each channel and not deleted since, for a client patch that
    /// must pick another message than a deleted one (`+:emoji:`, task 2.4.11).
    live: Mutex<HashMap<u64, BTreeSet<u64>>>,
    /// Messages taken off outside the plugin ([`Marks::take_off`]), which it has yet to forget.
    taken_off: Mutex<Vec<u64>>,
}

/// Live messages kept per channel, and channels kept.
const LIVE_PER_CHANNEL: usize = 64;
const LIVE_CHANNELS: usize = 256;

impl Marks {
    fn lock(&self) -> std::sync::MutexGuard<'_, MarkMap> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Says that a UI in this process now shows these marks. From then on the plugin keeping
    /// them no longer writes them into the messages' text.
    pub fn show_in_rows(&self) {
        self.in_rows.fetch_add(1, Ordering::AcqRel);
    }

    /// A UI that showed the marks is gone (a loader's push connection ended): when none is
    /// left, the text carries them again.
    pub fn rows_gone(&self) {
        let mut now = self.in_rows.load(Ordering::Acquire);
        while now > 0 {
            match self.in_rows.compare_exchange_weak(
                now,
                now - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(seen) => now = seen,
            }
        }
    }

    fn in_rows(&self) -> bool {
        self.rows() > 0
    }

    /// Says that a client now keeps your own deleted messages on screen (its pending-delete hook
    /// is in): their deletions are kept in place like anyone else's.
    pub fn client_keeps_own(&self) {
        self.keeps_own.fetch_add(1, Ordering::AcqRel);
    }

    /// A client that kept your own deleted messages is gone.
    pub fn own_keeper_gone(&self) {
        let mut now = self.keeps_own.load(Ordering::Acquire);
        while now > 0 {
            match self.keeps_own.compare_exchange_weak(
                now,
                now - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(seen) => now = seen,
            }
        }
    }

    /// Whether a client keeps your own deleted messages on screen itself.
    pub fn own_kept(&self) -> bool {
        self.keeps_own.load(Ordering::Acquire) > 0
    }

    /// A client that keeps your own deleted messages now says which ones it kept.
    pub fn kept_reports_on(&self) {
        self.kept_reports.fetch_add(1, Ordering::AcqRel);
    }

    /// A client that said which deletions it kept is gone.
    pub fn kept_reports_gone(&self) {
        // A compare-exchange loop: `fetch_update` is deprecated on new toolchains and its
        // replacement `try_update` is newer than the MSRV.
        let mut n = self.kept_reports.load(Ordering::Acquire);
        while n > 0 {
            match self.kept_reports.compare_exchange_weak(
                n,
                n - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(now) => n = now,
            }
        }
    }

    /// The client kept your message `id` on screen when you deleted it (its pending delete was
    /// given up).
    pub fn note_client_kept(&self, id: u64) {
        let mut kept = self.client_kept.lock().unwrap_or_else(|e| e.into_inner());
        if !kept.contains(&id) {
            kept.push_back(id);
            while kept.len() > 256 {
                kept.pop_front();
            }
        }
    }

    /// Whether the client kept your deleted message `id` on screen: it said so, or it keeps them
    /// all and says nothing of each (an older loader).
    pub fn own_kept_this(&self, id: u64) -> bool {
        self.own_kept()
            && (self.kept_reports.load(Ordering::Acquire) == 0
                || self
                    .client_kept
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&id))
    }

    /// How many UIs show the marks now (for the proxy's log).
    pub fn rows(&self) -> usize {
        self.in_rows.load(Ordering::Acquire)
    }

    /// Every mark with its id, the one set longest ago first: what the proxy pushes to the loader.
    pub fn all(&self) -> Vec<(u64, Mark)> {
        let map = self.lock();
        map.order
            .iter()
            .filter_map(|id| map.items.get(id).map(|m| (*id, m.clone())))
            .collect()
    }

    /// Puts a mark the proxy pushed (the loader's copy on the proxy transport).
    pub fn put(&self, id: u64, mark: Mark) {
        self.set(id, mark, LOGGED_LIMIT);
    }

    /// Takes away a mark the proxy no longer has.
    pub fn forget(&self, id: u64) {
        self.remove(id);
    }

    /// Another plugin took the kept message `id` off the screen (MessageClickActions): its mark
    /// goes, and MessageLogger forgets it at its next event, before a page of history could
    /// bring it back.
    pub fn take_off(&self, id: u64) {
        if self.remove(id).is_some() {
            let mut taken = self.taken_off.lock().unwrap_or_else(|e| e.into_inner());
            taken.push(id);
        }
    }

    fn taken_off(&self) -> Vec<u64> {
        std::mem::take(&mut *self.taken_off.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub fn get(&self, id: u64) -> Option<Mark> {
        self.lock().items.get(&id).cloned()
    }

    /// Whether `id` is a message kept after its deletion: the client's own logic must not pick
    /// it (edit-last, task 2.4.11), and "Remove Deleted Message" is drawn on it.
    pub fn is_deleted(&self, id: u64) -> bool {
        self.lock().items.get(&id).is_some_and(|mark| mark.deleted)
    }

    /// The marked messages of a channel, in no particular order.
    pub fn in_channel(&self, channel: u64) -> Vec<u64> {
        self.lock()
            .items
            .iter()
            .filter(|(_, mark)| mark.channel_id == channel)
            .map(|(&id, _)| id)
            .collect()
    }

    fn live(&self) -> std::sync::MutexGuard<'_, HashMap<u64, BTreeSet<u64>>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A message of `channel` the client holds.
    fn seen_live(&self, channel: u64, id: u64) {
        let mut live = self.live();
        let ids = live.entry(channel).or_default();
        ids.insert(id);
        while ids.len() > LIVE_PER_CHANNEL {
            ids.pop_first();
        }
        if live.len() > LIVE_CHANNELS {
            // The channel whose newest message is the oldest goes.
            let quiet = live
                .iter()
                .min_by_key(|(_, ids)| ids.last().copied().unwrap_or(0))
                .map(|(&c, _)| c);
            if let Some(c) = quiet {
                live.remove(&c);
            }
        }
    }

    /// A message was deleted (kept on screen or not): it is no longer a live one.
    fn forget_live(&self, id: u64) {
        for ids in self.live().values_mut() {
            ids.remove(&id);
        }
    }

    /// The newest message of `channel` older than `before` that the plugin saw and that is not
    /// deleted: what the client's `+:emoji:` reacts to instead of a deleted message (2.4.11).
    pub fn newest_live_before(&self, channel: u64, before: u64) -> Option<u64> {
        let candidates: Vec<u64> = self
            .live()
            .get(&channel)?
            .range(..before)
            .rev()
            .copied()
            .collect();
        candidates.into_iter().find(|&id| !self.is_deleted(id))
    }

    /// Every marked message, the one set longest ago first: what the loader's copy of the menu
    /// gate holds.
    pub fn ids(&self) -> Vec<u64> {
        self.lock().order.iter().copied().collect()
    }

    /// Every message marked deleted.
    pub fn deleted_ids(&self) -> Vec<u64> {
        let map = self.lock();
        map.order
            .iter()
            .copied()
            .filter(|id| map.items.get(id).is_some_and(|m| m.deleted))
            .collect()
    }

    /// Whose deleted messages are kept, as the menu gate has them
    /// ([`pair`](crate::menu_gate::pair) of the author and the channel, and of the author and 0).
    pub fn deleted_from(&self) -> Vec<u64> {
        let map = self.lock();
        let mut out = Vec::new();
        for id in &map.order {
            if let (Some(mark), Some(&author)) = (map.items.get(id), map.authors.get(id))
                && mark.deleted
            {
                out.push(crate::menu_gate::pair(author, mark.channel_id));
                out.push(crate::menu_gate::pair(author, 0));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Says who wrote message `id`, before its mark is set.
    fn set_author(&self, id: u64, author: Option<u64>) {
        if let Some(author) = author {
            self.lock().authors.insert(id, author);
        }
    }

    fn remove(&self, id: u64) -> Option<Mark> {
        let mark = {
            let mut map = self.lock();
            map.authors.remove(&id);
            let mark = map.items.remove(&id)?;
            map.order.retain(|&known| known != id);
            mark
        };
        crate::menu_gate::changed();
        Some(mark)
    }

    /// Replace the mark of `id`, keeping at most `cap` marks.
    fn set(&self, id: u64, mark: Mark, cap: usize) {
        let mut map = self.lock();
        if map.items.get(&id) == Some(&mark) {
            return;
        }
        if map.items.insert(id, mark).is_some() {
            map.order.retain(|&known| known != id);
        }
        map.order.push_back(id);
        while map.items.len() > cap {
            let Some(oldest) = map.order.pop_front() else {
                break;
            };
            map.items.remove(&oldest);
            map.authors.remove(&oldest);
        }
        drop(map);
        crate::menu_gate::changed();
    }

    /// Every mark goes.
    pub fn clear(&self) {
        let mut map = self.lock();
        map.items.clear();
        map.order.clear();
        map.authors.clear();
        drop(map);
        crate::menu_gate::changed();
    }
}

/// The marks of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_marks() -> Arc<Marks> {
    static SHARED: OnceLock<Arc<Marks>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// Whether deleted messages are kept. `deleteStyle` (`off`, `overlay`, `text`) decides when it is
/// set to one of those; otherwise the earlier switch (`keepDeleted`, `logDeletes`) does, so a
/// config saved with the switch off stays off.
fn keeps_deleted(style: Option<&str>, legacy_switch: bool) -> bool {
    match style.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("off") => false,
        Some("overlay" | "text") => true,
        _ => legacy_switch,
    }
}

/// Whether edit history is kept. `editHistory` (`off`, `link`, `below`, `above`) decides when it
/// is set to one of those; otherwise the earlier `keepEdits` / `show_edits` switch does.
fn keeps_edits(history: Option<&str>, legacy_switch: bool) -> bool {
    match history.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("off") => false,
        Some("link" | "below" | "above") => true,
        _ => legacy_switch,
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    cache_size: usize,
    keep_deleted: bool,
    keep_edits: bool,
    keep_attachments: bool,
    ignore_bots: bool,
    ignore_self: bool,
    ignore_users: Vec<u64>,
    ignore_channels: Vec<u64>,
    ignore_guilds: Vec<u64>,
    keep_across_restarts: bool,
    days_to_keep: u64,
    write_log: bool,
}

impl Settings {
    fn read(host: &dyn Host) -> Settings {
        // The reference mod key, else the earlier PhoeCord or Vencord one, else the default.
        let flag = |keys: &[&str], d: bool| {
            keys.iter()
                .find_map(|k| host.setting(k).and_then(|v| v.as_bool()))
                .unwrap_or(d)
        };
        let ids = |k: &str| -> Vec<u64> {
            host.setting(k)
                .and_then(|v| v.as_str().map(str::to_string))
                .map(|text| {
                    text.split(|c: char| !c.is_ascii_digit())
                        .filter_map(|part| part.parse().ok())
                        .collect()
                })
                .unwrap_or_default()
        };
        let number = |k: &str| {
            host.setting(k).and_then(|v| {
                v.as_i64().or_else(|| match &v {
                    Val::Float(f) if f.is_finite() => Some(f.floor() as i64),
                    _ => None,
                })
            })
        };
        Settings {
            cache_size: number("cache_size")
                .map_or(DEFAULT_CACHE, |n| (n.max(0) as usize).max(MIN_CACHE)),
            keep_deleted: keeps_deleted(
                host.setting("deleteStyle")
                    .and_then(|v| v.as_str().map(str::to_string))
                    .as_deref(),
                flag(&["keepDeleted", "logDeletes"], true),
            ),
            keep_edits: keeps_edits(
                host.setting("editHistory")
                    .and_then(|v| v.as_str().map(str::to_string))
                    .as_deref(),
                flag(&["keepEdits", "show_edits"], true),
            ),
            keep_attachments: flag(&["keepAttachments", "logDeletedAttachments"], true),
            ignore_bots: flag(&["ignoreBots", "ignore_bots"], true),
            ignore_self: flag(&["ignoreSelf", "ignore_self"], false),
            ignore_users: ids("ignoreUsers"),
            ignore_channels: ids("ignoreChannels"),
            ignore_guilds: ids("ignoreGuilds"),
            keep_across_restarts: flag(&["keepAcrossRestarts"], false),
            days_to_keep: number("daysToKeep").map_or(30, |n| n.max(0) as u64),
            write_log: flag(&["write_log"], true),
        }
    }

    /// The oldest change time saved history keeps (0: everything).
    fn cutoff(&self, now: u64) -> u64 {
        if self.days_to_keep > 0 {
            now.saturating_sub(self.days_to_keep.saturating_mul(DAY_MS))
        } else {
            0
        }
    }
}

/// Why a message is not kept or not shown (the setting's name), or `None`. The reference mod's
/// `excluded_entry`: under `ignoreSelf` a message whose author or account is not known is
/// skipped, since it may be yours. `accounts` are all of yours: with two signed in, each sees what
/// the other writes.
fn skip_reason(
    s: &Settings,
    accounts: &[u64],
    msg: &Val,
    guild: Option<u64>,
) -> Option<&'static str> {
    let author = msg.id_at(&["author", "id"]);
    let listed = |ids: &[u64], id: Option<u64>| id.is_some_and(|i| ids.contains(&i));
    let others = !accounts.is_empty() && author.is_some_and(|a| !accounts.contains(&a));
    if s.ignore_self && !others {
        Some("ignoreSelf")
    } else if s.ignore_bots && msg.at(&["author", "bot"]).and_then(Val::as_bool) == Some(true) {
        Some("ignoreBots")
    } else if listed(&s.ignore_users, author) {
        Some("ignoreUsers")
    } else if listed(&s.ignore_channels, msg.id_at(&["channel_id"])) {
        Some("ignoreChannels")
    } else if listed(&s.ignore_guilds, guild) {
        Some("ignoreGuilds")
    } else {
        None
    }
}

/// A message's text: JSON strings and ETF binaries both.
fn content_of(msg: &Val) -> Option<String> {
    match msg.get("content")? {
        Val::Bin(b) | Val::Charlist(b) => Some(String::from_utf8_lossy(b).into_owned()),
        v => v.as_str().map(str::to_string),
    }
}

/// `text` in the same shape as `like` (a binary stays a binary).
fn like(like: &Val, text: &str) -> Val {
    match like {
        Val::Bin(_) => Val::Bin(text.as_bytes().to_vec()),
        v => v.str_like(text),
    }
}

/// `2026-11-23T12:00:00Z` from unix seconds (civil-from-days, no time crate needed).
pub fn rfc3339(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn attachments_of(msg: &Val) -> Vec<Attachment> {
    msg.get("attachments")
        .map(Val::as_list)
        .unwrap_or_default()
        .iter()
        .filter_map(|a| {
            Some(Attachment {
                id: a.id_at(&["id"])?,
                filename: a.str_at(&["filename"]).unwrap_or_default().to_string(),
                url: a.str_at(&["url"]).unwrap_or_default().to_string(),
                content_type: a.str_at(&["content_type"]).map(str::to_string),
            })
        })
        .collect()
}

/// The attachments of `old` that `new` no longer has; none when `new` does not list any (a
/// partial update).
fn taken_away(old: &Val, new: &Val) -> Vec<Attachment> {
    let Some(kept) = new.get("attachments") else {
        return Vec::new();
    };
    let kept: Vec<u64> = kept
        .as_list()
        .iter()
        .filter_map(|a| a.id_at(&["id"]))
        .collect();
    attachments_of(old)
        .into_iter()
        .filter(|a| !kept.contains(&a.id))
        .collect()
}

/// The names `msg`'s header may show its author under: the server nickname, the display name
/// and the username, each once.
fn author_names(msg: &Val) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for path in [
        &["member", "nick"][..],
        &["author", "global_name"][..],
        &["author", "username"][..],
    ] {
        if let Some(name) = msg.str_at(path).filter(|n| !n.is_empty())
            && !names.iter().any(|n| n == name)
        {
            names.push(name.to_string());
        }
    }
    names
}

/// A copy of `msg` without what a kept copy never draws, here and in the
/// message it replies to.
fn slim(msg: &Val) -> Val {
    fn strip(v: &mut Val, author: bool) {
        let keys: &[&str] = if author {
            &UNUSED_AUTHOR_FIELDS
        } else {
            &UNUSED_FIELDS
        };
        for key in keys {
            v.remove(key);
        }
    }
    let mut copy = msg.clone();
    strip(&mut copy, false);
    if let Some(author) = copy.get_mut("author") {
        strip(author, true);
    }
    if let Some(parent) = copy.get_mut("referenced_message") {
        strip(parent, false);
        if let Some(author) = parent.get_mut("author") {
            strip(author, true);
        }
    }
    copy
}

/// A message PhoeCord shows again (kept after a deletion, restored into a history page, put
/// back, sent in an update) must never make the client notify or count a mention: the client
/// pings from `mentions`, `mention_roles` and `mention_everyone`, so they go, here and in the
/// message it replies to. The text keeps its `<@id>` pictures; no visible flag is added.
fn inert(msg: &mut Val) {
    for key in ["mentions", "mention_roles"] {
        msg.set(key, Val::List(Vec::new()));
    }
    msg.set("mention_everyone", Val::Bool(false));
    msg.remove("mention_channels");
    if let Some(parent) = msg.get_mut("referenced_message") {
        inert(parent);
    }
}

/// `text` with Discord's markdown and token characters escaped, for file
/// names shown as they are.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\*_~|`<>[]#-:@".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `text` then `note`: on a line of its own after a heading, subtext or code
/// block, which would otherwise draw it in their style.
fn after(text: &str, note: &str) -> String {
    let last = text.lines().last().unwrap_or_default().trim();
    if last.starts_with('#') || last.starts_with("-# ") || last.ends_with("```") {
        format!("{text}\n{note}")
    } else {
        format!("{text} · {note}")
    }
}

/// A Discord timestamp of `ms` in the reader's own time zone, as the reference mod writes it.
fn stamp(ms: u64) -> String {
    format!("<t:{}:t>", ms / 1000)
}

/// The history as Discord markup, one line per change, each a
/// subtext line when it is one line of plain text.
fn history_markup(host: &dyn Host, changes: &[Change]) -> String {
    changes
        .iter()
        .map(|change| {
            let at = stamp(change.at);
            if change.removed {
                format!(
                    "-# {}",
                    host.t(
                        "note-removed",
                        &[("files", &escape(&change.text)), ("time", &at)]
                    )
                )
            } else if change.text.trim().is_empty() {
                let empty = host.t("note-empty", &[]);
                format!(
                    "-# {}",
                    after(&empty, &host.t("note-edited", &[("time", &at)]))
                )
            } else {
                let note = host.t("note-edited", &[("time", &at)]);
                let line = after(&change.text, &note);
                if change.text.contains('\n') || change.text.contains("```") {
                    line
                } else {
                    format!("-# {line}")
                }
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Replace the event name and data of a gateway frame, keeping everything else (`s`, `op`).
fn rewrite(payload: &mut Val, name: &str, data: Val) {
    let t = payload
        .get("t")
        .map(|v| v.str_like(name))
        .unwrap_or_else(|| Val::Str(name.into()));
    payload.set("t", t);
    payload.set("d", data);
}

fn frame_like(template: &Val, name: &str, data: Val) -> Val {
    let mut p = template.clone();
    rewrite(&mut p, name, data);
    p
}

/// A bare `MESSAGE_UPDATE` of a message the rows mark deleted (sent by `redraw_soon`): its id, channel, server and its
/// unchanged text, as Discord's own partial updates (an embed's) carry only what they change.
/// The client takes the message as changed and lays its body out again, which is when the
/// loader's body colour hook paints the deleted text red; a dropped deletion alone changes
/// nothing for the client, so the text stayed in the client's colour (live on Linux 2.0.101321,
/// 2026-12-15: only a message edited before its deletion turned red).
fn redraw_update(msg: &Val) -> Option<Val> {
    let id = msg.id_at(&["id"])?;
    let channel = msg.id_at(&["channel_id"])?;
    let text = |v: u64| Val::Str(v.to_string());
    let mut d = vec![
        (Val::Str("id".into()), text(id)),
        (Val::Str("channel_id".into()), text(channel)),
    ];
    if let Some(guild) = msg.id_at(&["guild_id"]) {
        d.push((Val::Str("guild_id".into()), text(guild)));
    }
    if let Some(content) = msg.get("content") {
        d.push((Val::Str("content".into()), content.clone()));
    }
    Some(local_frame("MESSAGE_UPDATE", Val::Map(d)))
}

fn local_frame(name: &str, data: Val) -> Val {
    Val::Map(vec![
        (Val::Str("op".into()), Val::Int(0)),
        (Val::Str("t".into()), Val::Str(name.into())),
        (Val::Str("d".into()), data),
    ])
}

/// Gateway events the plugin reacts to.
fn wants_dispatch(name: &str) -> bool {
    matches!(
        name,
        "MESSAGE_CREATE"
            | "MESSAGE_UPDATE"
            | "MESSAGE_DELETE"
            | "MESSAGE_DELETE_BULK"
            | "READY"
            | LOCAL_DELETE_EVENT
            | TIMER_EVENT
    )
}

/// `GET /channels/{id}/messages`: history the client loaded, which we learn from.
/// `PATCH /channels/{channel}/messages/{id}`, the client saving an edit: the message's id.
fn edit_route(method: &str, route: &str) -> Option<u64> {
    if method != "PATCH" {
        return None;
    }
    match route
        .trim_matches('/')
        .split('/')
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["channels", _, "messages", id] => id.parse().ok(),
        _ => None,
    }
}

/// `typed` without the lines `added` wrote under a message's text: the whole block when the user
/// left it as it was, else every trailing line that is one of its stamped lines (the user
/// deleted some). `None` when there is nothing to take off.
fn without_added(typed: &str, added: &str) -> Option<String> {
    let trimmed = typed.trim_end();
    if let Some(text) = trimmed.strip_suffix(added) {
        let text = text.strip_suffix('\n').unwrap_or(text);
        return Some(text.trim_end().to_string());
    }
    let ours: HashSet<&str> = added.lines().filter(|l| l.contains("<t:")).collect();
    let mut lines: Vec<&str> = trimmed.lines().collect();
    let before = lines.len();
    while lines
        .last()
        .is_some_and(|l| l.trim().is_empty() || ours.contains(l.trim_end()))
    {
        lines.pop();
    }
    (lines.len() != before).then(|| lines.join("\n").trim_end().to_string())
}

/// `POST /channels/{id}/messages`, the client sending a message.
fn send_route(method: &str, route: &str) -> bool {
    method == "POST"
        && matches!(
            route.trim_matches('/').split('/').collect::<Vec<_>>().as_slice(),
            ["channels", c, "messages"] if c.parse::<u64>().is_ok()
        )
}

fn wants_history(method: &str, route: &str) -> bool {
    method == "GET"
        && route.trim_end_matches('/').ends_with("/messages")
        && message_route_channel(route).is_some()
}

#[derive(Default)]
struct State {
    cache: Cache,
    /// Messages kept with a deletion or a history.
    logged: HashMap<u64, Logged>,
    /// Messages the client removed itself when you deleted them (the request left; Discord has
    /// not confirmed yet): the confirmation must bring them back, not update them.
    dropped: VecDeque<u64>,
    /// The newest message id seen per channel.
    newest: BTreeMap<u64, u64>,
    /// Accounts whose saved history was read in this run.
    loaded: HashSet<u64>,
    /// Saved history was erased in this run because `keepAcrossRestarts` is off.
    erased: bool,
    /// The settings the marks were last made with, and the account.
    shown_with: Option<(Settings, Vec<u64>)>,
    /// Since when a save waits for [`SAVE_TAG`].
    save_pending: Option<Instant>,
    /// Bare updates waiting for [`REDRAW_TAG`].
    redraw: Vec<Val>,
    /// When the timer for them was last set.
    redraw_set: Option<Instant>,
}

impl State {
    /// Drops the oldest eighth of the logged messages.
    fn evict(&mut self) {
        if self.logged.len() < LOGGED_LIMIT {
            return;
        }
        let mut ids: Vec<(u64, u64)> = self
            .logged
            .iter()
            .map(|(id, e)| (e.last_at(), *id))
            .collect();
        ids.sort_unstable();
        for (_, id) in ids.into_iter().take(LOGGED_LIMIT / 8) {
            self.logged.remove(&id);
        }
    }

    /// The message as last seen, logged or only cached.
    fn known(&self, id: u64) -> Option<&Val> {
        self.logged.get(&id).map(|e| &e.msg).or(self.cache.get(id))
    }
}

pub struct MessageLogger {
    manifest: Manifest,
    state: Mutex<State>,
    marks: Arc<Marks>,
    /// Messages sent to the client with their lines written into the text, before a row drew
    /// the marks: [`Self::unline`] sends them again without, once the rows do.
    lined: Mutex<BTreeSet<u64>>,
    /// Lines written to [`LOG_FILE`] in this run: every [`LOG_CHECK`]th looks at its size.
    written: AtomicUsize,
}

/// The most [`LOG_FILE`] holds, and after how many lines that is checked.
const LOG_MAX: u64 = 16 * 1024 * 1024;
const LOG_CHECK: usize = 200;

impl MessageLogger {
    pub fn new() -> MessageLogger {
        MessageLogger::with_marks(Arc::default())
    }

    /// The plugin, recording what it shows in `marks`.
    pub fn with_marks(marks: Arc<Marks>) -> MessageLogger {
        MessageLogger {
            lined: Mutex::default(),
            written: AtomicUsize::new(0),
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "MessageLogger",
                    env!("CARGO_PKG_VERSION"),
                    "Keeps deleted messages and edit history",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("MessageLogger".into());
                m.menu = vec![
                    MenuEntry::new(MENU_REMOVE_DELETED, "menu-remove-deleted").with_icon("Trash"),
                    MenuEntry::new(MENU_CLEAR_LOGS, "menu-clear-logs").with_icon("Trash"),
                    MenuEntry::new(MENU_CLEAR_DELETED, "menu-clear-deleted")
                        .with_icon("Trash")
                        .in_menu(MenuKind::User),
                ];
                m
            },
            state: Mutex::default(),
            marks,
        }
    }
}

impl Default for MessageLogger {
    fn default() -> Self {
        Self::new()
    }
}

impl MessageLogger {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn guild_of(host: &dyn Host, msg: &Val) -> Option<u64> {
        msg.id_at(&["guild_id"]).or_else(|| {
            msg.id_at(&["channel_id"])
                .and_then(|c| host.channel_guild(c))
        })
    }

    /// Why `msg` is skipped, with the account of `host`.
    fn skip(host: &dyn Host, s: &Settings, msg: &Val) -> Option<&'static str> {
        skip_reason(s, &host.self_ids(), msg, Self::guild_of(host, msg))
    }

    /// The mark of a logged message as the settings show it; `None` when they skip it.
    fn mark_of(host: &dyn Host, s: &Settings, e: &Logged) -> Option<Mark> {
        if Self::skip(host, s, &e.msg).is_some() {
            return None;
        }
        let changes = if s.keep_edits {
            e.changes.clone()
        } else {
            Vec::new()
        };
        if e.deleted_at.is_none() && changes.is_empty() {
            return None;
        }
        let history = changes
            .iter()
            .filter(|c| !c.removed)
            .map(|c| Version {
                content: c.text.clone(),
                at: Some(rfc3339(c.at / 1000)),
            })
            .collect();
        let at = e
            .msg
            .str_at(&["edited_timestamp"])
            .or_else(|| e.msg.str_at(&["timestamp"]));
        Some(Mark {
            deleted: e.deleted_at.is_some(),
            deleted_at: e.deleted_at,
            channel_id: e.channel(),
            posted_at: e.msg.str_at(&["timestamp"]).map(str::to_string),
            changes,
            history,
            current: Version {
                content: content_of(&e.msg).unwrap_or_default(),
                at: at.map(str::to_string),
            },
            removed_attachments: e.removed.clone(),
            names: author_names(&e.msg),
        })
    }

    /// Puts the mark of `id` as the settings show it.
    fn sync_mark(&self, host: &dyn Host, s: &Settings, st: &State, id: u64) {
        match st.logged.get(&id).and_then(|e| Self::mark_of(host, s, e)) {
            Some(mark) => {
                let author = st
                    .logged
                    .get(&id)
                    .and_then(|e| e.msg.id_at(&["author", "id"]));
                self.marks.set_author(id, author);
                self.marks.set(id, mark, LOGGED_LIMIT);
            }
            None => {
                self.marks.remove(id);
            }
        }
    }

    /// Every mark made again, when the settings or the account changed: an ignore setting
    /// turned on hides what is kept, turned off shows it again (the reference mod re-checks each render).
    fn refresh(&self, host: &mut dyn Host, s: &Settings, st: &mut State) {
        // Every account, not the event's own: with two connected that one changes with each event.
        let now = (s.clone(), host.self_ids());
        if st.shown_with.as_ref() == Some(&now) {
            return;
        }
        let before = st.shown_with.replace(now);
        if let Some((old, _)) = &before
            && old.keep_across_restarts != s.keep_across_restarts
        {
            if s.keep_across_restarts {
                self.save_soon(host, st);
            } else {
                Self::erase(host, st);
            }
        }
        self.marks.clear();
        let ids: Vec<u64> = st.logged.keys().copied().collect();
        for id in ids {
            self.sync_mark(host, s, st, id);
        }
    }

    /// Reads the saved history of the account signed in, once per account.
    fn load(&self, host: &mut dyn Host, s: &Settings, st: &mut State) {
        if !s.keep_across_restarts {
            if !st.erased {
                st.erased = true;
                Self::erase(host, st);
            }
            // An account first seen later in the run (READY, a switch) loses its saved copy too.
            if let Some(account) = host.self_id()
                && st.loaded.insert(account)
                && host.kv_get(&format!("{SAVED}{account}")).is_some()
            {
                host.kv_set(&format!("{SAVED}{account}"), Val::Null);
            }
            return;
        }
        let Some(account) = host.self_id() else {
            return;
        };
        if !st.loaded.insert(account) {
            return;
        }
        let Some(rows) = host.kv_get(&format!("{SAVED}{account}")) else {
            return;
        };
        let oldest = s.cutoff(now_ms());
        let mut added = Vec::new();
        for row in rows.as_list() {
            let (Some(id), Some(msg)) = (row.id_at(&["id"]), row.get("msg")) else {
                continue;
            };
            if st.logged.contains_key(&id) || msg.id_at(&["id"]) != Some(id) {
                continue;
            }
            let changes: Vec<Change> = row
                .get("changes")
                .map(Val::as_list)
                .unwrap_or_default()
                .iter()
                .filter_map(|c| {
                    Some(Change {
                        text: c.str_at(&["text"]).unwrap_or_default().to_string(),
                        removed: c.get("removed").and_then(Val::as_bool).unwrap_or(false),
                        at: c.get("at").and_then(Val::as_i64).filter(|at| *at > 0)? as u64,
                    })
                })
                .collect();
            let removed = row
                .get("removed")
                .map(|r| {
                    attachments_of(&Val::Map(vec![(Val::Str("attachments".into()), r.clone())]))
                })
                .unwrap_or_default();
            let e = Logged {
                msg: msg.clone(),
                changes,
                removed,
                deleted_at: row
                    .get("deleted_at")
                    .and_then(Val::as_i64)
                    .map(|t| t as u64),
            };
            if !e.has_history() || e.last_at() < oldest {
                continue;
            }
            st.cache.pop(id);
            st.logged.insert(id, e);
            added.push(id);
        }
        st.evict();
        for id in &added {
            self.sync_mark(host, s, st, *id);
        }
        if !added.is_empty() {
            host.log(&format!(
                "message_logger: {} kept messages of account {account} read back",
                added.len()
            ));
        }
    }

    /// Every account's saved history goes: the accounts listed as having
    /// one, and the one signed in.
    fn erase(host: &mut dyn Host, st: &mut State) {
        let mut accounts: Vec<u64> = host
            .kv_get(SAVED_ACCOUNTS)
            .map(|v| v.as_list().iter().filter_map(Val::snowflake).collect())
            .unwrap_or_default();
        accounts.extend(host.self_id());
        for a in accounts {
            if host.kv_get(&format!("{SAVED}{a}")).is_some() {
                host.kv_set(&format!("{SAVED}{a}"), Val::Null);
            }
        }
        if host
            .kv_get(SAVED_ACCOUNTS)
            .is_some_and(|v| !v.as_list().is_empty())
        {
            host.kv_set(SAVED_ACCOUNTS, Val::List(Vec::new()));
        }
        st.loaded.clear();
    }

    /// The messages that went to the client with their lines written into the text, sent again
    /// as they are once the rows draw the marks. On Linux the client loads a channel's history
    /// before the loader subscribes (live on 2.0.101321, 2026-12-15: deleted messages kept
    /// "Deleted · 01:47" in their text after a restart, next to what the row drew).
    fn unline(&self, host: &mut dyn Host, st: &mut State) {
        if !self.marks.in_rows() {
            return;
        }
        let ids = std::mem::take(&mut *self.lined.lock().unwrap_or_else(|e| e.into_inner()));
        if ids.is_empty() {
            return;
        }
        host.log(&format!(
            "message_logger: the rows draw the marks now: {} message(s) sent before with their lines sent again without",
            ids.len()
        ));
        for id in ids {
            if let Some(msg) = st.logged.get(&id).map(|e| e.msg.clone()) {
                self.redraw_soon(host, st, &msg);
            }
        }
    }

    /// Saves in a moment, so a burst writes once.
    /// Has the client lay a kept deleted message out again ([`redraw_update`]) once the rows have
    /// its mark ([`REDRAW_DELAY_MS`]); at once where the host has no timers.
    fn redraw_soon(&self, host: &mut dyn Host, st: &mut State, msg: &Val) {
        let Some(update) = redraw_update(msg) else {
            return;
        };
        if st.redraw.is_empty() || !timer_waits(st.redraw_set) {
            if host.schedule(REDRAW_DELAY_MS, REDRAW_TAG).is_err() {
                host.emit_dispatch(update);
                return;
            }
            st.redraw_set = Some(Instant::now());
        }
        st.redraw.push(update);
    }

    fn save_soon(&self, host: &mut dyn Host, st: &mut State) {
        if timer_waits(st.save_pending) {
            return;
        }
        st.save_pending = Some(Instant::now());
        if host.schedule(SAVE_DELAY_MS, SAVE_TAG).is_err() {
            let s = Settings::read(host);
            self.save_now(host, &s, st);
        }
    }

    /// What is kept, under the account signed in: every account's messages,
    /// since memory holds them all; the newest [`SAVED_LIMIT`] within `daysToKeep`.
    fn save_now(&self, host: &mut dyn Host, s: &Settings, st: &mut State) {
        st.save_pending = None;
        if !s.keep_across_restarts {
            return;
        }
        let Some(account) = host.self_id() else {
            return;
        };
        let oldest = s.cutoff(now_ms());
        let mut rows: Vec<(u64, Val)> = st
            .logged
            .iter()
            .filter(|(_, e)| {
                e.has_history() && e.last_at() >= oldest && Self::skip(host, s, &e.msg).is_none()
            })
            .map(|(id, e)| {
                let changes = e
                    .changes
                    .iter()
                    .map(|c| {
                        Val::Map(vec![
                            (Val::Str("text".into()), Val::Str(c.text.clone())),
                            (Val::Str("removed".into()), Val::Bool(c.removed)),
                            (Val::Str("at".into()), Val::Int(c.at as i64)),
                        ])
                    })
                    .collect();
                let removed = e
                    .removed
                    .iter()
                    .map(|a| {
                        Val::Map(vec![
                            (Val::Str("id".into()), Val::Str(a.id.to_string())),
                            (Val::Str("filename".into()), Val::Str(a.filename.clone())),
                            (Val::Str("url".into()), Val::Str(a.url.clone())),
                        ])
                    })
                    .collect();
                let mut row = vec![
                    (Val::Str("id".into()), Val::Str(id.to_string())),
                    (Val::Str("msg".into()), e.msg.clone()),
                    (Val::Str("changes".into()), Val::List(changes)),
                    (Val::Str("removed".into()), Val::List(removed)),
                ];
                if let Some(at) = e.deleted_at {
                    row.push((Val::Str("deleted_at".into()), Val::Int(at as i64)));
                }
                (e.last_at(), Val::Map(row))
            })
            .collect();
        rows.sort_by_key(|(at, _)| *at);
        if rows.len() > SAVED_LIMIT {
            rows.drain(..rows.len() - SAVED_LIMIT);
        }
        let mut rows: Vec<Val> = rows.into_iter().map(|(_, row)| row).collect();
        while !rows.is_empty() && Val::List(rows.clone()).to_json().to_string().len() > SAVED_CHARS
        {
            let drop = rows.len().div_ceil(8);
            rows.drain(..drop);
        }
        host.kv_set(&format!("{SAVED}{account}"), Val::List(rows));
        let mut accounts: Vec<Val> = host
            .kv_get(SAVED_ACCOUNTS)
            .map(|v| v.as_list().to_vec())
            .unwrap_or_default();
        if !accounts.iter().any(|a| a.snowflake() == Some(account)) {
            accounts.push(Val::Str(account.to_string()));
            host.kv_set(SAVED_ACCOUNTS, Val::List(accounts));
        }
    }

    fn write(&self, host: &mut dyn Host, s: &Settings, kind: &str, msg: &Val, was: Option<&str>) {
        if !s.write_log {
            return;
        }
        let line = serde_json_line(kind, msg, was);
        if let Err(e) = host.append_data(LOG_FILE, &line) {
            host.log(&format!("could not write {LOG_FILE}: {e}"));
            return;
        }
        if self
            .written
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(LOG_CHECK)
            && let Err(e) = host.trim_data(LOG_FILE, LOG_MAX)
        {
            host.log(&format!("could not shorten {LOG_FILE}: {e}"));
        }
    }

    /// A message the client holds: remembered until it is edited or deleted.
    fn remember(&self, s: &Settings, st: &mut State, msg: &Val) {
        let Some(id) = msg.id_at(&["id"]) else {
            return;
        };
        if let Some(channel) = msg.id_at(&["channel_id"]) {
            self.marks.seen_live(channel, id);
            let top = st.newest.entry(channel).or_insert(id);
            *top = (*top).max(id);
            while st.newest.len() > 1024 {
                st.newest.pop_first();
            }
        }
        if st.cache.cap != s.cache_size {
            st.cache.set_cap(s.cache_size);
        }
        match st.logged.get_mut(&id) {
            // A newer copy of a message with history (the reference mod `remember` refresh).
            Some(e) if e.deleted_at.is_none() => e.msg = slim(msg),
            Some(_) => {}
            None => st.cache.put(id, slim(msg)),
        }
    }

    /// The message as the client should show it: as it is where the rows mark it, else with the
    /// history lines and "Deleted · time" written under its text.
    fn shown(&self, host: &dyn Host, s: &Settings, e: &Logged) -> Val {
        let mut shown = self.shown_with_lines(host, s, e);
        inert(&mut shown);
        shown
    }

    fn shown_with_lines(&self, host: &dyn Host, s: &Settings, e: &Logged) -> Val {
        let mut shown = e.msg.clone();
        let Some(added) = self.added_lines(host, s, e) else {
            return shown;
        };
        if let Some(id) = e.msg.id_at(&["id"]) {
            let mut lined = self.lined.lock().unwrap_or_else(|e| e.into_inner());
            lined.insert(id);
            // No more are kept than messages with something to show.
            while lined.len() > LOGGED_LIMIT {
                lined.pop_first();
            }
        }
        let text = content_of(&e.msg).unwrap_or_default();
        let body = [text, added]
            .into_iter()
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let content = e
            .msg
            .get("content")
            .map(|c| like(c, &body))
            .unwrap_or(Val::Str(body));
        shown.set("content", content);
        shown
    }

    /// The lines [`Self::shown_with_lines`] writes under the message's text (its history and
    /// "Deleted · time"), or `None` when it writes none.
    fn added_lines(&self, host: &dyn Host, s: &Settings, e: &Logged) -> Option<String> {
        if self.marks.in_rows() {
            return None;
        }
        let mark = Self::mark_of(host, s, e)?;
        let mut lines = Vec::new();
        if !mark.changes.is_empty() {
            lines.push(history_markup(host, &mark.changes));
        }
        if let Some(at) = mark.deleted_at {
            lines.push(format!(
                "-# {}",
                host.t("note-deleted", &[("time", &stamp(at))])
            ));
        }
        let added = lines.join("\n");
        (!added.is_empty()).then_some(added)
    }

    /// The user saves an edit of message `id`: the client's editor starts from the text the
    /// client holds, which carries the history lines this plugin wrote into it, so they would be
    /// sent to Discord and shown to everyone. Takes them off `body`'s `content`.
    fn strip_edit(
        &self,
        host: &dyn Host,
        s: &Settings,
        st: &State,
        id: u64,
        body: &mut Val,
    ) -> bool {
        let Some(added) = st
            .logged
            .get(&id)
            .and_then(|e| self.added_lines(host, s, e))
        else {
            return false;
        };
        let Some(typed) = content_of(body) else {
            return false;
        };
        let Some(kept) = without_added(&typed, &added) else {
            return false;
        };
        let content = body
            .get("content")
            .map(|c| like(c, &kept))
            .unwrap_or(Val::Str(kept));
        body.set("content", content);
        true
    }

    /// `id` was deleted: `Some(the message to keep showing)`, or `None` to let the deletion
    /// through.
    fn deleted(
        &self,
        host: &mut dyn Host,
        s: &Settings,
        st: &mut State,
        id: u64,
        channel: Option<u64>,
        guild: Option<u64>,
    ) -> Option<Val> {
        self.marks.forget_live(id);
        if let Some(e) = st.logged.get(&id)
            && e.deleted_at.is_some()
        {
            return Some(self.shown(host, s, e));
        }
        let why = if !s.keep_deleted {
            Some("deleteStyle is off")
        } else {
            None
        };
        let known = st.known(id).cloned().or_else(|| {
            // The reference mod `fill`: a message Phoenix drew from its own cache never crossed the
            // network; the cache still has it until the deletion is applied.
            let found = channel.and_then(|c| host.phoenix_message(c, id))?;
            host.log(&format!(
                "message_logger: message {id} read from Phoenix's own cache"
            ));
            Some(slim(&found))
        });
        let Some(msg) = known else {
            host.log(&format!(
                "message_logger: message {id} deleted but not kept: not seen (sent before PhoeCord saw this session or pushed out of the cache) and not in Phoenix's own cache"
            ));
            return None;
        };
        let flags = msg.get("flags").and_then(Val::as_i64).unwrap_or(0);
        let why = why
            .or((flags & EPHEMERAL != 0).then_some("an ephemeral message"))
            .or((flags & LOADING != 0).then_some("an interaction's placeholder"))
            .or_else(|| Self::skip(host, s, &msg));
        if let Some(why) = why {
            host.log(&format!(
                "message_logger: message {id} deleted but not kept: {why}"
            ));
            st.cache.pop(id);
            st.logged.remove(&id);
            self.marks.remove(id);
            return None;
        }
        st.cache.pop(id);
        let mut e = st
            .logged
            .remove(&id)
            .unwrap_or_else(|| Logged::new(msg.clone()));
        if e.msg.get("channel_id").is_none()
            && let Some(channel) = channel
        {
            e.msg.set("channel_id", Val::Str(channel.to_string()));
        }
        // A message known only from a history page (`GET /channels/{id}/messages`, whose items
        // carry no `guild_id`) is a server message all the same: the deletion says whose, else
        // the channel does. Without it, the update the client got in the deletion's place
        // named no server, and a server message was not kept on screen (live on 1.0.4).
        if e.msg.get("guild_id").is_none()
            && let Some(guild) = guild.or_else(|| channel.and_then(|c| host.channel_guild(c)))
        {
            e.msg.set("guild_id", Val::Str(guild.to_string()));
        }
        e.deleted_at = Some(now_ms());
        self.write(host, s, "deleted", &e.msg, None);
        let shown = self.shown(host, s, &e);
        st.evict();
        st.logged.insert(id, e);
        self.sync_mark(host, s, st, id);
        self.save_soon(host, st);
        Some(shown)
    }

    fn on_update(
        &self,
        host: &mut dyn Host,
        s: &Settings,
        st: &mut State,
        payload: &mut Val,
    ) -> Verdict {
        let Some(m) = payload.get("d").cloned() else {
            return Verdict::Pass;
        };
        let Some(id) = m.id_at(&["id"]) else {
            return Verdict::Pass;
        };
        let flags_of = |v: &Val| v.get("flags").and_then(Val::as_i64).unwrap_or(0);
        if flags_of(&m) & EPHEMERAL != 0 {
            return Verdict::Pass;
        }
        // The copy before this update: what we kept, else what the client holds itself (it has
        // not applied the update yet), so an edit of a message PhoeCord never saw keeps its
        // old text.
        let old = st.known(id).cloned().or_else(|| {
            let channel = m.id_at(&["channel_id"])?;
            let found = host.phoenix_message(channel, id)?;
            host.log(&format!(
                "message_logger: message {id} read from Phoenix's own cache before its update"
            ));
            Some(slim(&found))
        });
        let Some(old) = old else {
            if content_of(&m).is_some() && flags_of(&m) & LOADING == 0 {
                self.remember(s, st, &m);
            }
            return Verdict::Pass;
        };
        // An update without `content` (an embed arriving, a pin) leaves the text as it was.
        let Some(new) = content_of(&m).or_else(|| content_of(&old)) else {
            return Verdict::Pass;
        };
        // The answer replacing an "App is thinking..." placeholder is not an edit.
        if flags_of(&old) & LOADING != 0 {
            st.cache.pop(id);
            st.logged.remove(&id);
            self.marks.remove(id);
            if flags_of(&m) & LOADING == 0 {
                self.remember(s, st, &m);
            }
            return Verdict::Pass;
        }
        // An update need not repeat everything: what it leaves out stays.
        let mut next = slim(&m);
        for key in [
            "timestamp",
            "attachments",
            "guild_id",
            "author",
            "content",
            "member",
            "embeds",
            "mentions",
            "mention_roles",
            "mention_everyone",
        ] {
            if next.get(key).is_none()
                && let Some(kept) = old.get(key)
            {
                next.set(key, kept.clone());
            }
        }
        if Self::skip(host, s, &next).is_some() {
            self.remember(s, st, &next);
            return Verdict::Pass;
        }
        let at = now_ms();
        let mut changes = st
            .logged
            .get(&id)
            .map(|e| e.changes.clone())
            .unwrap_or_default();
        let mut removed_all = st
            .logged
            .get(&id)
            .map(|e| e.removed.clone())
            .unwrap_or_default();
        let known = changes.len();
        let old_text = content_of(&old).unwrap_or_default();
        if old_text != new {
            changes.push(Change {
                text: old_text.clone(),
                removed: false,
                at,
            });
        }
        let mut verdict = Verdict::Pass;
        let removed = taken_away(&old, &m);
        if !removed.is_empty() && s.keep_attachments {
            // The attachments stay on the message (the reference mod puts them back into the update).
            let gone: Vec<u64> = removed.iter().map(|a| a.id).collect();
            let back: Vec<Val> = old
                .get("attachments")
                .map(Val::as_list)
                .unwrap_or_default()
                .iter()
                .filter(|a| a.id_at(&["id"]).is_some_and(|i| gone.contains(&i)))
                .cloned()
                .collect();
            let mut list = m
                .get("attachments")
                .map(|a| a.as_list().to_vec())
                .unwrap_or_default();
            list.extend(back);
            next.set("attachments", Val::List(list.clone()));
            if let Some(d) = payload.get_mut("d") {
                d.set("attachments", Val::List(list));
            }
            verdict = Verdict::Changed;
            changes.push(Change {
                text: removed
                    .iter()
                    .map(|a| a.filename.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
                removed: true,
                at,
            });
            removed_all.extend(removed);
        }
        if changes.len() > CHANGES_LIMIT {
            changes.drain(..changes.len() - CHANGES_LIMIT);
        }
        if changes.len() == known && !st.logged.contains_key(&id) {
            self.remember(s, st, &next);
            return verdict;
        }
        if old_text != new {
            self.write(host, s, "edited", &m, Some(&old_text));
        }
        st.cache.pop(id);
        let e = Logged {
            msg: next,
            changes,
            removed: removed_all,
            deleted_at: None,
        };
        let changed = e.changes.len() != known;
        let text = (!self.marks.in_rows() && s.keep_edits && !e.changes.is_empty())
            .then(|| self.shown(host, s, &e));
        st.evict();
        st.logged.insert(id, e);
        self.sync_mark(host, s, st, id);
        if changed {
            self.save_soon(host, st);
        }
        if let (Some(shown), Some(data)) = (text, payload.get_mut("d")) {
            if let Some(content) = shown.get("content") {
                data.set("content", content.clone());
            }
            verdict = Verdict::Changed;
        }
        verdict
    }

    /// Takes message `id`'s deletion and history away: a deleted one goes
    /// from the screen, a live one keeps its text without the history. Returns whether there was
    /// anything.
    fn forget(&self, host: &mut dyn Host, s: &Settings, st: &mut State, id: u64) -> bool {
        let Some(e) = st.logged.remove(&id) else {
            return false;
        };
        self.marks.remove(id);
        if e.deleted_at.is_some() {
            let text = |id: u64| Val::Str(id.to_string());
            let mut data = vec![
                (Val::Str("id".into()), text(id)),
                (Val::Str("channel_id".into()), text(e.channel())),
            ];
            if let Some(guild) = e.msg.id_at(&["guild_id"]) {
                data.push((Val::Str("guild_id".into()), text(guild)));
            }
            host.emit_dispatch(local_frame("MESSAGE_DELETE", Val::Map(data)));
        } else {
            let msg = e.msg.clone();
            st.cache.put(id, msg.clone());
            if !self.marks.in_rows() {
                let mut msg = msg;
                inert(&mut msg);
                host.emit_dispatch(local_frame("MESSAGE_UPDATE", msg));
            }
        }
        let _ = s;
        true
    }

    /// "Clear Deleted Messages" in a user's menu (P.101): the deleted messages kept of `user`,
    /// in `channel` when the menu was opened from one, each as "Remove Deleted Message" does.
    /// Returns how many went.
    fn forget_deleted_of(
        &self,
        host: &mut dyn Host,
        s: &Settings,
        st: &mut State,
        user: u64,
        channel: Option<u64>,
    ) -> usize {
        let ids: Vec<u64> = st
            .logged
            .iter()
            .filter(|(_, e)| {
                e.deleted_at.is_some()
                    && e.msg.id_at(&["author", "id"]) == Some(user)
                    && channel.is_none_or(|c| e.channel() == c)
            })
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter(|id| self.forget(host, s, st, *id))
            .count()
    }

    /// "Clear Message Logs": everything kept goes, the saved history of every account and
    /// [`LOG_FILE`] too, whether or not `write_log` is still on.
    fn clear_all(&self, host: &mut dyn Host, s: &Settings, st: &mut State) {
        let ids: Vec<u64> = st.logged.keys().copied().collect();
        for id in ids {
            self.forget(host, s, st, id);
        }
        self.marks.clear();
        Self::erase(host, st);
        if let Some(account) = host.self_id() {
            st.loaded.insert(account);
        }
        if let Err(e) = host.trim_data(LOG_FILE, 0) {
            host.log(&format!("could not delete {LOG_FILE}: {e}"));
            let body = host.t("log-not-cleared", &[("file", LOG_FILE)]);
            host.notify("MessageLogger", &body);
        }
    }

    fn confirm_clear(&self, host: &mut dyn Host, s: &Settings, st: &mut State) {
        let modal = Modal::new(CONFIRM, host.t("confirm-title", &[]))
            .with(ModalItem::Text(host.t("confirm-body", &[])))
            .button(
                ModalButton::new(CONFIRM_CLEAR, host.t("confirm-clear", &[]))
                    .tone(ButtonTone::Danger),
            )
            .button(ModalButton::new(
                CONFIRM_CANCEL,
                host.t("confirm-cancel", &[]),
            ));
        if let Err(e) = host.open_modal(modal) {
            // No window to ask in: the menu entry clears at once.
            host.log(&format!(
                "message_logger: no confirmation window ({e}), cleared"
            ));
            self.clear_all(host, s, st);
            let body = host.t("cleared", &[]);
            host.notify("MessageLogger", &body);
        }
    }

    /// A page of `channel`'s history the client is about to load: the deleted messages that
    /// belong in it are put back. Returns whether it changed.
    fn restore_ghosts(
        &self,
        host: &dyn Host,
        s: &Settings,
        st: &State,
        channel: u64,
        query: Option<&str>,
        body: &mut Val,
    ) -> bool {
        if !s.keep_deleted {
            return false;
        }
        let ghosts: Vec<(u64, &Logged)> = st
            .logged
            .iter()
            .filter(|(_, e)| e.deleted_at.is_some() && e.channel() == channel)
            .filter(|(_, e)| Self::skip(host, s, &e.msg).is_none())
            .map(|(id, e)| (*id, e))
            .collect();
        if ghosts.is_empty() {
            return false;
        }
        let page: Vec<Val> = body.as_list().to_vec();
        let ids: Vec<u64> = page.iter().filter_map(|m| m.id_at(&["id"])).collect();
        let pairs = query
            .map(phoecord_core::route::query_pairs)
            .unwrap_or_default();
        let param = |k: &str| {
            pairs
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
        };
        let limit = param("limit")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(50);
        let full = page.len() >= limit;
        let (oldest, newest) = (ids.iter().min().copied(), ids.iter().max().copied());
        let mut low = if full { oldest } else { None };
        let mut high = None;
        if let Some(after) = param("after").and_then(|v| v.parse::<u64>().ok()) {
            low = Some(after);
            high = if full { newest } else { None };
        } else if let Some(before) = param("before").and_then(|v| v.parse::<u64>().ok()) {
            high = Some(before);
        } else if param("around").is_some() {
            low = oldest;
            high = newest;
        }
        let add: Vec<(u64, Val)> = ghosts
            .into_iter()
            .filter(|(id, _)| !ids.contains(id))
            .filter(|(id, _)| low.is_none_or(|l| *id > l) && high.is_none_or(|h| *id < h))
            .map(|(id, e)| (id, self.shown(host, s, e)))
            .collect();
        if add.is_empty() {
            return false;
        }
        let mut all: Vec<(u64, Val)> = page
            .into_iter()
            .map(|m| (m.id_at(&["id"]).unwrap_or(0), m))
            .collect();
        all.extend(add);
        // Discord sends a page newest first.
        all.sort_by_key(|a| std::cmp::Reverse(a.0));
        *body = Val::List(all.into_iter().map(|(_, m)| m).collect());
        true
    }

    fn on_delete(
        &self,
        host: &mut dyn Host,
        s: &Settings,
        st: &mut State,
        payload: &mut Val,
    ) -> Verdict {
        let Some(id) = payload.id_at(&["d", "id"]) else {
            return Verdict::Pass;
        };
        let channel = payload.id_at(&["d", "channel_id"]);
        let guild = payload.id_at(&["d", "guild_id"]);
        let dropped = {
            let before = st.dropped.len();
            st.dropped.retain(|&d| d != id);
            st.dropped.len() != before
        };
        let Some(mut shown) = self.deleted(host, s, st, id, channel, guild) else {
            return Verdict::Pass;
        };
        // Your own message whose `DELETE` request PhoeCord did not see go out (no local delete
        // came before): Phoenix removed it all the same (live on 2.0.101321, 2026-12-13: your
        // own deletions just disappeared), so it is brought back as one the client removed.
        let own = !dropped
            && host
                .self_id()
                .is_some_and(|me| shown.id_at(&["author", "id"]) == Some(me));
        if own {
            host.log(&format!(
                "message_logger: your message {id} was deleted with no DELETE request seen by PhoeCord before (deleted elsewhere, or the request went around the proxy): taken as removed by the client"
            ));
        }
        if (dropped || own) && self.marks.own_kept_this(id) {
            // The client never took it off (the loader's pending-delete hook): it stays where
            // it is, drawn red, like anyone else's deleted message.
            host.log(&format!(
                "message_logger: your message {id} was kept on screen by the client: its deletion is kept in place"
            ));
        } else if dropped || own {
            if self.marks.own_kept() {
                host.log(&format!(
                    "message_logger: your message {id} was taken off by the client although it keeps deletions (a delete that skipped its pending record, such as Shift+click on the trash button): brought back"
                ));
            }
            // The client removed the message itself: an update of a message it no longer has
            // shows nothing, so it comes back as a new one. Only the
            // channel's newest message comes back live (an older one would move the read state
            // and look new; it comes back with the history), with its own flags.
            let channel = shown.id_at(&["channel_id"]).unwrap_or(0);
            let newest = st.newest.get(&channel).copied().unwrap_or(0);
            if id >= newest {
                inert(&mut shown);
                // The flags, the timestamp and the author stay as they were: an "@silent" flag
                // would show the client's bell and a field Discord's own messages lack would
                // start a new group with its own header. The local echo's nonce goes.
                shown.remove("nonce");
                // Drawn by a row as a new message, before the rows may have its mark.
                if self.marks.in_rows() {
                    self.redraw_soon(host, st, &shown);
                }
                rewrite(payload, "MESSAGE_CREATE", shown);
                return Verdict::Changed;
            }
            host.log(&format!(
                "message_logger: message {id} is not the newest of channel {channel}: kept for its history, not added back live"
            ));
        }
        let place = match (channel, shown.id_at(&["guild_id"])) {
            (Some(c), Some(g)) => format!("channel {c} of server {g}"),
            (Some(c), None) => format!("channel {c} (no server)"),
            _ => "an unknown channel".to_string(),
        };
        if self.marks.in_rows() {
            // The row draws it: the deletion never reaches the client (the reference mod drops it), and a
            // bare update has the client lay the body out again, in red.
            host.log(&format!(
                "message_logger: kept deletion of {id} in {place}: dropped for the client (a row draws it)"
            ));
            self.redraw_soon(host, st, &shown);
            return Verdict::Drop;
        }
        host.log(&format!(
            "message_logger: kept deletion of {id} in {place}: sent to the client as an update with its lines (no row draws the marks)"
        ));
        rewrite(payload, "MESSAGE_UPDATE", shown);
        Verdict::Changed
    }

    fn on_bulk(
        &self,
        host: &mut dyn Host,
        s: &Settings,
        st: &mut State,
        payload: &mut Val,
        extra: &mut Vec<Val>,
    ) -> Verdict {
        let ids: Vec<Val> = payload
            .at(&["d", "ids"])
            .map(|l| l.as_list().to_vec())
            .unwrap_or_default();
        let channel = payload.id_at(&["d", "channel_id"]);
        let guild = payload.id_at(&["d", "guild_id"]);
        let template = payload.clone();
        let mut shown = Vec::new();
        let mut gone = Vec::new();
        for v in ids {
            match v
                .snowflake()
                .and_then(|id| self.deleted(host, s, st, id, channel, guild))
            {
                Some(m) => shown.push(m),
                None => gone.push(v),
            }
        }
        if shown.is_empty() {
            return Verdict::Pass;
        }
        host.log(&format!(
            "message_logger: kept {} of a bulk deletion in channel {}: {}",
            shown.len(),
            channel.unwrap_or(0),
            if self.marks.in_rows() {
                "dropped for the client (a row draws them)"
            } else {
                "sent to the client as updates with their lines"
            }
        ));
        if self.marks.in_rows() {
            // The reference mod: the kept ids leave the bulk deletion, the rest go through; each kept one
            // is laid out again, in red ([`redraw_update`]).
            for m in &shown {
                self.redraw_soon(host, st, m);
            }
            if gone.is_empty() {
                return Verdict::Drop;
            }
            if let Some(d) = payload.get_mut("d") {
                d.set("ids", Val::List(gone));
            }
            return Verdict::Changed;
        }
        let mut shown = shown.into_iter();
        let Some(first) = shown.next() else {
            return Verdict::Pass;
        };
        rewrite(payload, "MESSAGE_UPDATE", first);
        extra.extend(shown.map(|m| frame_like(&template, "MESSAGE_UPDATE", m)));
        // Messages not kept are still deleted.
        if !gone.is_empty() {
            let mut data = template.get("d").cloned().unwrap_or_else(Val::map);
            data.set("ids", Val::List(gone));
            extra.push(frame_like(&template, "MESSAGE_DELETE_BULK", data));
        }
        Verdict::Changed
    }
}

fn serde_json_line(kind: &str, msg: &Val, was: Option<&str>) -> String {
    use phoecord_core::Val as V;
    let attachments: Vec<V> = msg
        .get("attachments")
        .map(V::as_list)
        .unwrap_or_default()
        .iter()
        .filter_map(|a| a.str_at(&["url"]))
        .map(|u| V::Str(u.into()))
        .collect();
    let s = |v: Option<&str>| v.map_or(V::Null, |x| V::Str(x.into()));
    let id = |v: Option<u64>| v.map_or(V::Null, |x| V::Str(x.to_string()));
    let line = V::Map(vec![
        (V::Str("time".into()), V::Str(rfc3339(now_ms() / 1000))),
        (V::Str("kind".into()), V::Str(kind.into())),
        (V::Str("id".into()), id(msg.id_at(&["id"]))),
        (V::Str("channel".into()), id(msg.id_at(&["channel_id"]))),
        (V::Str("guild".into()), id(msg.id_at(&["guild_id"]))),
        (
            V::Str("author".into()),
            s(msg
                .str_at(&["author", "global_name"])
                .or_else(|| msg.str_at(&["author", "username"]))),
        ),
        (V::Str("content".into()), s(content_of(msg).as_deref())),
        (V::Str("was".into()), s(was)),
        (V::Str("attachments".into()), V::List(attachments)),
    ]);
    line.to_json().to_string()
}

impl Plugin for MessageLogger {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => wants_dispatch(name),
            EventKind::RestResponse { method, route } => {
                wants_history(method, route) || send_route(method, route)
            }
            EventKind::RestRequest { method, route } => edit_route(method, route).is_some(),
            EventKind::Ui { name } => {
                matches!(*name, "menu_action" | "user_menu_action" | "modal_action")
            }
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let s = Settings::read(host);
        let mut st = self.lock();
        let st = &mut *st;
        self.load(host, &s, st);
        let mut changed = false;
        for id in self.marks.taken_off() {
            changed |= st.logged.remove(&id).is_some();
        }
        if changed {
            self.save_soon(host, st);
        }
        self.refresh(host, &s, st);
        self.unline(host, st);
        match event {
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_REMOVE_DELETED,
                message_id,
                ..
            }) => {
                if st
                    .logged
                    .get(&message_id)
                    .is_some_and(|e| e.deleted_at.is_some())
                    && self.forget(host, &s, st, message_id)
                {
                    self.save_soon(host, st);
                }
                Verdict::Pass
            }
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_CLEAR_DELETED,
                user_id,
                channel_id,
                ..
            }) => {
                let gone = self.forget_deleted_of(host, &s, st, user_id, channel_id);
                host.log(&format!(
                    "message_logger: cleared {gone} deleted message(s) of user {user_id}{}",
                    channel_id.map_or(String::new(), |c| format!(" in channel {c}"))
                ));
                if gone == 0 {
                    let body = host.t("none-to-clear", &[]);
                    host.notify("MessageLogger", &body);
                } else {
                    self.save_soon(host, st);
                }
                Verdict::Pass
            }
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_CLEAR_LOGS,
                ..
            }) => {
                self.confirm_clear(host, &s, st);
                Verdict::Pass
            }
            Event::Ui(UiEvent::ModalAction {
                modal: CONFIRM,
                action: CONFIRM_CLEAR,
            }) => {
                self.clear_all(host, &s, st);
                Verdict::Pass
            }
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } => match edit_route(method, route) {
                Some(id) if self.strip_edit(host, &s, st, id, body) => {
                    host.log(&format!(
                        "message_logger: took the history lines off your edit of message {id}"
                    ));
                    Verdict::Changed
                }
                _ => Verdict::Pass,
            },
            Event::RestResponse {
                method,
                route,
                status,
                body,
            } if send_route(method, route) => {
                // The server's answer to a send is the message itself: known now, even if the
                // gateway's MESSAGE_CREATE comes late (a quick delete would find nothing).
                if (200..300).contains(&status)
                    && body.id_at(&["id"]).is_some()
                    && body.id_at(&["channel_id"]).is_some()
                {
                    self.remember(&s, st, body);
                }
                Verdict::Pass
            }
            Event::RestResponse {
                method,
                route,
                // A refusal or a rate limit is not a page: the client reads it as it is.
                status: 200..=299,
                body,
            } if wants_history(method, route) => {
                for m in body.as_list() {
                    self.remember(&s, st, m);
                }
                let Some(channel) = message_route_channel(route) else {
                    return Verdict::Pass;
                };
                let query = host.request_query();
                if self.restore_ghosts(host, &s, st, channel, query.as_deref(), body) {
                    host.log(&format!(
                        "message_logger: put the deleted messages of channel {channel} back into the history the client loaded"
                    ));
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            Event::Dispatch {
                name,
                payload,
                extra,
            } if wants_dispatch(name) => match name {
                "MESSAGE_CREATE" => {
                    if let Some(m) = payload.get("d") {
                        let m = m.clone();
                        self.remember(&s, st, &m);
                    }
                    Verdict::Pass
                }
                "MESSAGE_UPDATE" => self.on_update(host, &s, st, payload),
                LOCAL_DELETE_EVENT => {
                    let id = payload.id_at(&["d", "id"]);
                    let channel = payload.id_at(&["d", "channel_id"]);
                    // A local removal is no proof of a deletion (the client also removes the
                    // pending copy of a message it has just sent): only the gateway's
                    // MESSAGE_DELETE decides, so a quick delete is kept like any other (the log line below
                    // says the client removed it).
                    // A message of yours Phoenix drew from its cache: read it now, before
                    // Phoenix applies its own removal.
                    if let (Some(id), Some(channel)) = (id, channel)
                        && st.known(id).is_none()
                        && let Some(found) = host.phoenix_message(channel, id)
                    {
                        self.remember(&s, st, &found);
                    }
                    if let Some(id) = id {
                        if st.known(id).is_some() {
                            host.log(&format!(
                                "message_logger: you deleted message {id}; the client removed it, so it comes back when the deletion arrives"
                            ));
                            st.dropped.push_back(id);
                            while st.dropped.len() > 256 {
                                st.dropped.pop_front();
                            }
                        } else {
                            host.log(&format!(
                                "message_logger: you deleted message {id}, which PhoeCord never saw (not in its cache nor in Phoenix's): it cannot be kept"
                            ));
                        }
                    }
                    Verdict::Pass
                }
                "MESSAGE_DELETE" => self.on_delete(host, &s, st, payload),
                "MESSAGE_DELETE_BULK" => self.on_bulk(host, &s, st, payload, extra),
                TIMER_EVENT => {
                    match payload.str_at(&["d", "tag"]) {
                        Some(SAVE_TAG) => self.save_now(host, &s, st),
                        Some(REDRAW_TAG) => {
                            for update in std::mem::take(&mut st.redraw) {
                                host.emit_dispatch(update);
                            }
                        }
                        _ => {}
                    }
                    Verdict::Pass
                }
                // READY: the account is known now; `load` above read its history.
                _ => Verdict::Pass,
            },
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests;
