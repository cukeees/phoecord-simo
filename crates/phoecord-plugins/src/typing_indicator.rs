//! TypingIndicator: who is typing, per channel (Vencord: TypingIndicator).
//!
//! Ported from Vencord `src/plugins/typingIndicator/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; authors Nuckyz, fawn, Sqaaakoi). Vencord shows a dots and
//! avatars indicator on channels and servers that have someone typing. Here the gateway's
//! `TYPING_START` events are tracked per channel and shown by a command. A user counts as typing
//! for 10 seconds after the event (as the client does), or until their message arrives. Your own
//! typing is ignored. Traffic is never changed.
//!
//! Switching it on: `[plugins.typing_indicator] enabled = true`, or
//! `/phoecord toggle typing_indicator`. `/phoecord typing` lists who is typing where, and the
//! loader draws the indicator on the channel's row (P.80, `phoecord_loader::hooks::typing_row`,
//! from [`shared_rows`]; the rows are wrapped at start, so turning it on needs a restart).
//!
//! Settings, as Vencord (`[plugins.typing_indicator]`): `includeCurrentChannel`,
//! `includeMutedChannels`, `includeIgnoredUsers`, `includeBlockedUsers` and `indicatorMode`
//! (`"both"`, `"dots"` or `"avatars"`; Vencord stores 3, 1 and 2). All the switches are off by
//! default. That differs from Vencord for `includeCurrentChannel`, which is on there: P.80 hides
//! the open channel unless asked. Muted channels and blocked or ignored users are learned from
//! `READY` and the later updates.
//!
//! Not ported: the server list and chat header indicators and the tooltip with the names. At
//! most 2000 typing entries are kept.

use crate::commands::{Args, FnCmd, Subcommand};
use crate::state::{Bounded, Guilds, Shared, Users, dispatch_data, is_one_of};
use crate::typing_tweaks::avatar_url;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PLUGIN_ID: &str = "typing_indicator";
/// How long a `TYPING_START` counts, as in the client.
const TTL: Duration = Duration::from_secs(10);
const CAP: usize = 2000;
const EXTRA_EVENTS: &[&str] = &[
    "TYPING_START",
    "MESSAGE_CREATE",
    "READY",
    "USER_GUILD_SETTINGS_UPDATE",
    "RELATIONSHIP_ADD",
    "RELATIONSHIP_UPDATE",
    "RELATIONSHIP_REMOVE",
];
/// Avatars shown at most, as Vencord.
const MOST_AVATARS: usize = 3;
/// Relationship type of a blocked user.
const BLOCKED: u64 = 2;

/// What a channel's row shows (`indicatorMode`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Both,
    Dots,
    Avatars,
}

/// Vencord's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Options {
    current: bool,
    muted: bool,
    ignored: bool,
    blocked: bool,
    mode: Mode,
}

impl Options {
    fn read(host: &dyn Host) -> Options {
        let on = |key: &str| host.setting(key).and_then(|v| v.as_bool()) == Some(true);
        let mode = host.setting("indicatorMode");
        Options {
            current: on("includeCurrentChannel"),
            muted: on("includeMutedChannels"),
            ignored: on("includeIgnoredUsers"),
            blocked: on("includeBlockedUsers"),
            mode: match mode.as_ref().and_then(Val::as_str) {
                Some("dots") => Mode::Dots,
                Some("avatars") => Mode::Avatars,
                _ => Mode::Both,
            },
        }
    }
}

/// What to draw on a channel's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Indicator {
    /// Avatar addresses, empty in the dots-only mode.
    pub avatars: Vec<String>,
    pub dots: bool,
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

struct State {
    /// (channel, user) -> when typing started.
    typing: HashMap<(u64, u64), Instant>,
    guilds: Guilds,
    users: Users,
    options: Options,
    /// user -> avatar hash, from the user objects the events carry.
    avatars: Bounded<u64, String>,
    /// server (0: DMs) -> its muted channels, each with the end of a mute for a time (Unix
    /// seconds): Discord goes on calling such a channel muted after that.
    muted: HashMap<u64, HashMap<u64, Option<i64>>>,
    blocked: HashSet<u64>,
    ignored: HashSet<u64>,
}

impl Default for State {
    fn default() -> State {
        State {
            typing: HashMap::new(),
            guilds: Guilds::default(),
            users: Users::default(),
            options: Options::default(),
            avatars: Bounded::new(CAP),
            muted: HashMap::new(),
            blocked: HashSet::new(),
            ignored: HashSet::new(),
        }
    }
}

impl State {
    fn prune(&mut self, now: Instant) {
        self.typing.retain(|_, t| now.duration_since(*t) < TTL);
    }

    fn learn_avatar(&mut self, user: Option<&Val>) {
        if let Some(u) = user
            && let (Some(id), Some(hash)) =
                (u.id_at(&["id"]), u.at(&["avatar"]).and_then(Val::as_str))
        {
            self.avatars.insert(id, hash.to_string());
        }
    }

    /// One server's notification settings: which of its channels are muted.
    fn learn_muted(&mut self, entry: &Val) {
        let guild = entry.id_at(&["guild_id"]).unwrap_or(0);
        let Some(overrides) = entry.get("channel_overrides") else {
            return;
        };
        let muted = overrides
            .as_list()
            .iter()
            .filter(|o| o.at(&["muted"]).and_then(Val::as_bool) == Some(true))
            .filter_map(|o| {
                let until = o.str_at(&["mute_config", "end_time"]);
                let until = until.and_then(crate::friend_invites::iso_unix);
                Some((o.id_at(&["channel_id"])?, until))
            })
            .collect();
        self.muted.insert(guild, muted);
    }

    fn learn_relationship(&mut self, r: &Val) {
        let Some(id) = r.id_at(&["id"]).or_else(|| r.id_at(&["user_id"])) else {
            return;
        };
        if let Some(kind) = r.id_at(&["type"]) {
            if kind == BLOCKED {
                self.blocked.insert(id);
            } else {
                self.blocked.remove(&id);
            }
        }
        if r.at(&["user_ignored"]).and_then(Val::as_bool) == Some(true) {
            self.ignored.insert(id);
        } else {
            self.ignored.remove(&id);
        }
        self.learn_avatar(r.at(&["user"]));
    }

    fn is_muted(&self, channel: u64) -> bool {
        self.muted
            .values()
            .filter_map(|m| m.get(&channel))
            .any(|until| until.is_none_or(|end| end > unix_now()))
    }

    /// Who is shown as typing in `channel` while `open` is on screen.
    fn indicator(&self, channel: u64, open: Option<u64>, now: Instant) -> Option<Indicator> {
        let options = self.options;
        if (!options.current && open == Some(channel)) || (!options.muted && self.is_muted(channel))
        {
            return None;
        }
        let mut typers: Vec<(Instant, u64)> = self
            .typing
            .iter()
            .filter(|((ch, user), t)| {
                *ch == channel
                    && now.duration_since(**t) < TTL
                    && (options.blocked || !self.blocked.contains(user))
                    && (options.ignored || !self.ignored.contains(user))
            })
            .map(|((_, user), t)| (*t, *user))
            .collect();
        if typers.is_empty() {
            return None;
        }
        typers.sort_unstable();
        let avatars = if options.mode == Mode::Dots {
            Vec::new()
        } else {
            typers
                .iter()
                .take(MOST_AVATARS)
                .map(|(_, user)| avatar_url(*user, self.avatars.get(user).map(String::as_str)))
                .collect()
        };
        Some(Indicator {
            avatars,
            dots: options.mode != Mode::Avatars,
        })
    }

    fn observe(&mut self, name: &str, d: &Val, me: Option<u64>, now: Instant) {
        if is_one_of(name, Guilds::EVENTS) {
            self.guilds.observe(name, d);
        }
        if is_one_of(name, Users::EVENTS) {
            self.users.observe(name, d);
        }
        match name {
            "READY" => {
                let list = |v: Option<&Val>| v.map(Val::as_list).unwrap_or_default().to_vec();
                // An array, or `{entries: [...]}` with a versioned read state.
                let settings = d.get("user_guild_settings");
                let settings = settings.and_then(|s| s.get("entries").or(Some(s)));
                for entry in list(settings) {
                    self.learn_muted(&entry);
                }
                for r in list(d.get("relationships")) {
                    self.learn_relationship(&r);
                }
                for u in list(d.get("users")) {
                    self.learn_avatar(Some(&u));
                }
            }
            "USER_GUILD_SETTINGS_UPDATE" => self.learn_muted(d),
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => self.learn_relationship(d),
            "RELATIONSHIP_REMOVE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.blocked.remove(&id);
                    self.ignored.remove(&id);
                }
            }
            "TYPING_START" => {
                self.learn_avatar(d.at(&["member", "user"]));
                let (Some(ch), Some(user)) = (
                    d.id_at(&["channel_id"]),
                    d.id_at(&["user_id"])
                        .or_else(|| d.id_at(&["member", "user", "id"])),
                ) else {
                    return;
                };
                if Some(user) == me {
                    return;
                }
                self.prune(now);
                if self.typing.len() >= CAP && !self.typing.contains_key(&(ch, user)) {
                    // Full: drop the entry that started typing first.
                    if let Some(oldest) =
                        self.typing.iter().min_by_key(|(_, t)| **t).map(|(k, _)| *k)
                    {
                        self.typing.remove(&oldest);
                    }
                }
                self.typing.insert((ch, user), now);
            }
            "MESSAGE_CREATE" => {
                self.learn_avatar(d.at(&["author"]));
                if let (Some(ch), Some(user)) =
                    (d.id_at(&["channel_id"]), d.id_at(&["author", "id"]))
                {
                    self.typing.remove(&(ch, user));
                }
            }
            _ => {}
        }
    }

    fn channel_label(&self, ch: u64) -> String {
        match self.guilds.channel(ch) {
            Some(c) => {
                let guild = self
                    .guilds
                    .guild(c.guild_id)
                    .map(|g| g.name.as_str())
                    .filter(|n| !n.is_empty());
                match guild {
                    Some(g) => format!("#{} ({g})", c.name),
                    None => format!("#{}", c.name),
                }
            }
            None => format!("<#{ch}>"),
        }
    }

    fn report(&mut self, now: Instant) -> String {
        self.prune(now);
        let mut by_channel: HashMap<u64, Vec<u64>> = HashMap::new();
        for (ch, user) in self.typing.keys() {
            by_channel.entry(*ch).or_default().push(*user);
        }
        if by_channel.is_empty() {
            return "Nobody is typing right now.".into();
        }
        let mut rows: Vec<(String, Vec<u64>)> = by_channel
            .into_iter()
            .map(|(ch, mut users)| {
                users.sort_unstable();
                (self.channel_label(ch), users)
            })
            .collect();
        rows.sort();
        rows.iter()
            .map(|(label, users)| {
                let names: Vec<String> = users.iter().map(|u| self.users.display(*u)).collect();
                format!("{label}: {} typing", names.join(", "))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// What the channel rows show, for the loader (P.80).
#[derive(Clone)]
pub struct Rows(Shared<State>);

impl Rows {
    /// What `channel`'s row shows now, `open` being the channel on screen.
    pub fn indicator(&self, channel: u64, open: Option<u64>) -> Option<Indicator> {
        self.0.lock().indicator(channel, open, Instant::now())
    }
}

/// The typing state of the built-in plugin, which the channel rows read.
pub fn shared_rows() -> Rows {
    static SHARED: std::sync::OnceLock<Shared<State>> = std::sync::OnceLock::new();
    Rows(SHARED.get_or_init(Shared::default).clone())
}

pub struct TypingIndicator {
    manifest: Manifest,
    state: Shared<State>,
}

impl TypingIndicator {
    /// The built-in plugin, sharing its state with [`shared_rows`].
    pub fn builtin() -> TypingIndicator {
        let mut plugin = TypingIndicator::new();
        plugin.state = shared_rows().0;
        plugin
    }

    pub fn new() -> TypingIndicator {
        TypingIndicator {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "TypingIndicator",
                    env!("CARGO_PKG_VERSION"),
                    "Who is typing, per channel (collects typing events)",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("TypingIndicator".into());
                m
            },
            state: Shared::default(),
        }
    }

    /// The `/phoecord typing` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "typing",
            "Show who is typing, per channel",
            move |_host: &mut dyn Host, _args: &Args| state.lock().report(Instant::now()),
        )
        .boxed()
    }
}

impl Default for TypingIndicator {
    fn default() -> Self {
        Self::new()
    }
}

fn wanted(name: &str) -> bool {
    is_one_of(name, EXTRA_EVENTS)
        || is_one_of(name, Guilds::EVENTS)
        || is_one_of(name, Users::EVENTS)
}

impl Plugin for TypingIndicator {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if wanted(name))
    }

    /// Without this the loader never decodes the gateway for the rows.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event
            && wanted(name)
        {
            let me = host.self_id();
            let options = Options::read(host);
            let mut state = self.state.lock();
            state.options = options;
            state.observe(name, dispatch_data(payload), me, Instant::now());
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, Rec, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    fn feed(
        chain: &Chain,
        h: &mut dyn phoecord_core::ChainHost,
        name: &str,
        json: &str,
    ) -> Outcome {
        let mut d = j(json);
        chain.dispatch(h, name, &mut d, &mut Vec::new())
    }

    #[test]
    fn shows_who_types_where_and_clears_on_message() {
        let plugin = TypingIndicator::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"10","name":"Alpha","channels":[{"id":"20","name":"general","type":0}]}"#,
        );
        let out = feed(
            &chain,
            &mut h,
            "TYPING_START",
            r#"{"channel_id":"20","user_id":"5","member":{"user":{"id":"5","username":"ann"}}}"#,
        );
        assert_eq!(out, Outcome::Untouched);
        feed(
            &chain,
            &mut h,
            "TYPING_START",
            r#"{"channel_id":"20","user_id":"1"}"#,
        );
        feed(
            &chain,
            &mut h,
            "TYPING_START",
            r#"{"channel_id":"30","user_id":"6"}"#,
        );
        let text = cmd.run(&mut h, &Args { options: vec![] });
        assert!(text.contains("#general (Alpha): ann typing"), "{text}");
        assert!(text.contains("<#30>: <@6> typing"), "{text}");
        assert!(!text.contains("<@1>"), "own typing is ignored");
        feed(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"channel_id":"20","author":{"id":"5","username":"ann"}}"#,
        );
        let text = cmd.run(&mut h, &Args { options: vec![] });
        assert!(!text.contains("ann"), "{text}");
    }

    #[test]
    fn shows_who_types_from_real_gateway_frames() {
        let plugin = TypingIndicator::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"op":0,"t":"GUILD_CREATE","s":1,"d":{"id":"10","name":"Alpha",
               "channels":[{"id":"20","name":"general","type":0}]}}"#,
        );
        feed(
            &chain,
            &mut h,
            "TYPING_START",
            r#"{"op":0,"t":"TYPING_START","s":2,"d":{"channel_id":"20","user_id":"5",
               "member":{"user":{"id":"5","username":"ann"}}}}"#,
        );
        let text = cmd.run(&mut h, &Args { options: vec![] });
        assert!(text.contains("#general (Alpha): ann typing"), "{text}");
    }

    #[test]
    fn entries_expire_after_ten_seconds() {
        let mut st = State::default();
        let t0 = Instant::now();
        st.observe(
            "TYPING_START",
            &j(r#"{"channel_id":"2","user_id":"3"}"#),
            None,
            t0,
        );
        assert!(st.report(t0 + Duration::from_secs(5)).contains("typing"));
        assert!(
            st.report(t0 + Duration::from_secs(11))
                .contains("Nobody is typing")
        );
    }

    #[test]
    fn malformed_payloads_and_a_full_table_are_fine() {
        let chain = Chain::new(vec![Box::new(TypingIndicator::new())]);
        let mut h = Cfg::default();
        for d in ["{}", r#"{"channel_id":"x"}"#, "null", r#"{"user_id":"1"}"#] {
            assert_eq!(feed(&chain, &mut h, "TYPING_START", d), Outcome::Untouched);
        }
        let mut st = State::default();
        let t0 = Instant::now();
        for u in 0..(CAP as u64 + 5) {
            st.observe(
                "TYPING_START",
                &j(&format!(r#"{{"channel_id":"2","user_id":"{}"}}"#, u + 100)),
                None,
                t0,
            );
        }
        assert_eq!(st.typing.len(), CAP);
    }

    const T: &str =
        r#"{"channel_id":"20","user_id":"5","member":{"user":{"id":"5","avatar":"abc"}}}"#;

    fn state(events: &[(&str, &str)], now: Instant) -> State {
        let mut st = State::default();
        for (name, d) in events {
            st.observe(name, &j(d), Some(1), now);
        }
        st
    }

    #[test]
    fn a_row_shows_others_typing_but_not_the_open_channel_or_you() {
        let t0 = Instant::now();
        let mut st = state(&[("TYPING_START", T)], t0);
        let shown = st.indicator(20, Some(30), t0).unwrap();
        assert!(shown.dots);
        assert_eq!(shown.avatars, [avatar_url(5, Some("abc"))]);
        assert_eq!(st.indicator(21, None, t0), None);
        assert_eq!(st.indicator(20, Some(20), t0), None);
        st.options.current = true;
        assert!(st.indicator(20, Some(20), t0).is_some());
        assert_eq!(st.indicator(20, None, t0 + TTL), None);
        let mine = state(
            &[("TYPING_START", r#"{"channel_id":"20","user_id":"1"}"#)],
            t0,
        );
        assert_eq!(mine.indicator(20, None, t0), None);
    }

    #[test]
    fn muted_channels_and_blocked_or_ignored_users_are_left_out_unless_asked() {
        let t0 = Instant::now();
        let ready = r#"{"user_guild_settings":{"entries":[{"guild_id":"10",
            "channel_overrides":[{"channel_id":"20","muted":true}]}]}}"#;
        let mut muted = state(&[("READY", ready), ("TYPING_START", T)], t0);
        assert_eq!(muted.indicator(20, None, t0), None);
        muted.options.muted = true;
        assert!(muted.indicator(20, None, t0).is_some());
        muted.options.muted = false;
        let unmuted = j(r#"{"guild_id":"10","channel_overrides":[]}"#);
        muted.observe("USER_GUILD_SETTINGS_UPDATE", &unmuted, None, t0);
        assert!(muted.indicator(20, None, t0).is_some());

        for relation in [
            r#"{"id":"5","type":2}"#,
            r#"{"id":"5","type":1,"user_ignored":true}"#,
        ] {
            let mut st = state(&[("RELATIONSHIP_ADD", relation), ("TYPING_START", T)], t0);
            assert_eq!(st.indicator(20, None, t0), None, "{relation}");
            st.options.blocked = true;
            st.options.ignored = true;
            assert!(st.indicator(20, None, t0).is_some());
            st.options = Options::default();
            st.observe("RELATIONSHIP_REMOVE", &j(r#"{"id":"5"}"#), None, t0);
            assert!(st.indicator(20, None, t0).is_some());
        }
    }

    #[test]
    fn the_mode_picks_dots_and_at_most_three_avatars() {
        let t0 = Instant::now();
        let mut st = State::default();
        for user in 5..10 {
            let d = format!(r#"{{"channel_id":"20","user_id":"{user}"}}"#);
            st.observe("TYPING_START", &j(&d), None, t0);
        }
        assert_eq!(st.indicator(20, None, t0).unwrap().avatars.len(), 3);
        st.options.mode = Mode::Dots;
        assert!(st.indicator(20, None, t0).unwrap().avatars.is_empty());
        st.options.mode = Mode::Avatars;
        assert!(!st.indicator(20, None, t0).unwrap().dots);
    }

    #[test]
    fn command_refuses_while_the_plugin_is_off() {
        let cmd = TypingIndicator::new().command();
        let mut h = Cfg::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(
            cmd.run(&mut h, &Args { options: vec![] })
                .contains("is off")
        );
    }

    #[test]
    fn a_channel_muted_for_an_hour_shows_again_when_the_hour_is_over() {
        let t0 = Instant::now();
        let mut st = state(&[("TYPING_START", T)], t0);
        for (end, shown) in [
            (r#""2020-01-01T00:00:00+00:00""#, true),
            (r#""2999-01-01T00:00:00+00:00""#, false),
            ("null", false),
        ] {
            let settings = j(&format!(
                r#"{{"guild_id":"10","channel_overrides":[{{"channel_id":"20","muted":true,
                    "mute_config":{{"end_time":{end},"selected_time_window":3600}}}}]}}"#
            ));
            st.observe("USER_GUILD_SETTINGS_UPDATE", &settings, None, t0);
            assert_eq!(st.indicator(20, None, t0).is_some(), shown, "{end}");
        }
    }
}
