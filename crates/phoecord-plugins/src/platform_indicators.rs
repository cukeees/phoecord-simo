//! PlatformIndicators: which devices a user is online on (Vencord: PlatformIndicators).
//!
//! Ported from Vencord `src/plugins/platformIndicators/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; authors kemo, TheSun, Nuckyz, Ven). Vencord draws a desktop,
//! mobile or web icon next to a name from the presence's `client_status`. Here the same field is
//! collected from `READY` and `READY_SUPPLEMENTAL` (`presences`, `merged_presences`),
//! `GUILD_CREATE`, `GUILD_MEMBERS_CHUNK` (`presences`), `PRESENCES_REPLACE`,
//! `GUILD_MEMBER_LIST_UPDATE` (each member's `presence`) and `PRESENCE_UPDATE`; your own
//! platforms come from your sessions (`READY`'s `sessions`, `SESSIONS_REPLACE`), as in Vencord.
//! Traffic is never changed.
//!
//! # For a UI (task 2.4.9)
//!
//! [`Presences`] is what a member list, a name or a profile asks: [`Presences::indicators`] gives
//! a user's icons in a fixed order, none for a bot or an offline user. The built-in plugin fills
//! [`shared_presences`], and only while it is on; a new session (`READY`) starts it over. At
//! most 10 000 users are kept; the oldest are forgotten first.
//!
//! Switching it on: `[plugins.platform_indicators] enabled = true`, or
//! `/phoecord toggle platform_indicators`. Then `/phoecord platforms [user]` lists who is online
//! on which platform (`user` is a mention, an id or part of a name; without it, the first 25).
//!
//! Not ported: drawing the icons in the member list, user popout, profile and message headers,
//! and so Vencord's `list`, `badges`, `messages` and `colorMobileIndicator` settings.

use crate::commands::{Args, FnCmd, Subcommand};
use crate::state::{Bounded, Users, dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const PLUGIN_ID: &str = "platform_indicators";
/// The dispatches the presence model reads (RadialStatus feeds it too, P.85).
pub const EVENTS: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "GUILD_CREATE",
    "GUILD_MEMBERS_CHUNK",
    "GUILD_MEMBER_LIST_UPDATE",
    "PRESENCE_UPDATE",
    "PRESENCES_REPLACE",
    "SESSIONS_REPLACE",
];
const CAP: usize = 10_000;
const LIST_LIMIT: usize = 25;

/// A kind of client, as `client_status` names it. The order is the order icons are shown in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Desktop,
    Mobile,
    Web,
    /// A console or a game.
    Embedded,
    Vr,
}

impl Platform {
    pub const ALL: [Platform; 5] = [
        Platform::Desktop,
        Platform::Mobile,
        Platform::Web,
        Platform::Embedded,
        Platform::Vr,
    ];

    /// Discord's name in `client_status`.
    pub fn id(self) -> &'static str {
        match self {
            Platform::Desktop => "desktop",
            Platform::Mobile => "mobile",
            Platform::Web => "web",
            Platform::Embedded => "embedded",
            Platform::Vr => "vr",
        }
    }
}

/// A status a platform can show. The order is Vencord's choice between two sessions of one
/// platform: the first wins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Online,
    Idle,
    DoNotDisturb,
}

impl Status {
    /// Discord's name; `None` for offline, invisible and anything new.
    pub fn from_id(id: &str) -> Option<Status> {
        match id {
            "online" => Some(Status::Online),
            "idle" => Some(Status::Idle),
            "dnd" => Some(Status::DoNotDisturb),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Status::Online => "online",
            Status::Idle => "idle",
            Status::DoNotDisturb => "dnd",
        }
    }
}

/// One icon next to a user's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Indicator {
    pub platform: Platform,
    pub status: Status,
}

/// The status per [`Platform::ALL`] entry; `None` when not on that platform.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Platforms([Option<Status>; 5]);

impl Platforms {
    fn from_presence(p: &Val) -> Platforms {
        let mut out = Platforms::default();
        for (slot, platform) in out.0.iter_mut().zip(Platform::ALL) {
            *slot = p
                .str_at(&["client_status", platform.id()])
                .and_then(Status::from_id);
        }
        out
    }
    fn from_sessions(sessions: &Val) -> Platforms {
        let mut out = Platforms::default();
        for session in sessions.as_list() {
            let client = session.str_at(&["client_info", "client"]);
            let status = session.str_at(&["status"]).and_then(Status::from_id);
            let slot = Platform::ALL.iter().position(|p| client == Some(p.id()));
            if let (Some(slot), Some(status)) = (slot, status) {
                out.0[slot] = Some(out.0[slot].map_or(status, |known| known.min(status)));
            }
        }
        out
    }
    fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }
    fn indicators(&self) -> Vec<Indicator> {
        Platform::ALL
            .into_iter()
            .zip(self.0)
            .filter_map(|(platform, status)| {
                Some(Indicator {
                    platform,
                    status: status?,
                })
            })
            .collect()
    }
    fn describe(&self) -> String {
        let parts: Vec<String> = self
            .indicators()
            .iter()
            .map(|i| format!("{} ({})", i.platform.id(), i.status.id()))
            .collect();
        if parts.is_empty() {
            "offline".into()
        } else {
            parts.join(", ")
        }
    }
}

struct State {
    /// With the account whose connection told it: only that one's next session replaces it.
    online: Bounded<u64, (Platforms, Option<u64>)>,
    /// Each user's status as the client shows it (the presence's own `status`), bots included:
    /// RadialStatus's ring (P.85). A bot's presence often has no `client_status` at all.
    shown: Bounded<u64, (Status, Option<u64>)>,
    bots: Bounded<u64, ()>,
    /// The account the last event came for.
    me: Option<u64>,
    /// What the sessions of each of your accounts say; kept apart, and never forgotten.
    mine: HashMap<u64, Platforms>,
    users: Users,
}

impl Default for State {
    fn default() -> Self {
        State {
            online: Bounded::new(CAP),
            shown: Bounded::new(CAP),
            bots: Bounded::new(CAP),
            me: None,
            mine: HashMap::new(),
            users: Users::default(),
        }
    }
}

/// Drops what `account`'s connection told, and what came before any account was known.
fn forget<V>(told: &mut Bounded<u64, (V, Option<u64>)>, account: Option<u64>) {
    let old: HashSet<u64> = told
        .iter()
        .filter(|(_, (_, by))| by.is_none() || *by == account)
        .map(|(user, _)| *user)
        .collect();
    told.retain(|user| !old.contains(user));
}

impl State {
    fn set(&mut self, user: u64, p: Platforms) {
        if p.is_empty() {
            self.online.remove(&user);
        } else {
            self.online.insert(user, (p, self.me));
        }
    }

    fn learn(&mut self, user: &Val) {
        self.users.learn(user);
        if user.get("bot").and_then(Val::as_bool) == Some(true)
            && let Some(id) = user.id_at(&["id"])
        {
            self.bots.insert(id, ());
        }
    }

    fn presence(&mut self, p: &Val) {
        if let Some(u) = p.get("user") {
            self.learn(u);
        }
        if let Some(id) = p.id_at(&["user", "id"]).or_else(|| p.id_at(&["user_id"])) {
            let platforms = Platforms::from_presence(p);
            // The presence's own status, else the most present platform's.
            match p
                .str_at(&["status"])
                .map(Status::from_id)
                .unwrap_or_else(|| platforms.indicators().iter().map(|i| i.status).min())
            {
                Some(status) => {
                    self.shown.insert(id, (status, self.me));
                }
                None => {
                    self.shown.remove(&id);
                }
            }
            self.set(id, platforms);
        }
    }

    fn presences(&mut self, list: Option<&Val>) {
        for p in list.map(Val::as_list).unwrap_or(&[]) {
            self.presence(p);
        }
    }

    /// An item of `GUILD_MEMBER_LIST_UPDATE`: a member with its presence, or a group header.
    fn list_item(&mut self, item: &Val) {
        let Some(member) = item.get("member") else {
            return;
        };
        if let Some(u) = member.get("user") {
            self.learn(u);
        }
        if let Some(p) = member.get("presence") {
            self.presence(p);
        }
    }

    fn observe(&mut self, name: &str, d: &Val, me: Option<u64>) {
        self.users.observe(name, d);
        self.me = me.or(self.me);
        match name {
            "PRESENCE_UPDATE" => self.presence(d),
            "PRESENCES_REPLACE" => self.presences(Some(d)),
            "SESSIONS_REPLACE" => {
                if let Some(me) = self.me {
                    self.mine.insert(me, Platforms::from_sessions(d));
                }
            }
            "GUILD_CREATE" | "GUILD_MEMBERS_CHUNK" => {
                for m in d.get("members").map(Val::as_list).unwrap_or(&[]) {
                    if let Some(u) = m.get("user") {
                        self.learn(u);
                    }
                }
                self.presences(d.get("presences"));
            }
            "GUILD_MEMBER_LIST_UPDATE" => {
                for op in d.get("ops").map(Val::as_list).unwrap_or(&[]) {
                    for item in op.get("items").map(Val::as_list).unwrap_or(&[]) {
                        self.list_item(item);
                    }
                    if let Some(item) = op.get("item") {
                        self.list_item(item);
                    }
                }
            }
            "READY" | "READY_SUPPLEMENTAL" => {
                if name == "READY" {
                    // A new session: what the account's old one said no longer holds. Another
                    // account's stays.
                    self.me = d.id_at(&["user", "id"]).or(self.me);
                    let me = self.me;
                    forget(&mut self.online, me);
                    forget(&mut self.shown, me);
                    if let Some(me) = me {
                        self.mine.remove(&me);
                        if let Some(sessions) = d.get("sessions") {
                            self.mine.insert(me, Platforms::from_sessions(sessions));
                        }
                    }
                    for u in d.get("users").map(Val::as_list).unwrap_or(&[]) {
                        self.learn(u);
                    }
                }
                self.presences(d.get("presences"));
                if let Some(m) = d.get("merged_presences") {
                    self.presences(m.get("friends"));
                    for g in m.get("guilds").map(Val::as_list).unwrap_or(&[]) {
                        self.presences(Some(g));
                    }
                }
            }
            _ => {}
        }
    }

    /// The status the client shows for `user` (bots too): your own from your sessions, else the
    /// last presence's.
    fn shown_of(&self, user: u64) -> Option<Status> {
        match self.mine.get(&user) {
            Some(mine) => mine.indicators().iter().map(|i| i.status).min(),
            None => self.shown.get(&user).map(|&(status, _)| status),
        }
    }

    fn platforms_of(&self, user: u64) -> Platforms {
        if self.bots.get(&user).is_some() {
            return Platforms::default();
        }
        match self.mine.get(&user) {
            Some(mine) => *mine,
            None => self.online.get(&user).map(|&(p, _)| p).unwrap_or_default(),
        }
    }

    /// Everyone with an icon, sorted by id.
    fn listed(&self) -> Vec<u64> {
        let mine = self.mine.keys();
        let mut ids: Vec<u64> = self.online.keys().chain(mine).copied().collect();
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|&id| !self.platforms_of(id).is_empty());
        ids
    }

    /// Ids matching a mention, an id or part of a name.
    fn find(&self, query: &str) -> Vec<u64> {
        let q = query.trim().trim_start_matches("<@").trim_end_matches('>');
        let q = q.trim_start_matches('!');
        if let Ok(id) = q.parse::<u64>() {
            return vec![id];
        }
        let q = q.to_lowercase();
        let mut found = self.listed();
        found.retain(|id| {
            self.users
                .name(*id)
                .is_some_and(|n| n.to_lowercase().contains(&q))
        });
        found
    }
}

/// Who is online on which platform: the model a UI reads.
#[derive(Default)]
pub struct Presences(Mutex<State>);

impl Presences {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The icons to draw next to `user`'s name.
    pub fn indicators(&self, user: u64) -> Vec<Indicator> {
        self.lock().platforms_of(user).indicators()
    }

    /// `user`'s status as the client shows it: the presence's own `status` (do not disturb on
    /// the desktop stays do not disturb with the phone online), bots included; your own from
    /// your sessions, the most present first; `None` while offline, invisible or unseen
    /// (RadialStatus, P.85).
    pub fn status(&self, user: u64) -> Option<Status> {
        self.lock().shown_of(user)
    }

    /// Reads one dispatch's data `d`, as the built-in plugin does (RadialStatus feeds the model
    /// while PlatformIndicators is off, P.85).
    pub fn observe(&self, name: &str, d: &Val, me: Option<u64>) {
        self.lock().observe(name, d, me);
    }
}

/// The model the built-in plugin fills, which a UI hook in the same process reads.
pub fn shared_presences() -> Arc<Presences> {
    static SHARED: OnceLock<Arc<Presences>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct PlatformIndicators {
    manifest: Manifest,
    state: Arc<Presences>,
}

impl PlatformIndicators {
    pub fn new() -> PlatformIndicators {
        PlatformIndicators::with_model(Arc::default())
    }

    /// The plugin, keeping what it learns in `model`.
    pub fn with_model(model: Arc<Presences>) -> PlatformIndicators {
        PlatformIndicators {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "PlatformIndicators",
                    env!("CARGO_PKG_VERSION"),
                    "Desktop, mobile and web indicators (collects client status)",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("PlatformIndicators".into());
                m
            },
            state: model,
        }
    }

    /// The `/phoecord platforms` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "platforms",
            "Show which platforms users are online on",
            move |_host: &mut dyn Host, args: &Args| {
                let st = state.lock();
                let line = |id: u64| {
                    let platforms = st.platforms_of(id).describe();
                    format!("{}: {platforms}", st.users.display(id))
                };
                match args.get("user").map(str::trim).filter(|s| !s.is_empty()) {
                    Some(q) => {
                        let ids = st.find(q);
                        if ids.is_empty() {
                            return format!("No online user matches `{q}`.");
                        }
                        ids.iter()
                            .take(LIST_LIMIT)
                            .map(|&id| line(id))
                            .collect::<Vec<_>>()
                            .join("\n")
                    }
                    None => {
                        let ids = st.listed();
                        if ids.is_empty() {
                            return "No presence seen yet.".into();
                        }
                        let mut out = format!("{} users online:", ids.len());
                        for &id in ids.iter().take(LIST_LIMIT) {
                            out.push('\n');
                            out.push_str(&line(id));
                        }
                        if ids.len() > LIST_LIMIT {
                            out.push_str(&format!("\n... and {} more", ids.len() - LIST_LIMIT));
                        }
                        out
                    }
                }
            },
        )
        .option("user", "Mention, id or part of a name", false)
        .boxed()
    }
}

impl Default for PlatformIndicators {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for PlatformIndicators {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if is_one_of(name, EVENTS))
    }

    /// Without this the gateway is not decoded for these dispatches when no other plugin asks.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Dispatch { name, payload, .. } = event
            && is_one_of(name, EVENTS)
        {
            let me = host.self_id();
            self.state.lock().observe(name, dispatch_data(payload), me);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};
    use phoecord_plugin_runtime::{Chain, Outcome};
    use std::sync::Arc;

    fn args(user: Option<&str>) -> Args {
        Args {
            options: user
                .map(|s| vec![("user".to_string(), s.to_string())])
                .unwrap_or_default(),
        }
    }

    fn feed(chain: &Chain, h: &mut Cfg, name: &str, json: &str) -> Outcome {
        let mut d = j(json);
        chain.dispatch(h, name, &mut d, &mut Vec::new())
    }

    #[test]
    fn collects_presence_and_never_changes_traffic() {
        let plugin = PlatformIndicators::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        let out = feed(
            &chain,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"5","username":"ann"},"status":"online",
               "client_status":{"desktop":"online","mobile":"idle"}}"#,
        );
        assert_eq!(out, Outcome::Untouched);
        let all = cmd.run(&mut h, &args(None));
        assert!(
            all.contains("ann: desktop (online), mobile (idle)"),
            "{all}"
        );
        assert!(cmd.run(&mut h, &args(Some("<@5>"))).contains("ann:"));
        assert!(cmd.run(&mut h, &args(Some("AN"))).contains("ann:"));
        // Going offline sends an empty client_status.
        feed(
            &chain,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"5"},"status":"offline","client_status":{}}"#,
        );
        assert!(cmd.run(&mut h, &args(None)).contains("No presence"));
    }

    #[test]
    fn collects_presence_from_a_real_gateway_frame() {
        let plugin = PlatformIndicators::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        let out = feed(
            &chain,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"op":0,"t":"PRESENCE_UPDATE","s":1,"d":{"user":{"id":"5","username":"ann"},
               "status":"online","client_status":{"desktop":"online","mobile":"idle"}}}"#,
        );
        assert_eq!(out, Outcome::Untouched);
        assert!(
            cmd.run(&mut h, &args(None))
                .contains("ann: desktop (online), mobile (idle)")
        );
    }

    #[test]
    fn reads_ready_and_guild_create_presences() {
        let plugin = PlatformIndicators::new();
        let cmd = plugin.command();
        let chain = Chain::new(vec![Box::new(plugin)]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "READY",
            r#"{"users":[{"id":"1","username":"bob"}],
               "merged_presences":{"friends":[{"user_id":"1","client_status":{"web":"dnd"}}],
               "guilds":[[{"user_id":"2","client_status":{"mobile":"online"}}]]}}"#,
        );
        feed(
            &chain,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"9","presences":[{"user":{"id":"3","username":"cy"},"client_status":{"desktop":"idle"}}]}"#,
        );
        let all = cmd.run(&mut h, &args(None));
        assert!(all.starts_with("3 users online"), "{all}");
        assert!(all.contains("bob: web (dnd)"));
        assert!(all.contains("<@2>: mobile (online)"));
        assert!(all.contains("cy: desktop (idle)"));
    }

    /// The second account signs in (or reconnects): the people the first one sees keep their
    /// icons, and each account shows its own platforms.
    #[test]
    fn a_second_account_signing_in_forgets_nobody() {
        let model = Presences::default();
        let ready = |me: u64, client: &str| {
            let d = format!(
                r#"{{"user":{{"id":"{me}"}},"sessions":[{{"status":"online","client_info":{{"client":"{client}"}}}}]}}"#
            );
            model.observe("READY", &j(&d), Some(me));
        };
        let friend = |id: u64, me: u64| {
            let d = format!(
                r#"{{"user":{{"id":"{id}"}},"status":"dnd","client_status":{{"web":"dnd"}}}}"#
            );
            model.observe("PRESENCE_UPDATE", &j(&d), Some(me));
        };
        ready(1, "desktop");
        friend(10, 1);
        ready(2, "mobile");
        friend(20, 2);
        assert_eq!(model.indicators(10).len(), 1);
        assert_eq!(model.status(10), Some(Status::DoNotDisturb));
        assert_eq!(model.indicators(1)[0].platform, Platform::Desktop);
        assert_eq!(model.indicators(2)[0].platform, Platform::Mobile);
        // Its own next session replaces what it said.
        ready(2, "mobile");
        assert_eq!((model.status(20), model.indicators(20).len()), (None, 0));
        assert_eq!(model.indicators(10).len(), 1);
    }

    #[test]
    fn malformed_payloads_do_not_panic() {
        let chain = Chain::new(vec![Box::new(PlatformIndicators::new())]);
        let mut h = Cfg::default();
        for (n, d) in [
            ("PRESENCE_UPDATE", "{}"),
            (
                "PRESENCE_UPDATE",
                r#"{"user":{"id":"x"},"client_status":5}"#,
            ),
            ("GUILD_CREATE", r#"{"presences":"no"}"#),
            ("READY", "null"),
        ] {
            assert_eq!(feed(&chain, &mut h, n, d), Outcome::Untouched);
        }
    }

    #[test]
    fn command_refuses_while_the_plugin_is_off() {
        let cmd = PlatformIndicators::new().command();
        let mut h = Cfg::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(cmd.run(&mut h, &args(None)).contains("is off"));
    }

    #[test]
    fn store_is_bounded() {
        let mut st = State::default();
        for id in 1..=(CAP as u64 + 10) {
            st.set(
                id,
                Platforms::from_presence(&j(r#"{"client_status":{"web":"online"}}"#)),
            );
        }
        assert_eq!(st.online.len(), CAP);
        assert!(st.online.get(&1).is_none());
    }

    fn icons(model: &Presences, user: u64) -> Vec<(Platform, Status)> {
        model
            .indicators(user)
            .into_iter()
            .map(|i| (i.platform, i.status))
            .collect()
    }

    #[test]
    fn the_model_lists_a_users_platforms_for_a_ui() {
        let model = Arc::new(Presences::default());
        let chain = Chain::new(vec![Box::new(PlatformIndicators::with_model(
            model.clone(),
        ))]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"5"},"client_status":{"vr":"online","mobile":"idle",
               "embedded":"dnd","new_thing":"online","web":"mystery"}}"#,
        );
        // A fixed order; a platform or status Discord adds later is left out.
        assert_eq!(
            icons(&model, 5),
            [
                (Platform::Mobile, Status::Idle),
                (Platform::Embedded, Status::DoNotDisturb),
                (Platform::Vr, Status::Online),
            ]
        );
        assert_eq!(icons(&model, 6), []);
    }

    #[test]
    fn bots_get_no_indicators() {
        let model = Arc::new(Presences::default());
        let chain = Chain::new(vec![Box::new(PlatformIndicators::with_model(
            model.clone(),
        ))]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "READY",
            r#"{"users":[{"id":"7","bot":true,"username":"b"}],
               "merged_presences":{"friends":[{"user_id":"7","client_status":{"web":"online"}}]}}"#,
        );
        feed(
            &chain,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"8","bot":true},"client_status":{"web":"online"}}"#,
        );
        assert_eq!(icons(&model, 7), []);
        assert_eq!(icons(&model, 8), []);
    }

    #[test]
    fn reads_the_member_list_member_chunks_and_the_supplemental_ready() {
        let model = Arc::new(Presences::default());
        let chain = Chain::new(vec![Box::new(PlatformIndicators::with_model(
            model.clone(),
        ))]);
        let mut h = Cfg::default();
        feed(
            &chain,
            &mut h,
            "READY_SUPPLEMENTAL",
            r#"{"merged_presences":{"friends":[{"user_id":"1","client_status":{"web":"online"}}],
               "guilds":[[{"user_id":"2","client_status":{"desktop":"online"}}]]}}"#,
        );
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBERS_CHUNK",
            r#"{"guild_id":"9","presences":[{"user":{"id":"3"},"client_status":{"mobile":"online"}}]}"#,
        );
        feed(
            &chain,
            &mut h,
            "GUILD_MEMBER_LIST_UPDATE",
            r#"{"guild_id":"9","ops":[
               {"op":"SYNC","items":[{"group":{"id":"online"}},
                 {"member":{"user":{"id":"4"},"presence":{"user":{"id":"4"},"client_status":{"web":"idle"}}}}]},
               {"op":"UPDATE","index":1,"item":{"member":{"user":{"id":"6","bot":true},
                 "presence":{"user":{"id":"6"},"client_status":{"web":"idle"}}}}},
               {"op":"INSERT","index":2,"item":{"member":{"user":{"id":"7"},
                 "presence":{"user":{"id":"7"},"client_status":{"desktop":"dnd"}}}}}]}"#,
        );
        for user in [1, 2, 3, 4, 7] {
            assert_eq!(icons(&model, user).len(), 1, "user {user}");
        }
        assert_eq!(icons(&model, 6), [], "a bot from the member list");
        // A new session: what was seen before it is gone.
        feed(&chain, &mut h, "READY", r#"{"presences":[]}"#);
        assert_eq!(icons(&model, 1), []);
    }

    #[test]
    fn your_own_platforms_come_from_your_sessions() {
        let model = Arc::new(Presences::default());
        let chain = Chain::new(vec![Box::new(PlatformIndicators::with_model(
            model.clone(),
        ))]);
        let mut h = Cfg {
            me: Some(1),
            ..Cfg::default()
        };
        feed(
            &chain,
            &mut h,
            "READY",
            r#"{"user":{"id":"1"},"sessions":[{"status":"idle","client_info":{"client":"web"}}]}"#,
        );
        assert_eq!(icons(&model, 1), [(Platform::Web, Status::Idle)]);
        // As Vencord: on one platform with several sessions, online wins over idle and dnd.
        feed(
            &chain,
            &mut h,
            "SESSIONS_REPLACE",
            r#"[{"status":"online","client_info":{"client":"desktop"}},
                {"status":"idle","client_info":{"client":"desktop"}},
                {"status":"dnd","client_info":{"client":"mobile"}},
                {"status":"idle","client_info":{"client":"mobile"}},
                {"status":"online","client_info":{"client":"unknown"}}]"#,
        );
        assert_eq!(
            icons(&model, 1),
            [
                (Platform::Desktop, Status::Online),
                (Platform::Mobile, Status::Idle),
            ]
        );
        // A presence about you (from a shared server) does not replace what your sessions say.
        feed(
            &chain,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"1"},"client_status":{"web":"online"}}"#,
        );
        assert_eq!(icons(&model, 1).len(), 2);
    }
}
