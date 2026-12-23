//! FollowUser: follow a user from voice channel to voice channel (Vencord userplugin: FollowUser).
//!
//! Ported from the owner's userplugin `FollowUser`
//! (https://github.com/Nanda070/vencord-plugins/tree/main/plugins/FollowUser, GPL-3.0-or-later,
//! Copyright (c) 2024 Vendicated and contributors), modified for PhoeCord 2026-11-25.
//!
//! What the script does: it watches voice state changes. When the followed user joins or moves to
//! a channel you are not in, it joins that channel; when they leave voice and `followLeave` is on,
//! it disconnects; with `autoMoveBack` it follows again after you were moved; with `channelFull`
//! it tries again when a full channel of the followed user gets a free slot. Here the voice
//! channel table is kept from `READY`, `GUILD_CREATE` and `VOICE_STATE_UPDATE`, and joining is a
//! queued gateway op 4 (`guild_id`, `channel_id`, your last `self_mute` and `self_deaf`); leaving
//! is the same with `channel_id: null`. The script's toasts are written to the log.
//!
//! Switching it on: `[plugins.follow_user] enabled = true`. Picking the user (the header icon is
//! UI, task P.18):
//! - the user menu's "Follow / Unfollow User" (task P.18, [`MenuKind::User`]): the script's
//!   `toggleFollow`, so it follows that user (and joins them at once when `executeOnFollow` is
//!   on), or unfollows them when they are the one followed. A menu entry's label is fixed, so
//!   the one entry does both and a notification says which it did; the script's two labels and
//!   icons are not ported;
//! - setting `followUserId` (a user id), or
//! - `/phoecord follow <user>` (an id or a mention; sets the target, and joins them at once when
//!   `executeOnFollow` is on), `/phoecord follow` with no user (the header icon's click: join the
//!   followed user's channel now), `/phoecord unfollow` (the right-click). The command's choice
//!   (and the menu's) lives in memory and wins over the setting until the proxy restarts.
//!
//! Settings (`[plugins.follow_user]`, the script's names and defaults): `executeOnFollow` (`true`),
//! `onlyManualTrigger` (`false`), `followLeave` (`false`), `autoMoveBack` (`false`),
//! `followUserId` (`""`), `channelFull` (`true`), and `followAccountId` (`""`).
//!
//! Several accounts: each signed-in account has its own gateway connection and every one sees
//! the followed user's voice state, but only one account follows. `followAccountId` (an account's
//! user id) names it; empty, it is the account that last joined, moved or left voice itself, and
//! until that happens the first account the plugin saw. With one account nothing changes.
//!
//! Not ported: the header icon and tooltip (P.18, not located yet), toasts as on-screen toasts;
//! the CONNECT and MOVE_MEMBERS permission checks (the host exposes no permissions: CONNECT is
//! assumed, MOVE_MEMBERS is assumed missing); the choice made with the command or the menu is
//! not written back to `followUserId` (a plugin cannot write its own settings). The commands
//! queue their op 4 themselves and it goes out at once.

use crate::commands::{Args, FnCmd, Subcommand};
use crate::state::{Shared, VoiceChange, VoiceStates, is_one_of};
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::collections::HashMap;

const PLUGIN_ID: &str = "follow_user";
/// The user menu's entry (task P.18): follow this user, or stop when they are the one followed.
const MENU_FOLLOW: &str = "follow_user";
/// Gateway op 4: voice state update.
const VOICE_STATE_UPDATE: i64 = 4;
/// Dispatches that carry a channel's `user_limit`.
const CHANNEL_EVENTS: &[&str] = &["CHANNEL_CREATE", "CHANNEL_UPDATE", "CHANNEL_DELETE"];

#[derive(Default)]
struct State {
    /// Voice states as each account's own gateway connection reports them (the key is the
    /// account's id, 0 while unknown): every connection delivers the same change, and each
    /// must see it as a change.
    voices: HashMap<u64, VoiceStates>,
    /// channel -> `user_limit` (only channels with a limit).
    limits: HashMap<u64, i64>,
    /// Each account's last `self_mute` and `self_deaf` (the client's own op 4 on its connection).
    mute: HashMap<u64, (bool, bool)>,
    /// The account that moves with the followed user when the client holds several: the one that
    /// last joined, moved or left voice itself.
    bound: Option<u64>,
    /// The first account this plugin saw an event for: the fallback until `bound` is learned.
    first: Option<u64>,
    /// The target chosen with a command; `Some("")` means unfollowed. `None` = use the setting.
    target: Option<String>,
}

/// A user id from `123` or `<@123>` / `<@!123>`.
fn parse_user(s: &str) -> Option<u64> {
    s.trim()
        .trim_start_matches("<@")
        .trim_start_matches('!')
        .trim_end_matches('>')
        .parse()
        .ok()
}

fn flag(host: &dyn Host, key: &str, default: bool) -> bool {
    host.setting(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

fn id_val(id: Option<u64>) -> Val {
    id.map(|i| Val::Str(i.to_string())).unwrap_or(Val::Null)
}

impl State {
    /// The followed user: the command's choice, else `followUserId`.
    fn followed(&self, host: &dyn Host) -> Option<u64> {
        match &self.target {
            Some(t) => t.parse().ok(),
            None => host
                .setting("followUserId")
                .and_then(|v| v.as_str().and_then(|s| s.trim().parse().ok())),
        }
    }

    fn learn_limits(&mut self, channels: &[Val]) {
        for c in channels {
            let Some(id) = c.id_at(&["id"]) else { continue };
            match c.get("user_limit").and_then(Val::as_i64) {
                Some(n) if n > 0 => self.limits.insert(id, n),
                _ => self.limits.remove(&id),
            };
        }
    }

    fn observe(&mut self, account: u64, name: &str, d: &Val) -> Option<VoiceChange> {
        match name {
            "READY" => {
                for g in d.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                    self.learn_limits(g.get("channels").map(Val::as_list).unwrap_or(&[]));
                }
            }
            "GUILD_CREATE" => {
                self.learn_limits(d.get("channels").map(Val::as_list).unwrap_or(&[]));
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => self.learn_limits(std::slice::from_ref(d)),
            "CHANNEL_DELETE" => {
                if let Some(id) = d.id_at(&["id"]) {
                    self.limits.remove(&id);
                }
            }
            _ => {}
        }
        if is_one_of(name, VoiceStates::EVENTS) {
            return self.voices.entry(account).or_default().observe(name, d);
        }
        None
    }

    /// Whether the connection `host` speaks for is the account that follows. The client may hold
    /// several accounts, each with its own gateway connection, and every one of them sees the
    /// followed user's voice state; only one may answer it. `followAccountId` names it; else the
    /// account that last used voice itself; else the first one seen. One account: always.
    fn acts_for(&self, host: &dyn Host) -> bool {
        let Some(me) = host.self_id() else {
            return true;
        };
        if let Some(id) = host
            .setting("followAccountId")
            .and_then(|v| match v {
                Val::Str(s) => s.trim().parse::<u64>().ok(),
                v => v.as_i64().and_then(|n| u64::try_from(n).ok()),
            })
            .filter(|id| *id != 0)
        {
            return id == me;
        }
        if host.self_ids().len() <= 1 {
            return true;
        }
        Some(me) == self.bound.or(self.first)
    }

    /// The users in `channel` as this connection's account sees them.
    fn voice_in(&self, host: &dyn Host, channel: u64) -> Vec<u64> {
        self.voices
            .get(&host.self_id().unwrap_or(0))
            .map(|v| v.in_channel(channel))
            .unwrap_or_default()
    }

    fn voice_flags(&self, host: &dyn Host) -> (bool, bool) {
        host.self_id()
            .and_then(|m| self.mute.get(&m).copied())
            .unwrap_or_default()
    }

    fn my_channel(&self, host: &dyn Host) -> Option<u64> {
        let account = host.self_id().unwrap_or(0);
        self.voices.get(&account)?.channel_of(account)
    }

    /// The script's `triggerFollow(userChannelId)`; `None` means "the followed user is in no channel".
    fn trigger(&mut self, host: &mut dyn Host, channel: Option<u64>) {
        let mine = self.my_channel(&*host);
        match (channel, mine) {
            (Some(ch), mine) if mine != Some(ch) => {
                let limit = self.limits.get(&ch).copied().unwrap_or(0);
                let count = self.voice_in(&*host, ch).len() as i64;
                // MOVE_MEMBERS is not known here: a full channel always stops the join.
                if limit != 0 && count >= limit {
                    let text = host.t("follow-full", &[]);
                    host.log(&text);
                    return;
                }
                let mut d = Val::map();
                d.set("guild_id", id_val(host.channel_guild(ch)));
                d.set("channel_id", id_val(Some(ch)));
                let (mute, deaf) = self.voice_flags(&*host);
                d.set("self_mute", Val::Bool(mute));
                d.set("self_deaf", Val::Bool(deaf));
                host.emit_send(VOICE_STATE_UPDATE, d);
                let text = host.t("follow-joined", &[]);
                host.log(&text);
            }
            (Some(_), _) => {
                let text = host.t("follow-same", &[]);
                host.log(&text);
            }
            (None, Some(mine)) => {
                if flag(&*host, "followLeave", false) {
                    let mut d = Val::map();
                    d.set("guild_id", id_val(host.channel_guild(mine)));
                    d.set("channel_id", Val::Null);
                    let (mute, deaf) = self.voice_flags(&*host);
                    d.set("self_mute", Val::Bool(mute));
                    d.set("self_deaf", Val::Bool(deaf));
                    host.emit_send(VOICE_STATE_UPDATE, d);
                    let text = host.t("follow-left", &[]);
                    host.log(&text);
                } else {
                    let text = host.t("follow-left-stay", &[]);
                    host.log(&text);
                }
            }
            (None, None) => {
                let text = host.t("follow-not-in-voice", &[]);
                host.log(&text);
            }
        }
    }

    /// The script's `toggleFollow(userId)`, from the user menu: the user followed now, or
    /// unfollowed when they already were. The answer as a notification, since the entry's label
    /// cannot say which it will do.
    fn toggle(&mut self, host: &mut dyn Host, user: u64) {
        if self.followed(&*host) == Some(user) {
            self.target = Some(String::new());
            let body = host.t("follow_user-menu-unfollowed", &[]);
            host.notify("FollowUser", &body);
            return;
        }
        self.target = Some(user.to_string());
        let body = host.t("follow_user-menu-following", &[]);
        host.notify("FollowUser", &body);
        if flag(&*host, "executeOnFollow", true) {
            self.trigger_now(host);
        }
    }

    /// `triggerFollow()` with its default: the followed user's current channel.
    fn trigger_now(&mut self, host: &mut dyn Host) {
        if let Some(f) = self.followed(&*host) {
            let ch = self
                .voices
                .get(&host.self_id().unwrap_or(0))
                .and_then(|v| v.channel_of(f));
            self.trigger(host, ch);
        }
    }

    /// The script's `VOICE_STATE_UPDATES` handler for one change.
    fn voice_change(&mut self, host: &mut dyn Host, change: VoiceChange) {
        if flag(&*host, "onlyManualTrigger", false) || !self.acts_for(&*host) {
            return;
        }
        let Some(followed) = self.followed(&*host) else {
            return;
        };
        let (user, new, old) = match change {
            VoiceChange::Joined { user, channel } => (user, Some(channel), None),
            VoiceChange::Left { user, channel } => (user, None, Some(channel)),
            VoiceChange::Moved { user, from, to } => (user, Some(to), Some(from)),
        };
        let is_me = host.self_id() == Some(user);
        // Moved: go back to the followed user.
        if flag(&*host, "autoMoveBack", false) && is_me && new.is_some() && old.is_some() {
            self.trigger_now(host);
            return;
        }
        // Someone left a full channel the followed user sits in: try to get in.
        if flag(&*host, "channelFull", true)
            && !is_me
            && new.is_none()
            && let Some(old) = old
            && Some(old) != self.my_channel(&*host)
        {
            let limit = self.limits.get(&old).copied().unwrap_or(0);
            let users = self.voice_in(&*host, old);
            // MOVE_MEMBERS is not known here: it is taken as missing.
            if limit != 0 && users.len() as i64 == limit - 1 && users.contains(&followed) {
                self.trigger(host, Some(old));
                return;
            }
        }
        if user != followed {
            return;
        }
        match (new, old) {
            // moved or joined a channel -> also join
            (Some(ch), _) => self.trigger(host, Some(ch)),
            // left -> disconnect
            (None, Some(_)) => self.trigger(host, None),
            (None, None) => {}
        }
    }
}

pub struct FollowUser {
    manifest: Manifest,
    state: Shared<State>,
}

impl FollowUser {
    pub fn new() -> FollowUser {
        FollowUser {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "FollowUser",
                    env!("CARGO_PKG_VERSION"),
                    "Follow a user from voice channel to voice channel",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("FollowUser".into());
                m.menu = vec![
                    MenuEntry::new(MENU_FOLLOW, "menu-follow-user")
                        .with_icon("UserArrowDiagonalBottomRight")
                        .in_menu(MenuKind::User),
                ];
                m
            },
            state: Shared::default(),
        }
    }

    /// The `/phoecord follow` and `/phoecord unfollow` commands, sharing this plugin's state.
    /// Register both with `Commands::with`.
    pub fn commands(&self) -> Vec<Box<dyn Subcommand>> {
        let on = self.state.clone();
        let follow = FnCmd::new(
            PLUGIN_ID,
            "follow",
            "Follow a user into voice channels (no user: join them now)",
            move |host, args: &Args| {
                let mut st = on.lock();
                match args.get("user").map(str::trim).filter(|s| !s.is_empty()) {
                    None => {
                        st.trigger_now(host);
                        host.t("follow_user-trigger", &[])
                    }
                    Some(raw) => match parse_user(raw) {
                        Some(id) => {
                            st.target = Some(id.to_string());
                            if flag(&*host, "executeOnFollow", true) {
                                st.trigger_now(host);
                            }
                            host.t("follow_user-following", &[("id", &id.to_string())])
                        }
                        None => host.t("follow_user-bad-user", &[("user", raw)]),
                    },
                }
            },
        )
        .option(
            "user",
            "User id or mention; leave empty to join them now",
            false,
        )
        .boxed();
        let off = self.state.clone();
        let unfollow = FnCmd::new(
            PLUGIN_ID,
            "unfollow",
            "Stop following the user",
            move |host, _: &Args| {
                let mut st = off.lock();
                st.target = Some(String::new());
                host.t("follow_user-unfollowed", &[])
            },
        )
        .boxed();
        vec![follow, unfollow]
    }
}

impl Default for FollowUser {
    fn default() -> Self {
        Self::new()
    }
}

fn wanted(name: &str) -> bool {
    is_one_of(name, VoiceStates::EVENTS) || is_one_of(name, CHANNEL_EVENTS)
}

impl Plugin for FollowUser {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => wanted(name),
            EventKind::Send { op } => *op == VOICE_STATE_UPDATE,
            EventKind::Ui { name } => *name == "user_menu_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if wanted(name) => {
                // A gateway frame is `{"op","t","d"}`; accept a bare `d` too.
                let d = payload.get("d").unwrap_or(&*payload);
                let mut st = self.state.lock();
                if st.first.is_none() {
                    st.first = host.self_id();
                }
                let change = st.observe(host.self_id().unwrap_or(0), name, d);
                if let Some(change) = change {
                    st.voice_change(host, change);
                }
            }
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_FOLLOW,
                user_id,
                ..
            }) => self.state.lock().toggle(host, user_id),
            Event::Send {
                op: VOICE_STATE_UPDATE,
                payload,
            } => {
                let mut st = self.state.lock();
                if let Some(d) = payload.get("d").filter(|d| matches!(d, Val::Map(_))) {
                    let flags = (
                        d.get("self_mute").and_then(Val::as_bool) == Some(true),
                        d.get("self_deaf").and_then(Val::as_bool) == Some(true),
                    );
                    if let Some(me) = host.self_id() {
                        st.mute.insert(me, flags);
                        st.bound = Some(me);
                    }
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_plugin_runtime::Chain;

    const ME: u64 = 1;
    const BOB: u64 = 7;

    fn setup() -> (Chain, Rec, Vec<Box<dyn Subcommand>>) {
        let p = FollowUser::new();
        let cmds = p.commands();
        let mut h = Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
        .with("followUserId", Val::Str(BOB.to_string()));
        let chain = Chain::new(vec![Box::new(p)]);
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"10","channels":[{"id":"20","type":2,"user_limit":0},{"id":"21","type":2,"user_limit":2},
               {"id":"22","type":2,"user_limit":0}],
               "voice_states":[{"user_id":"1","channel_id":"22"}]}"#,
        );
        (chain, h, cmds)
    }

    fn feed(chain: &Chain, h: &mut Rec, name: &str, d: &str) {
        let mut f = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        chain.dispatch(h, name, &mut f, &mut Vec::new());
    }

    fn voice(chain: &Chain, h: &mut Rec, user: u64, ch: Option<u64>) {
        let c = ch.map_or("null".to_string(), |c| format!("\"{c}\""));
        feed(
            chain,
            h,
            "VOICE_STATE_UPDATE",
            &format!(r#"{{"guild_id":"10","user_id":"{user}","channel_id":{c}}}"#),
        );
    }

    fn joined(h: &Rec, ch: &str) -> bool {
        h.sent
            .iter()
            .any(|(op, d)| *op == 4 && d.str_at(&["channel_id"]) == Some(ch))
    }

    #[test]
    fn follows_the_user_into_a_new_channel_with_the_script_fields() {
        let (chain, mut h, _) = setup();
        chain.send(
            &mut h,
            4,
            &mut j(r#"{"op":4,"d":{"channel_id":"22","self_mute":true,"self_deaf":false}}"#),
        );
        voice(&chain, &mut h, BOB, Some(20));
        assert_eq!(h.sent.len(), 1);
        let (op, d) = &h.sent[0];
        assert_eq!(*op, 4);
        assert_eq!(d.str_at(&["channel_id"]), Some("20"));
        assert_eq!(d.at(&["self_mute"]), Some(&Val::Bool(true)));
        assert_eq!(d.at(&["self_deaf"]), Some(&Val::Bool(false)));
        // Same channel as me: nothing more to do.
        h.sent.clear();
        voice(&chain, &mut h, ME, Some(20));
        voice(&chain, &mut h, BOB, Some(20));
        assert!(h.sent.is_empty());
    }

    #[test]
    fn leaving_disconnects_only_with_follow_leave() {
        let (chain, mut h, _) = setup();
        voice(&chain, &mut h, BOB, Some(22));
        h.sent.clear();
        voice(&chain, &mut h, BOB, None);
        assert!(h.sent.is_empty());
        let mut on = Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
        .with("followUserId", Val::Str(BOB.to_string()))
        .with("followLeave", Val::Bool(true));
        voice(&chain, &mut on, BOB, Some(22));
        voice(&chain, &mut on, BOB, None);
        assert_eq!(on.sent.len(), 1);
        assert_eq!(on.sent[0].1.at(&["channel_id"]), Some(&Val::Null));
    }

    #[test]
    fn only_manual_trigger_and_other_users_are_ignored() {
        let (chain, mut h, _) = setup();
        voice(&chain, &mut h, 99, Some(20));
        assert!(h.sent.is_empty());
        let mut manual = Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
        .with("followUserId", Val::Str(BOB.to_string()))
        .with("onlyManualTrigger", Val::Bool(true));
        voice(&chain, &mut manual, BOB, Some(20));
        assert!(manual.sent.is_empty());
    }

    #[test]
    fn a_full_channel_stops_the_join_and_retries_when_a_slot_frees() {
        let (chain, mut h, _) = setup();
        voice(&chain, &mut h, 50, Some(21));
        voice(&chain, &mut h, BOB, Some(21));
        assert!(h.sent.is_empty(), "limit 2 reached: not joined");
        // 50 leaves: 1 of 2 in the channel, the followed user inside -> join.
        voice(&chain, &mut h, 50, None);
        assert!(joined(&h, "21"));
    }

    #[test]
    fn auto_move_back_follows_again_after_being_moved() {
        let (chain, mut h, _) = setup();
        voice(&chain, &mut h, BOB, Some(20));
        voice(&chain, &mut h, ME, Some(20));
        h.sent.clear();
        let mut cfg = Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
        .with("followUserId", Val::Str(BOB.to_string()))
        .with("autoMoveBack", Val::Bool(true));
        voice(&chain, &mut cfg, ME, Some(22));
        assert!(joined(&cfg, "20"));
    }

    #[test]
    fn commands_pick_clear_and_trigger_the_target() {
        let (chain, mut h, cmds) = setup();
        let args = |u: Option<&str>| Args {
            options: u
                .map(|u| vec![("user".into(), u.into())])
                .unwrap_or_default(),
        };
        assert!(cmds[0].run(&mut h, &args(Some("nope"))).contains("nope"));
        let mut h2 = Rec {
            self_id: Some(ME),
            ..Rec::default()
        };
        voice(&chain, &mut h2, 8, Some(20));
        cmds[0].run(&mut h2, &args(Some("<@!8>")));
        assert!(joined(&h2, "20"), "the command queues its op 4 itself");
        assert_eq!(h2.sent.len(), 1);
        // Cleared: the target no longer counts, even though the setting names one.
        cmds[1].run(&mut h, &args(None));
        voice(&chain, &mut h, BOB, Some(20));
        assert!(h.sent.is_empty());
        // Manual trigger with no user, nothing followed: nothing happens.
        cmds[0].run(&mut h, &args(None));
        assert!(h.sent.is_empty());
        // Manual trigger with a target in voice joins at once, even with executeOnFollow off.
        let mut off = Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
        .with("executeOnFollow", Val::Bool(false));
        voice(&chain, &mut off, 8, Some(20));
        cmds[0].run(&mut off, &args(Some("8")));
        assert!(
            off.sent.is_empty(),
            "executeOnFollow off: following does not join"
        );
        cmds[0].run(&mut off, &args(None));
        assert!(joined(&off, "20"));
    }

    fn menu(chain: &Chain, h: &mut Rec, user_id: u64) {
        chain.ui_to(
            h,
            PLUGIN_ID,
            UiEvent::UserMenuAction {
                entry: MENU_FOLLOW,
                user_id,
                guild_id: Some(10),
                channel_id: None,
            },
        );
    }

    #[test]
    fn the_entry_is_in_the_user_menu() {
        let p = FollowUser::new();
        let menu: Vec<(&str, MenuKind)> = p
            .manifest()
            .menu
            .iter()
            .map(|e| (e.id.as_str(), e.menu))
            .collect();
        assert_eq!(menu, [(MENU_FOLLOW, MenuKind::User)]);
        assert_eq!(
            Rec::default().t("menu-follow-user", &[]),
            "Follow / Unfollow User"
        );
    }

    #[test]
    fn the_menu_follows_a_user_and_joins_them_at_once() {
        let (chain, mut h, _) = setup();
        voice(&chain, &mut h, 8, Some(20));
        h.sent.clear();
        menu(&chain, &mut h, 8);
        assert!(joined(&h, "20"), "executeOnFollow is on by default");
        assert_eq!(
            h.notes.last().map(|(t, b)| (t.as_str(), b.as_str())),
            Some(("FollowUser", "Following this user into voice channels."))
        );
        // Now 8 is followed, not the setting's BOB.
        h.sent.clear();
        voice(&chain, &mut h, BOB, Some(20));
        assert!(h.sent.is_empty());
        voice(&chain, &mut h, 8, Some(21));
        assert!(joined(&h, "21"));
    }

    #[test]
    fn the_menu_on_the_followed_user_unfollows() {
        let (chain, mut h, _) = setup();
        // BOB is followed through the setting: the entry on BOB unfollows.
        menu(&chain, &mut h, BOB);
        assert_eq!(
            h.notes.last().map(|(_, b)| b.as_str()),
            Some("No longer following this user.")
        );
        voice(&chain, &mut h, BOB, Some(20));
        assert!(h.sent.is_empty());
        // A second click follows again.
        menu(&chain, &mut h, BOB);
        assert!(joined(&h, "20"));
    }

    #[test]
    fn following_from_the_menu_waits_with_execute_on_follow_off() {
        let (chain, _, _) = setup();
        let mut h = Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
        .with("executeOnFollow", Val::Bool(false));
        voice(&chain, &mut h, 8, Some(20));
        menu(&chain, &mut h, 8);
        assert!(h.sent.is_empty());
        voice(&chain, &mut h, 8, Some(21));
        assert!(joined(&h, "21"), "followed: the next move is joined");
    }

    #[test]
    fn the_menu_speaks_russian() {
        let (chain, mut h, _) = setup();
        h.lang = "ru";
        menu(&chain, &mut h, 8);
        assert_eq!(
            h.notes.last().map(|(_, b)| b.as_str()),
            Some("Теперь вы следуете за этим пользователем по голосовым каналам.")
        );
    }

    const ALT: u64 = 2;

    /// Two accounts' gateway sessions on one chain: each gets its own host (own `self_id`).
    fn two_accounts(follow_account: Option<u64>) -> (Chain, Rec, Rec) {
        let mk = |me: u64, other: u64| {
            let mut h = Rec {
                self_id: Some(me),
                other_accounts: vec![other],
                ..Rec::default()
            }
            .with("followUserId", Val::Str(BOB.to_string()));
            if let Some(id) = follow_account {
                h = h.with("followAccountId", Val::Str(id.to_string()));
            }
            h
        };
        let (mut a, mut b) = (mk(ME, ALT), mk(ALT, ME));
        let chain = Chain::new(vec![Box::new(FollowUser::new())]);
        let guild =
            r#"{"id":"10","channels":[{"id":"20","type":2,"user_limit":0}],"voice_states":[]}"#;
        feed(&chain, &mut a, "GUILD_CREATE", guild);
        feed(&chain, &mut b, "GUILD_CREATE", guild);
        (chain, a, b)
    }

    /// The followed user joins channel 20: every account's session sees the same dispatch.
    fn bob_joins(chain: &Chain, a: &mut Rec, b: &mut Rec) {
        voice(chain, a, BOB, Some(20));
        voice(chain, b, BOB, Some(20));
    }

    #[test]
    fn only_one_account_follows_the_first_seen_by_default() {
        let (chain, mut a, mut b) = two_accounts(None);
        bob_joins(&chain, &mut a, &mut b);
        assert!(joined(&a, "20"));
        assert!(b.sent.is_empty(), "the alt must not be moved");
    }

    #[test]
    fn the_account_that_used_voice_itself_is_the_follower() {
        let (chain, mut a, mut b) = two_accounts(None);
        chain.send(
            &mut b,
            4,
            &mut j(r#"{"op":4,"d":{"channel_id":"22","self_mute":true,"self_deaf":true}}"#),
        );
        bob_joins(&chain, &mut a, &mut b);
        assert!(a.sent.is_empty());
        assert_eq!(b.sent.len(), 1);
        let d = &b.sent[0].1;
        assert_eq!(d.str_at(&["channel_id"]), Some("20"));
        assert_eq!(d.at(&["self_mute"]), Some(&Val::Bool(true)));
    }

    #[test]
    fn follow_account_id_names_the_follower() {
        let (chain, mut a, mut b) = two_accounts(Some(ALT));
        // The first account's own voice use does not take the role from the named one.
        chain.send(&mut a, 4, &mut j(r#"{"op":4,"d":{"channel_id":"22"}}"#));
        bob_joins(&chain, &mut a, &mut b);
        assert!(a.sent.is_empty());
        assert!(joined(&b, "20"));
    }

    #[test]
    fn a_single_account_follows_without_any_binding() {
        let (chain, mut h, _) = setup();
        voice(&chain, &mut h, BOB, Some(20));
        assert!(joined(&h, "20"));
    }

    #[test]
    fn malformed_payloads_do_not_panic() {
        let (chain, mut h, _) = setup();
        for d in [r#"null"#, r#"{}"#, r#"{"user_id":5}"#, r#"[]"#] {
            feed(&chain, &mut h, "VOICE_STATE_UPDATE", d);
            feed(&chain, &mut h, "CHANNEL_UPDATE", d);
        }
        chain.send(&mut h, 4, &mut j(r#"{"op":4,"d":7}"#));
        assert!(h.sent.is_empty());
    }
}
