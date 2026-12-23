//! ExportMessages: save a channel, a DM or one message to a file (Equicord: ExportMessages).
//!
//! From Equicord `src/equicordplugins/exportMessages/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2025 Vendicated and contributors; authors veygax, dat_insanity). Equicord's message menu has
//! "Export Message", which writes that one message to a text file ([`format`] keeps its shape)
//! and shows the file in its folder (`openFileAfterExport`, on by default). Not ported:
//! `exportContacts`, the friends list to the clipboard.
//!
//! PhoeCord adds the whole chat: "Export Messages" in a channel's menu and in a DM's, and
//! `/phoecord export`. A window asks how much (the last N messages, since a date, or everything
//! the account can see) and saves as HTML, text or JSON.
//!
//! **How it runs.** `GET /channels/{id}/messages?limit=100&before=…` from the newest message back,
//! one page per timer step ([`PAUSE_MS`]), through the host's rate limiter; a 429 (Discord's or the
//! host's own) waits as long as it says. Messages sent meanwhile are not in the file. Each page is
//! written to disk at once ([`outside::ExportFile`]) and forgotten; the end turns the pages
//! around into one file, oldest message first, in the Downloads folder. Nothing but the count and
//! the place is kept in memory. Attachments are links, which Discord lets expire.
//!
//! **Errors.** A failed request is tried [`MAX_TRIES`] times, waiting longer each time; then the
//! export stands still and its window offers "Resume", which goes on from the same place, and
//! "Save what is there". A closed client ends it: the place is not kept over a restart.
//!
//! **Several accounts.** One export at a time for each account; its requests, timers and window
//! are that account's. Nothing about what is exported is logged, only counts.

mod format;

use crate::commands::{Args, FnCmd, Subcommand};
use crate::copy_file_contents::fetch_message;
use crate::outside::{self, ExportFile};
use crate::rmcord::{is_interaction, now_ms, opt, parse_date, parse_interaction, retry_in};
use crate::state::Shared;
use format::{Channel, EPOCH_MS, Format};
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton,
    ModalItem, Plugin, TIMER_EVENT, UiEvent, Val, Verdict,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "export_messages";
/// Equicord's setting: show the file in its folder once it is saved.
pub const SETTING_OPEN: &str = "openFileAfterExport";
/// The menu entries: one message (Equicord's), a channel, a DM (its user menu).
const MENU_MESSAGE: &str = "export_message";
const MENU_CHANNEL: &str = "export_channel";
const MENU_DM: &str = "export_dm";
/// The window that asks how much, its field, and the one that shows how far it is.
const ASK: &str = "ask";
const RANGE: &str = "range";
const RUN: &str = "run";
const RESUME: &str = "resume";
const KEEP: &str = "keep";
const CANCEL: &str = "cancel";
const CLOSE: &str = "close";
/// The timers' tag; the export's number follows.
const STEP: &str = "step:";
/// Messages one request asks for (Discord's most).
const PAGE: usize = 100;
/// Between two pages: the host lets a plugin make five calls in five seconds.
const PAUSE_MS: u64 = 1_100;
/// Failed requests in a row before the export stands still.
const MAX_TRIES: u32 = 5;
/// The longest wait taken from a 429.
const MAX_WAIT_MS: u64 = 15 * 60 * 1000;
/// Pages between two updates of the open window, and between two log lines.
const SHOW_EVERY: u64 = 5;
const LOG_EVERY: u64 = 50;
/// An export whose timer is this late lost it (the plugin was off for a while).
const LOST: Duration = Duration::from_secs(60);

/// How much is exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    /// The newest so many.
    Last(u64),
    /// From this snowflake on.
    Since(u64),
    All,
}

impl Range {
    /// Nothing or `all`; a number; a date (`YYYY-MM-DD`, from its start in local time, or with
    /// `THH:MM`). `None` for anything else, a zero or a date to come.
    pub fn parse(text: &str) -> Option<Range> {
        let text = text.trim();
        if text.is_empty() || text.eq_ignore_ascii_case("all") {
            return Some(Range::All);
        }
        if text.bytes().all(|b| b.is_ascii_digit()) {
            return text.parse().ok().filter(|n| *n > 0).map(Range::Last);
        }
        let ms = if text.contains(['T', ' ']) {
            parse_date(text)
        } else {
            parse_date(&format!("{text}T00:00"))
        }?;
        if ms > now_ms() {
            return None;
        }
        // Before Discord there is nothing: everything.
        Some(Range::Since(((ms - EPOCH_MS).max(0) as u64) << 22))
    }
}

/// Why an export stands still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    /// Discord did not answer, again and again.
    Network,
    /// The account may not read the channel (any more).
    Access,
    /// The disk refused a page or the file.
    Disk,
}

impl Stop {
    fn key(self) -> &'static str {
        match self {
            Stop::Network => "export-stopped-network",
            Stop::Access => "export-stopped-access",
            Stop::Disk => "export-stopped-disk",
        }
    }
}

/// One export.
struct Job {
    id: u64,
    channel: Channel,
    format: Format,
    range: Range,
    file: Box<dyn ExportFile>,
    /// The oldest message written: the next page is before it.
    before: Option<u64>,
    count: u64,
    pages: u64,
    tries: u32,
    stopped: Option<Stop>,
    /// Every message is written, only the file is to be saved.
    complete: bool,
    /// Its window is open.
    watched: bool,
    /// When the next step is due.
    due: Instant,
}

#[derive(Default)]
struct State {
    last_id: u64,
    /// The export of each account.
    jobs: HashMap<Option<u64>, Job>,
    /// The channel an account's window asks about, and what was typed in it.
    asked: HashMap<Option<u64>, (Channel, String)>,
    /// What the command answers, by account.
    replies: HashMap<Option<u64>, String>,
}

/// Starts a file.
type Start = fn() -> std::io::Result<Box<dyn ExportFile>>;

pub struct ExportMessages {
    manifest: Manifest,
    state: Shared<State>,
    start: Start,
}

/// The messages of one page that the range takes, newest first, and whether the range ends here.
fn take(page: &[Val], range: Range, count: u64) -> (Vec<&Val>, bool) {
    let mut messages: Vec<(u64, &Val)> = page
        .iter()
        .filter_map(|m| Some((m.id_at(&["id"])?, m)))
        .collect();
    messages.sort_unstable_by_key(|(id, _)| std::cmp::Reverse(*id));
    // Only an empty page is the end: Discord may leave messages out of a page.
    let mut end = messages.is_empty();
    match range {
        Range::All => {}
        Range::Last(n) => {
            let left = n.saturating_sub(count);
            messages.truncate(usize::try_from(left).unwrap_or(usize::MAX));
            end |= messages.len() as u64 >= left;
        }
        Range::Since(from) => {
            let all = messages.len();
            messages.retain(|(id, _)| *id >= from);
            end |= messages.len() < all;
        }
    }
    (messages.into_iter().map(|(_, m)| m).collect(), end)
}

/// How long a 429 asks to wait, ms.
fn wait_of(r: &HostResponse) -> u64 {
    let number = |v: &Val| match v {
        Val::Float(f) => Some(*f),
        v => v.as_i64().map(|n| n as f64),
    };
    let secs = r
        .body
        .as_ref()
        .and_then(|b| b.get("retry_after"))
        .and_then(number)
        .or_else(|| {
            let (_, v) = r.headers.iter().find(|(k, _)| k == "retry-after")?;
            v.trim().parse().ok()
        })
        .unwrap_or(5.0);
    wait_ms(secs)
}

fn wait_ms(secs: f64) -> u64 {
    ((secs.max(0.0) * 1000.0).ceil() as u64).min(MAX_WAIT_MS) + 250
}

/// What a channel object says for the file's title: its name, else who the DM is with.
fn channel_from(c: &Val) -> Channel {
    let guild = c.id_at(&["guild_id"]);
    let mut name = c.str_at(&["name"]).unwrap_or("").to_string();
    if name.is_empty() {
        let people: Vec<&str> = c
            .get("recipients")
            .map(Val::as_list)
            .unwrap_or(&[])
            .iter()
            .filter_map(|u| u.str_at(&["username"]))
            .collect();
        name = people.join(", ");
    }
    Channel {
        id: c.id_at(&["id"]).unwrap_or(0),
        guild,
        name,
        server: guild.is_some(),
    }
}

/// The file's name: what it is of and the day, short enough for every disk. The loader replaces
/// what a file name may not have.
fn file_name(channel: &Channel, format: Format) -> String {
    let name: String = channel.name.chars().take(60).collect();
    let name = name.replace(['/', '\\'], "_");
    let name = match name.trim() {
        "" => channel.id.to_string(),
        n => n.to_string(),
    };
    let day = format::local_time(now_ms());
    let day = day.split(' ').next().unwrap_or("");
    format!("{name} {day}.{}", format.extension())
}

fn title(host: &dyn Host) -> String {
    host.t("menu-export-messages", &[])
}

impl ExportMessages {
    pub fn new() -> ExportMessages {
        ExportMessages::with_files(outside::export)
    }

    fn with_files(start: Start) -> ExportMessages {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ExportMessages",
            env!("CARGO_PKG_VERSION"),
            "Saves a message, a channel or a DM to a file",
        );
        m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        m.authors = vec!["veygax".into(), "dat_insanity".into()];
        m.menu = vec![
            MenuEntry::new(MENU_MESSAGE, "menu-export-message").with_icon("Download"),
            MenuEntry::new(MENU_CHANNEL, "menu-export-messages")
                .in_menu(MenuKind::Channel)
                .with_icon("Download"),
            MenuEntry::new(MENU_DM, "menu-export-messages")
                .in_menu(MenuKind::User)
                .with_icon("Download"),
        ];
        ExportMessages {
            manifest: m,
            state: Shared::default(),
            start,
        }
    }

    /// `/phoecord export`. The work is done when its request passes this plugin, so that it runs
    /// as the plugin; the command hands back the answer.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "export",
            "Save this chat to a file",
            move |host: &mut dyn Host, _: &Args| {
                let account = host.self_id();
                let said = state.lock().replies.remove(&account);
                said.unwrap_or_else(|| host.t("export-none", &[]))
            },
        )
        .option(
            "range",
            "How many last messages, or a date (YYYY-MM-DD); empty: all",
            false,
        )
        .option("format", "html (default), text or json", false)
        .option(
            "action",
            "start (default), status, resume, keep (stop and save) or cancel",
            false,
        )
        .option("channel", "Channel ID; empty: this chat", false)
        .boxed()
    }

    // ---- the run ----

    /// Starts an export; what to tell the user.
    fn begin(
        &self,
        host: &mut dyn Host,
        channel: Channel,
        range: Range,
        format: Format,
    ) -> Result<String, String> {
        let account = host.self_id();
        if self.state.lock().jobs.contains_key(&account) {
            return Err(host.t("export-busy", &[]));
        }
        let file = (self.start)().map_err(|e| {
            host.log(&format!("export: no file ({})", e.kind()));
            host.t("export-stopped-disk", &[])
        })?;
        let name = channel.title();
        {
            let mut st = self.state.lock();
            st.last_id += 1;
            let id = st.last_id;
            st.jobs.insert(
                account,
                Job {
                    id,
                    channel,
                    format,
                    range,
                    file,
                    before: None,
                    count: 0,
                    pages: 0,
                    tries: 0,
                    stopped: None,
                    complete: false,
                    watched: false,
                    due: Instant::now(),
                },
            );
        }
        if !self.next(host, account, 50) {
            self.state.lock().jobs.remove(&account);
            return Err(host.t("export-stopped-network", &[]));
        }
        host.log(&format!("export: started ({})", format.name()));
        Ok(host.t("export-started", &[("channel", &name)]))
    }

    /// Asks for the next step of `account`'s export in `after_ms`; `false` when the host cannot.
    fn next(&self, host: &mut dyn Host, account: Option<u64>, after_ms: u64) -> bool {
        let id = {
            let mut st = self.state.lock();
            let Some(job) = st.jobs.get_mut(&account) else {
                return false;
            };
            job.due = Instant::now() + Duration::from_millis(after_ms);
            job.id
        };
        host.schedule_as_event(after_ms, &format!("{STEP}{id}"))
            .is_ok()
    }

    /// Stands the export still and says so.
    fn halt(&self, host: &mut dyn Host, account: Option<u64>, why: Stop) {
        let count = {
            let mut st = self.state.lock();
            let Some(job) = st.jobs.get_mut(&account) else {
                return;
            };
            job.stopped = Some(why);
            job.count
        };
        host.log(&format!("export: stopped after {count} messages ({why:?})"));
        let watched = self.refresh(host, account);
        if !watched {
            let (title, body) = (title(host), host.t(why.key(), &[]));
            let how = host.t("export-how-resume", &[]);
            host.notify(&title, &format!("{body} {how}"));
        }
    }

    /// One page. The state is not held while Discord is asked: the client's own threads may be
    /// waiting for it with a click.
    fn step(&self, host: &mut dyn Host, id: u64) {
        let account = host.self_id();
        let running = |st: &State| {
            st.jobs
                .get(&account)
                .is_some_and(|j| j.id == id && j.stopped.is_none())
        };
        let route = {
            let st = self.state.lock();
            let Some(job) = st.jobs.get(&account).filter(|_| running(&st)) else {
                return;
            };
            let limit = match job.range {
                Range::Last(n) => n.saturating_sub(job.count).clamp(1, PAGE as u64),
                _ => PAGE as u64,
            };
            let mut route = format!("/channels/{}/messages?limit={limit}", job.channel.id);
            if let Some(before) = job.before {
                route.push_str(&format!("&before={before}"));
            }
            route
        };
        let answer = host.rest("GET", &route, None);
        // Cancelled, or another one started, meanwhile.
        if !running(&self.state.lock()) {
            return;
        }
        let page = match answer {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(page @ Val::List(_)),
                ..
            }) => page,
            Ok(r) if r.status == 429 => {
                self.next(host, account, wait_of(&r));
                return;
            }
            Ok(r) if matches!(r.status, 401 | 403 | 404) => {
                return self.halt(host, account, Stop::Access);
            }
            Err(e) if retry_in(&e).is_some() => {
                self.next(host, account, wait_ms(retry_in(&e).unwrap_or(1.0)));
                return;
            }
            _ => {
                let tries = {
                    let mut st = self.state.lock();
                    let Some(job) = st.jobs.get_mut(&account).filter(|j| j.id == id) else {
                        return;
                    };
                    job.tries += 1;
                    job.tries
                };
                if tries >= MAX_TRIES || !self.next(host, account, 1000 << tries) {
                    self.halt(host, account, Stop::Network);
                }
                return;
            }
        };
        // Written under the lock, so a cancel cannot come between the page and its place.
        let (end, pages, count) = {
            let mut st = self.state.lock();
            if !running(&st) {
                return;
            }
            let Some(job) = st.jobs.get_mut(&account) else {
                return;
            };
            job.tries = 0;
            let (messages, end) = take(page.as_list(), job.range, job.count);
            if let Some(oldest) = messages.last().and_then(|m| m.id_at(&["id"])) {
                let format = job.format;
                let texts: Vec<String> = messages
                    .iter()
                    .rev()
                    .map(|m| format::message(m, format))
                    .collect();
                if job.file.write(&texts.join(format.between())).is_err() {
                    drop(st);
                    return self.halt(host, account, Stop::Disk);
                }
                job.before = Some(oldest);
                job.count += messages.len() as u64;
                job.pages += 1;
            }
            job.complete = end;
            (end, job.pages, job.count)
        };
        if end {
            return self.save(host, account);
        }
        if pages.is_multiple_of(LOG_EVERY) {
            host.log(&format!("export: {count} messages so far"));
        }
        if pages.is_multiple_of(SHOW_EVERY) || pages == 1 {
            self.refresh(host, account);
        }
        if !self.next(host, account, PAUSE_MS) {
            self.halt(host, account, Stop::Network);
        }
    }

    /// Writes the file from what there is and ends the export; a refused file keeps it.
    fn save(&self, host: &mut dyn Host, account: Option<u64>) {
        // Out of the state meanwhile: a long file takes a moment.
        let Some(mut job) = self.state.lock().jobs.remove(&account) else {
            return;
        };
        let (head, tail) = format::ends(job.format, &job.channel, job.count, now_ms());
        let name = file_name(&job.channel, job.format);
        let saved = job.file.save(&name, &head, job.format.between(), &tail);
        match saved {
            Ok(path) => {
                host.log(&format!("export: saved {} messages", job.count));
                self.saved(host, &path, job.count, job.watched);
            }
            Err(e) => {
                host.log(&format!("export: the file was not saved ({})", e.kind()));
                self.state.lock().jobs.entry(account).or_insert(job);
                self.halt(host, account, Stop::Disk);
            }
        }
    }

    /// Says where a file is, in the open window or a notification, and shows it in its folder.
    fn saved(&self, host: &mut dyn Host, path: &str, count: u64, window: bool) {
        let count = count.to_string();
        let title = title(host);
        let body = host.t("export-saved", &[("count", &count), ("path", path)]);
        let modal = Modal::new(RUN, title.clone())
            .text(body.clone())
            .button(ModalButton::new(CLOSE, host.t("export-close", &[])));
        if !window || host.open_modal(modal).is_err() {
            host.notify(&title, &body);
        }
        let open = host.setting(SETTING_OPEN).and_then(|v| v.as_bool());
        if open.unwrap_or(true) {
            outside::reveal(path);
        }
    }

    /// Goes on after a stop, or after a timer that was lost.
    fn resume(&self, host: &mut dyn Host) -> String {
        let account = host.self_id();
        let complete = {
            let mut st = self.state.lock();
            st.last_id += 1;
            let id = st.last_id;
            let Some(job) = st.jobs.get_mut(&account) else {
                return host.t("export-none", &[]);
            };
            if job.stopped.is_none() && job.due.elapsed() < LOST {
                None
            } else {
                // A new number: a step still on its way is no longer this export's.
                job.id = id;
                job.stopped = None;
                job.tries = 0;
                Some(job.complete)
            }
        };
        match complete {
            None => self.status(host),
            Some(true) => {
                self.save(host, account);
                self.status(host)
            }
            Some(false) => {
                if !self.next(host, account, 50) {
                    self.halt(host, account, Stop::Network);
                }
                self.status(host)
            }
        }
    }

    /// Stops and saves what is there.
    fn keep(&self, host: &mut dyn Host) -> String {
        let account = host.self_id();
        {
            let mut st = self.state.lock();
            let Some(job) = st.jobs.get_mut(&account) else {
                return host.t("export-none", &[]);
            };
            job.complete = true;
        }
        self.save(host, account);
        if self.state.lock().jobs.contains_key(&account) {
            return self.status(host);
        }
        host.t("export-kept", &[])
    }

    fn cancel(&self, host: &mut dyn Host) -> String {
        let account = host.self_id();
        let gone = self.state.lock().jobs.remove(&account).is_some();
        if gone {
            host.log("export: cancelled");
        }
        host.t(
            if gone {
                "export-cancelled"
            } else {
                "export-none"
            },
            &[],
        )
    }

    // ---- what the user sees ----

    /// How far the account's export is.
    fn status(&self, host: &dyn Host) -> String {
        let st = self.state.lock();
        let Some(job) = st.jobs.get(&host.self_id()) else {
            return host.t("export-none", &[]);
        };
        let channel = job.channel.title();
        let mut count = job.count.to_string();
        if let Range::Last(n) = job.range {
            count.push_str(&format!(" / {n}"));
        }
        let mut out = host.t(
            "export-progress",
            &[("channel", &channel), ("count", &count)],
        );
        if let Some(before) = job.before {
            let date = format::local_time(format::time_of(before));
            out.push('\n');
            out.push_str(&host.t("export-reached", &[("date", &date)]));
        }
        if let Some(why) = job.stopped {
            out.push('\n');
            out.push_str(&host.t(why.key(), &[]));
        }
        out
    }

    /// Opens (or draws again) the window of the account's export; `false` without one.
    fn show_run(&self, host: &mut dyn Host) -> bool {
        let account = host.self_id();
        let Some(still) = self
            .state
            .lock()
            .jobs
            .get(&account)
            .map(|j| j.stopped.is_some() || j.due.elapsed() >= LOST)
        else {
            return false;
        };
        let mut modal = Modal::new(RUN, title(host)).text(self.status(host));
        if still {
            modal = modal.button(
                ModalButton::new(RESUME, host.t("export-resume", &[])).tone(ButtonTone::Primary),
            );
        }
        let modal = modal
            .button(ModalButton::new(KEEP, host.t("export-keep", &[])))
            .button(ModalButton::new(CANCEL, host.t("export-cancel", &[])).tone(ButtonTone::Danger))
            .button(ModalButton::new(CLOSE, host.t("export-hide", &[])));
        let open = host.open_modal(modal).is_ok();
        if let Some(job) = self.state.lock().jobs.get_mut(&account) {
            job.watched = open;
        }
        open
    }

    /// Draws the export's window again if it is open.
    fn refresh(&self, host: &mut dyn Host, account: Option<u64>) -> bool {
        let watched = self
            .state
            .lock()
            .jobs
            .get(&account)
            .is_some_and(|j| j.watched);
        watched && self.show_run(host)
    }

    /// A menu's entry: the export that runs, else the question about `channel`.
    fn ask(&self, host: &mut dyn Host, channel: u64) {
        if self.show_run(host) {
            return;
        }
        let (title, account) = (title(host), host.self_id());
        let Some(channel) = self.channel(host, channel) else {
            let body = host.t("export-stopped-access", &[]);
            return host.notify(&title, &body);
        };
        let name = channel.title();
        let mut modal = Modal::new(ASK, title.clone())
            .text(host.t("export-ask", &[("channel", &name)]))
            .field(RANGE, host.t("export-range", &[]))
            .with(ModalItem::Muted(host.t("export-note", &[])));
        for f in Format::ALL {
            let label = host.t("export-as", &[("format", &f.name().to_uppercase())]);
            modal = modal.button(ModalButton::new(f.name(), label));
        }
        let modal = modal.button(ModalButton::new(CLOSE, host.t("export-close", &[])));
        self.state
            .lock()
            .asked
            .insert(account, (channel, String::new()));
        if host.open_modal(modal).is_err() {
            self.state.lock().asked.remove(&account);
            let body = host.t("export-command", &[]);
            host.notify(&title, &body);
        }
    }

    /// `channel`'s name and server from Discord; `None` when the account cannot see it.
    fn channel(&self, host: &mut dyn Host, channel: u64) -> Option<Channel> {
        match host.rest("GET", &format!("/channels/{channel}"), None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(c),
                ..
            }) => Some(Channel {
                id: channel,
                ..channel_from(&c)
            }),
            Ok(r) if matches!(r.status, 401 | 403 | 404) => None,
            // Discord is busy: the export itself waits for it, only the name is missing.
            _ => Some(Channel {
                id: channel,
                name: channel.to_string(),
                ..Channel::default()
            }),
        }
    }

    /// The DM with `user`, from the account's own list: nothing is opened.
    fn dm_with(&self, host: &mut dyn Host, user: u64) -> Option<u64> {
        let r = host.rest("GET", "/users/@me/channels", None).ok()?;
        r.body?
            .as_list()
            .iter()
            .find(|c| {
                c.get("type").and_then(Val::as_i64) == Some(1)
                    && c.get("recipients")
                        .map(Val::as_list)
                        .unwrap_or(&[])
                        .iter()
                        .any(|u| u.id_at(&["id"]) == Some(user))
            })?
            .id_at(&["id"])
    }

    /// Equicord's entry: one message, as text.
    fn one(&self, host: &mut dyn Host, channel: u64, message: u64) {
        let said = match fetch_message(host, channel, message) {
            None => "export-stopped-access",
            Some(m) => {
                let day = format::local_time(format::time_of(message));
                let day = day.split(' ').next().unwrap_or("");
                let name = format!("message-{message}-{day}.txt");
                let text = format::message(&m, Format::Text);
                match (self.start)().and_then(|mut f| f.save(&name, &text, "", "\n")) {
                    Ok(path) => return self.saved(host, &path, 1, false),
                    Err(_) => "export-stopped-disk",
                }
            }
        };
        let (title, body) = (host.t("menu-export-message", &[]), host.t(said, &[]));
        host.notify(&title, &body);
    }

    fn pressed(&self, host: &mut dyn Host, modal: &str, action: &str) {
        let account = host.self_id();
        match (modal, action) {
            (ASK, _) => {
                let asked = self.state.lock().asked.remove(&account);
                let (Some((channel, typed)), Some(format)) = (asked, Format::from_name(action))
                else {
                    return;
                };
                let said = match Range::parse(&typed) {
                    None => Err(host.t("export-bad-range", &[])),
                    Some(range) => self.begin(host, channel, range, format),
                };
                match said {
                    Ok(_) if self.show_run(host) => {}
                    Ok(said) | Err(said) => {
                        let title = title(host);
                        host.notify(&title, &said);
                    }
                }
            }
            (RUN, RESUME) => {
                self.resume(host);
                self.show_run(host);
            }
            (RUN, KEEP) => {
                self.keep(host);
            }
            (RUN, CANCEL) => {
                let (title, said) = (title(host), self.cancel(host));
                host.notify(&title, &said);
            }
            (RUN, _) => self.unwatch(account),
            _ => {}
        }
    }

    fn unwatch(&self, account: Option<u64>) {
        if let Some(job) = self.state.lock().jobs.get_mut(&account) {
            job.watched = false;
        }
    }

    /// `/phoecord export`, typed in `here`.
    fn commanded(
        &self,
        host: &mut dyn Host,
        here: Option<u64>,
        options: &[(String, String)],
    ) -> String {
        match opt(options, "action").unwrap_or("start") {
            "status" => self.status(host),
            "resume" => self.resume(host),
            "keep" | "stop" => self.keep(host),
            "cancel" => self.cancel(host),
            "start" => {
                let Some(range) = Range::parse(opt(options, "range").unwrap_or("")) else {
                    return host.t("export-bad-range", &[]);
                };
                let format = match opt(options, "format") {
                    None => Some(Format::Html),
                    Some(f) => Format::from_name(f),
                };
                let Some(format) = format else {
                    return host.t("export-bad-format", &[]);
                };
                let channel = match opt(options, "channel") {
                    None => here,
                    Some(c) => c
                        .trim_start_matches("<#")
                        .trim_end_matches('>')
                        .parse()
                        .ok(),
                };
                let channel = channel.and_then(|c| self.channel(host, c));
                match channel {
                    None => host.t("export-stopped-access", &[]),
                    Some(c) => self.begin(host, c, range, format).unwrap_or_else(|e| e),
                }
            }
            _ => host.t("export-bad-action", &[]),
        }
    }

    fn ui(&self, host: &mut dyn Host, event: UiEvent<'_>) {
        match event {
            UiEvent::MenuAction {
                entry: MENU_MESSAGE,
                channel_id,
                message_id,
            } => self.one(host, channel_id, message_id),
            UiEvent::ChannelMenuAction {
                entry: MENU_CHANNEL,
                channel_id,
                ..
            } => self.ask(host, channel_id),
            UiEvent::UserMenuAction {
                entry: MENU_DM,
                user_id,
                guild_id: None,
                ..
            } => match self.dm_with(host, user_id) {
                Some(dm) => self.ask(host, dm),
                None => {
                    let (title, body) = (title(host), host.t("export-no-dm", &[]));
                    host.notify(&title, &body);
                }
            },
            UiEvent::ModalField {
                modal: ASK,
                field: RANGE,
                value,
            } => {
                let account = host.self_id();
                if let Some((_, typed)) = self.state.lock().asked.get_mut(&account) {
                    *typed = value.chars().take(64).collect();
                }
            }
            UiEvent::ModalAction { modal, action } => self.pressed(host, modal, action),
            UiEvent::ModalClosed { modal: ASK, .. } => {
                let account = host.self_id();
                self.state.lock().asked.remove(&account);
            }
            UiEvent::ModalClosed { modal: RUN, .. } => self.unwatch(host.self_id()),
            _ => {}
        }
    }
}

impl Default for ExportMessages {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ExportMessages {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => is_interaction(method, route),
            EventKind::Dispatch { name } => *name == TIMER_EVENT,
            EventKind::Ui { name } => matches!(
                *name,
                "menu_action"
                    | "channel_menu_action"
                    | "user_menu_action"
                    | "modal_field"
                    | "modal_action"
                    | "modal_closed"
            ),
            _ => false,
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
                    && sub == "export"
                {
                    let said = self.commanded(host, body.id_at(&["channel_id"]), &options);
                    let account = host.self_id();
                    self.state.lock().replies.insert(account, said);
                }
            }
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                let id = payload
                    .str_at(&["d", "tag"])
                    .and_then(|t| t.strip_prefix(STEP))
                    .and_then(|n| n.parse().ok());
                if let Some(id) = id {
                    self.step(host, id);
                }
            }
            Event::Ui(event) => self.ui(host, event),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests;
