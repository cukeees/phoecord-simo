//! UserVoiceShow: show who is in voice (Vencord: UserVoiceShow).
//!
//! Ported from Vencord `src/plugins/userVoiceShow/index.tsx` (GPL-3.0-or-later, Copyright (c) 2024
//! Vendicated and contributors; authors Nuckyz, LordElias). Vencord adds a "in voice channel" badge
//! to the member list, user popout and profile. Here voice states are collected from `READY`,
//! `GUILD_CREATE` and `VOICE_STATE_UPDATE` and shown by a command. Traffic is never changed.
//!
//! Switching it on: `[plugins.user_voice_show] enabled = true`, or
//! `/phoecord toggle user_voice_show`. Then `/phoecord voice [user]` lists every voice channel
//! with people in it, or where one user is (`user` is a mention, an id or part of a name).
//!
//! The member list (2.4.27): a speaker icon next to the name of everyone in voice
//! (`phoecord_loader::hooks::voice_row`, on the member row, from [`shared_voice`]). The DM list
//! (P.82): the same icon on the one-to-one DM of someone in voice (`hooks::voice_dm`). The profile
//! popout and panel (P.82): a "Voice" section with the channel (`ui::profile`).
//!
//! Discord 2.0.x (Windows x64, the reference mod voice-indicator), where those rows are no views: the
//! member list's badge after the name (`hooks::member_nodes`) and the DM list's
//! (`hooks::dm_name`), both from [`Voice::badge_of`]: the client's own voice icons ([`Badge`]).
//!
//! Not ported: Vencord's settings (`showInUserProfile`, `showVoiceChannelSectionHeader` and the
//! rest) and a click that joins or opens the channel. Voice states of servers the proxy has not
//! seen a `GUILD_CREATE` for are not listed, nor are people already in a DM call at connect time.

use crate::bounded::Bounded;
use crate::commands::{Args, FnCmd, Subcommand};
use crate::header_marks::{HeaderMark, Mark, author_names};
use crate::state::{Guilds, Quiet, Shared, Users, VoiceStates, dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{BTreeMap, HashMap};

const PLUGIN_ID: &str = "user_voice_show";
/// Messages whose author is kept for the header icon, the oldest dropped first.
const AUTHORS: usize = 4096;
const GREEN: u32 = 0x23A55A;
const RED: u32 = 0xF23F43;

/// The icon of someone in voice: its glyph and colour.
pub fn icon(quiet: Option<Quiet>) -> (&'static str, u32) {
    match quiet {
        None => ("\u{1F50A}", GREEN),
        Some(Quiet::Muted) => ("\u{1F507}", RED),
        Some(Quiet::Deafened) => ("\u{1F515}", RED),
    }
}

/// The client's bundled icon for someone in voice, as the reference mod voice-indicator draws it: a
/// speaker, a crossed microphone when muted, crossed headphones when deafened. Every Stable
/// 2.0.x build read so far bundles all three (2.0.101652).
pub fn icon_path(quiet: Option<Quiet>) -> &'static str {
    match quiet {
        None => "icons/VoiceNormal.svg",
        Some(Quiet::Muted) => "icons/MicrophoneSlash.svg",
        Some(Quiet::Deafened) => "icons/HeadphonesSlash.svg",
    }
}

/// What a name of someone in voice gets: the glyph (where no icon can be drawn), its colour
/// (`0xRRGGBB`) and the client's bundled icon ([`icon_path`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Badge {
    pub glyph: &'static str,
    pub color: u32,
    pub icon: &'static str,
}

impl Badge {
    /// The badge of someone in voice, silenced as `quiet` says.
    pub fn of(quiet: Option<Quiet>) -> Badge {
        let (glyph, color) = icon(quiet);
        Badge {
            glyph,
            color,
            icon: icon_path(quiet),
        }
    }
}

struct State {
    guilds: Guilds,
    voice: VoiceStates,
    users: Users,
    /// One-to-one DM channel -> the other user, for the DM list's icon.
    dms: HashMap<u64, u64>,
    /// Message id to its author and the names it came with.
    authors: Bounded<u64, (u64, Vec<String>)>,
}

impl Default for State {
    fn default() -> Self {
        State {
            guilds: Guilds::default(),
            voice: VoiceStates::default(),
            users: Users::default(),
            dms: HashMap::new(),
            authors: Bounded::new(AUTHORS),
        }
    }
}

impl State {
    fn see_message(&mut self, d: &Val) {
        if let (Some(id), Some(author)) = (d.id_at(&["id"]), d.id_at(&["author", "id"])) {
            let names = author_names(d);
            if !names.is_empty() {
                self.authors.insert(id, (author, names));
            }
        }
    }

    fn observe(&mut self, name: &str, d: &Val) {
        self.observe_dms(name, d);
        if is_one_of(name, Guilds::EVENTS) {
            self.guilds.observe(name, d);
        }
        if is_one_of(name, Users::EVENTS) {
            self.users.observe(name, d);
        }
        if is_one_of(name, VoiceStates::EVENTS) {
            self.voice.observe(name, d);
        }
    }

    fn observe_dms(&mut self, name: &str, d: &Val) {
        match name {
            "READY" => {
                for c in d.get("private_channels").map(Val::as_list).unwrap_or(&[]) {
                    self.add_dm(c);
                }
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.add_dm(d),
            "CHANNEL_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.dms.remove(&id);
                }
            }
            _ => {}
        }
    }

    /// Keeps a one-to-one DM (type 1); group DMs get no icon, as in Vencord.
    fn add_dm(&mut self, c: &Val) {
        if c.get("type").and_then(Val::as_i64) != Some(1) {
            return;
        }
        let other = c
            .get("recipient_ids")
            .and_then(|ids| ids.as_list().first().and_then(Val::snowflake))
            .or_else(|| c.get("recipients")?.as_list().first()?.id_at(&["id"]));
        if let (Some(id), Some(other)) = (c.id_at(&["id"]), other) {
            self.dms.insert(id, other);
        }
    }

    /// Everyone in voice in known guilds and DM calls, grouped by channel.
    fn by_channel(&self) -> BTreeMap<u64, Vec<u64>> {
        let mut map: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        let mut scopes: Vec<u64> = self.guilds.guilds().iter().map(|g| g.id).collect();
        scopes.push(0);
        for scope in scopes {
            for user in self.voice.in_guild(scope) {
                if let Some(ch) = self.voice.channel_of(user) {
                    map.entry(ch).or_default().push(user);
                }
            }
        }
        map
    }

    fn channel_label(&self, ch: u64) -> String {
        match self.guilds.channel(ch) {
            Some(c) => match self.guilds.guild(c.guild_id) {
                Some(g) if !g.name.is_empty() => format!("{} / #{}", g.name, c.name),
                _ => format!("#{}", c.name),
            },
            None => format!("<#{ch}> (call)"),
        }
    }

    fn matches(&self, user: u64, query: &str) -> bool {
        let q = query.trim().trim_start_matches("<@").trim_end_matches('>');
        let q = q.trim_start_matches('!');
        if let Ok(id) = q.parse::<u64>() {
            return id == user;
        }
        self.users
            .name(user)
            .is_some_and(|n| n.to_lowercase().contains(&q.to_lowercase()))
    }

    fn report(&self, query: Option<&str>) -> String {
        let channels = self.by_channel();
        let mut rows = Vec::new();
        for (ch, users) in &channels {
            let shown: Vec<u64> = users
                .iter()
                .copied()
                .filter(|u| query.is_none_or(|q| self.matches(*u, q)))
                .collect();
            if shown.is_empty() {
                continue;
            }
            let names: Vec<String> = shown.iter().map(|u| self.users.display(*u)).collect();
            rows.push(match query {
                Some(_) => format!("{} is in {}", names.join(", "), self.channel_label(*ch)),
                None => format!(
                    "{} ({}): {}",
                    self.channel_label(*ch),
                    users.len(),
                    names.join(", ")
                ),
            });
        }
        rows.sort();
        if rows.is_empty() {
            return match query {
                Some(q) => format!("`{q}` is not in a voice channel."),
                None => "Nobody is in a voice channel.".into(),
            };
        }
        rows.join("\n")
    }
}

/// Who is in voice, for the loader's icons (member list 2.4.27; DM list and profile, P.82).
#[derive(Clone, Default)]
pub struct Voice(Shared<State>);

impl Voice {
    /// The channel `user` is in voice in, if any.
    pub fn channel_of(&self, user: u64) -> Option<u64> {
        self.0.lock().voice.channel_of(user)
    }

    /// Whether the other user of the one-to-one DM `channel` is in voice.
    pub fn dm_in_voice(&self, channel: u64) -> bool {
        let state = self.0.lock();
        state
            .dms
            .get(&channel)
            .is_some_and(|&user| state.voice.channel_of(user).is_some())
    }

    /// How `user` in voice is silenced.
    pub fn quiet_of(&self, user: u64) -> Option<Quiet> {
        self.0.lock().voice.quiet_of(user)
    }

    /// What message `id`'s header gets: a speaker while its author is in voice.
    pub fn of_message(&self, id: u64) -> Option<HeaderMark> {
        let state = self.0.lock();
        let (author, names) = state.authors.get(&id)?;
        state.voice.channel_of(*author)?;
        let (glyph, color) = icon(state.voice.quiet_of(*author));
        Some(HeaderMark {
            names: names.clone(),
            mark: Mark {
                text: glyph.to_string(),
                color,
            },
        })
    }

    /// The icon of `user`, if they are in voice.
    pub fn icon_of(&self, user: u64) -> Option<(&'static str, u32)> {
        let state = self.0.lock();
        state.voice.channel_of(user)?;
        Some(icon(state.voice.quiet_of(user)))
    }

    /// The badge after `user`'s name, if they are in voice (VoiceIndicator: the member list and
    /// the DM list on Discord 2.0.x).
    pub fn badge_of(&self, user: u64) -> Option<Badge> {
        let state = self.0.lock();
        state.voice.channel_of(user)?;
        Some(Badge::of(state.voice.quiet_of(user)))
    }

    /// The icon of the other user of the one-to-one DM `channel`, if they are in voice.
    pub fn dm_icon(&self, channel: u64) -> Option<(&'static str, u32)> {
        let state = self.0.lock();
        let &user = state.dms.get(&channel)?;
        state.voice.channel_of(user)?;
        Some(icon(state.voice.quiet_of(user)))
    }

    /// Whether `user` is in a DM or group call, which has no server channel to name.
    pub fn in_call(&self, user: u64) -> bool {
        self.0.lock().voice.in_guild(0).contains(&user)
    }

    /// Feeds one dispatch, for a stand-in test of a surface that reads this.
    pub fn observe(&self, name: &str, d: &Val) {
        self.0.lock().observe(name, d);
    }

    /// `Server / #channel` for the icon's meaning, or `#channel`.
    pub fn label(&self, channel: u64) -> String {
        self.0.lock().channel_label(channel)
    }
}

/// The voice states of the built-in plugin, which the member list's icon reads.
pub fn shared_voice() -> Voice {
    static SHARED: std::sync::OnceLock<Shared<State>> = std::sync::OnceLock::new();
    Voice(SHARED.get_or_init(Shared::default).clone())
}

pub struct UserVoiceShow {
    manifest: Manifest,
    state: Shared<State>,
}

impl UserVoiceShow {
    pub fn new() -> UserVoiceShow {
        UserVoiceShow::with_state(Shared::default())
    }

    /// The built-in plugin, sharing its voice states with [`shared_voice`].
    pub fn builtin() -> UserVoiceShow {
        UserVoiceShow::with_state(shared_voice().0)
    }

    fn with_state(state: Shared<State>) -> UserVoiceShow {
        UserVoiceShow {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "UserVoiceShow",
                    env!("CARGO_PKG_VERSION"),
                    "Show who is in voice (collects voice states)",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("UserVoiceShow".into());
                m
            },
            state,
        }
    }

    /// The `/phoecord voice` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "voice",
            "Show who is in voice channels",
            move |_host: &mut dyn Host, args: &Args| {
                let q = args.get("user").map(str::trim).filter(|s| !s.is_empty());
                state.lock().report(q)
            },
        )
        .option("user", "Mention, id or part of a name", false)
        .boxed()
    }
}

impl Default for UserVoiceShow {
    fn default() -> Self {
        Self::new()
    }
}

fn wanted(name: &str) -> bool {
    is_one_of(name, Guilds::EVENTS)
        || is_one_of(name, Users::EVENTS)
        || is_one_of(name, VoiceStates::EVENTS)
}

impl Plugin for UserVoiceShow {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => wanted(name) || is_message(name),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    /// Without this the gateway is not decoded for these dispatches when no other plugin asks.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, _host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } => {
                let data = dispatch_data(payload);
                if is_message(name) {
                    self.state.lock().see_message(data);
                }
                if wanted(name) {
                    self.state.lock().observe(name, data);
                }
            }
            Event::RestResponse {
                method,
                route,
                body,
                ..
            } if is_history(method, route) => {
                let mut state = self.state.lock();
                body.as_list().iter().for_each(|m| state.see_message(m));
            }
            _ => {}
        }
        Verdict::Pass
    }
}

fn is_message(name: &str) -> bool {
    matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
}

fn is_history(method: &str, route: &str) -> bool {
    method == "GET"
        && route.starts_with("/channels/")
        && route
            .split('?')
            .next()
            .is_some_and(|p| p.ends_with("/messages"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    fn feed(chain: &Chain, h: &mut Cfg, name: &str, json: &str) -> Outcome {
        let mut d = j(json);
        chain.dispatch(h, name, &mut d, &mut Vec::new())
    }

    fn args(user: Option<&str>) -> Args {
        Args {
            options: user
                .map(|s| vec![("user".to_string(), s.to_string())])
                .unwrap_or_default(),
        }
    }

    #[test]
    fn lists_voice_channels_and_one_user() {
        let plugin = UserVoiceShow::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        assert!(cmd.run(&mut h, &args(None)).contains("Nobody"));
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","name":"Alpha","channels":[{"id":"12","name":"Lounge","type":2}],
               "voice_states":[{"user_id":"7","channel_id":"12"}]}"#,
        );
        let out = feed(
            &chain,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"guild_id":"1","user_id":"8","channel_id":"12","member":{"user":{"id":"8","username":"bob"}}}"#,
        );
        assert_eq!(out, Outcome::Untouched);
        let all = cmd.run(&mut h, &args(None));
        assert!(all.contains("Alpha / #Lounge (2): <@7>, bob"), "{all}");
        assert_eq!(
            cmd.run(&mut h, &args(Some("BO"))),
            "bob is in Alpha / #Lounge"
        );
        assert!(cmd.run(&mut h, &args(Some("<@7>"))).contains("<@7> is in"));
        feed(
            &chain,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"guild_id":"1","user_id":"8","channel_id":null}"#,
        );
        assert!(
            cmd.run(&mut h, &args(Some("bob")))
                .contains("not in a voice")
        );
    }

    #[test]
    fn lists_voice_from_real_gateway_frames() {
        let plugin = UserVoiceShow::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"op":0,"t":"GUILD_CREATE","s":1,"d":{"id":"1","name":"Alpha",
               "channels":[{"id":"12","name":"Lounge","type":2}],
               "voice_states":[{"user_id":"7","channel_id":"12"}]}}"#,
        );
        feed(
            &chain,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"op":0,"t":"VOICE_STATE_UPDATE","s":2,"d":{"guild_id":"1","user_id":"8","channel_id":"12",
               "member":{"user":{"id":"8","username":"bob"}}}}"#,
        );
        let all = cmd.run(&mut h, &args(None));
        assert!(all.contains("Alpha / #Lounge (2): <@7>, bob"), "{all}");
    }

    #[test]
    fn follows_one_to_one_dms_for_the_dm_list() {
        let voice = Voice::default();
        voice.observe(
            "READY",
            &j(
                r#"{"private_channels":[{"id":"100","type":1,"recipient_ids":["7"]},
               {"id":"101","type":3,"recipient_ids":["7","8"]}]}"#,
            ),
        );
        voice.observe(
            "CHANNEL_CREATE",
            &j(r#"{"id":"102","type":1,"recipients":[{"id":"8","username":"bob"}]}"#),
        );
        assert!(!voice.dm_in_voice(100), "nobody is in voice yet");
        for user in ["7", "8"] {
            voice.observe(
                "VOICE_STATE_UPDATE",
                &j(&format!(
                    r#"{{"guild_id":"1","user_id":"{user}","channel_id":"12"}}"#
                )),
            );
        }
        assert!(voice.dm_in_voice(100));
        assert!(voice.dm_in_voice(102));
        assert!(!voice.dm_in_voice(101), "a group DM gets no icon");
        voice.observe("CHANNEL_DELETE", &j(r#"{"id":"102","type":1}"#));
        assert!(!voice.dm_in_voice(102));
    }

    #[test]
    fn a_message_of_someone_in_voice_gets_a_speaker_or_a_crossed_one() {
        let plugin = UserVoiceShow::new();
        let state = plugin.state.clone();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"1","author":{"id":"7","username":"ann"},"member":{"nick":"Annie"}}"#,
        );
        let voice = Voice(state);
        assert_eq!(voice.of_message(900), None, "not in voice");
        feed(
            &chain,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"guild_id":"1","user_id":"7","channel_id":"12"}"#,
        );
        let mark = voice.of_message(900).unwrap();
        assert_eq!(mark.names, ["Annie", "ann"]);
        assert_eq!(mark.mark.text, icon(None).0);
        feed(
            &chain,
            &mut h,
            "VOICE_STATE_UPDATE",
            r#"{"guild_id":"1","user_id":"7","channel_id":"12","self_deaf":true,"self_mute":true}"#,
        );
        assert_eq!(
            voice.of_message(900).unwrap().mark.text,
            icon(Some(Quiet::Deafened)).0
        );
        assert_eq!(voice.icon_of(7), Some(icon(Some(Quiet::Deafened))));
        assert_eq!(
            voice.badge_of(7).map(|b| b.icon),
            Some("icons/HeadphonesSlash.svg")
        );
    }

    #[test]
    fn a_badge_follows_the_voice_state() {
        let voice = Voice::default();
        assert_eq!(voice.badge_of(7), None, "not in voice");
        voice.observe(
            "VOICE_STATE_UPDATE",
            &j(r#"{"guild_id":"1","user_id":"7","channel_id":"12"}"#),
        );
        let badge = voice.badge_of(7).unwrap();
        assert_eq!((badge.icon, badge.color), ("icons/VoiceNormal.svg", GREEN));
        voice.observe(
            "VOICE_STATE_UPDATE",
            &j(r#"{"guild_id":"1","user_id":"7","channel_id":"12","self_mute":true}"#),
        );
        let badge = voice.badge_of(7).unwrap();
        assert_eq!(
            (badge.icon, badge.color),
            ("icons/MicrophoneSlash.svg", RED)
        );
        voice.observe(
            "VOICE_STATE_UPDATE",
            &j(r#"{"guild_id":"1","user_id":"7","channel_id":null}"#),
        );
        assert_eq!(voice.badge_of(7), None, "left");
    }

    #[test]
    fn malformed_payloads_do_not_panic() {
        let chain = Chain::new(vec![Box::new(UserVoiceShow::new())]);
        let mut h = Cfg::default();
        for (n, d) in [
            ("VOICE_STATE_UPDATE", "{}"),
            ("VOICE_STATE_UPDATE", r#"{"user_id":"x","channel_id":5}"#),
            ("GUILD_CREATE", r#"{"voice_states":7}"#),
            ("READY", "[]"),
        ] {
            assert_eq!(feed(&chain, &mut h, n, d), Outcome::Untouched);
        }
    }

    #[test]
    fn command_refuses_while_the_plugin_is_off() {
        let cmd = UserVoiceShow::new().command();
        let mut h = Cfg::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(cmd.run(&mut h, &args(None)).contains("is off"));
    }
}
