//! TimezoneDB: show the local time of the people you talk to (Vencord userplugin: TimezoneDB).
//!
//! Ported from the TimezoneDB plugin for Vencord (https://wiki.vencord.dev/article/TimezoneDB,
//! Vencord pull request 376; GPL-3.0-or-later, Copyright (c) 2022 AAGaming and contributors). The
//! plugin keeps a timezone per user in two places: a list of your own (`/phoecord timezone`,
//! saved in the plugin's store, always wins) and the public TimezoneDB service, where people set
//! their own zone (the browser's zone, after signing in with Discord). Vencord shows the local
//! time on profiles and next to message timestamps.
//!
//! Here: `MESSAGE_CREATE` notes who wrote each message; the first time an author is seen their zone
//! is asked from the service (`GET /api/user/{id}`, answer
//! `{"userId": "1", "timezoneId": "Europe/Berlin", "timezone": "+1"}`, 404 for a user who set none), the answer is kept for an hour and a failure pauses the lookups
//! for five minutes. The header clock is the author's local time, `◷ 14:05`, placed after the
//! author's name by the loader's row hook (`phoecord_loader::hooks::row_ui`, from
//! [`shared_zones`]). On a proxy launch the plugin runs in the proxy, and the loader asks it for
//! each drawn message's clock over the pipe ([`Zones::clock_of`], `zone.get`). The authors of the
//! history the client loads are noted too; their zone is asked from the service only once a row
//! with their message is drawn, a few at a time on the plugin's own timer ([`TICK_MS`]).
//!
//! A user's context menu has "Local time" with their time in the label (the loader's
//! `hooks::user_time`, from [`Zones::clock_of_user`]); a click tells the time and the zone's name.
//! Vencord's entry there sets a zone, which needs a text window: `/phoecord timezone` does it here.
//!
//! needs: the profile popout line; the service's sign-in (to
//! set your own zone) stays on its web page.
//!
//! Switching it on: `[plugins.timezone_db] enabled = true`. Settings: `showInMessages` (true),
//! `use24Hour` (true), `lookUp` (true; off keeps to your own list and never calls the service).

use crate::bounded::Bounded;
use crate::commands::{FnCmd, Subcommand};
use crate::header_marks::{HeaderMark, Mark, author_names};
use crate::state::Shared;
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "timezone_db";
const API_HOST: &str = "timezonedb.catvibers.me";
/// The user menu's entry.
pub const MENU_TIME: &str = "local_time";
const MENU_LABEL: &str = "menu-local-time";
/// The string for someone who set no zone.
pub const NO_ZONE: &str = "local-time-none";
const KV_OVERRIDES: &str = "overrides";
/// How long a looked-up zone (or "none") is trusted.
const TTL: Duration = Duration::from_secs(3600);
/// How long the service is left alone after a failed call.
const PAUSE: Duration = Duration::from_secs(300);
/// Authors whose zone is kept, and messages whose author is remembered.
const ZONES: usize = 2048;
const MESSAGES: usize = 4096;
const GREY: u32 = 0x949BA4;
/// How often the authors that drawn rows asked for are looked up, and how many each time.
pub const TICK_MS: u64 = 1000;
const TICK_TAG: &str = "look_up";
const PER_TICK: usize = 2;
/// A tick that did not come by now is lost (the plugin was off when it was due).
const TICK_LOST: Duration = Duration::from_millis(10 * TICK_MS);
/// The most authors waiting for a lookup.
const MAX_QUEUE: usize = 64;

/// What a row needs to draw a clock: numbers only, so it can cross the pipe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// The author's offset from UTC now, in minutes; `None`: no zone known.
    pub offset_min: Option<i32>,
    pub h24: bool,
    /// The author's zone is being looked up: ask again soon.
    pub pending: bool,
}

/// `14:05`, or `2:05 PM` when `h24` is off.
fn time_text(h: i64, m: i64, h24: bool) -> String {
    if h24 {
        format!("{h:02}:{m:02}")
    } else {
        let (h12, am) = (if h % 12 == 0 { 12 } else { h % 12 }, h < 12);
        format!("{h12}:{m:02} {}", if am { "AM" } else { "PM" })
    }
}

/// The local time of someone `offset_min` minutes from UTC, at `now_ms` (Unix milliseconds).
/// `None` for an offset no zone has.
pub fn offset_time(offset_min: i32, h24: bool, now_ms: i64) -> Option<String> {
    if offset_min.abs() > 26 * 60 {
        return None;
    }
    let minutes = (now_ms.div_euclid(60_000) + i64::from(offset_min)).rem_euclid(24 * 60);
    Some(time_text(minutes / 60, minutes % 60, h24))
}

/// [`offset_time`] as the header clock.
pub fn offset_mark(offset_min: i32, h24: bool, now_ms: i64) -> Option<Mark> {
    Some(Mark {
        text: format!("\u{25F7} {}", offset_time(offset_min, h24, now_ms)?),
        color: GREY,
    })
}

/// The offset of `zone` from UTC at `now`, in minutes.
fn offset_of(zone: &str, now: jiff::Timestamp) -> Option<i32> {
    let tz = jiff::tz::TimeZone::get(zone).ok()?;
    Some(tz.to_offset(now).seconds().div_euclid(60))
}

/// The clock text of `zone` (an IANA name) at `now`: `14:05`, or `2:05 PM` when `h24` is off.
/// `None` for a name the zone database does not know.
fn clock_text(zone: &str, now: jiff::Timestamp, h24: bool) -> Option<String> {
    let tz = jiff::tz::TimeZone::get(zone).ok()?;
    let t = jiff::ZonedDateTime::new(now, tz);
    Some(time_text(i64::from(t.hour()), i64::from(t.minute()), h24))
}

/// A zone name as the service and the command write it: trimmed, and known to the database.
fn valid_zone(name: &str) -> Option<String> {
    let name = name.trim();
    let tz = jiff::tz::TimeZone::get(name).ok()?;
    // `get` is case-insensitive; keep the database's own spelling.
    tz.iana_name().map(str::to_string)
}

/// The zone in the service's answer, `timezoneId`. Its `timezone` field is only the current UTC
/// offset (`+1`), which would go stale at the next clock change.
fn zone_of(body: &Val) -> Option<String> {
    valid_zone(body.str_at(&["timezoneId"])?)
}

/// A user id from what was typed: `123`, `<@123>` or `<@!123>`.
fn user_id(text: &str) -> Option<u64> {
    text.trim()
        .trim_start_matches("<@")
        .trim_end_matches('>')
        .trim_start_matches('!')
        .parse()
        .ok()
}

#[derive(Clone, Copy)]
struct Opts {
    in_messages: bool,
    h24: bool,
    look_up: bool,
}

impl Opts {
    fn read(host: &dyn Host) -> Opts {
        let flag =
            |k: &str, default: bool| host.setting(k).and_then(|v| v.as_bool()).unwrap_or(default);
        Opts {
            in_messages: flag("showInMessages", true),
            h24: flag("use24Hour", true),
            look_up: flag("lookUp", true),
        }
    }
}

/// What the service said about one user, and when.
struct Found {
    zone: Option<String>,
    at: Instant,
}

struct State {
    /// The user's zones from the service.
    found: Bounded<u64, Found>,
    /// Message id to its author and the names the client may show them under.
    authors: Bounded<u64, (u64, Vec<String>)>,
    /// Your own list, read from the store when a message arrives or a command runs.
    mine: Vec<(u64, String)>,
    paused_until: Option<Instant>,
    /// Authors of drawn messages whose zone is still to be asked from the service.
    queue: VecDeque<u64>,
    /// When the next tick was asked for.
    ticking: Option<Instant>,
    opts: Opts,
}

impl Default for State {
    fn default() -> Self {
        State {
            found: Bounded::new(ZONES),
            authors: Bounded::new(MESSAGES),
            mine: Vec::new(),
            paused_until: None,
            queue: VecDeque::new(),
            ticking: None,
            opts: Opts {
                in_messages: true,
                h24: true,
                look_up: false,
            },
        }
    }
}

impl State {
    /// The zone to show for `user`: your own entry first, then the service's.
    fn zone_of(&self, user: u64) -> Option<String> {
        self.mine
            .iter()
            .find(|(id, _)| *id == user)
            .map(|(_, z)| z.clone())
            .or_else(|| self.found.get(&user)?.zone.clone())
    }

    /// Queues `user` for the service when their zone is not known; whether they are waiting.
    fn want(&mut self, user: u64) -> bool {
        if !self.opts.look_up
            || self.mine.iter().any(|(id, _)| *id == user)
            || self.found.get(&user).is_some_and(|f| f.at.elapsed() < TTL)
            || self.paused_until.is_some_and(|t| Instant::now() < t)
        {
            return false;
        }
        let waiting = self.queue.contains(&user);
        if !waiting && self.queue.len() < MAX_QUEUE {
            self.queue.push_back(user);
        }
        waiting || self.queue.contains(&user)
    }

    /// [`State::want`], before the rows' own wishes: the next timer asks for them first.
    fn queue_up(&mut self, user: u64) {
        if self.want(user) {
            self.queue.retain(|&id| id != user);
            self.queue.push_front(user);
        }
    }

    fn clock(&mut self, user: u64, now: jiff::Timestamp) -> Clock {
        let pending = self.want(user);
        Clock {
            offset_min: self.zone_of(user).and_then(|zone| offset_of(&zone, now)),
            h24: self.opts.h24,
            pending,
        }
    }

    /// Whether a tick has to be asked for now (and notes that it is).
    fn tick_due(&mut self, now: Instant) -> bool {
        let due = self.opts.look_up
            && self
                .ticking
                .is_none_or(|at| now.saturating_duration_since(at) > TICK_LOST);
        if due {
            self.ticking = Some(now);
        }
        due
    }
}

fn read_mine(host: &dyn Host) -> Vec<(u64, String)> {
    let Some(Val::Map(fields)) = host.kv_get(KV_OVERRIDES) else {
        return Vec::new();
    };
    let mut out: Vec<(u64, String)> = fields
        .iter()
        .filter_map(|(k, v)| Some((k.as_str()?.parse().ok()?, v.as_str()?.to_string())))
        .collect();
    out.sort();
    out
}

fn write_mine(host: &mut dyn Host, mine: &[(u64, String)]) {
    let map = mine
        .iter()
        .map(|(id, zone)| (Val::Str(id.to_string()), Val::Str(zone.clone())))
        .collect();
    host.kv_set(KV_OVERRIDES, Val::Map(map));
}

/// The header clocks of the built-in plugin, which the loader's row hook reads.
#[derive(Clone, Default)]
pub struct Zones(Shared<State>);

impl Zones {
    /// What message `id`'s header gets: its author's local time now.
    pub fn of_message(&self, id: u64) -> Option<HeaderMark> {
        self.of_message_at(id, jiff::Timestamp::now())
    }

    fn of_message_at(&self, id: u64, now: jiff::Timestamp) -> Option<HeaderMark> {
        let clock = self.clock_at(id, now);
        let mark = offset_mark(clock.offset_min?, clock.h24, now.as_millisecond())?;
        let names = self.0.lock().authors.get(&id)?.1.clone();
        Some(HeaderMark { names, mark })
    }

    /// What the row of message `id` needs for its clock. The first question about an author whose
    /// zone is not known queues them for the service.
    pub fn clock_of(&self, id: u64) -> Clock {
        self.clock_at(id, jiff::Timestamp::now())
    }

    fn clock_at(&self, id: u64, now: jiff::Timestamp) -> Clock {
        let mut st = self.0.lock();
        let author = st.authors.get(&id).map(|(author, _)| *author);
        let Some(author) = author.filter(|_| st.opts.in_messages) else {
            return Clock::default();
        };
        st.clock(author, now)
    }

    /// The clock of `user`, for their context menu. The first question about someone whose zone is
    /// not known queues them for the service.
    pub fn clock_of_user(&self, user: u64) -> Clock {
        let mut st = self.0.lock();
        let clock = st.clock(user, jiff::Timestamp::now());
        // Their menu is open now: before the authors of rows.
        if clock.pending {
            st.queue.retain(|&id| id != user);
            st.queue.push_front(user);
            st.queue.truncate(MAX_QUEUE);
        }
        clock
    }
}

pub fn shared_zones() -> Zones {
    static SHARED: std::sync::OnceLock<Shared<State>> = std::sync::OnceLock::new();
    Zones(SHARED.get_or_init(Shared::default).clone())
}

pub struct TimezoneDb {
    manifest: Manifest,
    state: Shared<State>,
}

impl TimezoneDb {
    pub fn new() -> TimezoneDb {
        TimezoneDb::with_state(Shared::default())
    }

    /// The built-in plugin, sharing its zones with [`shared_zones`].
    pub fn builtin() -> TimezoneDb {
        TimezoneDb::with_state(shared_zones().0)
    }

    fn with_state(state: Shared<State>) -> TimezoneDb {
        TimezoneDb {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "TimezoneDB",
                    env!("CARGO_PKG_VERSION"),
                    "Shows the local time of the people you talk to",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.fetch = vec![API_HOST.into()];
                m.menu = vec![
                    MenuEntry::new(MENU_TIME, MENU_LABEL)
                        .with_icon("Clock")
                        .in_menu(MenuKind::User),
                ];
                m
            },
            state,
        }
    }

    /// The service's zone for `user`, from the cache or the network; `None` when unknown, paused
    /// or the lookup failed.
    fn look_up(&self, host: &mut dyn Host, user: u64) -> Option<String> {
        {
            let st = self.state.lock();
            if let Some(f) = st.found.get(&user)
                && f.at.elapsed() < TTL
            {
                return f.zone.clone();
            }
            if st.paused_until.is_some_and(|t| Instant::now() < t) {
                return None;
            }
        }
        let url = format!("https://{API_HOST}/api/user/{user}");
        let zone = match host.fetch_with("GET", &url, &[("Accept", "application/json")], None) {
            Ok(r) if r.status == 200 => r.body.as_ref().and_then(zone_of),
            // The user set no zone.
            Ok(r) if r.status == 404 => None,
            Ok(r) => {
                host.log(&format!("TimezoneDB answered {}", r.status));
                self.pause();
                return None;
            }
            Err(e) => {
                host.log(&format!("TimezoneDB: {e}"));
                self.pause();
                return None;
            }
        };
        self.state.lock().found.put(
            user,
            Found {
                zone: zone.clone(),
                at: Instant::now(),
            },
        );
        zone
    }

    fn pause(&self) {
        let mut st = self.state.lock();
        st.paused_until = Some(Instant::now() + PAUSE);
        st.queue.clear();
    }

    /// Tells the local time of `user` and the zone it is from: a click on [`MENU_TIME`].
    fn tell(&self, host: &mut dyn Host, user: u64, opts: Opts) {
        let mine = read_mine(host);
        let own = mine.iter().find(|(id, _)| *id == user).map(|(_, z)| z);
        let zone = match own {
            Some(zone) => Some(zone.clone()),
            None if opts.look_up => self.look_up(host, user),
            None => None,
        };
        self.state.lock().mine = mine;
        let time = zone.and_then(|zone| {
            let time = clock_text(&zone, jiff::Timestamp::now(), opts.h24)?;
            Some(format!("{time} ({zone})"))
        });
        let title = host.t(MENU_LABEL, &[]);
        let text = time.unwrap_or_else(|| host.t(NO_ZONE, &[]));
        host.notify(&title, &text);
    }

    /// Looks up a few of the authors the drawn rows asked for.
    fn look_up_queued(&self, host: &mut dyn Host) {
        for _ in 0..PER_TICK {
            // It stays in the queue until it is answered: a row that asks meanwhile waits.
            let Some(user) = self.state.lock().queue.front().copied() else {
                return;
            };
            self.look_up(host, user);
            self.state.lock().queue.retain(|u| *u != user);
        }
    }

    /// Who wrote `message` (not a bot), for its row; the author.
    fn note(&self, message: &Val) -> Option<u64> {
        let (id, author) = (message.id_at(&["id"])?, message.id_at(&["author", "id"])?);
        if message.at(&["author", "bot"]).and_then(Val::as_bool) == Some(true) {
            return None;
        }
        let names = author_names(message);
        self.state.lock().authors.put(id, (author, names));
        Some(author)
    }

    /// The `/phoecord timezone` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let plugin = TimezoneDb {
            manifest: self.manifest.clone(),
            state: self.state.clone(),
        };
        FnCmd::new(
            PLUGIN_ID,
            "timezone",
            "Show or set the timezone of a user (your own list wins over TimezoneDB)",
            move |host, args| {
                let mine = read_mine(host);
                plugin.state.lock().mine = mine.clone();
                let Some(typed) = args.get("user") else {
                    if mine.is_empty() {
                        return "No timezones of your own yet. `/phoecord timezone user:<id> \
                                zone:Europe/Berlin` sets one, `zone:clear` removes it."
                            .into();
                    }
                    let now = jiff::Timestamp::now();
                    let h24 = Opts::read(host).h24;
                    let mut out = format!("**{} timezones of your own**", mine.len());
                    for (id, zone) in &mine {
                        let time = clock_text(zone, now, h24).unwrap_or_default();
                        out.push_str(&format!("\n- <@{id}> {zone} ({time})"));
                    }
                    return out;
                };
                let Some(user) = user_id(typed) else {
                    return "`user` must be a user id or a mention.".into();
                };
                if let Some(zone) = args.get("zone") {
                    let mut mine = mine;
                    if zone.trim().eq_ignore_ascii_case("clear") {
                        mine.retain(|(id, _)| *id != user);
                        write_mine(host, &mine);
                        plugin.state.lock().mine = mine;
                        return format!("Removed the timezone of <@{user}>.");
                    }
                    let Some(zone) = valid_zone(zone) else {
                        return format!(
                            "`{}` is not a timezone name. Use one like `Europe/Berlin` or `America/New_York`.",
                            zone.trim()
                        );
                    };
                    mine.retain(|(id, _)| *id != user);
                    mine.push((user, zone.clone()));
                    mine.sort();
                    write_mine(host, &mine);
                    plugin.state.lock().mine = mine;
                    return format!("<@{user}> is now in {zone}.");
                }
                let opts = Opts::read(host);
                let own = mine.iter().find(|(id, _)| *id == user).map(|(_, z)| z.clone());
                let (zone, from) = match own {
                    Some(z) => (Some(z), "your list"),
                    None if opts.look_up => (plugin.look_up(host, user), "TimezoneDB"),
                    None => (None, "your list"),
                };
                match zone {
                    Some(z) => format!(
                        "<@{user}>: {z}, {} now (from {from}).",
                        clock_text(&z, jiff::Timestamp::now(), opts.h24).unwrap_or_default()
                    ),
                    None => format!("No timezone known for <@{user}>."),
                }
            },
        )
        .option("user", "User id or mention", false)
        .option(
            "zone",
            "Timezone name, like Europe/Berlin, or clear",
            false,
        )
        .boxed()
    }
}

impl Default for TimezoneDb {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for TimezoneDb {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => matches!(*name, "MESSAGE_CREATE" | TIMER_EVENT),
            EventKind::RestResponse { method, route } => {
                crate::anti_rickroll::is_history(method, route)
            }
            EventKind::Ui { name } => *name == "user_menu_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let opts = Opts::read(host);
        self.state.lock().opts = opts;
        match event {
            Event::Dispatch {
                name: TIMER_EVENT, ..
            } => {
                let mine = read_mine(host);
                {
                    let mut st = self.state.lock();
                    st.ticking = None;
                    st.mine = mine;
                }
                self.look_up_queued(host);
            }
            Event::Dispatch {
                name: "MESSAGE_CREATE",
                payload,
                ..
            } if opts.in_messages => {
                let mine = read_mine(host);
                self.state.lock().mine = mine;
                if let Some(author) = payload.get("d").and_then(|d| self.note(d)) {
                    let has_own = self.state.lock().mine.iter().any(|(u, _)| *u == author);
                    if opts.look_up && !has_own {
                        // The timer asks: the message does not wait for the service.
                        self.state.lock().queue_up(author);
                    }
                }
            }
            Event::RestResponse {
                status: 200, body, ..
            } if opts.in_messages => {
                let mine = read_mine(host);
                self.state.lock().mine = mine;
                for message in body.as_list() {
                    self.note(message);
                }
            }
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_TIME,
                user_id,
                ..
            }) => self.tell(host, user_id, opts),
            _ => {}
        }
        // The rows and the user menu ask between events: keep a tick coming to look up who they asked for.
        if self.state.lock().tick_due(Instant::now()) && host.schedule(TICK_MS, TICK_TAG).is_err() {
            self.state.lock().ticking = None;
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    fn at(s: &str) -> jiff::Timestamp {
        s.parse().unwrap()
    }

    fn create(p: &TimezoneDb, h: &mut Rec, id: u64, author: u64) {
        let mut frame = j(&format!(
            r#"{{"op":0,"t":"MESSAGE_CREATE","d":{{"id":"{id}","channel_id":"5","content":"hi","author":{{"id":"{author}","username":"ann","global_name":"Ann"}}}}}}"#
        ));
        let asked = h.fetch_calls.len();
        let mut ex = Vec::new();
        let v = p.on_event(
            h,
            Event::Dispatch {
                name: "MESSAGE_CREATE",
                payload: &mut frame,
                extra: &mut ex,
            },
        );
        assert_eq!(v, Verdict::Pass);
        assert_eq!(
            h.fetch_calls.len(),
            asked,
            "the message does not wait for the service"
        );
        let mut tick = Rec::timer_frame(TICK_TAG);
        let mut ex = Vec::new();
        p.on_event(
            h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut tick,
                extra: &mut ex,
            },
        );
    }

    fn run(p: &TimezoneDb, h: &mut Rec, options: &[(&str, &str)]) -> String {
        p.command().run(
            h,
            &Args {
                options: options
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            },
        )
    }

    const NOW: &str = "2026-12-20T13:05:00Z";

    #[test]
    fn clock_text_in_both_formats_and_with_dst() {
        assert_eq!(
            clock_text("Europe/Berlin", at(NOW), true).as_deref(),
            Some("14:05")
        );
        assert_eq!(
            clock_text("Asia/Tokyo", at(NOW), false).as_deref(),
            Some("10:05 PM")
        );
        // Summer time: Berlin is two hours ahead in July.
        assert_eq!(
            clock_text("Europe/Berlin", at("2026-07-01T00:30:00Z"), true).as_deref(),
            Some("02:30")
        );
        assert_eq!(
            clock_text("Pacific/Auckland", at("2026-12-20T11:00:00Z"), false).as_deref(),
            Some("12:00 AM")
        );
        assert_eq!(clock_text("Not/AZone", at(NOW), true), None);
    }

    #[test]
    fn zone_names_and_answers() {
        assert_eq!(
            valid_zone(" europe/berlin ").as_deref(),
            Some("Europe/Berlin")
        );
        assert_eq!(valid_zone("Mars/Base"), None);
        assert_eq!(
            zone_of(&j(r#"{"timezoneId":"America/New_York"}"#)).as_deref(),
            Some("America/New_York")
        );
        assert_eq!(zone_of(&j(r#"{"timezoneId":"nope"}"#)), None);
        // The service's answer as it is; the offset alone is not a zone.
        assert_eq!(
            zone_of(&j(
                r#"{"userId":"1","timezoneId":"Europe/Berlin","timezone":"+1"}"#
            ))
            .as_deref(),
            Some("Europe/Berlin")
        );
        assert_eq!(zone_of(&j(r#"{"timezone":"+1"}"#)), None);
        assert_eq!(user_id("<@!42>"), Some(42));
        assert_eq!(user_id(" 7 "), Some(7));
        assert_eq!(user_id("bob"), None);
    }

    #[test]
    fn a_message_gets_its_authors_local_time() {
        let p = TimezoneDb::new();
        let url = format!("GET https://{API_HOST}/api/user/77");
        let mut h = Rec::default().answer_fetch(
            "GET",
            &url["GET ".len()..],
            200,
            r#"{"timezoneId":"Europe/Berlin"}"#,
        );
        create(&p, &mut h, 900, 77);
        let zones = Zones(p.state.clone());
        let mark = zones.of_message_at(900, at(NOW)).unwrap();
        assert_eq!(mark.mark.text, "\u{25F7} 14:05");
        assert_eq!(mark.names, ["Ann", "ann"]);
        // The second message of the same author does not ask again.
        create(&p, &mut h, 901, 77);
        assert_eq!(h.fetch_calls.len(), 1);
        assert!(zones.of_message_at(901, at(NOW)).is_some());
        assert!(zones.of_message_at(1, at(NOW)).is_none());
    }

    /// A page of history names its authors; only one whose message is drawn is looked up, on the
    /// plugin's timer, and the rows get numbers to draw the clock from.
    #[test]
    fn a_drawn_history_message_gets_its_authors_clock() {
        let p = TimezoneDb::new();
        let zones = Zones(p.state.clone());
        let mut h = Rec::default().answer_fetch(
            "GET",
            &format!("https://{API_HOST}/api/user/77"),
            200,
            r#"{"timezoneId":"Europe/Berlin"}"#,
        );
        let history = |h: &mut Rec, body: &str| {
            let mut body = j(body);
            p.on_event(
                h,
                Event::RestResponse {
                    method: "GET",
                    route: "/channels/5/messages",
                    status: 200,
                    body: &mut body,
                },
            )
        };
        let page = r#"[{"id":"900","author":{"id":"77","username":"ann"}},
            {"id":"901","author":{"id":"78","username":"bob"}},
            {"id":"902","author":{"id":"79","username":"robot","bot":true}}]"#;
        assert_eq!(history(&mut h, page), Verdict::Pass);
        assert!(h.fetch_calls.is_empty(), "nobody was drawn yet");
        assert_eq!(h.scheduled.len(), 1);
        assert!(zones.clock_at(900, at(NOW)).pending);
        assert!(zones.clock_at(900, at(NOW)).pending, "asked once");
        assert_eq!(zones.clock_at(902, at(NOW)), Clock::default(), "a bot");
        assert_eq!(zones.clock_at(1, at(NOW)), Clock::default(), "not seen");
        let mut tick = Rec::timer_frame(TICK_TAG);
        let mut ex = Vec::new();
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut tick,
                extra: &mut ex,
            },
        );
        assert_eq!(h.fetch_calls.len(), 1, "the drawn author only");
        assert_eq!(h.scheduled.len(), 2, "the next tick");
        assert_eq!(
            zones.clock_at(900, at(NOW)),
            Clock {
                offset_min: Some(60),
                h24: true,
                pending: false
            }
        );
        assert_eq!(
            zones.of_message_at(900, at(NOW)).unwrap().mark.text,
            "\u{25F7} 14:05"
        );
        // Off: neither noted nor answered.
        let mut off = Rec::default().with("showInMessages", Val::Bool(false));
        history(&mut off, page);
        assert_eq!(zones.clock_at(900, at(NOW)), Clock::default());
        // Only your own list: nobody is looked up.
        let mut own = Rec::default().with("lookUp", Val::Bool(false));
        history(&mut own, page);
        assert!(!zones.clock_at(901, at(NOW)).pending);
        assert!(own.scheduled.is_empty());
    }

    /// The user menu asks about anyone, also with the message clocks off, and a click says it.
    #[test]
    fn the_user_menu_has_the_time_of_a_known_user_and_a_click_tells_it() {
        let p = TimezoneDb::new();
        let zones = Zones(p.state.clone());
        assert_eq!(
            (p.manifest.menu[0].id.as_str(), p.manifest.menu[0].menu),
            (MENU_TIME, MenuKind::User)
        );
        assert!(p.wants(&EventKind::Ui {
            name: "user_menu_action"
        }));
        let mut h = Rec::default()
            .with("showInMessages", Val::Bool(false))
            .answer_fetch(
                "GET",
                &format!("https://{API_HOST}/api/user/77"),
                200,
                r#"{"timezoneId":"Europe/Berlin"}"#,
            );
        let tick = |h: &mut Rec| {
            p.on_event(
                h,
                Event::Dispatch {
                    name: TIMER_EVENT,
                    payload: &mut Rec::timer_frame(TICK_TAG),
                    extra: &mut Vec::new(),
                },
            )
        };
        tick(&mut h);
        assert_eq!(h.scheduled.len(), 1, "a tick comes with the clocks off");
        for author in 100..110 {
            p.state.lock().want(author);
        }
        assert!(zones.clock_of_user(77).pending && zones.clock_of_user(78).pending);
        tick(&mut h);
        let known = zones.clock_of_user(77);
        assert!(known.offset_min.is_some() && !known.pending);
        assert_eq!(
            zones.clock_of_user(78),
            Clock {
                h24: true,
                ..Clock::default()
            },
            "asked, and they set none"
        );
        let mut click = |user_id| {
            p.on_event(
                &mut h,
                Event::Ui(UiEvent::UserMenuAction {
                    entry: MENU_TIME,
                    user_id,
                    guild_id: None,
                    channel_id: None,
                }),
            );
            h.notes.last().cloned().unwrap()
        };
        let (title, text) = click(77);
        assert_eq!(title, "Local time");
        assert!(text.ends_with(" (Europe/Berlin)"), "{text}");
        assert_eq!(click(78).1, "no timezone set");
    }

    #[test]
    fn a_clock_is_drawn_from_an_offset() {
        let now = at(NOW).as_millisecond();
        let text = |offset, h24| offset_mark(offset, h24, now).map(|m| m.text);
        assert_eq!(text(60, true).as_deref(), Some("\u{25F7} 14:05"));
        assert_eq!(text(540, false).as_deref(), Some("\u{25F7} 10:05 PM"));
        assert_eq!(text(-210, true).as_deref(), Some("\u{25F7} 09:35"));
        assert_eq!(text(-14 * 60, true).as_deref(), Some("\u{25F7} 23:05"));
        assert_eq!(text(100_000, true), None);
    }

    #[test]
    fn unknown_users_failures_and_bots_show_nothing() {
        let p = TimezoneDb::new();
        let mut h = Rec::default();
        create(&p, &mut h, 900, 77);
        assert!(Zones(p.state.clone()).of_message_at(900, at(NOW)).is_none());
        // A refused call pauses the service: the next author is not asked.
        let q = TimezoneDb::new();
        let mut h = Rec::default().answer_fetch(
            "GET",
            &format!("https://{API_HOST}/api/user/1"),
            500,
            "{}",
        );
        create(&q, &mut h, 10, 1);
        create(&q, &mut h, 11, 2);
        assert_eq!(h.fetch_calls.len(), 1);
        assert!(h.logs.iter().any(|l| l.contains("500")));
        // A switched-off message clock is not even noted.
        let b = TimezoneDb::new();
        let mut h = Rec::default().with("showInMessages", Val::Bool(false));
        create(&b, &mut h, 10, 1);
        assert!(h.fetch_calls.is_empty());
    }

    #[test]
    fn your_own_list_wins_and_needs_no_network() {
        let p = TimezoneDb::new();
        let mut h = Rec::default();
        assert!(
            run(&p, &mut h, &[("user", "<@77>"), ("zone", "asia/tokyo")]).contains("Asia/Tokyo")
        );
        create(&p, &mut h, 900, 77);
        assert!(
            h.fetch_calls.is_empty(),
            "an entry of your own skips the service"
        );
        let mark = Zones(p.state.clone()).of_message_at(900, at(NOW)).unwrap();
        assert_eq!(mark.mark.text, "\u{25F7} 22:05");
        assert!(run(&p, &mut h, &[]).contains("<@77> Asia/Tokyo"));
        assert!(run(&p, &mut h, &[("user", "77")]).contains("from your list"));
        assert!(run(&p, &mut h, &[("user", "77"), ("zone", "clear")]).contains("Removed"));
        assert!(run(&p, &mut h, &[]).contains("No timezones of your own"));
    }

    #[test]
    fn the_command_refuses_bad_input_and_asks_the_service() {
        let p = TimezoneDb::new();
        let mut h = Rec::default().answer_fetch(
            "GET",
            &format!("https://{API_HOST}/api/user/5"),
            200,
            r#"{"timezoneId":"Asia/Kolkata"}"#,
        );
        assert!(run(&p, &mut h, &[("user", "x")]).contains("must be a user id"));
        assert!(
            run(&p, &mut h, &[("user", "5"), ("zone", "Mars/Base")]).contains("not a timezone")
        );
        assert!(run(&p, &mut h, &[("user", "5")]).contains("Asia/Kolkata"));
        let mut off = Rec::default().with("lookUp", Val::Bool(false));
        assert!(run(&p, &mut off, &[("user", "5")]).contains("No timezone known"));
        assert!(off.fetch_calls.is_empty());
        assert_eq!(p.manifest().fetch, [API_HOST]);
    }
}
