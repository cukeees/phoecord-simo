//! MemberCount: online, total and voice member counts (Vencord: MemberCount).
//!
//! Ported from Vencord `src/plugins/memberCount/index.tsx` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; authors Ven, Commandtechno, Apexo). Vencord shows "online / total
//! members" above the member list and a voice count above the voice channel list. Here the numbers
//! are collected per server and shown by a command:
//! - total: `member_count` of `GUILD_CREATE`, kept current by `GUILD_MEMBER_ADD` / `REMOVE`;
//! - online: `approximate_presence_count` when the server sends it, otherwise the number of
//!   members seen online in `GUILD_CREATE` `presences` and `PRESENCE_UPDATE`. Large servers send
//!   no full presence list, so that number can be too low: the reply says "seen";
//! - voice: people seen in voice channels of the server (`VoiceStates::in_guild`).
//!
//! Traffic is never changed.
//!
//! Switching it on: `[plugins.member_count] enabled = true`, or `/phoecord toggle member_count`.
//! Then `/phoecord members [server]` lists every server, or one (id or part of its name).
//!
//! On screen (P.81; third-party code, EUPL-1.2: see LICENSES/):
//! the server list's tooltip shows the online and total counts under its line
//! (`phoecord-loader/src/hooks/server_tooltip.rs`), read through [`shared_counts`]. The reference mod asks
//! `GET /users/@me/guilds?with_counts=true` (`approximate_member_count` and
//! `approximate_presence_count` of every server, 200 a page) and keeps the answer 5 minutes; so
//! does this plugin, on a timer of its own, where the host has network. Those counts win over the
//! gateway's, which for a large server sees too few people online.
//!
//! Not ported: the counters in the member list and voice list, and the settings `toolTip`,
//! `memberList`, `voiceActivity`, which only change how they look.

use crate::commands::{Args, FnCmd, Subcommand};
use crate::state::{Guilds, Shared, VoiceStates, dispatch_data, is_one_of};
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const PLUGIN_ID: &str = "member_count";
const EXTRA_EVENTS: &[&str] = &["PRESENCE_UPDATE"];
/// Online users kept per guild at most.
const ONLINE_CAP: usize = 50_000;
/// The timer that asks for the counts, and when it first runs after the first event (the client
/// is still starting) and how often it runs after that (the reference mod keeps the counts 5 minutes).
const TICK_TAG: &str = "member_count_counts";
const FIRST_MS: u64 = 5_000;
const EVERY_MS: u64 = 5 * 60_000;
/// A timer this late does not come any more: the plugin was off when it was due.
const LOST: Duration = Duration::from_secs(30);
/// The most servers `/users/@me/guilds` returns at once.
const PAGE: usize = 200;
/// Pages asked for at most per run (4000 servers; the client allows far fewer).
const MAX_PAGES: usize = 20;
/// Below this many members the gateway sends every presence, so the online people seen are all of
/// them; above it the seen number is too low to show.
const SMALL: i64 = 1000;

/// What the server list's tooltip shows for one server; either number may be unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub members: Option<u64>,
    pub online: Option<u64>,
}

#[derive(Default)]
struct State {
    guilds: Guilds,
    voice: VoiceStates,
    /// guild -> members seen online.
    online: HashMap<u64, HashSet<u64>>,
    /// guild -> `approximate_presence_count`.
    approx_online: HashMap<u64, i64>,
    /// guild -> `approximate_member_count` of the last `/users/@me/guilds?with_counts=true`.
    approx_total: HashMap<u64, i64>,
}

impl State {
    fn set_online(&mut self, guild: u64, user: u64, status: &str) {
        let set = self.online.entry(guild).or_default();
        if status == "offline" || status == "invisible" {
            set.remove(&user);
        } else if set.len() < ONLINE_CAP || set.contains(&user) {
            set.insert(user);
        }
    }

    fn guild_presences(&mut self, gid: u64, d: &Val) {
        for p in d.get("presences").map(Val::as_list).unwrap_or(&[]) {
            if let Some(u) = p.id_at(&["user", "id"]).or_else(|| p.id_at(&["user_id"])) {
                let status = p.str_at(&["status"]).unwrap_or("online");
                self.set_online(gid, u, status);
            }
        }
        if let Some(n) = d.get("approximate_presence_count").and_then(Val::as_i64) {
            self.approx_online.insert(gid, n);
        }
    }

    fn observe(&mut self, name: &str, d: &Val) {
        if is_one_of(name, Guilds::EVENTS) {
            self.guilds.observe(name, d);
        }
        if is_one_of(name, VoiceStates::EVENTS) {
            self.voice.observe(name, d);
        }
        match name {
            "GUILD_CREATE" => {
                if let Some(gid) = d.id_at(&["id"]) {
                    self.online.remove(&gid);
                    self.guild_presences(gid, d);
                }
            }
            "READY" => {
                for g in d.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                    if let Some(gid) = g.id_at(&["id"]) {
                        self.guild_presences(gid, g);
                    }
                }
            }
            "PRESENCE_UPDATE" => {
                if let (Some(gid), Some(u)) = (d.id_at(&["guild_id"]), d.id_at(&["user", "id"])) {
                    let status = d.str_at(&["status"]).unwrap_or("online");
                    self.set_online(gid, u, status);
                }
            }
            "GUILD_DELETE" => {
                if d.get("unavailable").and_then(Val::as_bool) != Some(true)
                    && let Some(gid) = d.id_at(&["id"])
                {
                    self.online.remove(&gid);
                    self.approx_online.remove(&gid);
                    self.approx_total.remove(&gid);
                }
            }
            _ => {}
        }
    }

    /// The counts the tooltip shows: the REST ones, else the gateway's (the online people seen
    /// only of a small server).
    fn counts(&self, id: u64) -> Option<Counts> {
        let known = self.guilds.guild(id).and_then(|g| g.member_count);
        let members = self.approx_total.get(&id).copied().or(known);
        let online = self.approx_online.get(&id).copied().or_else(|| {
            let seen = self.online.get(&id).map_or(0, |s| s.len() as i64);
            (known.or(members)? <= SMALL && seen > 0).then_some(seen)
        });
        let count = |n: i64| u64::try_from(n).ok();
        let counts = Counts {
            members: members.and_then(count),
            online: online.and_then(count),
        };
        (counts != Counts::default()).then_some(counts)
    }

    /// One page of `/users/@me/guilds?with_counts=true`; the last server's id when a full page
    /// came (the next page starts after it).
    fn rest_page(&mut self, page: &[Val]) -> Option<u64> {
        let mut last = None;
        for g in page {
            let Some(id) = g.id_at(&["id"]) else {
                continue;
            };
            if let Some(n) = g.get("approximate_member_count").and_then(Val::as_i64) {
                self.approx_total.insert(id, n);
            }
            if let Some(n) = g.get("approximate_presence_count").and_then(Val::as_i64) {
                self.approx_online.insert(id, n);
            }
            last = Some(id);
        }
        last.filter(|_| page.len() == PAGE)
    }

    fn line(&self, id: u64) -> String {
        let Some(g) = self.guilds.guild(id) else {
            return format!("{id}: unknown server");
        };
        let name = if g.name.is_empty() { "?" } else { &g.name };
        let total = self
            .approx_total
            .get(&id)
            .copied()
            .or(g.member_count)
            .map_or_else(|| "total unknown".to_string(), |n| format!("{n} total"));
        let seen = self.online.get(&id).map_or(0, |s| s.len() as i64);
        let online = match self.approx_online.get(&id) {
            Some(n) => format!("{n} online"),
            None => format!("{seen} online (seen)"),
        };
        let voice = self.voice.in_guild(id).len();
        format!("{name}: {online}, {total}, {voice} in voice")
    }

    fn report(&self, query: Option<&str>) -> String {
        let guilds = self.guilds.guilds();
        let picked: Vec<u64> = match query {
            None => guilds.iter().map(|g| g.id).collect(),
            Some(q) => {
                let q = q.trim();
                let lower = q.to_lowercase();
                guilds
                    .iter()
                    .filter(|g| {
                        q.parse::<u64>() == Ok(g.id) || g.name.to_lowercase().contains(&lower)
                    })
                    .map(|g| g.id)
                    .collect()
            }
        };
        if picked.is_empty() {
            return match query {
                Some(q) => format!("No server matches `{q}`."),
                None => "No servers seen yet.".into(),
            };
        }
        picked
            .iter()
            .map(|id| self.line(*id))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// What the built-in plugin counts, which the server list's tooltip reads.
#[derive(Clone)]
pub struct Tooltips(Shared<State>);

impl Tooltips {
    /// The counts of server `guild`; `None` while nothing is known of it.
    pub fn of(&self, guild: u64) -> Option<Counts> {
        self.0.lock().counts(guild)
    }
}

/// The counts of the built-in plugin.
pub fn shared_counts() -> Tooltips {
    static SHARED: std::sync::OnceLock<Shared<State>> = std::sync::OnceLock::new();
    Tooltips(SHARED.get_or_init(Shared::default).clone())
}

pub struct MemberCount {
    manifest: Manifest,
    state: Shared<State>,
    /// When the timer that asks for the counts of an account's servers is due; each account knows
    /// only its own.
    due: Mutex<HashMap<Option<u64>, Instant>>,
}

impl MemberCount {
    /// The built-in plugin, sharing its counts with [`shared_counts`].
    pub fn builtin() -> MemberCount {
        MemberCount::with_state(shared_counts().0)
    }

    pub fn new() -> MemberCount {
        MemberCount::with_state(Shared::default())
    }

    fn with_state(state: Shared<State>) -> MemberCount {
        MemberCount {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "MemberCount",
                    env!("CARGO_PKG_VERSION"),
                    "Online, total and voice member counts",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("MemberCount".into());
                m
            },
            state,
            due: Mutex::default(),
        }
    }

    /// Asks for every server's counts, a page of [`PAGE`] at a time.
    fn fetch(&self, host: &mut dyn Host) {
        let mut after = String::new();
        for _ in 0..MAX_PAGES {
            let route = format!("/users/@me/guilds?with_counts=true&limit={PAGE}{after}");
            let answer = match host.rest("GET", &route, None) {
                Ok(answer) => answer,
                // No network now, or the rate limiter said no: the counts stay as they are until
                // the next tick asks again.
                Err(_) => return,
            };
            let Some(body) = answer.body.as_ref().filter(|_| answer.status == 200) else {
                return;
            };
            match self.state.lock().rest_page(body.as_list()) {
                Some(last) => after = format!("&after={last}"),
                None => return,
            }
        }
    }

    /// The `/phoecord members` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "members",
            "Show online, total and voice member counts",
            move |_host: &mut dyn Host, args: &Args| {
                let q = args.get("server").map(str::trim).filter(|s| !s.is_empty());
                state.lock().report(q)
            },
        )
        .option("server", "Server id or part of its name", false)
        .boxed()
    }
}

impl Default for MemberCount {
    fn default() -> Self {
        Self::new()
    }
}

fn wanted(name: &str) -> bool {
    name == TIMER_EVENT
        || is_one_of(name, EXTRA_EVENTS)
        || is_one_of(name, Guilds::EVENTS)
        || is_one_of(name, VoiceStates::EVENTS)
}

impl Plugin for MemberCount {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if wanted(name))
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event {
            if name == TIMER_EVENT {
                self.fetch(host);
            } else if wanted(name) {
                self.state.lock().observe(name, dispatch_data(payload));
            }
            let ticked = name == TIMER_EVENT;
            let mut due = self.due.lock().unwrap_or_else(PoisonError::into_inner);
            let me = host.self_id();
            if ticked || due.get(&me).is_none_or(|d| d.elapsed() > LOST) {
                let after = if ticked { EVERY_MS } else { FIRST_MS };
                due.remove(&me);
                if host.schedule_as_event(after, TICK_TAG).is_ok() {
                    due.insert(me, Instant::now() + Duration::from_millis(after));
                }
            }
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, Rec, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    fn feed(chain: &Chain, h: &mut Cfg, name: &str, json: &str) -> Outcome {
        let mut d = j(json);
        chain.dispatch(h, name, &mut d, &mut Vec::new())
    }

    fn args(server: Option<&str>) -> Args {
        Args {
            options: server
                .map(|s| vec![("server".to_string(), s.to_string())])
                .unwrap_or_default(),
        }
    }

    #[test]
    fn counts_total_online_and_voice() {
        let plugin = MemberCount::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        assert!(cmd.run(&mut h, &args(None)).contains("No servers"));
        let out = feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","name":"Alpha","member_count":100,
               "presences":[{"user":{"id":"5"},"status":"online"},{"user":{"id":"6"},"status":"idle"}],
               "voice_states":[{"user_id":"5","channel_id":"12"}]}"#,
        );
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(
            cmd.run(&mut h, &args(None)),
            "Alpha: 2 online (seen), 100 total, 1 in voice"
        );
        feed(
            &chain,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"guild_id":"1","user":{"id":"6"},"status":"offline"}"#,
        );
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBER_ADD",
            r#"{"guild_id":"1","user":{"id":"9"}}"#,
        );
        feed(
            &chain,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"guild_id":"1","user_id":"5","channel_id":null}"#,
        );
        assert_eq!(
            cmd.run(&mut h, &args(Some("alp"))),
            "Alpha: 1 online (seen), 101 total, 0 in voice"
        );
        assert!(
            cmd.run(&mut h, &args(Some("zzz")))
                .contains("No server matches")
        );
    }

    #[test]
    fn counts_from_a_real_gateway_frame() {
        let plugin = MemberCount::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        let mut frame = j(
            r#"{"op":0,"t":"GUILD_CREATE","s":1,"d":{"id":"1","name":"Alpha","member_count":100,
               "presences":[{"user":{"id":"5"},"status":"online"}],
               "voice_states":[{"user_id":"5","channel_id":"12"}]}}"#,
        );
        let out = chain.dispatch(&mut h, "GUILD_CREATE", &mut frame, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(
            cmd.run(&mut h, &args(None)),
            "Alpha: 1 online (seen), 100 total, 1 in voice"
        );
    }

    #[test]
    fn approximate_presence_count_wins() {
        let plugin = MemberCount::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","name":"Big","member_count":5000,"approximate_presence_count":321}"#,
        );
        assert_eq!(
            cmd.run(&mut h, &args(Some("1"))),
            "Big: 321 online, 5000 total, 0 in voice"
        );
    }

    #[test]
    fn malformed_payloads_do_not_panic() {
        let chain = Chain::new(vec![Box::new(MemberCount::new())]);
        let mut h = Cfg::default();
        for (n, d) in [
            ("PRESENCE_UPDATE", "{}"),
            ("GUILD_CREATE", r#"{"presences":[1,2],"member_count":"x"}"#),
            ("GUILD_DELETE", "null"),
            ("READY", r#"{"guilds":[{"presences":5}]}"#),
        ] {
            assert_eq!(feed(&chain, &mut h, n, d), Outcome::Untouched);
        }
    }

    fn tick(chain: &Chain, h: &mut Rec) -> Outcome {
        let mut d = j(r#"{"tag":"member_count_counts"}"#);
        chain.dispatch(h, TIMER_EVENT, &mut d, &mut Vec::new())
    }

    fn shown(plugin: &MemberCount, guild: u64) -> Option<Counts> {
        Tooltips(plugin.state.clone()).of(guild)
    }

    /// The timer came due while the plugin was off, so it was dropped: the counts are asked for
    /// again once the plugin is on.
    #[test]
    fn a_timer_lost_while_the_plugin_was_off_is_set_again() {
        let p = MemberCount::new();
        let mut h = Rec::default();
        let event = |h: &mut Rec| {
            p.on_event(
                h,
                Event::Dispatch {
                    name: "PRESENCE_UPDATE",
                    payload: &mut j("{}"),
                    extra: &mut Vec::new(),
                },
            );
        };
        event(&mut h);
        event(&mut h);
        assert_eq!(h.scheduled.len(), 1);
        let past = Instant::now().checked_sub(LOST * 2).unwrap();
        p.due.lock().unwrap().insert(None, past);
        event(&mut h);
        assert_eq!(h.scheduled.len(), 2);
    }

    #[test]
    fn the_gateway_counts_a_small_server_for_the_tooltip() {
        let plugin = MemberCount::new();
        let state = plugin.state.clone();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        assert_eq!(Tooltips(state.clone()).of(1), None);
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","name":"Alpha","member_count":100,
               "presences":[{"user":{"id":"5"},"status":"online"},{"user":{"id":"6"},"status":"dnd"}]}"#,
        );
        assert_eq!(
            Tooltips(state).of(1),
            Some(Counts {
                members: Some(100),
                online: Some(2)
            })
        );
    }

    #[test]
    fn a_large_server_shows_no_online_count_the_gateway_cannot_know() {
        let plugin = MemberCount::new();
        let state = plugin.state.clone();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","name":"Big","member_count":90000,
               "presences":[{"user":{"id":"5"},"status":"online"}]}"#,
        );
        assert_eq!(
            Tooltips(state).of(1),
            Some(Counts {
                members: Some(90_000),
                online: None
            })
        );
    }

    #[test]
    fn the_rest_counts_win_and_are_asked_on_a_timer() {
        let plugin = MemberCount::new();
        let state = plugin.state.clone();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Rec::default().answer(
            "GET",
            "/users/@me/guilds?with_counts=true&limit=200",
            200,
            r#"[{"id":"1","approximate_member_count":5000,"approximate_presence_count":321},
                {"id":"2","approximate_member_count":7}]"#,
        );
        let mut frame = j(r#"{"id":"1","name":"Big","member_count":4990}"#);
        chain.dispatch(&mut h, "GUILD_CREATE", &mut frame, &mut Vec::new());
        assert_eq!(h.scheduled, vec![(FIRST_MS, TICK_TAG.to_string())]);
        assert!(h.rest_calls.is_empty(), "nothing is asked outside the tick");
        tick(&chain, &mut h);
        assert_eq!(h.rest_calls.len(), 1);
        assert_eq!(
            Tooltips(state.clone()).of(1),
            Some(Counts {
                members: Some(5000),
                online: Some(321)
            })
        );
        // A server only the list knows has no online count.
        assert_eq!(
            Tooltips(state).of(2),
            Some(Counts {
                members: Some(7),
                online: None
            })
        );
        assert_eq!(
            h.scheduled.last(),
            Some(&(EVERY_MS, TICK_TAG.to_string())),
            "asked again in 5 minutes"
        );
    }

    #[test]
    fn a_full_page_asks_for_the_next_after_its_last_server() {
        let plugin = MemberCount::new();
        let state = plugin.state.clone();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let page = |from: u64| {
            let items: Vec<String> = (from..from + PAGE as u64)
                .map(|id| format!(r#"{{"id":"{id}","approximate_member_count":{id}}}"#))
                .collect();
            format!("[{}]", items.join(","))
        };
        let mut h = Rec::default()
            .answer(
                "GET",
                "/users/@me/guilds?with_counts=true&limit=200",
                200,
                &page(1),
            )
            .answer(
                "GET",
                "/users/@me/guilds?with_counts=true&limit=200&after=200",
                200,
                r#"[{"id":"201","approximate_member_count":9}]"#,
            );
        tick(&chain, &mut h);
        assert_eq!(h.rest_calls.len(), 2);
        assert_eq!(Tooltips(state.clone()).of(200).unwrap().members, Some(200));
        assert_eq!(Tooltips(state).of(201).unwrap().members, Some(9));
    }

    #[test]
    fn a_failed_request_keeps_the_counts_and_waits_for_the_next_tick() {
        let plugin = MemberCount::new();
        // `Cfg` has no `rest`: the request fails.
        plugin.fetch(&mut Cfg::default());
        let state = plugin.state.clone();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Rec::default();
        for _ in 0..2 {
            let mut frame = j(r#"{"id":"1","member_count":3}"#);
            chain.dispatch(&mut h, "GUILD_CREATE", &mut frame, &mut Vec::new());
        }
        assert!(h.rest_calls.is_empty(), "only a tick asks");
        assert_eq!(h.scheduled, [(FIRST_MS, TICK_TAG.to_string())]);
        tick(&chain, &mut h);
        assert_eq!(h.rest_calls.len(), 1);
        assert_eq!(Tooltips(state).of(1).unwrap().members, Some(3));
    }

    #[test]
    fn a_refused_page_leaves_the_counts_alone() {
        let plugin = MemberCount::new();
        let mut h = Rec::default().answer(
            "GET",
            "/users/@me/guilds?with_counts=true&limit=200",
            429,
            "{}",
        );
        plugin.fetch(&mut h);
        assert_eq!(shown(&plugin, 1), None);
    }

    #[test]
    fn command_refuses_while_the_plugin_is_off() {
        let cmd = MemberCount::new().command();
        let mut h = Cfg::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(cmd.run(&mut h, &args(None)).contains("is off"));
    }
    #[test]
    fn every_account_asks_for_the_counts_of_its_own_servers() {
        let p = MemberCount::new();
        for me in [1, 2] {
            let h = crate::testutil::as_account(&p, me, "READY", r#"{"guilds":[]}"#);
            assert_eq!(h.scheduled.len(), 1, "account {me}");
            let h = crate::testutil::as_account(&p, me, "READY", r#"{"guilds":[]}"#);
            assert!(h.scheduled.is_empty(), "one timer for each");
        }
    }
}
