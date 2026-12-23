//! GlobalBadges: badges from other client mods (Vencord, Equicord, Aliucord, BetterDiscord and
//! more) on everyone's profile.
//!
//! No Vencord original in its official list; PhoeCord's own plugin, written for 2.4.23. Not the
//! same as localDevBadges (which adds Discord's own badges to your own profile, with nothing
//! fetched): this one shows other people's community badges and needs a third-party server.
//!
//! **Privacy:** while it is on, PhoeCord downloads the whole badge list,
//! `https://badges.equicord.org/users` (Equibadges, run by the Equicord project; about 2 MB, every
//! user with a badge), through `Host::fetch_with`: once when the gateway connects and again every
//! six hours (after 30 seconds when it failed). That server sees your IP address and when you
//! connect; it is never told whose profile you open, since the list is matched locally. Off by
//! default.
//!
//! On the way in, the badges of the profile's user are put at the start of `badges` in the answer
//! to `GET /users/{id}/profile` (or `@me`): `id`, `description` (the badge's name, with the mod's
//! name in front of role badges such as "Contributor"), `icon` and `link` (the picture's address).
//! Only pictures on the hosts the badge services use (`cdn.discordapp.com`, `*.equicord.org`,
//! `badges.vencord.dev`, `gb.obamabot.me`, `nekocord.dev`, `codeberg.org`,
//! `paicord.llsc12.me`) are taken; Discord's own badges (`mod` = `discord`) are skipped.
//!
//! Settings (`[plugins.global_badges]`): `badgeVault` (`false`): also BadgeVault badges, which any
//! user can make for themselves.
//!
//! Open: the client draws a badge's picture from `cdn.discordapp.com/badge-icons/{icon}.png`, so a
//! picture on another host needs the picture URL hook (2.3.8) to learn badge icons; until then the
//! badge shows with its name and link and no picture. Needs a live Phoenix run (2.5.1).

use crate::late::Alarm;
use crate::state::Shared;
use phoecord_core::{
    Event, EventKind, Host, HostResponse, Manifest, Plugin, TIMER_EVENT, Val, Verdict,
};
use std::collections::{HashMap, HashSet};

const PLUGIN_ID: &str = "global_badges";
const HOST: &str = "badges.equicord.org";
const API: &str = "https://badges.equicord.org/users";
const REFRESH_MS: u64 = 6 * 60 * 60 * 1000;
const RETRY_MS: u64 = 30 * 1000;
const TAG: &str = "refresh";
/// Badge ids PhoeCord makes up start here, away from Discord's own names.
const ID_PREFIX: &str = "phoecord_global_";
const ART_HOSTS: &[&str] = &[
    "*.equicord.org",
    "badges.vencord.dev",
    "gb.obamabot.me",
    "nekocord.dev",
    "codeberg.org",
    "paicord.llsc12.me",
];
const PROVIDERS: &[(&str, &str)] = &[
    ("aliucord", "Aliucord"),
    ("equicord", "Equicord"),
    ("nekocord", "Nekocord"),
    ("raincord", "Raincord"),
    ("replugged", "Replugged"),
    ("reviewdb", "ReviewDB"),
    ("vencord", "Vencord"),
    ("enmity", "Enmity"),
    ("velocity", "Velocity"),
    ("aero", "Aero"),
    ("goosemod", "GooseMod"),
    ("vendroidenhanced", "Vendroid Enhanced"),
    ("paicord", "Paicord"),
    ("revenge", "Revenge"),
    ("betterdiscord", "BetterDiscord"),
    ("record", "ReCord"),
    ("bunny", "Bunny"),
];
/// Words that make a badge name a role, which reads better with the mod's name in front.
const ROLES: &[&str] = &[
    "contributor",
    "early user",
    "developer",
    "dev",
    "donor",
    "donator",
    "staff",
    "team",
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Badge {
    /// The mod's short name, lower case.
    kind: String,
    /// The mod's display name.
    source: String,
    name: String,
    uri: String,
}

impl Badge {
    /// A stable id from the picture address (FNV-1a).
    fn id(&self) -> String {
        let mut hash: u32 = 2_166_136_261;
        for c in self.uri.chars() {
            hash ^= c as u32;
            hash = hash.wrapping_mul(16_777_619);
        }
        format!("{ID_PREFIX}{hash:08x}")
    }

    fn display_name(&self) -> String {
        if is_role(&self.name)
            && !self
                .name
                .to_ascii_lowercase()
                .starts_with(&self.source.to_ascii_lowercase())
        {
            format!("{} {}", self.source, self.name)
        } else {
            self.name.clone()
        }
    }

    fn to_val(&self) -> Val {
        let mut v = Val::map();
        v.set("id", Val::Str(self.id()));
        v.set("description", Val::Str(self.display_name()));
        let icon: String = self.uri.bytes().map(|b| format!("{b:02x}")).collect();
        v.set("icon", Val::Str(format!("phx_u_{icon}")));
        v.set("link", Val::Str(self.uri.clone()));
        v
    }
}

fn is_role(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    ROLES.iter().any(|term| {
        lower.match_indices(term).any(|(at, _)| {
            let before = at.checked_sub(1).map_or(b' ', |i| bytes[i]);
            let after = bytes.get(at + term.len()).copied().unwrap_or(b' ');
            !before.is_ascii_alphanumeric() && !after.is_ascii_alphanumeric()
        })
    })
}

fn allowed_art(uri: &str) -> bool {
    let lower = uri.to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("https://") else {
        return false;
    };
    let host = &rest[..rest.find(['/', ':', '?', '#']).unwrap_or(rest.len())];
    !host.is_empty()
        && (host == "cdn.discordapp.com"
            || ART_HOSTS.iter().any(|a| match a.strip_prefix('*') {
                Some(suffix) => host.ends_with(suffix),
                None => host == *a,
            }))
}

/// The badges of one user's entries in the list.
fn parse(entries: &[Val]) -> Vec<Badge> {
    let mut seen = HashSet::new();
    entries
        .iter()
        .filter_map(|e| {
            let kind = e.str_at(&["mod"])?.trim().to_ascii_lowercase();
            if kind.is_empty() || kind == "discord" {
                return None;
            }
            let name = e.str_at(&["tooltip"])?.trim().to_string();
            let uri = e.str_at(&["badge"]).unwrap_or("").trim().to_string();
            if name.is_empty() || !allowed_art(&uri) || !seen.insert(uri.clone()) {
                return None;
            }
            let source = PROVIDERS
                .iter()
                .find(|(k, _)| *k == kind)
                .map_or_else(|| kind.clone(), |(_, n)| (*n).to_string());
            Some(Badge {
                kind,
                source,
                name,
                uri,
            })
        })
        .collect()
}

#[derive(Default)]
struct State {
    users: HashMap<u64, Vec<Badge>>,
    /// A refresh is scheduled or running.
    pending: Alarm,
}

/// The user of `GET /users/{id or @me}/profile`.
fn profile_user(method: &str, route: &str, me: Option<u64>) -> Option<u64> {
    if method != "GET" {
        return None;
    }
    let id = route
        .trim_end_matches('/')
        .strip_prefix("/users/")?
        .strip_suffix("/profile")?;
    if id == "@me" { me } else { id.parse().ok() }
}

pub struct GlobalBadges {
    manifest: Manifest,
    state: Shared<State>,
}

impl GlobalBadges {
    pub fn new() -> GlobalBadges {
        GlobalBadges {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "GlobalBadges",
                    env!("CARGO_PKG_VERSION"),
                    "Badges from other client mods on profiles (fetched from badges.equicord.org)",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.fetch = vec![HOST.into()];
                m
            },
            state: Shared::default(),
        }
    }

    fn schedule(&self, host: &mut dyn Host, after_ms: u64) {
        let mut st = self.state.lock();
        if !st.pending.is_set() && host.schedule(after_ms, TAG).is_ok() {
            st.pending.set(after_ms);
        }
    }

    fn refresh(&self, host: &mut dyn Host) {
        self.state.lock().pending.clear();
        let list = match host.fetch_with("GET", API, &[("Accept", "application/json")], None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(b),
                ..
            }) => b,
            Ok(HostResponse { status, .. }) => {
                host.log(&format!("badge list: HTTP {status}"));
                return self.schedule(host, RETRY_MS);
            }
            Err(e) => {
                host.log(&format!("badge list: {e}"));
                return self.schedule(host, RETRY_MS);
            }
        };
        let users: HashMap<u64, Vec<Badge>> = match list.get("users") {
            Some(Val::Map(m)) => m
                .iter()
                .filter_map(|(k, v)| {
                    let id = k.as_str()?.parse().ok()?;
                    let badges = parse(v.as_list());
                    (!badges.is_empty()).then_some((id, badges))
                })
                .collect(),
            _ => HashMap::new(),
        };
        if users.is_empty() {
            return self.schedule(host, RETRY_MS);
        }
        host.log(&format!("badge list: {} users with badges", users.len()));
        self.state.lock().users = users;
        self.schedule(host, REFRESH_MS);
    }
}

impl Default for GlobalBadges {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for GlobalBadges {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => *name == "READY" || *name == TIMER_EVENT,
            EventKind::RestResponse { method, route } => {
                *method == "GET" && route.starts_with("/users/") && route.ends_with("/profile")
            }
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name: "READY", .. } => {
                // Also when a refresh of a list already here fell due with the plugin off.
                self.schedule(host, 0);
                Verdict::Pass
            }
            Event::Dispatch {
                name: TIMER_EVENT,
                payload,
                ..
            } => {
                let tag = payload
                    .str_at(&["d", "tag"])
                    .or_else(|| payload.str_at(&["tag"]));
                if tag == Some(TAG) {
                    self.refresh(host);
                }
                Verdict::Pass
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } => {
                let Some(user) = profile_user(method, route, host.self_id()) else {
                    return Verdict::Pass;
                };
                let vault = host
                    .setting("badgeVault")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let extra: Vec<Val> = {
                    let st = self.state.lock();
                    if st.users.is_empty() && !st.pending.is_set() {
                        drop(st);
                        // The list never arrived (the plugin was switched on after READY).
                        self.schedule(host, 0);
                        return Verdict::Pass;
                    }
                    st.users
                        .get(&user)
                        .map(|b| {
                            b.iter()
                                .filter(|b| vault || b.kind != "badgevault")
                                .map(Badge::to_val)
                                .collect()
                        })
                        .unwrap_or_default()
                };
                if extra.is_empty() || !matches!(body, Val::Map(_)) {
                    return Verdict::Pass;
                }
                let mut list = extra;
                if let Some(old) = body.get("badges") {
                    let ours: HashSet<&str> =
                        list.iter().filter_map(|b| b.str_at(&["id"])).collect();
                    let kept: Vec<Val> = old
                        .as_list()
                        .iter()
                        .filter(|b| !b.str_at(&["id"]).is_some_and(|id| ours.contains(id)))
                        .cloned()
                        .collect();
                    list.extend(kept);
                }
                body.set("badges", Val::List(list));
                Verdict::Changed
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const LIST: &str = r#"{"status":200,"users":{
        "5":[{"tooltip":"Vencord Contributor","mod":"vencord","badge":"https://badges.equicord.org/public/badges/vencord.png"},
             {"tooltip":"Cute","mod":"badgevault","badge":"https://gb.obamabot.me/1.png"},
             {"tooltip":"Evil","mod":"x","badge":"https://evil.example/a.png"},
             {"tooltip":"Staff","mod":"discord","badge":"https://cdn.discordapp.com/a.png"},
             {"tooltip":"Dup","mod":"equicord","badge":"https://badges.equicord.org/public/badges/vencord.png"}],
        "6":[{"tooltip":"Equicord Donor","mod":"equicord","badge":"https://cdn.discordapp.com/emojis/1.webp"}]}}"#;

    fn ev(p: &GlobalBadges, h: &mut Rec, t: &str, frame: &str) {
        let mut f = j(frame);
        p.on_event(
            h,
            Event::Dispatch {
                name: t,
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
    }

    fn profile(p: &GlobalBadges, h: &mut Rec, route: &str, body: &str) -> (Verdict, Val) {
        let mut b = j(body);
        let v = p.on_event(
            h,
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body: &mut b,
            },
        );
        (v, b)
    }

    #[test]
    fn a_refresh_lost_while_the_plugin_was_off_is_made_up_for() {
        let p = GlobalBadges::new();
        let mut h = Rec::default().answer_fetch("GET", API, 200, LIST);
        let ready = r#"{"op":0,"t":"READY","d":{}}"#;
        ev(&p, &mut h, "READY", ready);
        // Off when it was due: the next login, or a profile, asks again.
        p.state.lock().pending.lose();
        ev(&p, &mut h, "READY", ready);
        assert_eq!(h.scheduled.len(), 2);
        p.state.lock().pending.lose();
        profile(&p, &mut h, "/users/5/profile", "{}");
        assert_eq!(h.scheduled.len(), 3);
    }

    #[test]
    fn fetches_on_ready_and_adds_badges_to_profiles() {
        let p = GlobalBadges::new();
        let mut h = Rec::default().answer_fetch("GET", API, 200, LIST);
        h.self_id = Some(6);
        ev(&p, &mut h, "READY", r#"{"op":0,"t":"READY","d":{}}"#);
        assert_eq!(h.scheduled, vec![(0, TAG.to_string())]);
        ev(
            &p,
            &mut h,
            TIMER_EVENT,
            &Rec::timer_frame(TAG).to_json().to_string(),
        );
        assert_eq!(h.fetch_calls.len(), 1);
        assert_eq!(h.scheduled[1], (REFRESH_MS, TAG.to_string()));
        let (v, b) = profile(
            &p,
            &mut h,
            "/users/5/profile",
            r#"{"user":{"id":"5"},"badges":[{"id":"hypesquad","description":"HypeSquad"}]}"#,
        );
        assert_eq!(v, Verdict::Changed);
        let badges = b.get("badges").unwrap().as_list();
        assert_eq!(badges.len(), 2, "{badges:?}");
        assert_eq!(
            badges[0].str_at(&["description"]),
            Some("Vencord Contributor")
        );
        assert!(badges[0].str_at(&["id"]).unwrap().starts_with(ID_PREFIX));
        assert_eq!(badges[1].str_at(&["id"]), Some("hypesquad"));
        // A role badge gets its mod's name; @me is the signed-in user.
        let (_, b) = profile(&p, &mut h, "/users/@me/profile", r#"{"user":{"id":"6"}}"#);
        assert_eq!(
            b.get("badges").unwrap().as_list()[0].str_at(&["description"]),
            Some("Equicord Donor")
        );
        // BadgeVault only when asked for.
        h.settings.insert("badgeVault".into(), Val::Bool(true));
        let (_, b) = profile(&p, &mut h, "/users/5/profile", r#"{"user":{"id":"5"}}"#);
        assert_eq!(b.get("badges").unwrap().as_list().len(), 2);
        // Nobody else is touched.
        let (v, _) = profile(&p, &mut h, "/users/7/profile", r#"{"user":{"id":"7"}}"#);
        assert_eq!(v, Verdict::Pass);
    }

    #[test]
    fn failures_retry_and_a_late_switch_on_fetches() {
        let p = GlobalBadges::new();
        let mut h = Rec::default();
        let (v, _) = profile(&p, &mut h, "/users/5/profile", r#"{"user":{"id":"5"}}"#);
        assert_eq!(v, Verdict::Pass);
        assert_eq!(h.scheduled, vec![(0, TAG.to_string())]);
        ev(
            &p,
            &mut h,
            TIMER_EVENT,
            &Rec::timer_frame(TAG).to_json().to_string(),
        );
        assert_eq!(h.scheduled[1], (RETRY_MS, TAG.to_string()));
        // Only one timer at a time.
        profile(&p, &mut h, "/users/5/profile", r#"{"user":{"id":"5"}}"#);
        assert_eq!(h.scheduled.len(), 2);
    }

    #[test]
    fn helpers() {
        assert!(allowed_art("https://cdn.discordapp.com/x.png"));
        assert!(allowed_art("https://a.equicord.org/x.png"));
        assert!(!allowed_art("http://badges.vencord.dev/x.png"));
        assert!(!allowed_art("https://equicord.org.evil/x"));
        assert!(is_role("Early User"));
        assert!(!is_role("Developerish"));
        assert_eq!(profile_user("GET", "/users/@me/profile", None), None);
        assert_eq!(profile_user("GET", "/users/5/profile", None), Some(5));
        assert_eq!(profile_user("GET", "/users/5/notes", None), None);
    }
}
