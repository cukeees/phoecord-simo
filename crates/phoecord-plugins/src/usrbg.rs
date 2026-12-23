//! USRBG: user banners from the USRBG database, so anyone can have a banner without Nitro
//! (Vencord: USRBG, task 3.2.7).
//!
//! Ported from Vencord `src/plugins/usrbg/index.tsx` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; authors AutumnVN, katlyn, pylix, TheKodeToad). Vencord patches the
//! profile's banner URL in the web client; here the picture URL hook (task 2.3.8,
//! `phoecord-loader` `hooks/cdn.rs`) swaps the URL Phoenix builds for a user's banner, and this
//! plugin tells it which URL through [`PictureOverrides`].
//!
//! **Privacy:** while it is on, PhoeCord downloads the whole USRBG list,
//! `https://usrbg.is-hardly.online/users` (every user with a USRBG banner), through
//! `Host::fetch_with`: when the gateway connects and again every [`REFRESH_MS`] (after
//! [`RETRY_MS`] when it failed). That server sees your IP address and when you connect; it is never
//! told whose profile you open, since the list is matched locally. The pictures themselves are
//! loaded by the client from the list's `endpoint`. Off by default.
//!
//! On the way in, the answer to `GET /users/{id}/profile` (or `@me`) of a user in the list decides
//! the banner. With Vencord's `nitroFirst` (`true`, the default) a user's own Nitro banner wins and
//! the override is removed; otherwise the USRBG picture is set for that user id. A user with no
//! banner of their own gets a stand-in hash ([`STAND_IN`]) in `user.banner` and
//! `user_profile.banner`, so the client asks for a banner at all; it is an animated one (`a_`), so
//! an animated USRBG banner (a GIF) plays (#987). A user with a Nitro banner of their own keeps
//! its hash (with `nitroFirst` off), so a still Nitro hash still gives a still USRBG picture.
//!
//! Only the banners this plugin set itself are ever changed or removed: one named by hand in
//! `[plugins.picture_hook]` is left alone, and its user gets no stand-in. A user who was given the
//! stand-in and then leaves the list keeps their last override until their profile is opened
//! again (which tells the client they have no banner), because the client keeps the stand-in in
//! its user store and would otherwise ask the Discord CDN for it (what the client does there is on
//! 2.5.1's list).
//!
//! Nothing is downloaded and nothing is edited unless the hook's banner detour reads these
//! overrides ([`PictureOverrides::hooked`] for [`Picture::Banner`]): in this process on an
//! in-process launch, or, on a proxy launch (every launch of Discord 2.0.x), in the loader the
//! proxy pushes them to while it is subscribed (#978). Anywhere else the plugin could show
//! nothing, and the client would load the stand-in from the Discord CDN as a broken picture. The
//! loader subscribes a moment after the client starts, often after `READY`: until it does, the
//! plugin looks again every [`HOOK_WAIT_MS`], at most [`HOOK_WAITS`] times, without the network.
//!
//! Settings (`[plugins.usrbg]`): `nitroFirst` (`true`): the Nitro banner when a user has both.
//! Not ported: `voiceBackground` (USRBG banners behind voice chat tiles) needs a hook on Phoenix's
//! voice tile *(2)*. The hook is installed when the client starts, so switching the plugin on
//! takes a restart of the client, as Vencord's patches do. Needs a live Phoenix run (2.5.1),
//! including whether the client accepts the stand-in hash.

use crate::picture_overrides::{Picture, PictureOverrides, shared_pictures};
use crate::state::Shared;
use phoecord_core::{
    Event, EventKind, Host, HostResponse, Manifest, Plugin, TIMER_EVENT, Val, Verdict,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PLUGIN_ID: &str = "usrbg";
const HOST: &str = "usrbg.is-hardly.online";
/// Vencord's `API_URL`.
pub const API_URL: &str = "https://usrbg.is-hardly.online/users";
/// How often the list is downloaded again.
pub const REFRESH_MS: u64 = 6 * 60 * 60 * 1000;
/// How long after a failed download it is tried again.
pub const RETRY_MS: u64 = 60 * 1000;
/// How long after `READY` the plugin looks again whether a loader's banner detour reads it.
pub const HOOK_WAIT_MS: u64 = 15 * 1000;
/// How many times it looks before it waits for an opened profile instead.
pub const HOOK_WAITS: u32 = 8;
/// How long after its time a download can still be running.
const LOST: Duration = Duration::from_secs(120);
const TAG: &str = "refresh";
/// The banner hash given to a user who has none, so the client builds a banner URL for them.
///
/// It starts with `a_`, Discord's mark of an animated picture (#987): the client builds the
/// animated URL of a banner, and hands its picture element an animated source, only for such a
/// hash (`starts_with("a_")` before the second, animated call of the banner builder; read
/// statically on Stable 2.0.101652). With any other hash it asks for the still alone, and a GIF
/// from USRBG shows its first frame. The hook swaps both URLs for the USRBG one; a picture that
/// is not animated shows as before.
pub const STAND_IN: &str = "a_phoecord_usrbg";

/// The downloaded list: Vencord's `UsrbgApiReturn`.
#[derive(Debug, Default, PartialEq, Eq)]
struct List {
    endpoint: String,
    bucket: String,
    prefix: String,
    /// User id -> etag.
    users: HashMap<u64, String>,
}

impl List {
    fn parse(body: &Val) -> Option<List> {
        let text = |key: &str| body.str_at(&[key]).map(str::to_string);
        let users = match body.get("users") {
            Some(Val::Map(m)) => m
                .iter()
                .filter_map(|(k, v)| Some((k.as_str()?.parse().ok()?, v.as_str()?.to_string())))
                .collect(),
            _ => return None,
        };
        Some(List {
            endpoint: text("endpoint")?.trim_end_matches('/').to_string(),
            bucket: text("bucket")?,
            prefix: text("prefix").unwrap_or_default(),
            users,
        })
    }

    /// Vencord's `getImageUrl`: `{endpoint}/{bucket}/{prefix}{userId}?{etag}`.
    fn image_url(&self, user: u64) -> Option<String> {
        let etag = self.users.get(&user)?;
        Some(format!(
            "{}/{}/{}{user}?{etag}",
            self.endpoint, self.bucket, self.prefix
        ))
    }
}

#[derive(Default)]
struct State {
    list: Option<List>,
    /// When the scheduled download is due (cleared when it has finished).
    pending: Option<Instant>,
    /// The users whose banner override this plugin set; any other override is someone else's.
    ours: HashSet<u64>,
    /// The users given the stand-in hash, which the client keeps until their next profile.
    stand_in: HashSet<u64>,
    /// How many times the plugin looked for the banner detour since `READY`.
    waits: u32,
    /// The first banner given was logged (one line for a live check).
    told_first: bool,
}

impl State {
    /// Whether a download is to come or running. One long past its time is lost: the plugin was
    /// off when its timer was due.
    fn busy(&self) -> bool {
        self.pending.is_some_and(|due| due + LOST > Instant::now())
    }

    /// Sets `user`'s override unless one was named by someone else. Whether it is ours now.
    fn set(&mut self, pictures: &PictureOverrides, user: u64, url: &str) -> bool {
        if !self.ours.contains(&user) && pictures.banner(user).is_some() {
            return false;
        }
        if !pictures.set_banner(user, url) {
            return false;
        }
        self.ours.insert(user);
        true
    }

    /// Removes `user`'s override if it is ours; the client no longer holds the stand-in.
    fn remove(&mut self, pictures: &PictureOverrides, user: u64) {
        if self.ours.remove(&user) {
            pictures.remove_banner(user);
        }
        self.stand_in.remove(&user);
    }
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

/// A banner hash of the user's own: set, and not the stand-in.
fn own_banner(v: Option<&Val>) -> bool {
    v.and_then(Val::as_str)
        .is_some_and(|h| !h.is_empty() && h != STAND_IN)
}

pub struct Usrbg {
    manifest: Manifest,
    pictures: Arc<PictureOverrides>,
    state: Shared<State>,
}

impl Usrbg {
    /// The plugin, filling the overrides the loader's hook reads.
    pub fn new() -> Usrbg {
        Usrbg::with_pictures(shared_pictures())
    }

    /// The plugin, filling `pictures` (tests use their own).
    pub fn with_pictures(pictures: Arc<PictureOverrides>) -> Usrbg {
        Usrbg {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "USRBG",
                    env!("CARGO_PKG_VERSION"),
                    "Displays user banners from USRBG, allowing anyone to get a banner without Nitro",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec![
                    "AutumnVN".into(),
                    "katlyn".into(),
                    "pylix".into(),
                    "TheKodeToad".into(),
                ];
                m.vencord = Some("USRBG".into());
                m.fetch = vec![HOST.into()];
                m
            },
            pictures,
            state: Shared::default(),
        }
    }

    fn schedule(&self, host: &mut dyn Host, after_ms: u64) {
        let mut st = self.state.lock();
        if !st.busy() && host.schedule(after_ms, TAG).is_ok() {
            st.pending = Some(Instant::now() + Duration::from_millis(after_ms));
        }
    }

    /// The download has finished: the next one in `after_ms`.
    fn finish(&self, host: &mut dyn Host, after_ms: u64) {
        self.state.lock().pending = None;
        self.schedule(host, after_ms);
    }

    fn refresh(&self, host: &mut dyn Host) {
        if !self.pictures.hooked(Picture::Banner) {
            // Nothing could show it (yet); no request to a third party for nothing.
            let again = {
                let mut st = self.state.lock();
                st.pending = None;
                st.waits += 1;
                st.waits < HOOK_WAITS
            };
            if again {
                self.schedule(host, HOOK_WAIT_MS);
            }
            return;
        }
        let body = match host.fetch_with("GET", API_URL, &[("Accept", "application/json")], None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(b),
                ..
            }) => b,
            Ok(HostResponse { status, .. }) => {
                host.log(&format!("usrbg list: HTTP {status}"));
                return self.finish(host, RETRY_MS);
            }
            Err(e) => {
                host.log(&format!("usrbg list: {e}"));
                return self.finish(host, RETRY_MS);
            }
        };
        let Some(list) = List::parse(&body) else {
            host.log("usrbg list: not in the expected shape");
            return self.finish(host, RETRY_MS);
        };
        // The banners this plugin set follow the new list (a new etag, or gone).
        let mut st = self.state.lock();
        let ours: Vec<u64> = st.ours.iter().copied().collect();
        for user in ours {
            match list.image_url(user) {
                Some(url) => {
                    st.set(&self.pictures, user, &url);
                }
                // The client still holds the stand-in: the old override stays until the profile.
                None if st.stand_in.contains(&user) => {}
                None => st.remove(&self.pictures, user),
            }
        }
        host.log(&format!(
            "usrbg: list loaded ({} users); banners go to the picture URL hook",
            list.users.len()
        ));
        st.list = Some(list);
        drop(st);
        self.finish(host, REFRESH_MS);
    }

    /// Decides `user`'s banner from their profile; whether `body` was changed.
    fn on_profile(&self, host: &mut dyn Host, user: u64, body: &mut Val) -> bool {
        if !self.pictures.hooked(Picture::Banner) {
            return false;
        }
        let url = {
            if !self.state.lock().busy() {
                // The list never arrived (the plugin was switched on after READY), or its
                // refresh was lost.
                self.schedule(host, 0);
            }
            let mut st = self.state.lock();
            let url = st.list.as_ref().and_then(|l| l.image_url(user));
            if url.is_none() {
                // Not (or no longer) in the list; this answer gives the client their real banner.
                st.remove(&self.pictures, user);
            }
            url
        };
        let Some(url) = url else {
            return false;
        };
        let has_own = own_banner(body.at(&["user_profile", "banner"]))
            || own_banner(body.at(&["guild_member_profile", "banner"]))
            || own_banner(body.at(&["user", "banner"]));
        let nitro_first = host
            .setting("nitroFirst")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let mut st = self.state.lock();
        if has_own && nitro_first {
            st.remove(&self.pictures, user);
            return false;
        }
        if !st.set(&self.pictures, user, &url) {
            // Named by hand in `[plugins.picture_hook]`, or not an https URL.
            return false;
        }
        if has_own {
            st.stand_in.remove(&user);
            return false;
        }
        st.stand_in.insert(user);
        let first = !std::mem::replace(&mut st.told_first, true);
        drop(st);
        let mut changed = false;
        for part in ["user", "user_profile"] {
            if let Some(obj @ Val::Map(_)) = body.get_mut(part) {
                obj.set("banner", Val::Str(STAND_IN.into()));
                changed = true;
            }
        }
        if first && changed {
            host.log(&format!(
                "usrbg: first banner given: user {user} (stand-in hash in the profile, picture {url})"
            ));
        }
        changed
    }
}

impl Default for Usrbg {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for Usrbg {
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
                if self.state.lock().list.is_none() {
                    if self.pictures.hooked(Picture::Banner) {
                        self.schedule(host, 0);
                    } else {
                        // A proxy launch: the loader may subscribe a little later.
                        self.state.lock().waits = 0;
                        self.schedule(host, HOOK_WAIT_MS);
                    }
                }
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
                if matches!(body, Val::Map(_)) && self.on_profile(host, user, body) {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{DuringFetch, Rec, j};

    const LIST: &str = r#"{"endpoint":"https://cdn.usrbg.example/","bucket":"usrbg","prefix":"v2/",
        "users":{"5":"etag5","6":"etag6","8":"etag8","x":"bad"}}"#;
    const URL5: &str = "https://cdn.usrbg.example/usrbg/v2/5?etag5";
    const NO_BANNER: &str = r#"{"user":{"id":"5","banner":null},"user_profile":{"banner":null}}"#;

    fn ev(p: &Usrbg, h: &mut dyn Host, t: &str, frame: &str) {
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

    fn timer(p: &Usrbg, h: &mut dyn Host) {
        ev(
            p,
            h,
            TIMER_EVENT,
            &Rec::timer_frame(TAG).to_json().to_string(),
        );
    }

    fn profile(p: &Usrbg, h: &mut dyn Host, route: &str, body: &str) -> (Verdict, Val) {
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

    fn hooked() -> Arc<PictureOverrides> {
        let pictures = Arc::new(PictureOverrides::default());
        pictures.mark_hooked(Picture::Banner);
        pictures
    }

    fn loaded() -> (Usrbg, Rec, Arc<PictureOverrides>) {
        let pictures = hooked();
        let p = Usrbg::with_pictures(pictures.clone());
        let mut h = Rec::default().answer_fetch("GET", API_URL, 200, LIST);
        h.self_id = Some(6);
        ev(&p, &mut h, "READY", r#"{"op":0,"t":"READY","d":{}}"#);
        assert_eq!(h.scheduled, vec![(0, TAG.to_string())]);
        timer(&p, &mut h);
        assert_eq!(h.fetch_calls.len(), 1);
        assert_eq!(h.scheduled[1], (REFRESH_MS, TAG.to_string()));
        (p, h, pictures)
    }

    fn new_list(h: Rec, users: &str) -> Rec {
        h.answer_fetch(
            "GET",
            API_URL,
            200,
            &format!(
                r#"{{"endpoint":"https://cdn.usrbg.example","bucket":"usrbg","prefix":"v2/","users":{users}}}"#
            ),
        )
    }

    #[test]
    fn a_user_without_a_banner_gets_the_usrbg_one() {
        let (p, mut h, pictures) = loaded();
        let (v, b) = profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        assert_eq!(v, Verdict::Changed);
        assert_eq!(b.str_at(&["user", "banner"]), Some(STAND_IN));
        assert_eq!(b.str_at(&["user_profile", "banner"]), Some(STAND_IN));
        assert_eq!(pictures.banner(5).as_deref(), Some(URL5));
        // @me is the signed-in user; nobody outside the list is touched.
        profile(&p, &mut h, "/users/@me/profile", r#"{"user":{"id":"6"}}"#);
        assert!(pictures.banner(6).is_some());
        let (v, _) = profile(&p, &mut h, "/users/7/profile", r#"{"user":{"id":"7"}}"#);
        assert_eq!(v, Verdict::Pass);
        assert_eq!(pictures.banner(7), None);
    }

    #[test]
    fn nitro_first_decides_between_two_banners() {
        let (p, mut h, pictures) = loaded();
        let own = r#"{"user":{"id":"5","banner":"a_nitro"},"user_profile":{"banner":"a_nitro"}}"#;
        // nitroFirst = false: the USRBG picture replaces it, the client's hash is kept.
        h.settings.insert("nitroFirst".into(), Val::Bool(false));
        let (v, b) = profile(&p, &mut h, "/users/5/profile", own);
        assert_eq!(v, Verdict::Pass);
        assert_eq!(b.str_at(&["user_profile", "banner"]), Some("a_nitro"));
        assert_eq!(pictures.banner(5).as_deref(), Some(URL5));
        // Default: the Nitro banner stays, and our override goes.
        h.settings.remove("nitroFirst");
        let (v, b) = profile(&p, &mut h, "/users/5/profile", own);
        assert_eq!(v, Verdict::Pass);
        assert_eq!(b.str_at(&["user", "banner"]), Some("a_nitro"));
        assert_eq!(pictures.banner(5), None);
    }

    #[test]
    fn a_banner_named_by_hand_is_never_touched() {
        let (p, mut h, pictures) = loaded();
        let mine = "https://e.org/mine.png";
        assert!(pictures.set_banner(5, mine));
        // Neither the profile (either nitroFirst) nor a refresh changes or removes it.
        let own = r#"{"user":{"id":"5","banner":"a_nitro"}}"#;
        assert_eq!(
            profile(&p, &mut h, "/users/5/profile", own).0,
            Verdict::Pass
        );
        h.settings.insert("nitroFirst".into(), Val::Bool(false));
        assert_eq!(
            profile(&p, &mut h, "/users/5/profile", own).0,
            Verdict::Pass
        );
        let (v, b) = profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        assert_eq!(v, Verdict::Pass, "no stand-in for a hand-named banner");
        assert_eq!(b.str_at(&["user", "banner"]), None);
        h = new_list(h, r#"{"5":"new"}"#);
        timer(&p, &mut h);
        h = new_list(h, "{}");
        timer(&p, &mut h);
        assert_eq!(pictures.banner(5).as_deref(), Some(mine));
    }

    #[test]
    fn a_refresh_follows_the_new_list_and_keeps_stand_ins() {
        let (p, mut h, pictures) = loaded();
        // 5 gets the stand-in; 6 and 8 have banners of their own (nitroFirst off).
        h.settings.insert("nitroFirst".into(), Val::Bool(false));
        profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        let own = |id: u64| format!(r#"{{"user":{{"id":"{id}","banner":"own"}}}}"#);
        profile(&p, &mut h, "/users/6/profile", &own(6));
        profile(&p, &mut h, "/users/8/profile", &own(8));
        h = new_list(h, r#"{"8":"new"}"#);
        timer(&p, &mut h);
        assert_eq!(
            pictures.banner(8).as_deref(),
            Some("https://cdn.usrbg.example/usrbg/v2/8?new")
        );
        assert_eq!(pictures.banner(6), None, "own banner, so nothing to keep");
        // 5 left the list but the client still holds the stand-in: the old override stays.
        assert_eq!(pictures.banner(5).as_deref(), Some(URL5));
        // Their next profile gives the client their real banner, so it goes then.
        let (v, _) = profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        assert_eq!(v, Verdict::Pass);
        assert_eq!(pictures.banner(5), None);
    }

    #[test]
    fn without_the_banner_detour_nothing_is_fetched_or_edited() {
        let pictures = Arc::new(PictureOverrides::default());
        // The decoration detour alone does not count for USRBG.
        pictures.mark_hooked(Picture::Decoration);
        let p = Usrbg::with_pictures(pictures.clone());
        let mut h = Rec::default().answer_fetch("GET", API_URL, 200, LIST);
        ev(&p, &mut h, "READY", r#"{"op":0,"t":"READY","d":{}}"#);
        let (v, b) = profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        assert_eq!(v, Verdict::Pass);
        assert!(b.str_at(&["user", "banner"]).is_none());
        // It looks again a few times, then stops; never with the network.
        for _ in 0..HOOK_WAITS + 2 {
            timer(&p, &mut h);
        }
        assert_eq!(h.scheduled.len(), HOOK_WAITS as usize);
        assert!(h.scheduled.iter().all(|s| s.0 == HOOK_WAIT_MS));
        assert!(h.fetch_calls.is_empty());
        assert!(pictures.is_empty());
    }

    /// A proxy launch: the loader subscribes after `READY`, and the list comes then.
    #[test]
    fn a_loader_that_subscribes_after_ready_gets_the_list() {
        let pictures = Arc::new(PictureOverrides::default());
        let p = Usrbg::with_pictures(pictures.clone());
        let mut h = Rec::default().answer_fetch("GET", API_URL, 200, LIST);
        ev(&p, &mut h, "READY", r#"{"op":0,"t":"READY","d":{}}"#);
        assert_eq!(h.scheduled, vec![(HOOK_WAIT_MS, TAG.to_string())]);
        timer(&p, &mut h);
        assert!(h.fetch_calls.is_empty());
        let held = pictures.hook_remotely(Picture::Banner);
        timer(&p, &mut h);
        assert_eq!(h.fetch_calls.len(), 1);
        assert!(h.logs.iter().any(|l| l.contains("list loaded (3 users)")));
        let (v, _) = profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        assert_eq!(v, Verdict::Changed);
        assert_eq!(pictures.banner(5).as_deref(), Some(URL5));
        assert!(
            h.logs
                .iter()
                .any(|l| l.contains("first banner given: user 5"))
        );
        profile(
            &p,
            &mut h,
            "/users/8/profile",
            r#"{"user":{"id":"8","banner":null}}"#,
        );
        let firsts = h.logs.iter().filter(|l| l.contains("first banner")).count();
        assert_eq!(firsts, 1, "said once");
        // The loader went: nothing more is edited.
        drop(held);
        let (v, _) = profile(&p, &mut h, "/users/6/profile", r#"{"user":{"id":"6"}}"#);
        assert_eq!(v, Verdict::Pass);
    }

    #[test]
    fn a_profile_during_the_download_starts_no_second_one() {
        let p = Usrbg::with_pictures(hooked());
        let mut rec = Rec::default().answer_fetch("GET", API_URL, 200, LIST);
        ev(&p, &mut rec, "READY", r#"{"op":0,"t":"READY","d":{}}"#);
        assert_eq!(rec.scheduled.len(), 1);
        {
            let p = &p;
            let mut h = DuringFetch {
                rec: &mut rec,
                during: Box::new(move |r| {
                    profile(p, r, "/users/5/profile", NO_BANNER);
                }),
            };
            timer(p, &mut h);
        }
        // Only the refresh after the download, no `refresh(0)` from the profile.
        assert_eq!(
            rec.scheduled,
            vec![(0, TAG.to_string()), (REFRESH_MS, TAG.to_string())]
        );
    }

    #[test]
    fn failures_retry_and_a_late_switch_on_fetches() {
        let pictures = hooked();
        let p = Usrbg::with_pictures(pictures.clone());
        let mut h = Rec::default();
        let (v, _) = profile(&p, &mut h, "/users/5/profile", r#"{"user":{"id":"5"}}"#);
        assert_eq!(v, Verdict::Pass);
        assert_eq!(h.scheduled, vec![(0, TAG.to_string())]);
        timer(&p, &mut h);
        assert_eq!(h.scheduled[1], (RETRY_MS, TAG.to_string()));
        // Only one timer at a time.
        profile(&p, &mut h, "/users/5/profile", r#"{"user":{"id":"5"}}"#);
        assert_eq!(h.scheduled.len(), 2);
        // A list in another shape is a failure too.
        let mut h = Rec::default().answer_fetch("GET", API_URL, 200, r#"{"users":[]}"#);
        let p = Usrbg::with_pictures(pictures.clone());
        ev(&p, &mut h, "READY", r#"{"op":0,"t":"READY","d":{}}"#);
        timer(&p, &mut h);
        assert_eq!(h.scheduled[1], (RETRY_MS, TAG.to_string()));
        assert!(pictures.is_empty());
    }

    #[test]
    fn helpers() {
        let list = List::parse(&j(LIST)).unwrap();
        assert_eq!(list.users.len(), 3, "a key that is no user id is skipped");
        assert_eq!(list.image_url(5).as_deref(), Some(URL5));
        assert_eq!(list.image_url(7), None);
        assert_eq!(profile_user("GET", "/users/@me/profile", None), None);
        assert_eq!(profile_user("GET", "/users/5/profile", None), Some(5));
        assert_eq!(profile_user("PATCH", "/users/5/profile", None), None);
        assert_eq!(profile_user("GET", "/users/5/notes", None), None);
        assert!(!own_banner(Some(&Val::Str(STAND_IN.into()))));
        // The client builds an animated banner only for an `a_` hash (#987).
        assert!(STAND_IN.starts_with("a_"));
        assert!(!own_banner(Some(&Val::Null)));
        assert!(own_banner(Some(&Val::Str("abc".into()))));
    }

    #[test]
    fn a_refresh_lost_while_the_plugin_was_off_is_asked_for_again() {
        let (p, mut h, _) = loaded();
        profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        assert_eq!(h.scheduled.len(), 2);
        let lost = Instant::now().checked_sub(LOST + Duration::from_secs(1));
        p.state.lock().pending = lost;
        let (v, _) = profile(&p, &mut h, "/users/5/profile", NO_BANNER);
        assert_eq!(v, Verdict::Changed, "the old list serves meanwhile");
        assert_eq!(h.scheduled[2..], [(0, TAG.to_string())]);
    }
}
