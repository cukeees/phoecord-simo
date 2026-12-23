//! rmcord: delete your own messages in bulk, with filters, a schedule and adaptive delays
//! (Vencord userplugin: rmcord).
//!
//! Ported from the owner's userplugin `rmcord`
//! (https://github.com/Nanda070/vencord-plugins/tree/main/plugins/rmcord, GPL-3.0-or-later,
//! Copyright (c) 2024 Vendicated and contributors), modified for PhoeCord 2026-11-25. The
//! script's README and LEGAL.md (GPL-3.0 licence text included there) travel with this port in
//! spirit: the warning below is shown by `/phoecord rmcord` (`action: help`, and on start).
//!
//! WARNING (from the script's README and LEGAL.md): automating actions on a user account can
//! violate Discord's Terms of Service. Your account can be rate limited, suspended or banned,
//! and deleted messages are gone for good. The authors have no affiliation with Discord Inc., give
//! no warranty and accept no liability. You use this entirely at your own risk and are
//! responsible for following Discord's current Terms of Service and the law where you live.
//! Discord rate limits every API action; the engine backs off on its own, and a 10 s pause
//! between search pages is intentional (the search index needs time to catch up after deletions).
//!
//! Switching it on: `[plugins.rmcord] enabled = true` (off by default). The script has no
//! settings. Its button at the top of the window is a title bar button (`MenuKind::TitleBar`,
//! [`TITLE_BUTTON`], #541): it shows the run's status with Stop while one runs, else asks before
//! deleting in the channel shown, else shows the status and how to start. The channel menu has
//! "Delete My Messages", which asks before it starts (this channel, no filters) and shows the
//! run's status with Stop while one runs. The panel's other controls are the `/phoecord rmcord`
//! command (`action` picks the control):
//! - `start`: delete in `channels` (ids, comma or space separated) with the filters `from` and `to`
//!   (a date, `YYYY-MM-DDTHH:MM` in your local time or `YYYY-MM-DD`), `types` (a list of text,
//!   image, video, link, embed, sound, file, sticker; default all), `regex` and `mode` (`include`
//!   or `exclude`, default include).
//! - `schedule`: the same options plus `at` (a date and time): starts then.
//! - `cancel` (drop the schedule), `pause`, `resume`, `stop`, `status` (counts, current channel,
//!   ETA, schedule), `log` (the latest progress lines), `help`.
//!
//! The engine starts from the script's `utils.tsx`: search through `GET
//! /guilds/{id}/messages/search` (`GET /channels/{id}/messages/search` in DMs) with `author_id`,
//! `sort_by=timestamp`, `sort_order=desc`, `offset`, `channel_id` and `include_nsfw=true` (guilds:
//! without it age-restricted channels are left out), `min_id` / `max_id` from the date filters;
//! your hits are deleted one by one with `DELETE /channels/{id}/messages/{id}` (the bulk endpoint
//! is for bots). `SEARCH_DELAY` 10000 ms and `DELETE_DELAY` 600 ms adapt: a 429 raises the search
//! delay by `retry_after` or the delete delay to it, then waits `retry_after * 2`; every 5 loops
//! without a throttle both fall back by 30 % (never below the base). Every `sleep` of the script
//! is one timer step (`host.schedule`), nothing blocks.
//!
//! What #541 changed so that a run deletes every message it can ("Delete My Messages" left some):
//! - A 429 on a delete is no failed attempt (it used to use up the message's three tries, and a
//!   throttled run gave messages up). Other errors are retried up to 3 times.
//! - Messages that stay are counted once and the offset moves past them: the client's notices
//!   (types 1 to 5, and code 50021), a refused delete (403, 50001, 50013, no retries), an archived
//!   thread that cannot be opened again, an error after its retries; and hits your filters leave
//!   out. A 404 / 10008 is a message already gone (the index lags), not a failure.
//! - A page that holds only messages this run deleted, or an empty page while `total_results` is
//!   above the offset, means the index still lists them: search again after a search delay, at most
//!   [`MAX_INDEX_WAITS`] times in a row, then give the channel up and report the rest. A channel
//!   ends when the search lists no more than the messages that stay.
//! - A group without `hit` marks gives the message you wrote (or its only one); 202 (not
//!   indexed) waits `retry_after` (5 s without it).
//! - A 400 / 50083 (archived thread) opens the thread again (`PATCH archived: false`, which needs
//!   only the right to send unless it is locked) and deletes the message then.
//! - After a server channel, its threads are searched too: the active ones the client was told
//!   of (`GUILD_CREATE`, `THREAD_*`) and the archived ones listed with `GET
//!   /channels/{id}/threads/archived/public` and `/users/@me/threads/archived/private`.
//! - The run ends with a report (in the log, `log`, and a toast): how many were deleted and how
//!   many stayed, by why.
//!
//! A local refusal of the host's REST limiter ("rate limited: ... retry in X.Xs") is handled as a
//! Discord 429 with `retry_after = X`, the same way (delays rise, wait `X * 2`).
//!
//! How commands reach the engine: a `/phoecord` subcommand runs inside the command plugin, whose
//! timers and REST calls belong to it. So this plugin reads the `POST /interactions` of its own
//! subcommand (it sits before the command plugin in the chain), does the work as itself, and the
//! subcommand only hands back the text.
//!
//! Not ported (on-screen, Phase 2): the floating panel, the button's progress bar,
//! the guild, DM and "import dump" pickers (give channel ids instead; the picker only makes a
//! selection), streamer mode, the log export, the date and type widgets. Regexes use Rust's
//! `regex` syntax (no look-around or back-references). Unlike the script, which ignores an invalid
//! one and then deletes everything, a filter that cannot be applied (a regex that does not compile,
//! an option left empty, `mode` without a `regex`) stops the start with a message that names it,
//! and nothing is deleted. Pausing, like the script's, takes effect at the next loop check.

use crate::commands::{Args, FnCmd, Subcommand};
use crate::state::{Fed, Guilds, Users, is_one_of};
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton, Plugin,
    TIMER_EVENT, UiEvent, Val, Verdict,
};
use regex::Regex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const PLUGIN_ID: &str = "rmcord";
const STEP: &str = "step";
const SCHED: &str = "sched";
/// The channel menu entry and its windows.
const MENU_DELETE: &str = "delete_mine";
const CONFIRM_WINDOW: &str = "confirm";
/// The title bar's button (#541) and the window it opens when no run is going and no channel is
/// shown.
pub const TITLE_BUTTON: &str = "panel";
const IDLE_WINDOW: &str = "idle";
const RUN_WINDOW: &str = "run";
const CONFIRM: &str = "delete";
const STOP: &str = "stop";
const PAUSE: &str = "pause";
const RESUME: &str = "resume";
const CLOSE: &str = "close";
const SEARCH_DELAY: f64 = 10_000.0;
const DELETE_DELAY: f64 = 600.0;
const MAX_RETRY: u32 = 3;
const DISCORD_EPOCH: i128 = 1_420_070_400_000;
const COOLDOWN_ITERATIONS: u32 = 5;
const DAY_MS: i64 = 86_400_000;
/// Searches in a row that find nothing to do while the index still lists more (it lags behind
/// deletions) before a channel is given up: about five minutes at the base search delay.
const MAX_INDEX_WAITS: u32 = 30;
/// Message types that are the client's own notices (recipient added or removed, a call, a name or
/// icon change): Discord never lets anyone delete them.
const SYSTEM_TYPES: std::ops::RangeInclusive<i64> = 1..=5;
/// Thread channel types (announcement, public and private threads).
const THREAD_TYPES: [i64; 3] = [10, 11, 12];
/// Threads one archived-threads page asks for.
const THREAD_PAGE: u32 = 100;
/// Progress lines kept for `log`.
const LOG_LINES: usize = 5000;
/// Lines `log` shows.
const LOG_SHOWN: usize = 20;
/// A progress toast ("deleted N of total") after this many deletions.
const TOAST_EVERY: u64 = 25;

const TYPES: [&str; 8] = [
    "text", "image", "video", "link", "embed", "sound", "file", "sticker",
];

/// Dispatches that tell which channels, threads and DMs exist.
const EVENTS: &[&str] = &[
    "READY",
    "GUILD_CREATE",
    "GUILD_UPDATE",
    "GUILD_DELETE",
    "CHANNEL_CREATE",
    "CHANNEL_UPDATE",
    "CHANNEL_DELETE",
    "THREAD_CREATE",
    "THREAD_UPDATE",
    "THREAD_DELETE",
    "THREAD_LIST_SYNC",
];

/// Why a message of yours was left in place: the run's report counts them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Kept {
    /// A notice of the client's own (types 1 to 5), or Discord answered 50021.
    System,
    /// In an archived thread that could not be opened again (locked, or no right to).
    Archived,
    /// Discord refused: no access to the channel or no right to delete there (403, 50001, 50013).
    NoAccess,
    /// Another error, still there after every retry (the last status, 0 when there was none).
    Failed(u16),
    /// The search kept listing messages it never returned.
    Unreachable,
}

impl Kept {
    /// The reason's text key and the status for its `$status`.
    fn key(self) -> (&'static str, String) {
        match self {
            Kept::System => ("rmcord-kept-system", String::new()),
            Kept::Archived => ("rmcord-kept-archived", String::new()),
            Kept::NoAccess => ("rmcord-kept-no-access", String::new()),
            Kept::Failed(0) => ("rmcord-kept-no-answer", String::new()),
            Kept::Failed(s) => ("rmcord-kept-failed", s.to_string()),
            Kept::Unreachable => ("rmcord-kept-unreachable", String::new()),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------------------------

#[derive(Clone)]
struct Filters {
    min_id: Option<String>,
    max_id: Option<String>,
    types: [bool; 8],
    regex: Option<Regex>,
    include: bool,
}

impl Default for Filters {
    fn default() -> Self {
        Filters {
            min_id: None,
            max_id: None,
            types: [true; 8],
            regex: None,
            include: true,
        }
    }
}

fn link_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"https?://\S+").expect("static regex"))
}

fn date_to_snowflake(ms: i64) -> String {
    ((i128::from(ms) - DISCORD_EPOCH) << 22).to_string()
}

fn content_type(a: &Val) -> &str {
    a.str_at(&["content_type"]).unwrap_or("")
}

fn matches_types(msg: &Val, types: &[bool; 8]) -> bool {
    if types.iter().all(|t| *t) {
        return true;
    }
    let has = |name: &str| {
        TYPES
            .iter()
            .position(|t| *t == name)
            .is_some_and(|i| types[i])
    };
    let content = msg.str_at(&["content"]).unwrap_or("");
    let attachments = msg.get("attachments").map(Val::as_list).unwrap_or(&[]);
    let any = |prefix: &str| {
        attachments
            .iter()
            .any(|a| content_type(a).starts_with(prefix) && !content_type(a).is_empty())
    };
    if has("text") && !content.trim().is_empty() {
        return true;
    }
    if has("image") && any("image/") {
        return true;
    }
    if has("video") && any("video/") {
        return true;
    }
    if has("sound") && any("audio/") {
        return true;
    }
    if has("file")
        && attachments.iter().any(|a| {
            let c = content_type(a);
            !c.is_empty()
                && !c.starts_with("image/")
                && !c.starts_with("video/")
                && !c.starts_with("audio/")
        })
    {
        return true;
    }
    if has("link") && link_re().is_match(content) {
        return true;
    }
    if has("embed")
        && !msg
            .get("embeds")
            .map(Val::as_list)
            .unwrap_or(&[])
            .is_empty()
    {
        return true;
    }
    if has("sticker")
        && !msg
            .get("sticker_items")
            .map(Val::as_list)
            .unwrap_or(&[])
            .is_empty()
    {
        return true;
    }
    false
}

fn matches_regex(msg: &Val, f: &Filters) -> bool {
    let Some(re) = &f.regex else { return true };
    let hit = re.is_match(msg.str_at(&["content"]).unwrap_or(""));
    if f.include { hit } else { !hit }
}

fn matches_filters(msg: &Val, f: &Filters) -> bool {
    matches_types(msg, &f.types) && matches_regex(msg, f)
}

// ---------------------------------------------------------------------------------------------
// Dates
// ---------------------------------------------------------------------------------------------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        _ => 28,
    }
}

/// The local UTC offset in seconds at this unix time (0 when the system will not say).
pub(crate) fn local_offset(unix_secs: i64) -> i64 {
    time::OffsetDateTime::from_unix_timestamp(unix_secs)
        .ok()
        .and_then(|t| time::UtcOffset::local_offset_at(t).ok())
        .map_or(0, |o| i64::from(o.whole_seconds()))
}

/// What JavaScript's `new Date(text).getTime()` gives for the shapes the panel's date inputs make:
/// `YYYY-MM-DD` (UTC), `YYYY-MM-DDTHH:MM[:SS[.fff]]` (local time), and the same with `Z` or
/// `+HH:MM` (that zone). `None` for anything else.
pub(crate) fn parse_date(text: &str) -> Option<i64> {
    let text = text.trim();
    let (date, rest) = match text.split_once(['T', ' ']) {
        Some((d, r)) => (d, Some(r)),
        None => (text, None),
    };
    let mut parts = date.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || y.len() != 4 || m.len() != 2 || d.len() != 2 {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (y.parse().ok()?, m.parse().ok()?, d.parse().ok()?);
    if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    let day_ms = days_from_civil(y, m, d) * DAY_MS;
    let Some(rest) = rest else {
        return Some(day_ms);
    };
    let (clock, zone) = if let Some(c) = rest.strip_suffix(['Z', 'z']) {
        (c, Some(0))
    } else if let Some(i) = rest.rfind(['+', '-']).filter(|i| *i > 0) {
        let (c, z) = rest.split_at(i);
        let sign = if z.starts_with('-') { -1 } else { 1 };
        let (zh, zm) = z[1..].split_once(':')?;
        let secs =
            i64::from(zh.parse::<u8>().ok()?) * 3600 + i64::from(zm.parse::<u8>().ok()?) * 60;
        (c, Some(sign * secs))
    } else {
        (rest, None)
    };
    let mut hms = clock.split(':');
    let hh: i64 = hms.next()?.parse().ok()?;
    let mm: i64 = hms.next()?.parse().ok()?;
    let (ss, frac_ms) = match hms.next() {
        None => (0, 0),
        Some(s) => {
            let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
            let ms = format!("{frac:0<3}");
            (
                whole.parse::<i64>().ok()?,
                ms.get(..3)?.parse::<i64>().ok()?,
            )
        }
    };
    if hms.next().is_some()
        || !(0..24).contains(&hh)
        || !(0..60).contains(&mm)
        || !(0..60).contains(&ss)
    {
        return None;
    }
    let naive = day_ms + ((hh * 60 + mm) * 60 + ss) * 1000 + frac_ms;
    let offset = zone.unwrap_or_else(|| local_offset(naive / 1000));
    Some(naive - offset * 1000)
}

pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// `HH:MM:SS` in local time, like the script's `toLocaleTimeString`.
fn clock(ms: i64) -> String {
    let secs = ms.div_euclid(1000) + local_offset(ms.div_euclid(1000));
    let day = secs.rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}", day / 3600, day % 3600 / 60, day % 60)
}

fn format_eta(ms: f64) -> String {
    let seconds = (ms / 1000.0).ceil() as i64;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let (minutes, secs) = (seconds / 60, seconds % 60);
    if minutes < 60 {
        return format!("{minutes}m {secs}s");
    }
    format!("{}h {}m", minutes / 60, minutes % 60)
}

/// A number as JavaScript prints it in a template string.
fn js_num(n: f64) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

// ---------------------------------------------------------------------------------------------
// REST
// ---------------------------------------------------------------------------------------------

struct Resp {
    /// `None`: the call never got an answer (the script's "unknown" status).
    status: Option<u16>,
    body: Option<Val>,
    /// `retry_after` in seconds.
    retry_after: Option<f64>,
}

fn num(v: &Val) -> Option<f64> {
    match v {
        Val::Float(f) => Some(*f),
        v => v.as_i64().map(|n| n as f64),
    }
}

/// X of "rate limited: ... retry in X.Xs".
pub(crate) fn retry_in(err: &str) -> Option<f64> {
    if !err.contains("rate limited") {
        return None;
    }
    let tail = err.split("retry in ").nth(1)?;
    tail.trim_end_matches('s')
        .split('s')
        .next()?
        .trim()
        .parse()
        .ok()
}

fn call(host: &mut dyn Host, method: &str, route: &str) -> Resp {
    match host.rest(method, route, None) {
        Ok(r) => {
            let retry_after = r
                .body
                .as_ref()
                .and_then(|b| b.get("retry_after"))
                .and_then(num)
                .or_else(|| {
                    r.headers
                        .iter()
                        .find(|(k, _)| k == "retry-after")
                        .and_then(|(_, v)| v.trim().parse().ok())
                });
            Resp {
                status: Some(r.status),
                body: r.body,
                retry_after,
            }
        }
        // A local refusal is a 429 for the engine, as the owner ruled.
        Err(e) => match retry_in(&e) {
            Some(x) => Resp {
                status: Some(429),
                body: None,
                retry_after: Some(x),
            },
            None => Resp {
                status: None,
                body: None,
                retry_after: None,
            },
        },
    }
}

fn status_text(s: Option<u16>, host: &dyn Host) -> String {
    s.map_or_else(|| host.t("rmcord-unknown", &[]), |s| s.to_string())
}

/// `(retryAfter || 2) * 1000`.
fn wait_ms(r: &Resp) -> f64 {
    r.retry_after.filter(|x| *x != 0.0).unwrap_or(2.0) * 1000.0
}

// ---------------------------------------------------------------------------------------------
// Job
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Next {
    /// The top of `runDeletion`'s channel loop.
    Channel,
    /// The top of `deleteChannelMessages`' search loop.
    Search,
    /// The `for` over the page's messages (and what follows it).
    Delete,
    /// Listing the archived threads of the channel just searched, one page a step.
    Threads,
}

/// Channels a report names as given up.
const SKIPPED_SHOWN: usize = 5;

struct Delays {
    search: f64,
    delete: f64,
    since_throttle: u32,
}

#[derive(Default)]
struct Progress {
    deleted: u64,
    failed: u64,
    /// Messages the search listed that were already gone when deleted (the index lags).
    gone: u64,
    /// Messages your filters left out (not a failure).
    filtered: u64,
    /// Messages left in place, by why.
    kept: std::collections::BTreeMap<Kept, u64>,
    /// Channels given up before they were searched to the end, a line each.
    skipped: Vec<String>,
    total: i64,
    current: Option<String>,
    eta: Option<String>,
    paused: bool,
    stopped: bool,
    logs: VecDeque<String>,
}

struct ChanRun {
    id: u64,
    guild: Option<u64>,
    label: String,
    offset: i64,
    total_counted: bool,
    total: i64,
    deleted: i64,
    start: Instant,
    queue: VecDeque<Val>,
    /// The message being deleted and how many attempts it has had.
    cur: Option<(Val, u32)>,
    /// Hits that stay in the search (filtered out, or not deletable): they hold the places the
    /// offset skips, each counted once.
    kept: HashSet<String>,
    /// Searches in a row that found nothing to do while the index still listed more.
    waits: u32,
}

/// The archived threads of a channel being listed: public ones, then private ones you are in.
struct ThreadScan {
    parent: u64,
    guild: u64,
    label: String,
    private: bool,
    /// The `before` of the next page (the last thread's archive time).
    before: Option<String>,
    found: Vec<(u64, String)>,
}

struct Job {
    user: String,
    filters: Filters,
    channels: Vec<u64>,
    ci: usize,
    delays: Delays,
    paused: bool,
    stopped: bool,
    finished: bool,
    next: Next,
    ch: Option<ChanRun>,
    progress: Progress,
    /// Ids this run deleted (or found gone): the index may list them a while longer.
    gone: HashSet<String>,
    /// Threads found under the channels, with their guild and label.
    known: HashMap<u64, (u64, String)>,
    /// Channels whose threads were listed.
    scanned: HashSet<u64>,
    /// Archived threads this run asked to open again.
    unarchived: HashSet<u64>,
    scan: Option<ThreadScan>,
}

impl Job {
    fn new(user: String, channels: Vec<u64>, filters: Filters) -> Job {
        Job {
            user,
            filters,
            channels,
            ci: 0,
            delays: Delays {
                search: SEARCH_DELAY,
                delete: DELETE_DELAY,
                since_throttle: 0,
            },
            paused: false,
            stopped: false,
            finished: false,
            next: Next::Channel,
            ch: None,
            progress: Progress::default(),
            gone: HashSet::new(),
            known: HashMap::new(),
            scanned: HashSet::new(),
            unarchived: HashSet::new(),
            scan: None,
        }
    }

    fn running(&self) -> bool {
        !self.finished
    }
}

struct Sched {
    at: i64,
    channels: Vec<u64>,
    filters: Filters,
}

#[derive(Default)]
struct State {
    guilds: Guilds,
    users: Users,
    /// DM and group DM channels: id -> first recipient.
    dms: HashMap<u64, Option<u64>>,
    job: Option<Job>,
    sched: Option<Sched>,
    /// What the `/phoecord rmcord` command should show for the interaction just handled.
    reply: Option<String>,
    /// The channel the confirmation window asks about.
    confirm: Option<u64>,
}

impl State {
    fn observe(&mut self, name: &str, d: &Val) {
        self.guilds.observe(name, d);
        match name {
            "READY" => {
                self.users.observe(name, d);
                self.dms.clear();
                for c in d.get("private_channels").map(Val::as_list).unwrap_or(&[]) {
                    self.put_dm(c);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.put_dm(d),
            // Threads are channels of their guild: the thread list below a channel reads them.
            "THREAD_CREATE" | "THREAD_UPDATE" => self.guilds.observe("CHANNEL_CREATE", d),
            "THREAD_DELETE" => self.guilds.observe("CHANNEL_DELETE", d),
            "THREAD_LIST_SYNC" => {
                for t in d.get("threads").map(Val::as_list).unwrap_or(&[]) {
                    self.guilds.observe("CHANNEL_CREATE", t);
                }
            }
            "CHANNEL_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.dms.remove(&id);
                }
            }
            _ => {}
        }
    }

    fn put_dm(&mut self, c: &Val) {
        if c.get("guild_id").is_some_and(|g| !matches!(g, Val::Null)) {
            return;
        }
        let Some(id) = c.id_at(&["id"]) else { return };
        if !matches!(c.get("type").and_then(Val::as_i64), Some(1 | 3)) {
            return;
        }
        let mut first = c
            .get("recipient_ids")
            .and_then(|l| l.as_list().first())
            .and_then(Val::snowflake);
        for r in c.get("recipients").map(Val::as_list).unwrap_or(&[]) {
            if matches!(r, Val::Map(_)) {
                self.users.learn(r);
                first = first.or_else(|| r.id_at(&["id"]));
            } else {
                first = first.or_else(|| r.snowflake());
            }
        }
        self.dms.insert(id, first);
    }
}

fn t(host: &dyn Host, key: &str, args: &[(&str, &str)]) -> String {
    host.t(key, args)
}

/// Add a progress line (the script's `infoLog` / `messageLog`) and write it to the log.
fn note(host: &mut dyn Host, job: &mut Job, text: String) {
    host.log(&format!("rmcord: {text}"));
    keep_line(job, text);
}

/// Add a progress line that is not for the log.
fn keep_line(job: &mut Job, text: String) {
    let line = format!("{} {text}", clock(now_ms()));
    job.progress.logs.push_back(line);
    while job.progress.logs.len() > LOG_LINES {
        job.progress.logs.pop_front();
    }
}

/// Wait `ms` (a timer step) and run the next step then.
fn again(host: &mut dyn Host, job: &mut Job, ms: f64) {
    if let Err(e) = host.schedule(ms.max(0.0).ceil() as u64, STEP) {
        let text = format!("could not schedule the next step: {e}");
        note(host, job, text);
        job.finished = true;
        job.progress.stopped = true;
    }
}

fn finish(host: &mut dyn Host, job: &mut Job) {
    if job.stopped {
        let text = t(host, "rmcord-log-stopped", &[]);
        note(host, job, text);
    } else {
        let text = t(host, "rmcord-log-done", &[]);
        note(host, job, text);
        job.progress.stopped = true;
    }
    job.progress.current = None;
    job.progress.eta = None;
    job.finished = true;
    let report = report(&*host, &job.progress);
    note(host, job, report.clone());
    let title = host.t("menu-rmcord-delete", &[]);
    host.notify(&title, &report);
}

/// `count` messages left for `kept`, as one phrase ("3 notices of the client's own").
fn reason_text(host: &dyn Host, kept: Kept, count: u64) -> String {
    let (key, status) = kept.key();
    t(
        host,
        key,
        &[("count", &count.to_string()), ("status", &status)],
    )
}

/// The run's last line, also its toast: how many were deleted, and what stayed and why.
fn report(host: &dyn Host, p: &Progress) -> String {
    let mut out = t(
        host,
        "rmcord-report",
        &[
            ("deleted", &p.deleted.to_string()),
            ("gone", &p.gone.to_string()),
        ],
    );
    let left: u64 = p.kept.values().sum();
    if left > 0 {
        let reasons: Vec<String> = p
            .kept
            .iter()
            .map(|(k, n)| reason_text(host, *k, *n))
            .collect();
        out.push(' ');
        out.push_str(&t(
            host,
            "rmcord-report-kept",
            &[
                ("count", &left.to_string()),
                ("reasons", &reasons.join(", ")),
            ],
        ));
    } else if p.skipped.is_empty() {
        out.push(' ');
        out.push_str(&t(host, "rmcord-report-all", &[]));
    }
    // A run over many channels names the first few; the log has them all.
    for line in p.skipped.iter().take(SKIPPED_SHOWN) {
        out.push(' ');
        out.push_str(line);
    }
    if p.skipped.len() > SKIPPED_SHOWN {
        out.push_str(&format!(" (+{})", p.skipped.len() - SKIPPED_SHOWN));
    }
    if p.filtered > 0 {
        out.push(' ');
        out.push_str(&t(
            host,
            "rmcord-report-filtered",
            &[("count", &p.filtered.to_string())],
        ));
    }
    out
}

fn end_channel(job: &mut Job) {
    job.ch = None;
    job.progress.current = None;
    job.progress.eta = None;
}

/// The script's `maybeRecoverDelays`.
fn maybe_recover(d: &mut Delays) {
    d.since_throttle += 1;
    if d.since_throttle >= COOLDOWN_ITERATIONS {
        if d.search > SEARCH_DELAY {
            d.search = SEARCH_DELAY.max((d.search * 0.7).floor());
        }
        if d.delete > DELETE_DELAY {
            d.delete = DELETE_DELAY.max((d.delete * 0.7).floor());
        }
        d.since_throttle = 0;
    }
}

/// `(guild id, label)` of a channel the client knows, as `runDeletion` labels it.
fn lookup(
    host: &dyn Host,
    st: (&Guilds, &Users, &HashMap<u64, Option<u64>>),
    id: u64,
) -> Option<(Option<u64>, String)> {
    let (guilds, users, dms) = st;
    let guild_label = |gid: u64, name: &str| {
        let g = guilds
            .guild(gid)
            .map(|g| g.name.as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("???");
        format!("{g} > #{name}")
    };
    if let Some(c) = guilds.channel(id) {
        return Some((Some(c.guild_id), guild_label(c.guild_id, &c.name)));
    }
    if let Some(recipient) = dms.get(&id) {
        let name = recipient
            .and_then(|u| users.name(u))
            .unwrap_or("Unknown")
            .to_string();
        return Some((None, format!("DM > {name}")));
    }
    host.channel_guild(id)
        .map(|g| (Some(g), guild_label(g, "")))
}

fn search_route(ch: &ChanRun, user: &str, f: &Filters) -> String {
    let mut q = format!(
        "author_id={user}&sort_by=timestamp&sort_order=desc&offset={}",
        ch.offset
    );
    if ch.guild.is_some() {
        // Without `include_nsfw` a server's search leaves age-restricted channels out.
        q.push_str(&format!("&channel_id={}&include_nsfw=true", ch.id));
    }
    if let Some(m) = &f.min_id {
        q.push_str(&format!("&min_id={m}"));
    }
    if let Some(m) = &f.max_id {
        q.push_str(&format!("&max_id={m}"));
    }
    match ch.guild {
        Some(g) => format!("/guilds/{g}/messages/search?{q}"),
        None => format!("/channels/{}/messages/search?{q}", ch.id),
    }
}

fn is_ok(r: &Resp) -> bool {
    r.status.is_some_and(|s| (200..300).contains(&s))
}

/// A deleted message's line (`kept: None`), or one left in place with why.
fn message_log(host: &mut dyn Host, job: &mut Job, kept: Option<Kept>, msg: &Val, channel: u64) {
    let content = match msg.str_at(&["content"]).filter(|c| !c.is_empty()) {
        Some(c) => c.to_string(),
        None if !msg
            .get("attachments")
            .map(Val::as_list)
            .unwrap_or(&[])
            .is_empty() =>
        {
            "[attachment]".to_string()
        }
        None => String::new(),
    };
    let label = job
        .ch
        .as_ref()
        .map_or_else(|| channel.to_string(), |c| c.label.clone());
    let when = msg.str_at(&["timestamp"]).unwrap_or("");
    let refused = kept.is_some();
    let text = match kept {
        None => {
            job.progress.deleted += 1;
            t(
                host,
                "rmcord-log-deleted",
                &[("channel", &label), ("when", when), ("content", &content)],
            )
        }
        Some(kept) => {
            job.progress.failed += 1;
            let reason = reason_text(&*host, kept, 1);
            t(
                host,
                "rmcord-log-failed",
                &[
                    ("channel", &label),
                    ("when", when),
                    ("content", &content),
                    ("reason", &reason),
                ],
            )
        }
    };
    // The line quotes the message: it is shown on request, and the log gets its id only.
    let id = msg.id_at(&["id"]).unwrap_or(0);
    let what = if refused { "not deleted" } else { "deleted" };
    host.log(&format!("rmcord: message {id} in {channel} {what}"));
    keep_line(job, text);
}

/// One step of the engine: the script's loops from where the last timer left off until the next
/// `sleep` (which becomes a timer) or the end.
fn step(host: &mut dyn Host, st: &mut State) {
    let State {
        guilds,
        users,
        dms,
        job,
        ..
    } = st;
    let Some(job) = job.as_mut() else { return };
    if job.finished {
        return;
    }
    loop {
        match job.next {
            Next::Channel => {
                if job.stopped || job.ci >= job.channels.len() {
                    finish(host, job);
                    return;
                }
                if job.paused {
                    again(host, job, 500.0);
                    return;
                }
                let id = job.channels[job.ci];
                job.ci += 1;
                let found = match job.known.get(&id) {
                    Some((guild, label)) => Some((Some(*guild), label.clone())),
                    None => lookup(host, (guilds, users, dms), id),
                };
                let Some((guild, label)) = found else {
                    let text = t(host, "rmcord-log-not-found", &[("id", &id.to_string())]);
                    job.progress.skipped.push(text.clone());
                    note(host, job, text);
                    continue;
                };
                job.progress.current = Some(label.clone());
                job.progress.eta = None;
                let text = t(host, "rmcord-log-searching", &[("label", &label)]);
                note(host, job, text);
                job.ch = Some(ChanRun {
                    id,
                    guild,
                    label,
                    offset: 0,
                    total_counted: false,
                    total: 0,
                    deleted: 0,
                    start: Instant::now(),
                    queue: VecDeque::new(),
                    cur: None,
                    kept: HashSet::new(),
                    waits: 0,
                });
                job.next = Next::Search;
            }
            Next::Search => {
                if job.stopped {
                    end_channel(job);
                    job.next = Next::Channel;
                    continue;
                }
                if job.paused {
                    again(host, job, 500.0);
                    return;
                }
                let Some(ch) = job.ch.as_ref() else {
                    job.next = Next::Channel;
                    continue;
                };
                let label = ch.label.clone();
                let route = search_route(ch, &job.user, &job.filters);
                let r = call(host, "GET", &route);
                if r.status == Some(429) {
                    search_limited(host, job, &r);
                    return;
                }
                if r.status == Some(202) {
                    // Discord says how long indexing takes in `retry_after`; 5 s without it.
                    let text = t(host, "rmcord-log-not-indexed", &[]);
                    note(host, job, text);
                    let wait = r.retry_after.filter(|x| *x > 0.0).unwrap_or(5.0) * 1000.0;
                    again(host, job, wait);
                    return;
                }
                if !is_ok(&r) {
                    let status = status_text(r.status, host);
                    let text = t(
                        host,
                        "rmcord-log-search-error",
                        &[("status", &status), ("label", &label)],
                    );
                    job.progress.skipped.push(text.clone());
                    note(host, job, text);
                    end_channel(job);
                    job.next = Next::Channel;
                    continue;
                }
                let data = r.body.unwrap_or(Val::Null);
                let total = data.get("total_results").and_then(Val::as_i64).unwrap_or(0);
                let groups = data.get("messages").map(Val::as_list).unwrap_or(&[]);
                if let Some(ch) = job.ch.as_mut()
                    && !ch.total_counted
                    && !groups.is_empty()
                {
                    ch.total = total;
                    job.progress.total += total;
                    ch.total_counted = true;
                }
                let page = sort_page(job, groups);
                if page.newly_kept > 0 {
                    if let Some(ch) = job.ch.as_mut() {
                        ch.offset += page.newly_kept;
                        ch.total -= page.newly_kept;
                    }
                    job.progress.total = (job.progress.total - page.newly_kept).max(0);
                }
                if !page.queue.is_empty() {
                    if let Some(ch) = job.ch.as_mut() {
                        ch.queue = page.queue.into();
                        ch.waits = 0;
                    }
                    job.next = Next::Delete;
                    continue;
                }
                if page.newly_kept > 0 {
                    // The offset moved past them: the next page has others.
                    let text = t(
                        host,
                        "rmcord-log-skipped",
                        &[("count", &page.newly_kept.to_string())],
                    );
                    note(host, job, text);
                    if let Some(ch) = job.ch.as_mut() {
                        ch.waits = 0;
                    }
                    let delay = job.delays.search;
                    again(host, job, delay);
                    return;
                }
                let offset = job.ch.as_ref().map_or(0, |c| c.offset);
                // Nothing to do on this page. Done only when the search lists no more than the
                // messages that stay; else the index still lists messages already deleted (or
                // not yet the ones behind them): search again until it catches up.
                if groups.is_empty() && total <= offset {
                    let text = t(host, "rmcord-log-no-more", &[("label", &label)]);
                    note(host, job, text);
                    channel_done(host, guilds, job);
                    continue;
                }
                let waits = job.ch.as_mut().map_or(0, |c| {
                    c.waits += 1;
                    c.waits
                });
                if waits > MAX_INDEX_WAITS {
                    let left = (total - offset).max(0);
                    let text = t(
                        host,
                        "rmcord-log-index-stuck",
                        &[("total", &left.to_string()), ("label", &label)],
                    );
                    note(host, job, text);
                    if left > 0 {
                        *job.progress.kept.entry(Kept::Unreachable).or_default() += left as u64;
                    }
                    channel_done(host, guilds, job);
                    continue;
                }
                let pending = (total - offset).max(0);
                let text = t(
                    host,
                    "rmcord-log-index-updating",
                    &[("total", &pending.to_string())],
                );
                note(host, job, text);
                let delay = job.delays.search;
                again(host, job, delay);
                return;
            }
            Next::Delete => {
                let Some(ch) = job.ch.as_mut() else {
                    job.next = Next::Channel;
                    continue;
                };
                if ch.cur.is_none() {
                    if job.stopped {
                        ch.queue.clear();
                    }
                    if ch.queue.is_empty() {
                        maybe_recover(&mut job.delays);
                        job.next = Next::Search;
                        let delay = job.delays.search;
                        again(host, job, delay);
                        return;
                    }
                    if job.paused {
                        again(host, job, 500.0);
                        return;
                    }
                    ch.cur = ch.queue.pop_front().map(|m| (m, 0));
                }
                let Some((msg, attempt)) = ch.cur.clone() else {
                    continue;
                };
                let channel = msg.id_at(&["channel_id"]).unwrap_or(ch.id);
                let Some(mid) = msg.str_at(&["id"]).map(str::to_string) else {
                    // A hit without an id cannot be deleted.
                    delete_done(host, job, &msg, Outcome::Kept(Kept::Failed(0)));
                    return;
                };
                let route = format!("/channels/{channel}/messages/{mid}");
                let r = call(host, "DELETE", &route);
                if is_ok(&r) {
                    delete_done(host, job, &msg, Outcome::Deleted);
                    return;
                }
                let code = r
                    .body
                    .as_ref()
                    .and_then(|b| b.get("code"))
                    .and_then(Val::as_i64);
                if r.status == Some(429) {
                    // A rate limit is no failed attempt: the same message goes again after it.
                    let wait = wait_ms(&r);
                    job.delays.delete = job.delays.delete.max(wait);
                    job.delays.since_throttle = 0;
                    let text = t(
                        host,
                        "rmcord-log-delete-limited",
                        &[
                            ("wait", &format!("{:.1}", wait / 1000.0)),
                            ("delay", &js_num(job.delays.delete)),
                        ],
                    );
                    note(host, job, text);
                    again(host, job, wait * 2.0);
                    return;
                }
                if r.status == Some(404) || code == Some(10008) {
                    // Deleted already (here a moment ago, or elsewhere): the index lags.
                    delete_done(host, job, &msg, Outcome::Gone);
                    return;
                }
                if r.status == Some(400) && code == Some(50083) {
                    if job.unarchived.insert(channel) {
                        match unarchive(host, job, channel) {
                            Opened::Yes => {
                                // The same message again, now that the thread is open.
                                let delay = job.delays.delete;
                                again(host, job, delay);
                                return;
                            }
                            Opened::Limited(wait) => {
                                // Asked again after the wait, as a rate-limited delete is.
                                job.unarchived.remove(&channel);
                                job.delays.delete = job.delays.delete.max(wait);
                                job.delays.since_throttle = 0;
                                again(host, job, wait * 2.0);
                                return;
                            }
                            Opened::No => {}
                        }
                    }
                    let text = t(host, "rmcord-log-archived", &[]);
                    note(host, job, text);
                    delete_done(host, job, &msg, Outcome::Kept(Kept::Archived));
                    return;
                }
                if code == Some(50021) {
                    delete_done(host, job, &msg, Outcome::Kept(Kept::System));
                    return;
                }
                if r.status == Some(403) || matches!(code, Some(50001 | 50013)) {
                    delete_done(host, job, &msg, Outcome::Kept(Kept::NoAccess));
                    return;
                }
                if attempt + 1 < MAX_RETRY {
                    if let Some(c) = job.ch.as_mut().and_then(|c| c.cur.as_mut()) {
                        c.1 += 1;
                    }
                    let status = status_text(r.status, host);
                    let text = t(
                        host,
                        "rmcord-log-delete-retry",
                        &[
                            ("status", &status),
                            ("n", &(attempt + 1).to_string()),
                            ("max", &MAX_RETRY.to_string()),
                        ],
                    );
                    note(host, job, text);
                    let delay = job.delays.delete;
                    again(host, job, delay);
                    return;
                }
                let kept = Kept::Failed(r.status.unwrap_or(0));
                delete_done(host, job, &msg, Outcome::Kept(kept));
                return;
            }
            Next::Threads => {
                if job.stopped {
                    job.scan = None;
                    job.next = Next::Channel;
                    continue;
                }
                if job.paused {
                    again(host, job, 500.0);
                    return;
                }
                let Some(scan) = job.scan.as_ref() else {
                    job.next = Next::Channel;
                    continue;
                };
                let route = threads_route(scan);
                let r = call(host, "GET", &route);
                if r.status == Some(429) {
                    search_limited(host, job, &r);
                    return;
                }
                let Some(scan) = job.scan.as_mut() else {
                    continue;
                };
                if !is_ok(&r) {
                    // No right to list them (private ones need it): the active ones still count.
                    let status = status_text(r.status, host);
                    let text = t(
                        host,
                        "rmcord-log-threads-error",
                        &[("status", &status), ("label", &scan.label)],
                    );
                    let next_stage = !scan.private;
                    scan.private = true;
                    scan.before = None;
                    note(host, job, text);
                    if !next_stage {
                        threads_listed(host, guilds, job);
                        continue;
                    }
                    let delay = DELETE_DELAY;
                    again(host, job, delay);
                    return;
                }
                let body = r.body.unwrap_or(Val::Null);
                let threads = body.get("threads").map(Val::as_list).unwrap_or(&[]);
                for th in threads {
                    if let Some(id) = th.id_at(&["id"])
                        && !scan.found.iter().any(|(f, _)| *f == id)
                    {
                        let name = th.str_at(&["name"]).unwrap_or_default().to_string();
                        scan.found.push((id, name));
                    }
                }
                let more = body.get("has_more").and_then(Val::as_bool) == Some(true);
                let last = threads
                    .last()
                    .and_then(|th| th.str_at(&["thread_metadata", "archive_timestamp"]))
                    .map(str::to_string);
                match (more, last) {
                    (true, Some(before)) => scan.before = Some(before),
                    _ if !scan.private => {
                        scan.private = true;
                        scan.before = None;
                    }
                    _ => {
                        threads_listed(host, guilds, job);
                        continue;
                    }
                }
                again(host, job, DELETE_DELAY);
                return;
            }
        }
    }
}

/// What a search page holds for the run.
struct Page {
    /// The hits to delete, in order.
    queue: Vec<Val>,
    /// Hits that stay and were not counted before: the offset moves past them.
    newly_kept: i64,
}

/// The message of a search result group: the one marked `hit`, else (an answer without the
/// marks) the one you wrote, else the only one.
fn hit_of<'a>(group: &'a Val, user: &str) -> Option<&'a Val> {
    let list = group.as_list();
    list.iter()
        .find(|m| m.get("hit").and_then(Val::as_bool) == Some(true))
        .or_else(|| {
            list.iter()
                .find(|m| m.str_at(&["author", "id"]) == Some(user))
        })
        .or_else(|| (list.len() == 1).then(|| &list[0]))
}

/// Sorts a search page: the hits to delete; the ones that stay (your filters, the client's
/// notices), each counted once; and the ones this run deleted already, which the index still
/// lists.
fn sort_page(job: &mut Job, groups: &[Val]) -> Page {
    let mut page = Page {
        queue: Vec::new(),
        newly_kept: 0,
    };
    for group in groups {
        let Some(m) = hit_of(group, &job.user) else {
            continue;
        };
        let id = m.str_at(&["id"]).unwrap_or_default().to_string();
        if job.gone.contains(&id) {
            continue;
        }
        let Some(ch) = job.ch.as_mut() else { break };
        if !id.is_empty() && ch.kept.contains(&id) {
            continue;
        }
        let ty = m.get("type").and_then(Val::as_i64).unwrap_or(0);
        let stays = if SYSTEM_TYPES.contains(&ty) {
            *job.progress.kept.entry(Kept::System).or_default() += 1;
            true
        } else if !matches_filters(m, &job.filters) {
            job.progress.filtered += 1;
            true
        } else {
            false
        };
        if stays {
            ch.kept.insert(id);
            page.newly_kept += 1;
        } else {
            page.queue.push(m.clone());
        }
    }
    page
}

/// A search answered 429: the search delay rises by the wait, then waits twice that.
fn search_limited(host: &mut dyn Host, job: &mut Job, r: &Resp) {
    let wait = wait_ms(r);
    job.delays.search += wait;
    job.delays.since_throttle = 0;
    let text = t(
        host,
        "rmcord-log-search-limited",
        &[
            ("wait", &format!("{:.1}", wait / 1000.0)),
            ("delay", &js_num(job.delays.search)),
        ],
    );
    note(host, job, text);
    again(host, job, wait * 2.0);
}

/// Opens an archived thread again (`archived: false` needs only the right to send there, unless
/// the thread is locked), so its messages can be deleted. Whether it opened.
fn unarchive(host: &mut dyn Host, job: &mut Job, thread: u64) -> Opened {
    let body = Val::Map(vec![(Val::Str("archived".into()), Val::Bool(false))]);
    let (status, retry_after) =
        match host.rest("PATCH", &format!("/channels/{thread}"), Some(&body)) {
            Ok(r) => (
                r.status,
                r.body
                    .as_ref()
                    .and_then(|b| b.get("retry_after"))
                    .and_then(num),
            ),
            // A local refusal of the host's limiter is a 429, as for the other calls.
            Err(e) => match retry_in(&e) {
                Some(x) => (429, Some(x)),
                None => (0, None),
            },
        };
    if status == 429 {
        return Opened::Limited(retry_after.filter(|x| *x > 0.0).unwrap_or(2.0) * 1000.0);
    }
    let ok = (200..300).contains(&status);
    let key = if ok {
        "rmcord-log-unarchived"
    } else {
        "rmcord-log-unarchive-failed"
    };
    let text = t(host, key, &[("id", &thread.to_string())]);
    note(host, job, text);
    if ok { Opened::Yes } else { Opened::No }
}

/// Whether an archived thread opened again.
enum Opened {
    Yes,
    No,
    /// Rate limited: try again after this many milliseconds.
    Limited(f64),
}

/// A channel's search is done: in a server, its threads come next (listed once), else the next
/// channel.
fn channel_done(host: &mut dyn Host, guilds: &Guilds, job: &mut Job) {
    let parent = job.ch.as_ref().map(|c| (c.id, c.guild, c.label.clone()));
    end_channel(job);
    job.next = Next::Channel;
    let Some((id, Some(guild), label)) = parent else {
        return;
    };
    let is_thread = job.known.contains_key(&id)
        || guilds
            .channel(id)
            .is_some_and(|c| THREAD_TYPES.contains(&c.kind));
    if is_thread || !job.scanned.insert(id) {
        return;
    }
    let text = t(host, "rmcord-log-threads", &[("label", &label)]);
    note(host, job, text);
    job.scan = Some(ThreadScan {
        parent: id,
        guild,
        label,
        private: false,
        before: None,
        found: Vec::new(),
    });
    job.next = Next::Threads;
}

/// The archived threads page `scan` asks for next.
fn threads_route(scan: &ThreadScan) -> String {
    let kind = if scan.private {
        "users/@me/threads/archived/private"
    } else {
        "threads/archived/public"
    };
    let mut route = format!("/channels/{}/{kind}?limit={THREAD_PAGE}", scan.parent);
    if let Some(before) = &scan.before {
        route.push_str(&format!("&before={before}"));
    }
    route
}

/// The listing is done: the archived threads found and the active ones the client knows go next,
/// right after the channel, each searched as a channel of its own.
fn threads_listed(host: &mut dyn Host, guilds: &Guilds, job: &mut Job) {
    let Some(scan) = job.scan.take() else {
        job.next = Next::Channel;
        return;
    };
    let mut threads = scan.found;
    for c in guilds.channels_of(scan.guild) {
        if c.parent_id == Some(scan.parent)
            && THREAD_TYPES.contains(&c.kind)
            && !threads.iter().any(|(id, _)| *id == c.id)
        {
            threads.push((c.id, c.name.clone()));
        }
    }
    threads.retain(|(id, _)| !job.channels.contains(id));
    for (n, (id, name)) in threads.iter().enumerate() {
        job.channels.insert(job.ci + n, *id);
        job.known
            .insert(*id, (scan.guild, format!("{} > {name}", scan.label)));
    }
    let text = t(
        host,
        "rmcord-log-threads-found",
        &[
            ("count", &threads.len().to_string()),
            ("label", &scan.label),
        ],
    );
    note(host, job, text);
    job.next = Next::Channel;
}

/// How a message's delete ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    Deleted,
    /// Already gone when deleted.
    Gone,
    Kept(Kept),
}

/// The end of `tryDeleteMessage` and what `deleteChannelMessages` does with its result, then the
/// `sleep(deleteDelay)`.
fn delete_done(host: &mut dyn Host, job: &mut Job, msg: &Val, outcome: Outcome) {
    let channel = job.ch.as_ref().map_or(0, |c| c.id);
    let channel = msg.id_at(&["channel_id"]).unwrap_or(channel);
    let id = msg.str_at(&["id"]).unwrap_or_default().to_string();
    if let Some(ch) = job.ch.as_mut() {
        ch.cur = None;
    }
    match outcome {
        Outcome::Deleted => {
            job.gone.insert(id);
            if let Some(ch) = job.ch.as_mut() {
                ch.deleted += 1;
            }
            message_log(host, job, None, msg, channel);
            if job.progress.deleted.is_multiple_of(TOAST_EVERY) {
                let title = host.t("menu-rmcord-delete", &[]);
                let body = host.t(
                    "rmcord-progress",
                    &[
                        ("deleted", &job.progress.deleted.to_string()),
                        ("total", &job.progress.total.to_string()),
                    ],
                );
                host.notify(&title, &body);
            }
        }
        Outcome::Gone => {
            job.gone.insert(id);
            job.progress.gone += 1;
            if let Some(ch) = job.ch.as_mut() {
                ch.total -= 1;
            }
            job.progress.total = (job.progress.total - 1).max(0);
            let text = t(host, "rmcord-log-gone", &[]);
            note(host, job, text);
        }
        Outcome::Kept(kept) => {
            // It stays in the search: the offset moves past it.
            if let Some(ch) = job.ch.as_mut() {
                if ch.kept.insert(id) {
                    ch.offset += 1;
                }
                ch.total -= 1;
            }
            job.progress.total = (job.progress.total - 1).max(0);
            *job.progress.kept.entry(kept).or_default() += 1;
            message_log(host, job, Some(kept), msg, channel);
        }
    }
    if let Some(ch) = job.ch.as_ref()
        && ch.deleted > 0
    {
        let elapsed = ch.start.elapsed().as_millis() as f64;
        let remaining = (ch.total - ch.deleted).max(0) as f64;
        let eta = elapsed / ch.deleted as f64 * remaining;
        job.progress.eta = Some(format_eta(eta));
    }
    let delay = job.delays.delete;
    again(host, job, delay);
}

// ---------------------------------------------------------------------------------------------
// The channel menu
// ---------------------------------------------------------------------------------------------

fn show(host: &mut dyn Host, modal: Modal) {
    if let Err(e) = host.open_modal(modal) {
        host.log(&format!("rmcord: no window ({e})"));
        let title = host.t("menu-rmcord-delete", &[]);
        let body = host.t("rmcord-no-window", &[]);
        host.notify(&title, &body);
    }
}

/// The menu entry: a run's status with Stop, else the question before deleting. Nothing is
/// deleted without the confirmation.
fn menu_clicked(host: &mut dyn Host, st: &mut State, channel: u64) {
    let title = host.t("menu-rmcord-delete", &[]);
    if st.job.as_ref().is_some_and(Job::running) {
        let status = status_reply(&*host, st);
        let paused = st.job.as_ref().is_some_and(|j| j.paused);
        let (flip, flip_key) = if paused {
            (RESUME, "rmcord-window-resume")
        } else {
            (PAUSE, "rmcord-window-pause")
        };
        let modal = Modal::new(RUN_WINDOW, title)
            .text(status)
            .button(ModalButton::new(flip, host.t(flip_key, &[])))
            .button(
                ModalButton::new(STOP, host.t("rmcord-window-stop", &[])).tone(ButtonTone::Danger),
            )
            .button(ModalButton::new(CLOSE, host.t("rmcord-window-close", &[])));
        return show(host, modal);
    }
    let label = lookup(&*host, (&st.guilds, &st.users, &st.dms), channel)
        .map_or_else(|| channel.to_string(), |(_, label)| label);
    st.confirm = Some(channel);
    let modal = Modal::new(CONFIRM_WINDOW, title)
        .text(host.t("rmcord-confirm", &[("channel", &label)]))
        .with(phoecord_core::ModalItem::Alert(
            host.t("rmcord-warning", &[]),
        ))
        .button(
            ModalButton::new(CONFIRM, host.t("rmcord-window-delete", &[])).tone(ButtonTone::Danger),
        )
        .button(ModalButton::new(CLOSE, host.t("rmcord-window-cancel", &[])));
    show(host, modal);
}

/// The title bar's button (#541), where Vencord's rmcord has its own: a run's status with Stop;
/// else the question before deleting in the channel shown; else (no channel known) the status and
/// how to start.
fn title_clicked(host: &mut dyn Host, st: &mut State, channel: Option<u64>) {
    let running = st.job.as_ref().is_some_and(Job::running);
    match (running, channel) {
        (true, _) => menu_clicked(host, st, 0),
        (false, Some(channel)) => menu_clicked(host, st, channel),
        (false, None) => {
            let title = host.t("menu-rmcord-delete", &[]);
            let text = format!(
                "{}\n{}",
                status_reply(&*host, st),
                host.t("rmcord-title-idle", &[])
            );
            let modal = Modal::new(IDLE_WINDOW, title)
                .text(text)
                .button(ModalButton::new(CLOSE, host.t("rmcord-window-close", &[])));
            show(host, modal);
        }
    }
}

fn pressed(host: &mut dyn Host, st: &mut State, modal: &str, action: &str) {
    let title = host.t("menu-rmcord-delete", &[]);
    match (modal, action) {
        (RUN_WINDOW, STOP | PAUSE | RESUME) => {
            let said = handle(host, st, &[("action".into(), action.into())]);
            host.notify(&title, &said);
        }
        (CONFIRM_WINDOW, CONFIRM) => {
            let Some(channel) = st.confirm.take() else {
                return;
            };
            let options = [
                ("action".to_string(), "start".to_string()),
                ("channels".to_string(), channel.to_string()),
            ];
            let said = handle(host, st, &options);
            host.notify(&title, &said);
        }
        _ => st.confirm = None,
    }
}

// ---------------------------------------------------------------------------------------------
// The scheduled run
// ---------------------------------------------------------------------------------------------

fn start_job(st: &mut State, user: String, channels: Vec<u64>, filters: Filters) {
    st.job = Some(Job::new(user, channels, filters));
}

fn sched_tick(host: &mut dyn Host, st: &mut State) {
    let Some(s) = st.sched.as_ref() else { return };
    let left = s.at - now_ms();
    if left > 0 {
        // Timers last 24 h at most; the rest of a longer wait is another timer.
        if let Err(e) = host.schedule(left.min(DAY_MS) as u64, SCHED) {
            host.log(&format!("rmcord: could not keep the schedule: {e}"));
            st.sched = None;
        }
        return;
    }
    let Some(s) = st.sched.take() else { return };
    if st.job.as_ref().is_some_and(Job::running) {
        host.log(&t(host, "rmcord-sched-busy", &[]));
        return;
    }
    let Some(user) = host.self_id().map(|u| u.to_string()) else {
        host.log(&t(host, "rmcord-not-signed-in", &[]));
        return;
    };
    start_job(st, user, s.channels, s.filters);
    step(host, st);
}

// ---------------------------------------------------------------------------------------------
// The command
// ---------------------------------------------------------------------------------------------

fn text_of(v: &Val) -> Option<String> {
    match v {
        Val::Bin(b) | Val::Charlist(b) => Some(String::from_utf8_lossy(b).into_owned()),
        v => v.as_str().map(str::to_string),
    }
}

/// `(subcommand, options)` of a `/phoecord <sub>` interaction.
pub(crate) fn parse_interaction(body: &Val) -> Option<(String, Vec<(String, String)>)> {
    let data = body.get("data")?;
    if data.get("name").and_then(text_of).as_deref() != Some("phoecord") {
        return None;
    }
    let sub = data
        .get("options")?
        .as_list()
        .iter()
        .find(|o| o.get("type").and_then(Val::as_i64) == Some(1))?;
    let name = sub.get("name").and_then(text_of)?;
    let options = sub
        .get("options")
        .map(Val::as_list)
        .unwrap_or_default()
        .iter()
        .filter_map(|o| {
            let v = match o.get("value")? {
                Val::Int(n) => n.to_string(),
                v => text_of(v)?,
            };
            Some((text_of(o.get("name")?)?, v))
        })
        .collect();
    Some((name, options))
}

pub(crate) fn is_interaction(method: &str, route: &str) -> bool {
    method == "POST" && route.trim_end_matches('/') == "/interactions"
}

pub(crate) fn opt<'a>(options: &'a [(String, String)], name: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.trim())
        .filter(|v| !v.is_empty())
}

fn parse_channels(text: &str) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    for tok in text.split(|c: char| c == ',' || c.is_whitespace()) {
        let tok = tok.trim_start_matches("<#").trim_end_matches('>');
        if let Ok(id) = tok.parse::<u64>()
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    out
}

/// The panel's filters from the command's options; `Err` is the text to show. Every filter given
/// is applied or refused, never left out: without it the job would delete more than was asked.
fn parse_filters(host: &dyn Host, options: &[(String, String)]) -> Result<Filters, String> {
    let mut f = Filters::default();
    // A regex of spaces is a regex; the others are read trimmed.
    let given = |name: &str| options.iter().find(|(k, _)| k == name).map(|(_, v)| v);
    for name in ["from", "to", "types", "regex", "mode"] {
        let empty = |v: &String| match name {
            "regex" => v.is_empty(),
            "types" => v
                .split(|c: char| c == ',' || c.is_whitespace())
                .all(str::is_empty),
            _ => v.trim().is_empty(),
        };
        if given(name).is_some_and(empty) {
            return Err(t(host, "rmcord-empty-filter", &[("filter", name)]));
        }
    }
    for (name, slot) in [("from", 0), ("to", 1)] {
        if let Some(v) = opt(options, name) {
            let Some(ms) = parse_date(v) else {
                return Err(t(host, "rmcord-bad-date", &[("value", v)]));
            };
            if slot == 0 {
                f.min_id = Some(date_to_snowflake(ms));
            } else {
                f.max_id = Some(date_to_snowflake(ms));
            }
        }
    }
    if let Some(list) = opt(options, "types") {
        f.types = [false; 8];
        for tok in list.split(|c: char| c == ',' || c.is_whitespace()) {
            let tok = tok.trim().to_lowercase();
            if tok.is_empty() {
                continue;
            }
            let Some(i) = TYPES.iter().position(|t| *t == tok) else {
                return Err(t(host, "rmcord-bad-type", &[("type", &tok)]));
            };
            f.types[i] = true;
        }
    }
    match opt(options, "mode").map(str::to_lowercase).as_deref() {
        None | Some("include") => {}
        Some("exclude") => f.include = false,
        Some(other) => return Err(t(host, "rmcord-bad-mode", &[("mode", other)])),
    }
    match given("regex").map(|src| Regex::new(src)) {
        Some(Ok(re)) => f.regex = Some(re),
        Some(Err(e)) => {
            // The last line says what is wrong; the ones before draw the pattern.
            let e = e.to_string();
            let why = e.lines().last().unwrap_or_default().trim();
            let why = why.strip_prefix("error: ").unwrap_or(why);
            return Err(t(host, "rmcord-bad-regex", &[("error", why)]));
        }
        None if given("mode").is_some() => return Err(t(host, "rmcord-mode-alone", &[])),
        None => {}
    }
    Ok(f)
}

fn status_reply(host: &dyn Host, st: &State) -> String {
    let mut out = Vec::new();
    match &st.job {
        None => out.push(t(host, "rmcord-status-idle", &[])),
        Some(j) => {
            let p = &j.progress;
            let state = if j.finished {
                if j.stopped {
                    "rmcord-state-stopped"
                } else {
                    "rmcord-state-done"
                }
            } else if j.paused {
                "rmcord-state-paused"
            } else {
                "rmcord-state-running"
            };
            out.push(t(
                host,
                "rmcord-status",
                &[
                    ("state", &t(host, state, &[])),
                    ("deleted", &p.deleted.to_string()),
                    ("total", &p.total.to_string()),
                    ("failed", &p.failed.to_string()),
                    ("search", &js_num(j.delays.search)),
                    ("delete", &js_num(j.delays.delete)),
                ],
            ));
            if let Some(c) = &p.current {
                out.push(t(host, "rmcord-status-channel", &[("channel", c)]));
            }
            if let Some(e) = &p.eta {
                out.push(t(host, "rmcord-status-eta", &[("eta", e)]));
            }
        }
    }
    if let Some(s) = &st.sched {
        out.push(t(
            host,
            "rmcord-status-scheduled",
            &[
                ("when", &utc_text(s.at)),
                ("count", &s.channels.len().to_string()),
            ],
        ));
    }
    out.join("\n")
}

/// `YYYY-MM-DD HH:MM UTC` (also ServerInfo's window).
pub(crate) fn utc_text(ms: i64) -> String {
    let days = ms.div_euclid(DAY_MS);
    let rem = ms.rem_euclid(DAY_MS) / 1000;
    // civil_from_days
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
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

fn handle(host: &mut dyn Host, st: &mut State, options: &[(String, String)]) -> String {
    let action = opt(options, "action")
        .map(str::to_lowercase)
        .unwrap_or_else(|| "help".into());
    match action.as_str() {
        "start" | "schedule" => {
            let Some(user) = host.self_id().map(|u| u.to_string()) else {
                return t(host, "rmcord-not-signed-in", &[]);
            };
            let channels = opt(options, "channels")
                .map(parse_channels)
                .unwrap_or_default();
            if channels.is_empty() {
                return t(host, "rmcord-no-channels", &[]);
            }
            let filters = match parse_filters(host, options) {
                Ok(f) => f,
                Err(e) => return e,
            };
            let mut out = if action == "start" {
                if st.job.as_ref().is_some_and(Job::running) {
                    return t(host, "rmcord-already-running", &[]);
                }
                start_job(st, user, channels.clone(), filters);
                // The first step: the least a timer can wait.
                if let Err(e) = host.schedule(50, STEP) {
                    st.job = None;
                    return t(host, "rmcord-schedule-failed", &[("error", &e)]);
                }
                t(
                    host,
                    "rmcord-started",
                    &[("count", &channels.len().to_string())],
                )
            } else {
                let Some(at) = opt(options, "at") else {
                    return t(host, "rmcord-need-at", &[]);
                };
                let Some(at) = parse_date(at) else {
                    return t(host, "rmcord-bad-date", &[("value", at)]);
                };
                let left = at - now_ms();
                if left <= 0 {
                    return t(host, "rmcord-schedule-past", &[]);
                }
                host.cancel_schedule(SCHED);
                if let Err(e) = host.schedule(left.min(DAY_MS) as u64, SCHED) {
                    return t(host, "rmcord-schedule-failed", &[("error", &e)]);
                }
                st.sched = Some(Sched {
                    at,
                    channels: channels.clone(),
                    filters,
                });
                t(host, "rmcord-scheduled", &[("when", &utc_text(at))])
            };
            out.push('\n');
            out.push_str(&t(host, "rmcord-warning", &[]));
            out
        }
        "cancel" => {
            if st.sched.take().is_some() {
                host.cancel_schedule(SCHED);
                t(host, "rmcord-schedule-cancelled", &[])
            } else {
                t(host, "rmcord-nothing-scheduled", &[])
            }
        }
        "pause" | "resume" | "stop" => {
            let Some(job) = st.job.as_mut().filter(|j| j.running()) else {
                return t(host, "rmcord-nothing-running", &[]);
            };
            match action.as_str() {
                "pause" => {
                    job.paused = true;
                    job.progress.paused = true;
                    let text = t(host, "rmcord-log-paused", &[]);
                    note(host, job, text);
                    // The wait the run was in (a delete delay, a search pause) is replaced by a
                    // poll in half a second, so the pause shows at once.
                    host.cancel_schedule(STEP);
                    again(host, job, 500.0);
                    t(host, "rmcord-paused", &[])
                }
                "resume" => {
                    job.paused = false;
                    job.progress.paused = false;
                    let text = t(host, "rmcord-log-resumed", &[]);
                    note(host, job, text);
                    t(host, "rmcord-resumed", &[])
                }
                _ => {
                    job.stopped = true;
                    job.paused = false;
                    job.progress.stopped = true;
                    job.progress.paused = false;
                    job.progress.eta = None;
                    job.progress.current = None;
                    // Ends now, not at the next timer (a delete delay, a 10 s search pause or a
                    // rate-limit wait): the pending step finds the run finished and does nothing.
                    host.cancel_schedule(STEP);
                    finish(host, job);
                    t(host, "rmcord-stopped", &[])
                }
            }
        }
        "status" => status_reply(host, st),
        "log" => match st.job.as_ref().filter(|j| !j.progress.logs.is_empty()) {
            None => t(host, "rmcord-log-empty", &[]),
            Some(j) => {
                let logs = &j.progress.logs;
                let skip = logs.len().saturating_sub(LOG_SHOWN);
                logs.iter()
                    .skip(skip)
                    .map(|l| {
                        let mut line: String = l.chars().take(160).collect();
                        if l.chars().count() > 160 {
                            line.push('…');
                        }
                        line
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        },
        "help" => format!(
            "{}\n{}",
            t(host, "rmcord-help", &[]),
            t(host, "rmcord-warning", &[])
        ),
        other => t(host, "rmcord-bad-action", &[("action", other)]),
    }
}

// ---------------------------------------------------------------------------------------------
// The plugin
// ---------------------------------------------------------------------------------------------

pub struct Rmcord {
    manifest: Manifest,
    state: Fed<State>,
}

impl Rmcord {
    pub fn new() -> Rmcord {
        Rmcord {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "rmcord",
                    env!("CARGO_PKG_VERSION"),
                    "Bulk delete your own Discord messages (search, filters, schedule)",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("rmcord".into());
                m.menu = vec![
                    MenuEntry::new(MENU_DELETE, "menu-rmcord-delete")
                        .with_icon("Trash")
                        .in_menu(MenuKind::Channel),
                    MenuEntry::new(TITLE_BUTTON, "rmcord-title-button").in_menu(MenuKind::TitleBar),
                ];
                m
            },
            state: Fed::new(State::default(), State::observe),
        }
    }

    /// `/phoecord rmcord <action> ...`. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "rmcord",
            "Delete your own messages in bulk. Risk: can get your account banned. See action help",
            move |host: &mut dyn Host, _: &Args| {
                state
                    .lock()
                    .reply
                    .take()
                    .unwrap_or_else(|| host.t("rmcord-no-reply", &[]))
            },
        )
        .option(
            "action",
            "start, schedule, cancel, pause, resume, stop, status, log or help",
            true,
        )
        .option(
            "channels",
            "start and schedule: channel ids, comma or space separated",
            false,
        )
        .option(
            "from",
            "Only messages after this date: YYYY-MM-DDTHH:MM (local time) or YYYY-MM-DD",
            false,
        )
        .option(
            "to",
            "Only messages before this date: YYYY-MM-DDTHH:MM (local time) or YYYY-MM-DD",
            false,
        )
        .option(
            "types",
            "Message types: text, image, video, link, embed, sound, file, sticker (default all)",
            false,
        )
        .option(
            "regex",
            "Only messages whose text matches this regular expression",
            false,
        )
        .option(
            "mode",
            "include (default): delete matches of regex; exclude: delete the rest",
            false,
        )
        .option(
            "at",
            "schedule: when to start, YYYY-MM-DDTHH:MM (local time)",
            false,
        )
        .boxed()
    }
}

impl Default for Rmcord {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for Rmcord {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => is_interaction(method, route),
            EventKind::Dispatch { name } => *name == TIMER_EVENT || is_one_of(name, EVENTS),
            EventKind::Ui { name } => matches!(
                *name,
                "channel_menu_action" | "title_bar_action" | "modal_action"
            ),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    /// While a run goes, both entries say so: the title bar's button "deleting, click to pause or
    /// stop" (or "paused"), the channel menu's "Delete My Messages: stop or pause".
    fn menu_label(&self, entry: &str) -> Option<&'static str> {
        let st = self.state.lock();
        let job = st.job.as_ref().filter(|j| j.running())?;
        match entry {
            TITLE_BUTTON if job.paused => Some("rmcord-title-paused"),
            TITLE_BUTTON => Some("rmcord-title-running"),
            MENU_DELETE => Some("menu-rmcord-running"),
            _ => None,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } if is_interaction(method, route) => {
                if let Some((sub, options)) = parse_interaction(body)
                    && sub == "rmcord"
                {
                    let mut st = self.state.lock();
                    let reply = handle(host, &mut st, &options);
                    st.reply = Some(reply);
                }
                Verdict::Pass
            }
            Event::Dispatch { name, payload, .. } => {
                if name == TIMER_EVENT {
                    let tag = payload
                        .str_at(&["d", "tag"])
                        .or_else(|| payload.str_at(&["tag"]))
                        .unwrap_or("")
                        .to_string();
                    let mut st = self.state.lock();
                    match tag.as_str() {
                        STEP => step(host, &mut st),
                        SCHED => sched_tick(host, &mut st),
                        _ => {}
                    }
                } else {
                    let d = payload.get("d").unwrap_or(&*payload);
                    self.state.feed(name, d);
                }
                Verdict::Pass
            }
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU_DELETE,
                channel_id,
                ..
            }) => {
                menu_clicked(host, &mut self.state.lock(), channel_id);
                Verdict::Pass
            }
            Event::Ui(UiEvent::TitleBarAction {
                entry: TITLE_BUTTON,
                channel_id,
            }) => {
                title_clicked(host, &mut self.state.lock(), channel_id);
                Verdict::Pass
            }
            Event::Ui(UiEvent::ModalAction { modal, action }) => {
                pressed(host, &mut self.state.lock(), modal, action);
                Verdict::Pass
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const READY: &str = r#"{"op":0,"t":"READY","d":{"user":{"id":"5","username":"me"},
        "users":[{"id":"8","username":"bob","global_name":"Bob"}],
        "guilds":[{"id":"7","properties":{"name":"Home"},"channels":[{"id":"9","name":"general","type":0}]}],
        "private_channels":[{"id":"20","type":1,"recipient_ids":["8"]}]}}"#;

    fn plugin() -> Rmcord {
        let p = Rmcord::new();
        let mut h = Rec::default();
        let mut f = j(READY);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "READY",
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
        p
    }

    fn host() -> Rec {
        Rec {
            self_id: Some(5),
            ..Rec::default()
        }
    }

    /// Run `/phoecord rmcord` with these options and return the reply text.
    fn run(p: &Rmcord, h: &mut Rec, opts: &[(&str, &str)]) -> String {
        let options: Vec<String> = opts
            .iter()
            .map(|(k, v)| format!(r#"{{"type":3,"name":"{k}","value":"{v}"}}"#))
            .collect();
        let mut body = j(&format!(
            r#"{{"type":2,"channel_id":"9","data":{{"name":"phoecord","options":[{{"type":1,"name":"rmcord","options":[{}]}}]}}}}"#,
            options.join(",")
        ));
        let v = p.on_event(
            h,
            Event::RestRequest {
                method: "POST",
                route: "/interactions",
                body: Some(&mut body),
            },
        );
        assert_eq!(v, Verdict::Pass);
        p.command().run(
            h,
            &Args {
                options: Vec::new(),
            },
        )
    }

    fn tick(p: &Rmcord, h: &mut Rec, tag: &str) {
        let mut f = Rec::timer_frame(tag);
        p.on_event(
            h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
    }

    const SEARCH: &str = "GET /guilds/7/messages/search?author_id=5&sort_by=timestamp&sort_order=desc&offset=0&channel_id=9&include_nsfw=true";

    fn page(msgs: &str, total: i64) -> String {
        format!(r#"{{"total_results":{total},"messages":[{msgs}]}}"#)
    }

    fn hit(id: &str, content: &str) -> String {
        format!(
            r#"[{{"id":"{id}","channel_id":"9","type":0,"hit":true,"content":"{content}","attachments":[],"embeds":[]}}]"#
        )
    }

    fn answer(h: Rec, key: &str, status: u16, body: &str) -> Rec {
        let (m, r) = key.split_once(' ').unwrap();
        h.answer(m, r, status, body)
    }

    #[test]
    fn the_menu_entry_asks_before_deleting() {
        let p = plugin();
        let mut h = host();
        h.draws_modals = true;
        let click = UiEvent::ChannelMenuAction {
            entry: MENU_DELETE,
            channel_id: 9,
            guild_id: Some(7),
        };
        p.on_event(&mut h, Event::Ui(click));
        assert_eq!(h.modals.last().map(|m| m.id.as_str()), Some(CONFIRM_WINDOW));
        assert!(h.rest_calls.is_empty(), "nothing before the confirmation");
        let press = UiEvent::ModalAction {
            modal: CONFIRM_WINDOW,
            action: CONFIRM,
        };
        p.on_event(&mut h, Event::Ui(press));
        tick(&p, &mut h, STEP);
        assert!(
            h.rest_calls[0]
                .0
                .starts_with("GET /guilds/7/messages/search")
        );
    }

    #[test]
    fn start_searches_deletes_one_by_one_and_ends() {
        let p = plugin();
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
        h = h.answer("DELETE", "/channels/9/messages/100", 204, "null");
        let r = run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        assert!(
            r.contains("Started deleting") && r.contains("Warning"),
            "{r}"
        );
        assert_eq!(h.scheduled, vec![(50, "step".to_string())]);
        tick(&p, &mut h, "step");
        let calls: Vec<_> = h.rest_calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(calls, vec![SEARCH, "DELETE /channels/9/messages/100"]);
        assert_eq!(h.scheduled.last(), Some(&(600, "step".to_string())));
        // The loop's second half: recover delays, wait one search delay.
        tick(&p, &mut h, "step");
        assert_eq!(h.scheduled.last(), Some(&(10_000, "step".to_string())));
        // The next search finds nothing: the channel, then the job, is done.
        h.rest_answers.clear();
        let calls_before = h.rest_calls.len();
        let h2 = answer(
            std::mem::take(&mut h),
            "GET /guilds/7/messages/search?author_id=5&sort_by=timestamp&sort_order=desc&offset=0&channel_id=9&include_nsfw=true",
            200,
            r#"{"total_results":0,"messages":[]}"#,
        );
        h = h2;
        h.rest_calls.truncate(calls_before);
        // In a server the channel's threads come next: the archived ones are listed (none
        // here: the stand-in answers 404), public then private.
        tick(&p, &mut h, "step");
        assert_eq!(
            h.rest_calls.last().map(|c| c.0.as_str()),
            Some("GET /channels/9/threads/archived/public?limit=100")
        );
        let n = h.scheduled.len();
        tick(&p, &mut h, "step");
        assert_eq!(
            h.rest_calls.last().map(|c| c.0.as_str()),
            Some("GET /channels/9/users/@me/threads/archived/private?limit=100")
        );
        assert_eq!(h.scheduled.len(), n, "nothing more to wait for");
        assert!(
            h.notes
                .iter()
                .any(|(_, body)| body.contains("Deleted 1 message(s)")
                    && body.contains("Nothing of yours was left")),
            "the report is a toast: {:?}",
            h.notes
        );
        let st = status(&p, &mut h);
        assert!(
            st.contains("is done") && st.contains("deleted 1 of 1"),
            "{st}"
        );
        assert!(h.logs.iter().any(|l| l.contains("rmcord:")));
    }

    fn status(p: &Rmcord, h: &mut Rec) -> String {
        run(p, h, &[("action", "status")])
    }

    #[test]
    fn dm_search_uses_the_channel_route_and_date_filters() {
        let p = plugin();
        let mut h = host();
        run(
            &p,
            &mut h,
            &[
                ("action", "start"),
                ("channels", "20"),
                ("from", "2024-01-01"),
                ("to", "2024-02-01"),
            ],
        );
        tick(&p, &mut h, "step");
        let min = date_to_snowflake(1_704_067_200_000);
        let max = date_to_snowflake(1_706_745_600_000);
        assert_eq!(
            h.rest_calls[0].0,
            format!(
                "GET /channels/20/messages/search?author_id=5&sort_by=timestamp&sort_order=desc&offset=0&min_id={min}&max_id={max}"
            )
        );
        assert_eq!(min, "1191168914227200000");
        assert_eq!(max, "1202402938060800000");
    }

    #[test]
    fn rate_limits_raise_the_delays_and_wait_double() {
        let p = plugin();
        let mut h = answer(host(), SEARCH, 429, r#"{"retry_after":1.5}"#);
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        tick(&p, &mut h, "step");
        assert_eq!(h.scheduled.last(), Some(&(3000, "step".to_string())));
        // A delete 429 raises the delete delay to retry_after and waits twice that.
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
        h = h.answer(
            "DELETE",
            "/channels/9/messages/100",
            429,
            r#"{"retry_after":2}"#,
        );
        let p = plugin();
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        tick(&p, &mut h, "step");
        assert_eq!(h.scheduled.last(), Some(&(4000, "step".to_string())));
        assert!(status(&p, &mut h).contains("2000"));
        // A local refusal of the host limiter is handled the same way.
        struct Limited(Rec);
        impl Host for Limited {
            fn setting(&self, k: &str) -> Option<Val> {
                self.0.setting(k)
            }
            fn kv_get(&self, k: &str) -> Option<Val> {
                self.0.kv_get(k)
            }
            fn kv_set(&mut self, k: &str, v: Val) {
                self.0.kv_set(k, v)
            }
            fn self_id(&self) -> Option<u64> {
                Some(5)
            }
            fn notify(&mut self, a: &str, b: &str) {
                self.0.notify(a, b)
            }
            fn log(&mut self, m: &str) {
                self.0.log(m)
            }
            fn emit_send(&mut self, o: i64, p: Val) {
                self.0.emit_send(o, p)
            }
            fn guild_emojis(&self, _: u64) -> Vec<u64> {
                Vec::new()
            }
            fn channel_guild(&self, _: u64) -> Option<u64> {
                None
            }
            fn t(&self, k: &str, a: &[(&str, &str)]) -> String {
                self.0.t(k, a)
            }
            fn schedule(&mut self, ms: u64, tag: &str) -> Result<(), String> {
                self.0.schedule(ms, tag)
            }
            fn rest(
                &mut self,
                _: &str,
                _: &str,
                _: Option<&Val>,
            ) -> Result<phoecord_core::plugin::HostResponse, String> {
                Err(
                    "rate limited: at most 5 Discord API calls per 5 s per plugin, retry in 2.5s"
                        .into(),
                )
            }
        }

        impl phoecord_core::ChainHost for Limited {}
        let p = plugin();
        let mut l = Limited(host());
        run(&p, &mut l.0, &[("action", "start"), ("channels", "9")]);
        let mut f = Rec::timer_frame("step");
        p.on_event(
            &mut l,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(l.0.scheduled.last(), Some(&(5000, "step".to_string())));
    }

    #[test]
    fn filters_skip_hits_and_move_the_offset() {
        let p = plugin();
        let msgs = format!("{},{}", hit("100", "hello"), hit("101", "see https://x.y"));
        let mut h = answer(host(), SEARCH, 200, &page(&msgs, 2));
        h = h.answer("DELETE", "/channels/9/messages/101", 204, "null");
        run(
            &p,
            &mut h,
            &[("action", "start"), ("channels", "9"), ("types", "link")],
        );
        tick(&p, &mut h, "step");
        let calls: Vec<_> = h.rest_calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(calls, vec![SEARCH, "DELETE /channels/9/messages/101"]);
        assert!(
            status(&p, &mut h).contains("deleted 1 of 1"),
            "one hit was skipped, one deleted"
        );
        // Only filtered hits on the page: skip, wait one search delay, search from the new offset.
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hello"), 1));
        let p = plugin();
        run(
            &p,
            &mut h,
            &[("action", "start"), ("channels", "9"), ("regex", "zzz")],
        );
        tick(&p, &mut h, "step");
        assert_eq!(h.scheduled.last(), Some(&(10_000, "step".to_string())));
        tick(&p, &mut h, "step");
        assert!(h.rest_calls.last().unwrap().0.contains("offset=1"));
        // exclude mode keeps what does not match.
        let f = Filters {
            regex: Regex::new("zzz").ok(),
            include: false,
            ..Filters::default()
        };
        assert!(matches_filters(&j(r#"{"content":"hello"}"#), &f));
    }

    #[test]
    fn a_filter_that_cannot_be_applied_starts_nothing_and_is_named() {
        for action in ["start", "schedule"] {
            for (filters, named) in [
                (&[("regex", "foo(?=bar)")][..], "`regex`"),
                (&[("regex", "(")], "`regex`"),
                (&[("regex", "")], "`regex`"),
                (&[("types", " , ")], "`types`"),
                (&[("from", " ")], "`from`"),
                (&[("mode", "exclude")], "`mode`"),
                (&[("mode", "include")], "`mode`"),
                (&[("to", "yesterday")], "yesterday"),
            ] {
                let p = plugin();
                let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
                let mut options = vec![("action", action), ("channels", "9")];
                options.push(("at", "2999-01-01T00:00Z"));
                options.extend(filters);
                let reply = run(&p, &mut h, &options);
                assert!(reply.contains(named), "{filters:?}: {reply}");
                assert!(h.scheduled.is_empty(), "{filters:?}");
                tick(&p, &mut h, "step");
                assert!(h.rest_calls.is_empty(), "{filters:?}");
            }
        }
        // A regex of spaces is one, and reaches the job untrimmed.
        let options = [("regex".to_string(), " x".to_string())];
        let f = parse_filters(&host(), &options).unwrap_or_default();
        assert_eq!(f.regex.unwrap().as_str(), " x");
    }

    #[test]
    fn archived_threads_skip_and_other_errors_retry_three_times() {
        let p = plugin();
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
        h = h.answer(
            "DELETE",
            "/channels/9/messages/100",
            400,
            r#"{"code":50083}"#,
        );
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        tick(&p, &mut h, "step");
        assert_eq!(h.scheduled.last(), Some(&(600, "step".to_string())));
        // The thread could not be opened again (the stand-in answers the PATCH with 404): the
        // message stays and the run says why.
        assert!(h.rest_calls.iter().any(|c| {
            c.0 == "PATCH /channels/9"
                && c.1
                    .as_ref()
                    .and_then(|b| b.get("archived"))
                    .and_then(Val::as_bool)
                    == Some(false)
        }));
        assert!(status(&p, &mut h).contains("deleted 0 of 0, failed 1"));
        let p = plugin();
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
        h = h.answer("DELETE", "/channels/9/messages/100", 500, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        tick(&p, &mut h, "step");
        tick(&p, &mut h, "step");
        tick(&p, &mut h, "step");
        let deletes = h
            .rest_calls
            .iter()
            .filter(|c| c.0.starts_with("DELETE"))
            .count();
        assert_eq!(deletes, 3);
        assert_eq!(h.scheduled.last(), Some(&(600, "step".to_string())));
    }

    #[test]
    fn delays_recover_after_five_loops() {
        let mut d = Delays {
            search: 20_000.0,
            delete: 1000.0,
            since_throttle: 0,
        };
        for _ in 0..4 {
            maybe_recover(&mut d);
        }
        assert_eq!((d.search, d.delete), (20_000.0, 1000.0));
        maybe_recover(&mut d);
        assert_eq!((d.search, d.delete), (14_000.0, 700.0));
        for _ in 0..5 {
            maybe_recover(&mut d);
        }
        assert_eq!((d.search, d.delete), (10_000.0, 600.0));
    }

    #[test]
    fn pause_polls_and_stop_ends_the_job() {
        let p = plugin();
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
        h = h.answer("DELETE", "/channels/9/messages/100", 204, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        run(&p, &mut h, &[("action", "pause")]);
        tick(&p, &mut h, "step");
        assert!(h.rest_calls.is_empty());
        assert_eq!(h.scheduled.last(), Some(&(500, "step".to_string())));
        run(&p, &mut h, &[("action", "resume")]);
        run(&p, &mut h, &[("action", "stop")]);
        tick(&p, &mut h, "step");
        assert!(h.rest_calls.is_empty());
        assert!(h.logs.iter().any(|l| l.contains("Stopped by user.")));
        assert!(run(&p, &mut h, &[("action", "stop")]).contains("No deletion is running"));
    }

    #[test]
    fn stop_ends_the_run_at_once_and_the_labels_follow_the_run() {
        let p = plugin();
        assert_eq!(p.menu_label(TITLE_BUTTON), None);
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
        h = h.answer("DELETE", "/channels/9/messages/100", 204, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        assert_eq!(p.menu_label(TITLE_BUTTON), Some("rmcord-title-running"));
        assert_eq!(p.menu_label(MENU_DELETE), Some("menu-rmcord-running"));
        run(&p, &mut h, &[("action", "pause")]);
        assert_eq!(p.menu_label(TITLE_BUTTON), Some("rmcord-title-paused"));
        assert!(h.cancelled.iter().any(|t| t == "step"));
        let reply = run(&p, &mut h, &[("action", "stop")]);
        assert_eq!(reply, "Stopped.");
        // No timer step needed: the run is over, the toast is out, the labels are back.
        assert!(h.logs.iter().any(|l| l.contains("Stopped by user.")));
        assert!(!h.notes.is_empty());
        assert_eq!(p.menu_label(TITLE_BUTTON), None);
        assert!(run(&p, &mut h, &[("action", "stop")]).contains("No deletion is running"));
    }

    #[test]
    fn schedule_waits_in_day_steps_and_can_be_cancelled() {
        let p = plugin();
        let mut h = host();
        let r = run(
            &p,
            &mut h,
            &[
                ("action", "schedule"),
                ("channels", "9"),
                ("at", "2999-01-01T00:00Z"),
            ],
        );
        assert!(!r.is_empty());
        assert_eq!(h.scheduled, vec![(86_400_000, "sched".to_string())]);
        tick(&p, &mut h, "sched");
        assert_eq!(h.scheduled.last(), Some(&(86_400_000, "sched".to_string())));
        run(&p, &mut h, &[("action", "cancel")]);
        assert_eq!(h.cancelled.last(), Some(&"sched".to_string()));
        let n = h.scheduled.len();
        tick(&p, &mut h, "sched");
        assert_eq!(h.scheduled.len(), n);
        // A time in the past is refused.
        run(
            &p,
            &mut h,
            &[
                ("action", "schedule"),
                ("channels", "9"),
                ("at", "2001-01-01T00:00Z"),
            ],
        );
        assert_eq!(h.scheduled.len(), n);
    }

    #[test]
    fn a_due_schedule_starts_the_job() {
        let p = plugin();
        let mut h = answer(host(), SEARCH, 200, &page(&hit("100", "hi"), 1));
        h = h.answer("DELETE", "/channels/9/messages/100", 204, "null");
        {
            let mut st = p.state.lock();
            st.sched = Some(Sched {
                at: now_ms() - 1,
                channels: vec![9],
                filters: Filters::default(),
            });
        }
        tick(&p, &mut h, "sched");
        assert_eq!(h.rest_calls.len(), 2);
        assert_eq!(h.scheduled.last(), Some(&(600, "step".to_string())));
    }

    #[test]
    fn bad_input_is_refused_and_nothing_panics() {
        let p = plugin();
        let mut h = host();
        assert!(!run(&p, &mut h, &[("action", "start")]).is_empty());
        assert!(
            !run(
                &p,
                &mut h,
                &[("action", "start"), ("channels", "9"), ("from", "soon")]
            )
            .is_empty()
        );
        assert!(
            !run(
                &p,
                &mut h,
                &[("action", "start"), ("channels", "9"), ("types", "gif")]
            )
            .is_empty()
        );
        assert!(!run(&p, &mut h, &[("action", "nope")]).is_empty());
        assert!(!run(&p, &mut h, &[("action", "log")]).is_empty());
        assert!(h.scheduled.is_empty());
        // Unknown channel: skipped, the job ends without any REST call.
        run(&p, &mut h, &[("action", "start"), ("channels", "12345")]);
        tick(&p, &mut h, "step");
        assert!(h.rest_calls.is_empty());
        // Garbage frames and a timer with no job.
        let mut f = j(r#"{"op":0,"t":"PHOECORD_TIMER"}"#);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
        let mut no_user = Rec::default();
        assert!(!run(&p, &mut no_user, &[("action", "start"), ("channels", "9")]).is_empty());
    }

    #[test]
    fn dates_parse_like_the_script_and_types_match() {
        assert_eq!(parse_date("2024-01-01"), Some(1_704_067_200_000));
        assert_eq!(parse_date("2024-01-01T00:00:00Z"), Some(1_704_067_200_000));
        assert_eq!(
            parse_date("2024-01-01T02:00+02:00"),
            Some(1_704_067_200_000)
        );
        assert_eq!(parse_date("2024-02-30"), None);
        assert_eq!(parse_date("nope"), None);
        let all = [true; 8];
        assert!(matches_types(&j(r#"{}"#), &all));
        let mut only = [false; 8];
        only[1] = true; // image
        assert!(matches_types(
            &j(r#"{"attachments":[{"content_type":"image/png"}]}"#),
            &only
        ));
        assert!(!matches_types(&j(r#"{"content":"x"}"#), &only));
        assert_eq!(
            retry_in("rate limited: at most 5, retry in 1.5s"),
            Some(1.5)
        );
        assert_eq!(retry_in("boom"), None);
        assert_eq!(format_eta(61_000.0), "1m 1s");
    }

    // --- #541: "Delete My Messages" left some of your messages ------------------------------

    const DM_SEARCH: &str =
        "GET /channels/20/messages/search?author_id=5&sort_by=timestamp&sort_order=desc&offset=";

    fn dm_hit(id: &str, ty: i64) -> String {
        format!(
            r#"[{{"id":"{id}","channel_id":"20","type":{ty},"hit":true,"content":"m{id}","attachments":[],"embeds":[]}}]"#
        )
    }

    /// Ticks the run's timer until it ends (at most `max` steps); the steps it took.
    fn drain(p: &Rmcord, h: &mut Rec, max: usize) -> usize {
        for n in 0..max {
            if p.state.lock().job.as_ref().is_none_or(|j| j.finished) {
                return n;
            }
            tick(p, h, STEP);
        }
        panic!("the run did not end in {max} steps: {:?}", h.rest_calls);
    }

    fn deletes(h: &Rec) -> Vec<&str> {
        h.rest_calls
            .iter()
            .filter(|c| c.0.starts_with("DELETE"))
            .map(|c| c.0.as_str())
            .collect()
    }

    fn report_of(h: &Rec) -> String {
        h.notes.last().map(|n| n.1.clone()).unwrap_or_default()
    }

    /// Discord refused the search, or the channel is not known: nothing was looked at, so the
    /// report does not say that nothing is left.
    #[test]
    fn a_channel_that_could_not_be_searched_is_in_the_report() {
        let p = plugin();
        let mut h = host().answer("GET", &format!("{}0", &DM_SEARCH[4..]), 403, "{}");
        run(&p, &mut h, &[("action", "start"), ("channels", "20,999")]);
        drain(&p, &mut h, 20);
        let report = report_of(&h);
        assert!(!report.contains("Nothing of yours was left"), "{report}");
        assert!(report.contains("Search error (403)"), "{report}");
        assert!(report.contains("Channel 999 not found"), "{report}");
    }

    #[test]
    fn a_rate_limit_is_no_failed_attempt() {
        // Four 429s in a row on one message used to use up its three attempts and leave it.
        let p = plugin();
        let mut h = host()
            .answer_once(
                "GET",
                &format!("{}0", &DM_SEARCH[4..]),
                200,
                &page(&dm_hit("100", 0), 1),
            )
            .answer("GET", &format!("{}0", &DM_SEARCH[4..]), 200, &page("", 0));
        for _ in 0..4 {
            h = h.answer_once(
                "DELETE",
                "/channels/20/messages/100",
                429,
                r#"{"retry_after":0.5}"#,
            );
        }
        h = h.answer_once("DELETE", "/channels/20/messages/100", 204, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "20")]);
        drain(&p, &mut h, 50);
        assert_eq!(deletes(&h).len(), 5);
        let st = status(&p, &mut h);
        assert!(st.contains("deleted 1 of 1, failed 0"), "{st}");
        assert!(
            report_of(&h).contains("Nothing of yours was left"),
            "{}",
            report_of(&h)
        );
    }

    #[test]
    fn messages_that_stay_are_counted_once_and_the_run_ends_with_why() {
        // A call notice (type 3), a message Discord refuses, one that deletes. The two that stay
        // keep their places in the search: the offset moves past them and the run ends.
        let p = plugin();
        let first = format!(
            "{},{},{}",
            dm_hit("100", 3),
            dm_hit("101", 0),
            dm_hit("102", 19)
        );
        let mut h = host()
            .answer(
                "GET",
                &format!("{}0", &DM_SEARCH[4..]),
                200,
                &page(&first, 3),
            )
            .answer("GET", &format!("{}2", &DM_SEARCH[4..]), 200, &page("", 2))
            .answer(
                "DELETE",
                "/channels/20/messages/101",
                403,
                r#"{"code":50013}"#,
            )
            .answer("DELETE", "/channels/20/messages/102", 204, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "20")]);
        drain(&p, &mut h, 20);
        assert_eq!(
            deletes(&h),
            [
                "DELETE /channels/20/messages/101",
                "DELETE /channels/20/messages/102"
            ],
            "the notice is never sent, the refused one once (no retries)"
        );
        assert!(h.rest_calls.iter().any(|c| c.0 == format!("{DM_SEARCH}2")));
        let report = report_of(&h);
        assert!(report.contains("Deleted 1 message(s)"), "{report}");
        assert!(report.contains("Left 2"), "{report}");
        assert!(
            report.contains("1 notice(s) of the client's own"),
            "{report}"
        );
        assert!(report.contains("1 where Discord refused"), "{report}");
        assert!(h.logs.iter().any(|l| l.contains("not deleted")));
    }

    #[test]
    fn the_index_lag_is_waited_out_and_nothing_is_deleted_twice() {
        let p = plugin();
        let first = &format!("{}0", &DM_SEARCH[4..]);
        let mut h = host()
            .answer_once("GET", first, 200, &page(&dm_hit("100", 0), 1))
            // The index still lists the deleted message once more.
            .answer_once("GET", first, 200, &page(&dm_hit("100", 0), 1))
            .answer("GET", first, 200, &page("", 0))
            .answer("DELETE", "/channels/20/messages/100", 204, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "20")]);
        drain(&p, &mut h, 20);
        assert_eq!(deletes(&h).len(), 1);
        let searches = h
            .rest_calls
            .iter()
            .filter(|c| c.0.starts_with("GET"))
            .count();
        assert_eq!(searches, 3, "searched again until the index caught up");
        assert!(h.logs.iter().any(|l| l.contains("index updating")));
        assert!(report_of(&h).contains("Nothing of yours was left"));
    }

    #[test]
    fn a_message_deleted_elsewhere_is_gone_not_failed() {
        let p = plugin();
        let first = &format!("{}0", &DM_SEARCH[4..]);
        let mut h = host()
            .answer_once("GET", first, 200, &page(&dm_hit("100", 0), 1))
            .answer("GET", first, 200, &page("", 0))
            .answer(
                "DELETE",
                "/channels/20/messages/100",
                404,
                r#"{"code":10008}"#,
            );
        run(&p, &mut h, &[("action", "start"), ("channels", "20")]);
        drain(&p, &mut h, 20);
        assert_eq!(deletes(&h).len(), 1, "no retries");
        assert!(status(&p, &mut h).contains("failed 0"));
        assert!(
            report_of(&h).contains("(1 were already gone)"),
            "{}",
            report_of(&h)
        );
    }

    #[test]
    fn a_search_that_never_catches_up_gives_up_and_says_so() {
        let p = plugin();
        let mut h = host().answer("GET", &format!("{}0", &DM_SEARCH[4..]), 200, &page("", 5));
        run(&p, &mut h, &[("action", "start"), ("channels", "20")]);
        drain(&p, &mut h, 100);
        let searches = h.rest_calls.len();
        assert_eq!(searches, MAX_INDEX_WAITS as usize + 1);
        let report = report_of(&h);
        assert!(
            report.contains("5 the search listed but never returned"),
            "{report}"
        );
    }

    #[test]
    fn an_answer_without_hit_marks_still_deletes_your_message() {
        let p = plugin();
        let group = r#"[{"id":"100","channel_id":"20","type":0,"author":{"id":"5"},"content":"x","attachments":[],"embeds":[]}]"#;
        let first = &format!("{}0", &DM_SEARCH[4..]);
        let mut h = host()
            .answer_once("GET", first, 200, &page(group, 1))
            .answer("GET", first, 200, &page("", 0))
            .answer("DELETE", "/channels/20/messages/100", 204, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "20")]);
        drain(&p, &mut h, 20);
        assert_eq!(deletes(&h), ["DELETE /channels/20/messages/100"]);
    }

    #[test]
    fn an_archived_thread_is_opened_again_and_its_message_deleted() {
        let p = plugin();
        let mut h = host()
            .answer_once("GET", &SEARCH[4..], 200, &page(&hit("100", "hi"), 1))
            .answer("GET", &SEARCH[4..], 200, &page("", 0))
            .answer_once(
                "DELETE",
                "/channels/9/messages/100",
                400,
                r#"{"code":50083}"#,
            )
            .answer("DELETE", "/channels/9/messages/100", 204, "null")
            .answer("PATCH", "/channels/9", 200, r#"{"id":"9"}"#);
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        drain(&p, &mut h, 30);
        assert_eq!(deletes(&h).len(), 2);
        assert!(status(&p, &mut h).contains("deleted 1 of 1, failed 0"));
        assert!(
            h.logs
                .iter()
                .any(|l| l.contains("Opened archived thread 9 again"))
        );
    }

    #[test]
    fn a_rate_limited_unarchive_is_asked_again_not_given_up() {
        let p = plugin();
        let mut h = host()
            .answer_once("GET", &SEARCH[4..], 200, &page(&hit("100", "hi"), 1))
            .answer("GET", &SEARCH[4..], 200, &page("", 0))
            .answer_once(
                "DELETE",
                "/channels/9/messages/100",
                400,
                r#"{"code":50083}"#,
            )
            .answer_once(
                "DELETE",
                "/channels/9/messages/100",
                400,
                r#"{"code":50083}"#,
            )
            .answer("DELETE", "/channels/9/messages/100", 204, "null")
            .answer_once("PATCH", "/channels/9", 429, r#"{"retry_after":1}"#)
            .answer("PATCH", "/channels/9", 200, r#"{"id":"9"}"#);
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        drain(&p, &mut h, 30);
        assert_eq!(deletes(&h).len(), 3);
        assert!(status(&p, &mut h).contains("deleted 1 of 1, failed 0"));
    }

    #[test]
    fn the_channels_threads_are_searched_too() {
        let p = plugin();
        // An active thread the client was told of, and an archived one the listing finds.
        let mut f = j(
            r#"{"op":0,"t":"THREAD_CREATE","d":{"id":"31","guild_id":"7","parent_id":"9","type":11,"name":"live"}}"#,
        );
        p.on_event(
            &mut Rec::default(),
            Event::Dispatch {
                name: "THREAD_CREATE",
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
        let thread_search = |id: &str| {
            format!(
                "/guilds/7/messages/search?author_id=5&sort_by=timestamp&sort_order=desc&offset=0&channel_id={id}&include_nsfw=true"
            )
        };
        let in_thread = r#"[{"id":"300","channel_id":"30","type":0,"hit":true,"content":"t","attachments":[],"embeds":[]}]"#;
        let mut h = host()
            .answer("GET", &SEARCH[4..], 200, &page("", 0))
            .answer(
                "GET",
                "/channels/9/threads/archived/public?limit=100",
                200,
                r#"{"threads":[{"id":"30","name":"old","thread_metadata":{"archive_timestamp":"2024-01-01T00:00:00+00:00"}}],"has_more":false}"#,
            )
            .answer(
                "GET",
                "/channels/9/users/@me/threads/archived/private?limit=100",
                200,
                r#"{"threads":[],"has_more":false}"#,
            )
            .answer_once("GET", &thread_search("30"), 200, &page(in_thread, 1))
            .answer("GET", &thread_search("30"), 200, &page("", 0))
            .answer("GET", &thread_search("31"), 200, &page("", 0))
            .answer("DELETE", "/channels/30/messages/300", 204, "null");
        run(&p, &mut h, &[("action", "start"), ("channels", "9")]);
        drain(&p, &mut h, 40);
        let calls: Vec<&str> = h.rest_calls.iter().map(|c| c.0.as_str()).collect();
        assert!(
            calls.contains(&format!("GET {}", thread_search("30")).as_str()),
            "{calls:?}"
        );
        assert!(
            calls.contains(&format!("GET {}", thread_search("31")).as_str()),
            "{calls:?}"
        );
        assert_eq!(deletes(&h), ["DELETE /channels/30/messages/300"]);
        assert!(
            h.logs.iter().any(|l| l.contains("Home > #general > old")),
            "{:?}",
            h.logs
        );
        // The threads' own threads are not listed again.
        let listings = calls
            .iter()
            .filter(|c| c.contains("/threads/archived/"))
            .count();
        assert_eq!(listings, 2);
    }

    #[test]
    fn a_page_of_archived_threads_pages_on_with_before() {
        let scan = ThreadScan {
            parent: 9,
            guild: 7,
            label: "x".into(),
            private: false,
            before: Some("2024-01-01T00:00:00+00:00".into()),
            found: Vec::new(),
        };
        assert_eq!(
            threads_route(&scan),
            "/channels/9/threads/archived/public?limit=100&before=2024-01-01T00:00:00+00:00"
        );
    }

    #[test]
    fn the_manifest_and_wants_match_the_plan() {
        let p = Rmcord::new();
        assert_eq!(p.manifest().id, "rmcord");
        assert_eq!(p.manifest().vencord.as_deref(), Some("rmcord"));
        assert!(p.wants(&EventKind::Dispatch { name: TIMER_EVENT }));
        assert!(p.wants(&EventKind::RestRequest {
            method: "POST",
            route: "/interactions"
        }));
        assert!(!p.wants(&EventKind::RestRequest {
            method: "GET",
            route: "/users/@me"
        }));
        assert!(p.wants_gateway());
        assert!(p.wants(&EventKind::Ui {
            name: "title_bar_action"
        }));
        assert!(p.wants(&EventKind::Dispatch {
            name: "THREAD_CREATE"
        }));
    }

    #[test]
    fn the_title_bar_button_is_declared_and_opens_the_right_window() {
        let p = plugin();
        assert!(
            p.manifest()
                .menu
                .iter()
                .any(|e| e.id == TITLE_BUTTON && e.menu == MenuKind::TitleBar)
        );
        let click = |channel_id| UiEvent::TitleBarAction {
            entry: TITLE_BUTTON,
            channel_id,
        };
        // No channel known and no run: the status and how to start, nothing deleted.
        let mut h = host();
        h.draws_modals = true;
        p.on_event(&mut h, Event::Ui(click(None)));
        assert_eq!(h.modals.last().map(|m| m.id.as_str()), Some(IDLE_WINDOW));
        // The channel shown: the same question as the channel menu's.
        p.on_event(&mut h, Event::Ui(click(Some(9))));
        assert_eq!(h.modals.last().map(|m| m.id.as_str()), Some(CONFIRM_WINDOW));
        assert!(h.rest_calls.is_empty(), "nothing before the confirmation");
        let press = UiEvent::ModalAction {
            modal: CONFIRM_WINDOW,
            action: CONFIRM,
        };
        p.on_event(&mut h, Event::Ui(press));
        // While it runs: the status with Stop.
        p.on_event(&mut h, Event::Ui(click(Some(20))));
        assert_eq!(h.modals.last().map(|m| m.id.as_str()), Some(RUN_WINDOW));
    }
}
