//! BetterActivities: icons of each member's activities in the member list, and every activity
//! on a profile (Vencord userplugin: BetterActivities).
//!
//! Adapted from Equicord `src/equicordplugins/betterActivities` (GPL-3.0-or-later, Copyright (c)
//! 2024-2025 Vendicated and contributors; authors D3SOX, Arjix, AutumnVN, thororen). Vencord
//! draws an icon per activity after the member list's activity line: an activity counts when it
//! has an `application_id`, a `platform` or a `spotify:` id; its picture is the `large_image`
//! asset, else the `small_image` (`mp:` → `media.discordapp.net`, `spotify:` → `i.scdn.co`,
//! anything else → the application's `app-assets`); with no assets, the application's own icon.
//! A Twitch stream gets the Twitch icon, first when `specialFirst` is on. Icons are de-duplicated
//! by picture; with none but some activity other than a custom status, one default icon. The
//! profile popout shows every activity but the custom status.
//!
//! Here the presences are collected as PlatformIndicators does (`READY`, `READY_SUPPLEMENTAL`,
//! `GUILD_CREATE`, `GUILD_MEMBERS_CHUNK`, `GUILD_MEMBER_LIST_UPDATE`, `PRESENCE_UPDATE`,
//! `PRESENCES_REPLACE`; your own from `SESSIONS_REPLACE`) into [`Activities`], which the loader's
//! member list and profile read ([`shared_activities`]). An application's icon needs
//! `GET /applications/{id}/rpc`: it is asked on a timer, two at a time, where the host has the
//! network (an in-process launch); elsewhere (the loader's observer behind the proxy) such an
//! activity gets the default icon. Traffic is never changed.
//!
//! Settings (`[plugins.better_activities]`): `memberList` (true), `iconSize` (15, 10 to 20),
//! `specialFirst` (true), `renderGifs` (true). Vencord's profile list (`userPopout`,
//! `allActivitiesStyle`) is removed: Phoenix's own profile card already shows the activity, so
//! the list only repeated it (owner, 2026-12-11). Not ported:
//! `removeGameActivityStatus` (the client's own activity line has no hook) and the tooltips
//! (`hideTooltip`; no hover on pinned icons).

use crate::late::Alarm;
use crate::state::{Bounded, dispatch_data};
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, VecDeque};

use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const PLUGIN_ID: &str = "better_activities";
const EVENTS: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "GUILD_CREATE",
    "GUILD_MEMBERS_CHUNK",
    "GUILD_MEMBER_LIST_UPDATE",
    "PRESENCE_UPDATE",
    "PRESENCES_REPLACE",
    "SESSIONS_REPLACE",
];
/// Users kept; the oldest are forgotten first.
const CAP: usize = 10_000;
/// Application icons kept.
const APP_CAP: usize = 2_000;
/// Application lookups per tick, and the tick.
const PER_TICK: usize = 2;
const TICK_MS: u64 = 1_000;
const TICK_TAG: &str = "app_icons";
/// The custom status, which never gets an icon or a profile line.
pub const CUSTOM: u8 = 4;
/// Streaming.
pub const STREAMING: u8 = 1;

/// One activity as kept: what the icons and the profile lines are made from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    pub kind: u8,
    pub name: String,
    pub details: Option<String>,
    pub state: Option<String>,
    pub application: Option<u64>,
    pub platform: Option<String>,
    pub id: Option<String>,
    pub url: Option<String>,
    pub large_image: Option<String>,
    pub large_text: Option<String>,
    pub small_image: Option<String>,
    pub small_text: Option<String>,
}

impl Activity {
    pub fn from_val(a: &Val) -> Option<Activity> {
        let text = |path: &[&str]| a.str_at(path).filter(|s| !s.is_empty()).map(str::to_owned);
        Some(Activity {
            kind: u8::try_from(a.get("type")?.as_i64()?).ok()?,
            name: text(&["name"]).unwrap_or_default(),
            details: text(&["details"]),
            state: text(&["state"]),
            application: a.id_at(&["application_id"]),
            platform: text(&["platform"]),
            id: text(&["id"]),
            url: text(&["url"]),
            large_image: text(&["assets", "large_image"]),
            large_text: text(&["assets", "large_text"]),
            small_image: text(&["assets", "small_image"]),
            small_text: text(&["assets", "small_text"]),
        })
    }

    fn is_spotify(&self) -> bool {
        self.id
            .as_deref()
            .is_some_and(|id| id.starts_with("spotify:"))
    }

    fn is_twitch(&self) -> bool {
        self.kind == STREAMING
            && self
                .url
                .as_deref()
                .is_some_and(|u| u.contains("twitch.tv/"))
    }

    fn has_assets(&self) -> bool {
        self.large_image.is_some() || self.small_image.is_some()
    }
}

/// One icon in the member list: a picture, or the default (or Twitch) glyph where `url` is `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityIcon {
    pub url: Option<String>,
    /// The asset's text or the activity's name.
    pub label: String,
    pub twitch: bool,
}

/// How the icons are chosen (the plugin's settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconOptions {
    pub special_first: bool,
    pub render_gifs: bool,
}

impl Default for IconOptions {
    fn default() -> Self {
        IconOptions {
            special_first: true,
            render_gifs: true,
        }
    }
}

/// The picture URL of an asset, as Vencord maps it; `None` for a GIF when GIFs are off, or an
/// app asset without an application.
pub fn asset_url(image: &str, application: Option<u64>, render_gifs: bool) -> Option<String> {
    if let Some(rest) = image.strip_prefix("mp:") {
        let url = format!("https://media.discordapp.net/{rest}");
        let gif = url.split('?').next().is_some_and(|u| u.ends_with(".gif"));
        return (!gif || render_gifs).then_some(url);
    }
    if let Some(rest) = image.strip_prefix("spotify:") {
        return Some(format!("https://i.scdn.co/image/{rest}"));
    }
    application.map(|app| format!("https://cdn.discordapp.com/app-assets/{app}/{image}.png"))
}

/// The member list's icons for `activities`, given the application icons known (`app_icon`).
pub fn icons(
    activities: &[Activity],
    options: IconOptions,
    app_icon: impl Fn(u64) -> Option<String>,
) -> Vec<ActivityIcon> {
    let mut icons: Vec<ActivityIcon> = Vec::new();
    let push = |icons: &mut Vec<ActivityIcon>, icon: ActivityIcon| {
        if icon.url.is_none() || !icons.iter().any(|i| i.url == icon.url) {
            icons.push(icon);
        }
    };
    for a in activities {
        if !(a.application.is_some() || a.platform.is_some() || a.is_spotify()) {
            continue;
        }
        if a.has_assets() {
            let (image, text) = match &a.large_image {
                Some(large) => (large, &a.large_text),
                None => (a.small_image.as_ref().expect("has assets"), &a.small_text),
            };
            if let Some(url) = asset_url(image, a.application, options.render_gifs) {
                let label = text.clone().unwrap_or_else(|| a.name.clone());
                push(
                    &mut icons,
                    ActivityIcon {
                        url: Some(url),
                        label,
                        twitch: false,
                    },
                );
            }
        } else if let Some(app) = a.application
            && let Some(icon) = app_icon(app)
        {
            let url = format!("https://cdn.discordapp.com/app-icons/{app}/{icon}.png");
            push(
                &mut icons,
                ActivityIcon {
                    url: Some(url),
                    label: a.name.clone(),
                    twitch: false,
                },
            );
        }
    }
    if let Some(at) = activities.iter().position(Activity::is_twitch) {
        let twitch = ActivityIcon {
            url: None,
            label: activities[at].name.clone(),
            twitch: true,
        };
        // Vencord's own index: the activity's place, not the icon's.
        let at = if options.special_first {
            0
        } else {
            at.min(icons.len())
        };
        icons.insert(at, twitch);
    }
    if icons.is_empty() && activities.iter().any(|a| a.kind != CUSTOM) {
        let label = activities
            .iter()
            .find(|a| a.kind != CUSTOM)
            .map(|a| a.name.clone())
            .unwrap_or_default();
        icons.push(ActivityIcon {
            url: None,
            label,
            twitch: false,
        });
    }
    icons
}

/// Every activity but the custom status, for a profile.
pub fn profile_lines(activities: &[Activity]) -> Vec<Activity> {
    activities
        .iter()
        .filter(|a| a.kind != CUSTOM)
        .cloned()
        .collect()
}

#[derive(Default)]
struct AppIcons {
    /// `Some(None)`: asked, the application has no icon (or the lookup failed).
    known: Option<Bounded<u64, Option<String>>>,
    queue: VecDeque<u64>,
}

struct State {
    users: Bounded<u64, Vec<Activity>>,
    /// Your own activities, by which of your accounts.
    mine: HashMap<u64, Vec<Activity>>,
    apps: AppIcons,
}

impl Default for State {
    fn default() -> Self {
        State {
            users: Bounded::new(CAP),
            mine: HashMap::new(),
            apps: AppIcons::default(),
        }
    }
}

fn activities_of(list: Option<&Val>) -> Vec<Activity> {
    list.map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(Activity::from_val)
        .collect()
}

impl State {
    fn known_apps(&mut self) -> &mut Bounded<u64, Option<String>> {
        self.apps.known.get_or_insert_with(|| Bounded::new(APP_CAP))
    }

    fn want_icons(&mut self, activities: &[Activity]) {
        for a in activities {
            let Some(app) = a.application.filter(|_| !a.has_assets()) else {
                continue;
            };
            if self.known_apps().get(&app).is_none() && !self.apps.queue.contains(&app) {
                self.apps.queue.push_back(app);
            }
        }
    }

    fn set(&mut self, user: u64, activities: Vec<Activity>) {
        self.want_icons(&activities);
        if activities.is_empty() {
            self.users.remove(&user);
        } else {
            self.users.insert(user, activities);
        }
    }

    fn presence(&mut self, p: &Val) {
        let Some(id) = p.id_at(&["user", "id"]).or_else(|| p.id_at(&["user_id"])) else {
            return;
        };
        let offline = p.str_at(&["status"]) == Some("offline");
        let list = if offline {
            Vec::new()
        } else {
            activities_of(p.get("activities"))
        };
        self.set(id, list);
    }

    fn presences(&mut self, list: Option<&Val>) {
        for p in list.map(Val::as_list).unwrap_or(&[]) {
            self.presence(p);
        }
    }

    fn sessions(&mut self, me: Option<u64>, sessions: &Val) {
        // The first session that has activities speaks for you, as the client's own presence.
        let mine = sessions
            .as_list()
            .iter()
            .map(|s| activities_of(s.get("activities")))
            .find(|a| !a.is_empty())
            .unwrap_or_default();
        self.want_icons(&mine);
        if let Some(me) = me {
            self.mine.insert(me, mine);
        }
    }

    /// One dispatch of the account `me`; `only` when the client has no other one signed in.
    fn observe(&mut self, name: &str, d: &Val, me: Option<u64>, only: bool) {
        match name {
            "PRESENCE_UPDATE" => self.presence(d),
            "PRESENCES_REPLACE" => self.presences(Some(d)),
            "SESSIONS_REPLACE" => self.sessions(me, d),
            "GUILD_CREATE" | "GUILD_MEMBERS_CHUNK" => self.presences(d.get("presences")),
            "GUILD_MEMBER_LIST_UPDATE" => {
                for op in d.get("ops").map(Val::as_list).unwrap_or(&[]) {
                    let items = op.get("items").map(Val::as_list).unwrap_or(&[]);
                    for item in items.iter().chain(op.get("item")) {
                        if let Some(p) = item.get("member").and_then(|m| m.get("presence")) {
                            self.presence(p);
                        }
                    }
                }
            }
            "READY" | "READY_SUPPLEMENTAL" => {
                if name == "READY" {
                    if only {
                        self.users.clear();
                    }
                    if let Some(s) = d.get("sessions") {
                        self.sessions(d.id_at(&["user", "id"]).or(me), s);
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

    fn of(&self, user: u64) -> Vec<Activity> {
        let known = self.mine.get(&user).or_else(|| self.users.get(&user));
        known.cloned().unwrap_or_default()
    }

    fn app_icon(&self, app: u64) -> Option<String> {
        self.apps.known.as_ref()?.get(&app).cloned().flatten()
    }
}

/// What each user is doing: the model the member list and the profile read.
#[derive(Default)]
pub struct Activities(Mutex<State>);

impl Activities {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `user`'s activities as last seen, the custom status included.
    pub fn of(&self, user: u64) -> Vec<Activity> {
        self.lock().of(user)
    }

    /// The icons to draw in `user`'s member list row.
    pub fn icons(&self, user: u64, options: IconOptions) -> Vec<ActivityIcon> {
        let state = self.lock();
        icons(&state.of(user), options, |app| state.app_icon(app))
    }

    /// `user`'s activities but the custom status, for the profile.
    pub fn profile(&self, user: u64) -> Vec<Activity> {
        profile_lines(&self.lock().of(user))
    }
}

/// The process's one model.
pub fn shared_activities() -> Arc<Activities> {
    static SHARED: OnceLock<Arc<Activities>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// The settings that pick the icons: `specialFirst`, `renderGifs`.
pub fn icon_options(host: &dyn Host) -> IconOptions {
    let flag = |key: &str| host.setting(key).and_then(|v| v.as_bool()).unwrap_or(true);
    IconOptions {
        special_first: flag("specialFirst"),
        render_gifs: flag("renderGifs"),
    }
}

pub struct BetterActivities {
    manifest: Manifest,
    model: Arc<Activities>,
    ticking: Mutex<Alarm>,
}

impl BetterActivities {
    pub fn new() -> BetterActivities {
        Self::with_model(shared_activities())
    }

    pub fn with_model(model: Arc<Activities>) -> BetterActivities {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterActivities",
            env!("CARGO_PKG_VERSION"),
            "Shows activity icons in the member list and allows showing all activities",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("BetterActivities".into());
        BetterActivities {
            manifest: m,
            model,
            ticking: Mutex::default(),
        }
    }

    fn ticking(&self) -> MutexGuard<'_, Alarm> {
        self.ticking.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Asks for up to [`PER_TICK`] queued applications' icons.
    fn fetch(&self, host: &mut dyn Host) {
        for _ in 0..PER_TICK {
            let Some(app) = self.model.lock().apps.queue.pop_front() else {
                return;
            };
            let icon = match host.rest("GET", &format!("/applications/{app}/rpc"), None) {
                Ok(r) if r.status == 200 => r
                    .body
                    .as_ref()
                    .and_then(|b| b.str_at(&["icon"]))
                    .map(str::to_owned),
                // Busy or broken for now: no answer about this one, it is asked again when seen.
                Ok(r) if r.status == 429 || r.status >= 500 => return,
                Ok(_) => None,
                Err(e) if e.starts_with("rate limited") => {
                    // PhoeCord's own limit, shared with other plugins' calls: the next tick asks.
                    self.model.lock().apps.queue.push_front(app);
                    return;
                }
                Err(_) => {
                    // No network on this host: leave the rest queued for none, and stop asking.
                    self.model.lock().apps.queue.clear();
                    return;
                }
            };
            self.model.lock().known_apps().insert(app, icon);
        }
    }
}

impl Default for BetterActivities {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterActivities {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if EVENTS.contains(name) || *name == TIMER_EVENT)
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::Dispatch { name, payload, .. } = event else {
            return Verdict::Pass;
        };
        if name == TIMER_EVENT {
            self.ticking().clear();
            self.fetch(host);
        } else {
            let (me, only) = (host.self_id(), host.self_ids().len() < 2);
            self.model
                .lock()
                .observe(name, dispatch_data(payload), me, only);
        }
        let queued = !self.model.lock().apps.queue.is_empty();
        let mut ticking = self.ticking();
        if queued && !ticking.is_set() && host.schedule(TICK_MS, TICK_TAG).is_ok() {
            ticking.set(TICK_MS);
        }
        drop(ticking);
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn activity(json: &str) -> Activity {
        Activity::from_val(&j(json)).unwrap()
    }

    fn dispatch(p: &BetterActivities, h: &mut Rec, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        let before = payload.clone();
        assert!(p.wants(&EventKind::Dispatch { name }));
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(payload, before, "traffic is never changed");
    }

    #[test]
    fn assets_map_as_vencord_maps_them() {
        assert_eq!(
            asset_url("mp:external/abc/x.png", None, true).as_deref(),
            Some("https://media.discordapp.net/external/abc/x.png")
        );
        assert_eq!(asset_url("mp:external/x.gif", None, false), None);
        assert!(asset_url("mp:external/x.gif?a=1", None, true).is_some());
        assert_eq!(
            asset_url("spotify:ab67", None, true).as_deref(),
            Some("https://i.scdn.co/image/ab67")
        );
        assert_eq!(
            asset_url("1234", Some(9), true).as_deref(),
            Some("https://cdn.discordapp.com/app-assets/9/1234.png")
        );
        assert_eq!(asset_url("1234", None, true), None);
    }

    #[test]
    fn icons_follow_vencords_rules() {
        let game = activity(
            r#"{"type":0,"name":"Game","application_id":"9","assets":{"large_image":"77","large_text":"Lvl 3"}}"#,
        );
        let same = activity(
            r#"{"type":0,"name":"Again","application_id":"9","assets":{"small_image":"77"}}"#,
        );
        let spotify = activity(
            r#"{"type":2,"name":"Spotify","id":"spotify:1","assets":{"large_image":"spotify:abc"}}"#,
        );
        let custom = activity(r#"{"type":4,"name":"Custom Status","state":"hi"}"#);
        let twitch = activity(r#"{"type":1,"name":"Live","url":"https://www.twitch.tv/me"}"#);
        let got = icons(
            &[custom.clone(), game, same, spotify, twitch.clone()],
            IconOptions::default(),
            |_| None,
        );
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(got[0].twitch, "Twitch first with specialFirst");
        assert_eq!(got[1].label, "Lvl 3");
        assert_eq!(got[2].url.as_deref(), Some("https://i.scdn.co/image/abc"));
        // Without specialFirst Twitch takes its activity's index.
        let later = icons(
            &[
                twitch,
                activity(
                    r#"{"type":0,"name":"G","application_id":"9","assets":{"large_image":"1"}}"#,
                ),
            ],
            IconOptions {
                special_first: false,
                render_gifs: true,
            },
            |_| None,
        );
        assert!(later[0].twitch);
        // Only a custom status: nothing.
        assert!(icons(&[custom], IconOptions::default(), |_| None).is_empty());
    }

    #[test]
    fn a_game_without_assets_takes_its_application_icon_or_the_default() {
        let game = activity(r#"{"type":0,"name":"Detected","application_id":"42"}"#);
        let known = icons(std::slice::from_ref(&game), IconOptions::default(), |_| {
            Some("hash".into())
        });
        assert_eq!(
            known[0].url.as_deref(),
            Some("https://cdn.discordapp.com/app-icons/42/hash.png")
        );
        let unknown = icons(&[game], IconOptions::default(), |_| None);
        assert_eq!(
            unknown,
            vec![ActivityIcon {
                url: None,
                label: "Detected".into(),
                twitch: false
            }]
        );
    }

    #[test]
    fn presences_fill_the_model_and_an_offline_user_empties_it() {
        let model = Arc::new(Activities::default());
        let p = BetterActivities::with_model(model.clone());
        let mut h = Rec::default();
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"5"},"status":"online","activities":[{"type":0,"name":"G","application_id":"9","assets":{"large_image":"1"}}]}"#,
        );
        assert_eq!(model.icons(5, IconOptions::default()).len(), 1);
        assert_eq!(model.profile(5)[0].name, "G");
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"5"},"status":"offline","activities":[]}"#,
        );
        assert!(model.of(5).is_empty());
    }

    #[test]
    fn your_own_activities_come_from_your_sessions() {
        let model = Arc::new(Activities::default());
        let p = BetterActivities::with_model(model.clone());
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        dispatch(
            &p,
            &mut h,
            "READY",
            r#"{"user":{"id":"1"},"sessions":[{"activities":[]},{"activities":[{"type":0,"name":"Mine","application_id":"3","assets":{"large_image":"1"}}]}],
               "merged_presences":{"friends":[{"user_id":"2","status":"online","activities":[{"type":2,"name":"Spotify","id":"spotify:x","assets":{"large_image":"spotify:y"}}]}]}}"#,
        );
        assert_eq!(model.profile(1)[0].name, "Mine");
        assert_eq!(model.profile(2)[0].name, "Spotify");
    }

    #[test]
    fn each_of_two_accounts_shows_its_own_activities_and_keeps_its_friends() {
        let model = Arc::new(Activities::default());
        let p = BetterActivities::with_model(model.clone());
        let ready = |me: u64, friend: u64| {
            let mut h = Rec {
                self_id: Some(me),
                other_accounts: vec![3 - me],
                ..Rec::default()
            };
            dispatch(
                &p,
                &mut h,
                "READY",
                &format!(
                    r#"{{"user":{{"id":"{me}"}},"sessions":[{{"activities":[{{"type":0,"name":"Of {me}"}}]}}],
                       "merged_presences":{{"friends":[{{"user_id":"{friend}","status":"online","activities":[{{"type":0,"name":"G"}}]}}]}}}}"#
                ),
            );
        };
        ready(1, 10);
        ready(2, 20);
        assert_eq!(model.profile(1)[0].name, "Of 1");
        assert_eq!(model.profile(2)[0].name, "Of 2");
        assert_eq!(model.profile(10).len(), 1);
    }

    #[test]
    fn application_icons_are_asked_on_a_timer_two_at_a_time() {
        let model = Arc::new(Activities::default());
        let p = BetterActivities::with_model(model.clone());
        let mut h = Rec::default().answer(
            "GET",
            "/applications/7/rpc",
            200,
            r#"{"id":"7","icon":"abc"}"#,
        );
        let mut list = String::new();
        for app in [7, 8, 9] {
            list.push_str(&format!(
                r#"{{"user_id":"{app}","status":"online","activities":[{{"type":0,"name":"G{app}","application_id":"{app}"}}]}},"#
            ));
        }
        list.pop();
        dispatch(&p, &mut h, "PRESENCES_REPLACE", &format!("[{list}]"));
        assert_eq!(h.scheduled, vec![(TICK_MS, TICK_TAG.to_string())]);
        assert!(h.rest_calls.is_empty(), "nothing asked outside the tick");
        dispatch(&p, &mut h, TIMER_EVENT, r#"{"tag":"app_icons"}"#);
        assert_eq!(h.rest_calls.len(), 2);
        assert_eq!(
            model.icons(7, IconOptions::default())[0].url.as_deref(),
            Some("https://cdn.discordapp.com/app-icons/7/abc.png")
        );
        // App 8 answered 404: the default icon, and it is not asked again.
        assert_eq!(model.icons(8, IconOptions::default())[0].url, None);
        assert_eq!(h.scheduled.len(), 2, "one more tick for app 9");
    }

    /// The host lets a plugin make five calls in five seconds, and refuses the next.
    #[test]
    fn a_refused_or_failed_lookup_is_not_an_application_without_an_icon() {
        let model = Arc::new(Activities::default());
        let p = BetterActivities::with_model(model.clone());
        let game = r#"{"user":{"id":"5"},"status":"online","activities":[{"type":0,"name":"G","application_id":"7"}]}"#;
        let mut h = Rec {
            rest_refused: Some("rate limited: at most 5, retry in 2.0s".into()),
            ..Rec::default()
        };
        dispatch(&p, &mut h, "PRESENCE_UPDATE", game);
        dispatch(&p, &mut h, TIMER_EVENT, r#"{"tag":"app_icons"}"#);
        assert_eq!(h.scheduled.len(), 2, "asked again at the next tick");
        h.rest_refused = None;
        let mut h = h
            .answer_once("GET", "/applications/7/rpc", 503, "{}")
            .answer("GET", "/applications/7/rpc", 200, r#"{"icon":"abc"}"#);
        dispatch(&p, &mut h, TIMER_EVENT, r#"{"tag":"app_icons"}"#);
        dispatch(&p, &mut h, "PRESENCE_UPDATE", game);
        dispatch(&p, &mut h, TIMER_EVENT, r#"{"tag":"app_icons"}"#);
        assert!(model.icons(5, IconOptions::default())[0].url.is_some());
    }

    #[test]
    fn a_tick_lost_while_the_plugin_was_off_does_not_stop_the_icons() {
        let p = BetterActivities::with_model(Arc::default());
        let mut h = Rec::default();
        let game = r#"{"user":{"id":"5"},"status":"online","activities":[{"type":0,"name":"G","application_id":"7"}]}"#;
        dispatch(&p, &mut h, "PRESENCE_UPDATE", game);
        dispatch(&p, &mut h, "PRESENCE_UPDATE", game);
        assert_eq!(h.scheduled.len(), 1);
        p.ticking().lose();
        dispatch(&p, &mut h, "PRESENCE_UPDATE", game);
        assert_eq!(h.scheduled.len(), 2);
    }

    #[test]
    fn a_host_without_network_stops_asking() {
        let model = Arc::new(Activities::default());
        let p = BetterActivities::with_model(model.clone());
        let mut h = crate::testutil::Cfg::default();
        let mut payload = j(
            r#"{"op":0,"t":"PRESENCE_UPDATE","d":{"user":{"id":"5"},"status":"online","activities":[{"type":0,"name":"G","application_id":"9"}]}}"#,
        );
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "PRESENCE_UPDATE",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        let mut tick = j(r#"{"op":0,"t":"PHOECORD_TIMER","d":{"tag":"app_icons"}}"#);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut tick,
                extra: &mut Vec::new(),
            },
        );
        assert!(model.lock().apps.queue.is_empty());
        assert_eq!(model.icons(5, IconOptions::default())[0].url, None);
    }

    /// A host at PhoeCord's own limit of Discord calls until `free`.
    struct Limited {
        free: bool,
        asked: usize,
        inner: Rec,
    }

    impl Host for Limited {
        fn setting(&self, key: &str) -> Option<Val> {
            self.inner.setting(key)
        }
        fn kv_get(&self, _: &str) -> Option<Val> {
            None
        }
        fn kv_set(&mut self, _: &str, _: Val) {}
        fn self_id(&self) -> Option<u64> {
            None
        }
        fn notify(&mut self, _: &str, _: &str) {}
        fn log(&mut self, _: &str) {}
        fn emit_send(&mut self, _: i64, _: Val) {}
        fn guild_emojis(&self, _: u64) -> Vec<u64> {
            Vec::new()
        }
        fn channel_guild(&self, _: u64) -> Option<u64> {
            None
        }
        fn schedule(&mut self, after_ms: u64, tag: &str) -> Result<(), String> {
            self.inner.schedule(after_ms, tag)
        }
        fn rest(
            &mut self,
            method: &str,
            route: &str,
            body: Option<&Val>,
        ) -> Result<phoecord_core::plugin::HostResponse, String> {
            self.asked += 1;
            if !self.free {
                return Err("rate limited: at most 5 Discord API calls per 5 s per plugin".into());
            }
            self.inner.rest(method, route, body)
        }
    }

    /// Two calls a second against five in 5 seconds: from the sixth application on, the icons
    /// were never asked for.
    #[test]
    fn a_refusal_of_phoecords_own_limit_keeps_the_applications_waiting() {
        let model = Arc::new(Activities::default());
        let p = BetterActivities::with_model(model.clone());
        let mut h = Limited {
            free: false,
            asked: 0,
            inner: Rec::default().answer(
                "GET",
                "/applications/9/rpc",
                200,
                r#"{"id":"9","icon":"abc"}"#,
            ),
        };
        let run = |h: &mut Limited, name: &str, payload: &str| {
            p.on_event(
                h,
                Event::Dispatch {
                    name,
                    payload: &mut j(payload),
                    extra: &mut Vec::new(),
                },
            );
        };
        run(
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"op":0,"t":"PRESENCE_UPDATE","d":{"user":{"id":"5"},"status":"online","activities":[{"type":0,"name":"G","application_id":"9"}]}}"#,
        );
        let tick = r#"{"op":0,"t":"PHOECORD_TIMER","d":{"tag":"app_icons"}}"#;
        run(&mut h, TIMER_EVENT, tick);
        assert_eq!(h.asked, 1, "it stops at the refusal");
        assert_eq!(h.inner.scheduled.len(), 2, "and comes back");
        h.free = true;
        run(&mut h, TIMER_EVENT, tick);
        assert!(model.lock().apps.queue.is_empty());
        assert!(model.icons(5, IconOptions::default())[0].url.is_some());
    }
}
