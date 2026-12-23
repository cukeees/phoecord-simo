//! Decor: community avatar decorations from the Decor database (Vencord: Decor, task 3.2.7).
//!
//! Ported from Vencord `src/plugins/decor/` (`index.tsx`, `lib/constants.ts`, `lib/api.ts`,
//! `lib/stores/UsersDecorationsStore.ts`; GPL-3.0-or-later, Copyright (c) 2023 Vendicated,
//! FieryFlames and contributors; author FieryFlames). Vencord gives a user Decor's decoration in
//! the web client's render and patches the URL resolver; here the user objects the client receives
//! get Decor's `avatar_decoration_data` (`asset`, `sku_id` [`SKU_ID`]) and the picture URL hook
//! (task 2.3.8, `phoecord-loader` `hooks/cdn.rs`) swaps the URL Phoenix builds for that asset
//! for `https://ugc.decor.fieryflames.dev/{asset}.png` through [`PictureOverrides`]. As in
//! Vencord, a Decor decoration wins over a Discord one.
//!
//! **Privacy:** while it is on, PhoeCord asks Decor's server,
//! `https://decor.fieryflames.dev/api/users?ids=[…]`, through `Host::fetch_with`, for the
//! decorations of the users it sees (your own when the gateway connects, the authors of messages,
//! members, profiles), as Vencord does: in batches of at most [`BATCH`], a second after the
//! first unknown user, each user again after Vencord's four hours ([`COOLDOWN_MS`]), a profile
//! you open again at once. That server learns those user ids and your IP address; the pictures
//! are loaded by the client from `ugc.decor.fieryflames.dev`. Off by default.
//!
//! What is learnt shows the next time the user's data arrives (the next message, the next time
//! the profile is opened), since the answer that made PhoeCord ask has already gone on. After a
//! failed request the batch goes back to the front of the queue and the next try waits
//! [`RETRY_MS`], doubled for each failure in a row up to the cooldown.
//!
//! Nobody is asked about and no user object is changed unless the hook's decoration detour runs
//! in this process ([`PictureOverrides::hooked`] for [`Picture::Decoration`], an in-process launch
//! on Phoenix whose build has the decoration builder): anywhere else nothing could show, and the
//! client would load Decor's asset from the Discord CDN as a broken picture. Only the decoration
//! overrides this plugin set are changed, and each goes once no remembered user wears it; one
//! named by hand in `[plugins.picture_hook]` is left alone.
//!
//! Settings: none. Vencord's `changeDecoration` is its settings panel for picking and creating
//! your own decoration (signed in to Decor through Discord OAuth), and `agreedToGuidelines` a
//! hidden flag of that panel; neither is ported *(2)*. The hook is installed when the client
//! starts, so switching the plugin on takes a restart of the client. Needs a live Phoenix run
//! (2.5.1).

use crate::bounded::Bounded;
use crate::late::Alarm;
use crate::picture_overrides::{Picture, PictureOverrides, shared_pictures};
use crate::state::{Shared, dispatch_data_mut};
use phoecord_core::{
    Event, EventKind, Host, HostResponse, Manifest, Plugin, TIMER_EVENT, Val, Verdict,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

const PLUGIN_ID: &str = "decor";
const HOST: &str = "decor.fieryflames.dev";
/// Vencord's `API_URL`.
pub const API_URL: &str = "https://decor.fieryflames.dev/api";
/// Vencord's `CDN_URL`.
pub const CDN_URL: &str = "https://ugc.decor.fieryflames.dev";
/// Vencord's `SKU_ID`: "decor" in ASCII numbers; only Decor decorations carry it.
pub const SKU_ID: &str = "100101099111114";
/// Vencord's `DECORATION_FETCH_COOLDOWN`: four hours.
pub const COOLDOWN_MS: u64 = 4 * 60 * 60 * 1000;
/// How long the first unknown user waits for others before a batch is asked.
pub const DELAY_MS: u64 = 1000;
/// How long after a failed request it is tried again.
pub const RETRY_MS: u64 = 60 * 1000;
/// Users asked about in one request.
pub const BATCH: usize = 100;
/// Users remembered.
const CACHE: usize = 20_000;
/// Users waiting to be asked about.
const QUEUE: usize = 2_000;
/// The longest asset taken from Decor.
const MAX_ASSET: usize = 128;
const TAG: &str = "fetch";

/// The dispatches whose user objects get a decoration.
const DISPATCHES: &[&str] = &[
    "READY",
    "READY_SUPPLEMENTAL",
    "MESSAGE_CREATE",
    "MESSAGE_UPDATE",
    "GUILD_CREATE",
    "GUILD_MEMBER_ADD",
    "GUILD_MEMBER_UPDATE",
    "GUILD_MEMBERS_CHUNK",
    "PRESENCE_UPDATE",
    "RELATIONSHIP_ADD",
    "CHANNEL_CREATE",
    "THREAD_MEMBERS_UPDATE",
    "TYPING_START",
    "USER_UPDATE",
];

type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn wall_clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Known {
    /// Decor's asset, `None` for a user without a Decor decoration.
    asset: Option<String>,
    fetched_at: u64,
}

/// Longer than a request takes with its timeouts.
const REQUEST_MS: u64 = 120_000;

struct State {
    /// Users asked about, the most recently asked last (the oldest are forgotten first).
    users: Bounded<u64, Known>,
    queue: VecDeque<u64>,
    queued: HashSet<u64>,
    /// A request is scheduled or running (cleared when it has finished).
    pending: Alarm,
    /// Failed requests in a row, for the back-off.
    failures: u32,
    /// The decoration overrides this plugin set, with the remembered users wearing each; any
    /// other override is someone else's and never touched.
    ours: HashMap<String, usize>,
}

impl Default for State {
    fn default() -> Self {
        State {
            users: Bounded::new(CACHE),
            queue: VecDeque::new(),
            queued: HashSet::new(),
            pending: Alarm::default(),
            failures: 0,
            ours: HashMap::new(),
        }
    }
}

impl State {
    /// Remembers what Decor said about `user`, keeping the overrides to the assets still worn.
    fn learn(&mut self, pictures: &PictureOverrides, user: u64, known: Known) {
        let asset = known.asset.clone();
        if let Some(asset) = &asset {
            let ours = self.ours.contains_key(asset);
            // An asset named by hand in `[plugins.picture_hook]` is left as it is.
            if (ours || pictures.decoration(asset).is_none())
                && pictures.set_decoration(asset, &picture_url(asset))
            {
                *self.ours.entry(asset.clone()).or_insert(0) += 1;
            }
        }
        let (old, dropped) = self.users.put(user, known);
        let gone = old
            .into_iter()
            .chain(dropped.into_iter().map(|(_, k)| k))
            .filter_map(|k| k.asset);
        for asset in gone.collect::<Vec<_>>() {
            self.release(pictures, &asset);
        }
    }

    /// One fewer remembered user wears `asset`; its override goes with the last one.
    fn release(&mut self, pictures: &PictureOverrides, asset: &str) {
        let Some(count) = self.ours.get_mut(asset) else {
            return;
        };
        *count = count.saturating_sub(1);
        if *count == 0 {
            self.ours.remove(asset);
            pictures.remove_decoration(asset);
        }
    }

    /// Puts a failed batch back at the front of the queue, within [`QUEUE`].
    fn put_back(&mut self, batch: &[u64]) {
        let rest = std::mem::take(&mut self.queue);
        let mut queue: VecDeque<u64> = batch.iter().copied().chain(rest).collect();
        for id in queue.drain(QUEUE.min(queue.len())..) {
            self.queued.remove(&id);
        }
        self.queue = queue;
    }

    /// How long to wait after a failure: [`RETRY_MS`], doubled for each failure in a row, at
    /// most [`COOLDOWN_MS`].
    fn back_off(&mut self) -> u64 {
        self.failures = self.failures.saturating_add(1);
        RETRY_MS
            .saturating_mul(1 << (self.failures - 1).min(12))
            .min(COOLDOWN_MS)
    }
}

/// An asset Decor may give: letters, digits and `_`, so it is safe in a URL path.
fn usable_asset(asset: &str) -> bool {
    !asset.is_empty()
        && asset.len() <= MAX_ASSET
        && asset
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Vencord's `getDecorAvatarDecorationURL` for an animated client: `{CDN_URL}/{asset}.png`.
fn picture_url(asset: &str) -> String {
    format!("{CDN_URL}/{asset}.png")
}

/// Vencord's `getUsersDecorations(ids)`: `/users?ids=<JSON array>`, percent-encoded.
fn users_url(ids: &[u64]) -> String {
    let list: Vec<String> = ids.iter().map(|id| format!("\"{id}\"")).collect();
    let json = format!("[{}]", list.join(","));
    let mut url = format!("{API_URL}/users?ids=");
    for b in json.bytes() {
        if b.is_ascii_alphanumeric() {
            url.push(b as char);
        } else {
            url.push_str(&format!("%{b:02X}"));
        }
    }
    url
}

/// A user object: a map with a snowflake `id` and a `username`.
fn user_id(v: &Val) -> Option<u64> {
    v.get("username")?;
    v.get("id")?.as_str()?.parse().ok()
}

/// Calls `f` on every user object in `v`, depth first.
fn each_user(v: &mut Val, f: &mut dyn FnMut(u64, &mut Val)) {
    match v {
        Val::Map(entries) => {
            for (_, child) in entries.iter_mut() {
                each_user(child, f);
            }
            if let Some(id) = user_id(v) {
                f(id, v);
            }
        }
        Val::List(items) => {
            for child in items {
                each_user(child, f);
            }
        }
        _ => {}
    }
}

/// The routes whose answers carry user objects worth a decoration.
fn wanted_route(method: &str, route: &str) -> bool {
    if method != "GET" {
        return false;
    }
    let route = route.trim_end_matches('/');
    let parts: Vec<&str> = route.split('/').collect();
    matches!(
        parts.as_slice(),
        ["", "users", _, "profile"]
            | ["", "users", "@me"]
            | ["", "users", "@me", "relationships"]
            | ["", "channels", _, "messages"]
            | ["", "channels", _, "pins"]
            | ["", "channels", _, "messages", "pins"]
            | ["", "guilds", _, "members"]
            | ["", "guilds", _, "members", "search"]
            | ["", "guilds", _, "messages", "search"]
            | ["", "channels", _, "messages", "search"]
    )
}

/// The user of `GET /users/{id or @me}/profile`.
fn profile_user(route: &str, me: Option<u64>) -> Option<u64> {
    let id = route
        .trim_end_matches('/')
        .strip_prefix("/users/")?
        .strip_suffix("/profile")?;
    if id == "@me" { me } else { id.parse().ok() }
}

pub struct Decor {
    manifest: Manifest,
    pictures: Arc<PictureOverrides>,
    clock: Clock,
    state: Shared<State>,
}

impl Decor {
    /// The plugin, filling the overrides the loader's hook reads.
    pub fn new() -> Decor {
        Decor::with(shared_pictures(), Arc::new(wall_clock))
    }

    /// The plugin, filling `pictures`, with `clock` (milliseconds) for the cooldown.
    pub fn with(pictures: Arc<PictureOverrides>, clock: Clock) -> Decor {
        Decor {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "Decor",
                    env!("CARGO_PKG_VERSION"),
                    "Custom avatar decorations from Decor, shown on everyone who has one",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["FieryFlames".into()];
                m.vencord = Some("Decor".into());
                m.fetch = vec![HOST.into()];
                m
            },
            pictures,
            clock,
            state: Shared::default(),
        }
    }

    /// Puts `user` in the queue unless it was asked about within the cooldown (`force`: anyway).
    fn want(&self, st: &mut State, user: u64, force: bool) {
        let now = (self.clock)();
        let fresh = st
            .users
            .get(&user)
            .is_some_and(|k| now.saturating_sub(k.fetched_at) < COOLDOWN_MS);
        if (force || !fresh) && st.queue.len() < QUEUE && st.queued.insert(user) {
            st.queue.push_back(user);
        }
    }

    fn schedule(&self, host: &mut dyn Host, after_ms: u64) {
        let mut st = self.state.lock();
        if !st.queue.is_empty() && !st.pending.is_set() && host.schedule(after_ms, TAG).is_ok() {
            st.pending.set(after_ms);
        }
    }

    /// The request has finished: the next batch in `after_ms`, if any.
    fn finish(&self, host: &mut dyn Host, after_ms: u64) {
        self.state.lock().pending.clear();
        self.schedule(host, after_ms);
    }

    /// Asks Decor about the next batch of the queue.
    fn fetch(&self, host: &mut dyn Host) {
        if !self.pictures.hooked(Picture::Decoration) {
            // Nothing could show it; no user ids to a third party for nothing.
            let mut st = self.state.lock();
            st.pending.clear();
            st.queue.clear();
            st.queued.clear();
            return;
        }
        let batch: Vec<u64> = {
            let mut st = self.state.lock();
            // One request at a time, however long this one takes.
            st.pending.set(REQUEST_MS);
            let n = st.queue.len().min(BATCH);
            st.queue.drain(..n).collect()
        };
        if batch.is_empty() {
            self.state.lock().pending.clear();
            return;
        }
        let url = users_url(&batch);
        let failed = |host: &mut dyn Host, why: String| {
            host.log(&format!("decor users: {why}"));
            let mut st = self.state.lock();
            st.put_back(&batch);
            let wait = st.back_off();
            drop(st);
            self.finish(host, wait);
        };
        match host.fetch_with("GET", &url, &[("Accept", "application/json")], None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(body @ Val::Map(_)),
                ..
            }) => {
                let now = (self.clock)();
                let mut st = self.state.lock();
                st.failures = 0;
                for id in &batch {
                    st.queued.remove(id);
                    let asset = body
                        .str_at(&[&id.to_string()])
                        .filter(|a| usable_asset(a))
                        .map(str::to_string);
                    let known = Known {
                        asset,
                        fetched_at: now,
                    };
                    st.learn(&self.pictures, *id, known);
                }
                drop(st);
                self.finish(host, DELAY_MS);
            }
            Ok(HostResponse {
                status: 200..=299, ..
            }) => failed(host, "the answer is not a JSON object".into()),
            Ok(HostResponse { status, .. }) => failed(host, format!("HTTP {status}")),
            Err(e) => failed(host, e),
        }
    }

    /// Gives the user objects in `v` their Decor decoration and queues the ones not known yet.
    /// Whether `v` was changed.
    fn decorate(&self, v: &mut Val, force: Option<u64>) -> bool {
        if !self.pictures.hooked(Picture::Decoration) {
            // Nothing could show a decoration, so nobody is asked about.
            return false;
        }
        let mut st = self.state.lock();
        let mut changed = false;
        if let Some(user) = force {
            self.want(&mut st, user, true);
        }
        each_user(v, &mut |id, user| {
            self.want(&mut st, id, false);
            let Some(asset) = st.users.get(&id).and_then(|k| k.asset.clone()) else {
                return;
            };
            if user.str_at(&["avatar_decoration_data", "asset"]) == Some(&asset) {
                return;
            }
            let mut data = Val::map();
            data.set("asset", Val::Str(asset));
            data.set("sku_id", Val::Str(SKU_ID.into()));
            data.set("expires_at", Val::Null);
            user.set("avatar_decoration_data", data);
            changed = true;
        });
        changed
    }
}

impl Default for Decor {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for Decor {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => *name == TIMER_EVENT || DISPATCHES.contains(name),
            EventKind::RestResponse { method, route } => wanted_route(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let changed = match event {
            Event::Dispatch {
                name: TIMER_EVENT,
                payload,
                ..
            } => {
                let tag = payload
                    .str_at(&["d", "tag"])
                    .or_else(|| payload.str_at(&["tag"]));
                if tag == Some(TAG) {
                    self.fetch(host);
                }
                false
            }
            Event::Dispatch { name, payload, .. } if DISPATCHES.contains(&name) => {
                // Vencord's CONNECTION_OPEN: the signed-in user, asked about again.
                let me = (name == "READY").then(|| host.self_id()).flatten();
                self.decorate(dispatch_data_mut(payload), me)
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if wanted_route(method, route) => {
                // Vencord's USER_PROFILE_MODAL_OPEN: an opened profile is asked about again.
                let opened = profile_user(route, host.self_id());
                self.decorate(body, opened)
            }
            _ => return Verdict::Pass,
        };
        self.schedule(host, DELAY_MS);
        if changed {
            Verdict::Changed
        } else {
            Verdict::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{DuringFetch, Rec, j};
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Setup {
        p: Decor,
        h: Rec,
        pictures: Arc<PictureOverrides>,
        now: Arc<AtomicU64>,
    }

    fn setup(hooked: bool) -> Setup {
        let pictures = Arc::new(PictureOverrides::default());
        if hooked {
            pictures.mark_hooked(Picture::Decoration);
        } else {
            // The banner detour alone does not count for Decor.
            pictures.mark_hooked(Picture::Banner);
        }
        let now = Arc::new(AtomicU64::new(1_000_000));
        let clock = now.clone();
        let p = Decor::with(
            pictures.clone(),
            Arc::new(move || clock.load(Ordering::Relaxed)),
        );
        let h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        Setup {
            p,
            h,
            pictures,
            now,
        }
    }

    fn dispatch(s: &mut Setup, t: &str, d: &str) -> (Verdict, Val) {
        let mut f = j(&format!(r#"{{"op":0,"t":"{t}","d":{d}}}"#));
        let v = s.p.on_event(
            &mut s.h,
            Event::Dispatch {
                name: t,
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
        (v, f)
    }

    fn timer(s: &mut Setup) {
        let mut f = Rec::timer_frame(TAG);
        s.p.on_event(
            &mut s.h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut f,
                extra: &mut Vec::new(),
            },
        );
    }

    fn answer(s: &mut Setup, ids: &[u64], body: &str) {
        let h = std::mem::take(&mut s.h);
        s.h = h.answer_fetch("GET", &users_url(ids), 200, body);
    }

    const MSG: &str = r#"{"id":"9","author":{"id":"2","username":"bob","avatar_decoration_data":null},
        "mentions":[{"id":"3","username":"eve"}]}"#;

    #[test]
    fn a_request_lost_while_the_plugin_was_off_is_made_up_for() {
        let mut s = setup(true);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        assert_eq!(s.h.scheduled.len(), 1);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        assert_eq!(s.h.scheduled.len(), 1);
        s.p.state.lock().pending.lose();
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        assert_eq!(s.h.scheduled.len(), 2);
    }

    #[test]
    fn seen_users_are_asked_about_in_one_batch_and_decorated_next_time() {
        let mut s = setup(true);
        let (v, _) = dispatch(&mut s, "READY", r#"{"user":{"id":"1","username":"me"}}"#);
        assert_eq!(v, Verdict::Pass);
        let (v, _) = dispatch(&mut s, "MESSAGE_CREATE", MSG);
        assert_eq!(v, Verdict::Pass, "nothing is known yet");
        assert_eq!(s.h.scheduled, vec![(DELAY_MS, TAG.to_string())]);
        answer(
            &mut s,
            &[1, 2, 3],
            r#"{"2":"a_dec2","3":null,"1":"bad/../x"}"#,
        );
        timer(&mut s);
        assert_eq!(s.h.fetch_calls.len(), 1);
        assert_eq!(
            s.pictures.decoration("a_dec2").as_deref(),
            Some("https://ugc.decor.fieryflames.dev/a_dec2.png")
        );
        // The next message by bob carries the decoration; eve has none.
        let (v, f) = dispatch(&mut s, "MESSAGE_CREATE", MSG);
        assert_eq!(v, Verdict::Changed);
        assert_eq!(
            f.str_at(&["d", "author", "avatar_decoration_data", "asset"]),
            Some("a_dec2")
        );
        assert_eq!(
            f.str_at(&["d", "author", "avatar_decoration_data", "sku_id"]),
            Some(SKU_ID)
        );
        assert_eq!(
            f.at(&["d", "mentions"]).unwrap().as_list()[0].get("avatar_decoration_data"),
            None
        );
        // Nothing new to ask about within the cooldown.
        assert_eq!(s.h.scheduled.len(), 1);
    }

    #[test]
    fn the_cooldown_and_an_opened_profile_ask_again() {
        let mut s = setup(true);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        answer(&mut s, &[2, 3], r#"{"2":"dec2"}"#);
        timer(&mut s);
        // An opened profile is asked about at once, even within the cooldown.
        let mut body = j(r#"{"user":{"id":"2","username":"bob"}}"#);
        let v = s.p.on_event(
            &mut s.h,
            Event::RestResponse {
                method: "GET",
                route: "/users/2/profile",
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(v, Verdict::Changed);
        assert_eq!(
            body.str_at(&["user", "avatar_decoration_data", "asset"]),
            Some("dec2")
        );
        assert_eq!(s.h.scheduled.len(), 2);
        answer(&mut s, &[2], r#"{"2":null}"#);
        timer(&mut s);
        assert_eq!(s.h.fetch_calls.len(), 2);
        let (v, _) = dispatch(&mut s, "MESSAGE_CREATE", MSG);
        assert_eq!(v, Verdict::Pass, "bob took his decoration off");
        // After four hours a seen user is asked about again.
        s.now.fetch_add(COOLDOWN_MS, Ordering::Relaxed);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        assert_eq!(s.h.scheduled.len(), 3);
    }

    #[test]
    fn without_the_decoration_detour_nobody_is_asked_about() {
        let mut s = setup(false);
        dispatch(&mut s, "READY", r#"{"user":{"id":"1","username":"me"}}"#);
        let (v, f) = dispatch(&mut s, "MESSAGE_CREATE", MSG);
        timer(&mut s);
        assert_eq!(v, Verdict::Pass);
        assert!(
            f.str_at(&["d", "author", "avatar_decoration_data", "asset"])
                .is_none()
        );
        assert!(s.h.scheduled.is_empty());
        assert!(s.h.fetch_calls.is_empty());
        assert!(s.p.state.lock().queue.is_empty());
    }

    #[test]
    fn a_decoration_named_by_hand_is_never_touched() {
        let mut s = setup(true);
        assert!(s.pictures.set_decoration("dec2", "https://e.org/mine.png"));
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        answer(&mut s, &[2, 3], r#"{"2":"dec2"}"#);
        timer(&mut s);
        assert_eq!(
            s.pictures.decoration("dec2").as_deref(),
            Some("https://e.org/mine.png")
        );
        // bob takes it off: the hand-named override stays.
        s.now.fetch_add(COOLDOWN_MS, Ordering::Relaxed);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        answer(&mut s, &[2, 3], "{}");
        timer(&mut s);
        assert_eq!(
            s.pictures.decoration("dec2").as_deref(),
            Some("https://e.org/mine.png")
        );
    }

    #[test]
    fn an_override_goes_once_nobody_remembered_wears_it() {
        let pictures = PictureOverrides::default();
        let mut st = State {
            users: Bounded::new(2),
            ..State::default()
        };
        let known = |asset: Option<&str>| Known {
            asset: asset.map(str::to_string),
            fetched_at: 0,
        };
        st.learn(&pictures, 1, known(Some("a")));
        st.learn(&pictures, 2, known(Some("a")));
        assert!(pictures.decoration("a").is_some());
        // 1 asked again: now the newest, so 2 is forgotten first; 1 still wears "a".
        st.learn(&pictures, 1, known(Some("a")));
        st.learn(&pictures, 3, known(None));
        assert!(st.users.get(&2).is_none() && st.users.get(&1).is_some());
        assert!(pictures.decoration("a").is_some());
        // 1 takes it off: nobody wears "a" any more.
        st.learn(&pictures, 1, known(Some("b")));
        assert_eq!(pictures.decoration("a"), None);
        assert!(pictures.decoration("b").is_some());
        assert_eq!(st.ours.get("b"), Some(&1));
    }

    #[test]
    fn a_profile_during_a_request_starts_no_second_one() {
        let mut s = setup(true);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        answer(&mut s, &[2, 3], r#"{"2":"dec2"}"#);
        let p = &s.p;
        {
            let mut h = DuringFetch {
                rec: &mut s.h,
                during: Box::new(move |r| {
                    let mut body = j(r#"{"user":{"id":"4","username":"zed"}}"#);
                    p.on_event(
                        r,
                        Event::RestResponse {
                            method: "GET",
                            route: "/users/4/profile",
                            status: 200,
                            body: &mut body,
                        },
                    );
                }),
            };
            let mut f = Rec::timer_frame(TAG);
            p.on_event(
                &mut h,
                Event::Dispatch {
                    name: TIMER_EVENT,
                    payload: &mut f,
                    extra: &mut Vec::new(),
                },
            );
        }
        // The profile queued user 4 while the request ran; the one timer after it asks for 4.
        assert_eq!(
            s.h.scheduled,
            vec![(DELAY_MS, TAG.to_string()), (DELAY_MS, TAG.to_string())]
        );
        assert_eq!(s.p.state.lock().queue, VecDeque::from([4]));
    }

    #[test]
    fn an_answer_that_is_no_object_backs_off() {
        let mut s = setup(true);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        answer(&mut s, &[2, 3], "[]");
        timer(&mut s);
        timer(&mut s);
        timer(&mut s);
        let waits: Vec<u64> = s.h.scheduled.iter().map(|(ms, _)| *ms).collect();
        assert_eq!(waits, vec![DELAY_MS, RETRY_MS, 2 * RETRY_MS, 4 * RETRY_MS]);
        assert!(s.h.logs.iter().any(|l| l.contains("not a JSON object")));
        assert!(!s.h.logs.iter().any(|l| l.contains("HTTP 200")));
        // A good answer resets the back-off.
        answer(&mut s, &[2, 3], "{}");
        timer(&mut s);
        assert_eq!(s.p.state.lock().failures, 0);
        let mut st = State {
            failures: 40,
            ..State::default()
        };
        assert_eq!(st.back_off(), COOLDOWN_MS);
    }

    #[test]
    fn a_failed_batch_goes_back_within_the_cap() {
        let mut st = State::default();
        let rest: Vec<u64> = (1000..1000 + QUEUE as u64).collect();
        st.queue = rest.iter().copied().collect();
        st.queued = rest.iter().copied().collect();
        let batch: Vec<u64> = (1..=BATCH as u64).collect();
        st.queued.extend(batch.iter().copied());
        st.put_back(&batch);
        assert_eq!(st.queue.len(), QUEUE);
        assert_eq!(st.queue.front(), Some(&1));
        assert_eq!(
            st.queued.len(),
            QUEUE,
            "the ids cut off are no longer marked queued"
        );
        assert!(!st.queued.contains(&(1000 + QUEUE as u64 - 1)));
    }

    #[test]
    fn a_failed_request_keeps_the_users_and_retries() {
        let mut s = setup(true);
        dispatch(&mut s, "MESSAGE_CREATE", MSG);
        timer(&mut s);
        assert_eq!(s.h.scheduled[1], (RETRY_MS, TAG.to_string()));
        answer(&mut s, &[2, 3], r#"{"2":"dec2"}"#);
        timer(&mut s);
        assert!(s.pictures.decoration("dec2").is_some());
    }

    #[test]
    fn big_queues_go_in_batches() {
        let mut s = setup(true);
        let members: Vec<String> = (10..10 + BATCH as u64 + 5)
            .map(|id| format!(r#"{{"user":{{"id":"{id}","username":"u{id}"}}}}"#))
            .collect();
        dispatch(
            &mut s,
            "GUILD_MEMBERS_CHUNK",
            &format!(r#"{{"members":[{}]}}"#, members.join(",")),
        );
        let first: Vec<u64> = (10..10 + BATCH as u64).collect();
        answer(&mut s, &first, "{}");
        timer(&mut s);
        assert_eq!(s.h.fetch_calls.len(), 1);
        assert_eq!(s.h.fetch_calls[0].0, format!("GET {}", users_url(&first)));
        // The rest follows in the next batch.
        assert_eq!(s.h.scheduled.len(), 2);
        assert_eq!(s.p.state.lock().queue.len(), 5);
    }

    #[test]
    fn helpers() {
        assert_eq!(
            users_url(&[1, 22]),
            "https://decor.fieryflames.dev/api/users?ids=%5B%221%22%2C%2222%22%5D"
        );
        assert!(usable_asset("a_0f1e"));
        assert!(!usable_asset(""));
        assert!(!usable_asset("a/b"));
        assert!(!usable_asset(&"a".repeat(MAX_ASSET + 1)));
        assert!(wanted_route("GET", "/channels/5/messages"));
        assert!(wanted_route("GET", "/users/5/profile"));
        assert!(!wanted_route("POST", "/channels/5/messages"));
        assert!(!wanted_route("GET", "/channels/5/messages/6/reactions"));
        assert_eq!(profile_user("/users/@me/profile", Some(4)), Some(4));
        assert_eq!(profile_user("/channels/5/messages", Some(4)), None);
        let mut v =
            j(r#"{"id":"7","username":"x","nested":[{"id":"8","username":"y"},{"id":"9"}]}"#);
        let mut seen = Vec::new();
        each_user(&mut v, &mut |id, _| seen.push(id));
        assert_eq!(seen, vec![8, 7]);
    }
}
