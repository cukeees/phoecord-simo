//! ReviewDB: read the reviews people left on a user's profile (Vencord: ReviewDB), data part.
//!
//! Ported from Vencord `src/plugins/reviewDB/` (GPL-3.0-or-later, Copyright (c) 2022 Vendicated
//! and contributors). Vencord shows a reviews section on profiles, read from
//! `https://manti.vendicated.dev/api/reviewdb/users/{id}/reviews` (50 per page, `offset`, the
//! `flags` bit 2 hides the "be respectful" notice when `showWarning` is off), and lets you write,
//! vote on, report and delete reviews after authorizing with ReviewDB.
//!
//! Here: `/phoecord reviews user:<id or mention> [page]` reads the same list through
//! `Host::fetch_with` and shows it as a message only you see: who wrote it, when (unless
//! `hideTimestamps`), and the text; reviews by people you blocked on Discord are left out with
//! `hideBlockedUsers` (default on; your blocked list comes from `GET /users/@me/relationships`).
//! An answer longer than Discord's 2000 characters is cut.
//!
//! Profile section (2.4.23): when the client loads a profile (`GET /users/{id}/profile`), the
//! first page of that user's reviews is read on a timer (not in the answer's path, so the profile
//! is not held up) and kept in [`shared_reviews`], the last 256 users. The loader's profile hook
//! (`ui::profile`, task 2.3.14) shows them in the ReviewDB section. The same settings apply;
//! blocked users come from `READY` and the `RELATIONSHIP_*` events here, so no extra Discord call
//! is made. A user is asked for again after ten minutes at the earliest.
//!
//! Menu: "View Reviews" in a user's menu opens the first page of their reviews in a window, as
//! Vencord's does (read again when the kept ones are older than ten minutes).
//!
//! Not ported: writing, voting, reporting and deleting, and `notifyReviews`. They need the
//! ReviewDB token in an `Authorization` header, which `Host::fetch_with` refuses.

use crate::commands::{Kept, Subcommand, invocation, is_interaction, kept_answer, snowflake_arg};
use crate::state::{Bounded, dispatch_data};
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton, ModalItem, Plugin,
    TIMER_EVENT, UiEvent, Val, Verdict,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

pub const PLUGIN_ID: &str = "review_db";
/// "View Reviews" in a user's menu.
pub const MENU_REVIEWS: &str = "view_reviews";
const WINDOW: &str = "reviews";
/// Reviews the window shows: two parts each, within a window's
/// [`MAX_PARTS`](phoecord_core::modal::MAX_PARTS).
const WINDOW_REVIEWS: usize = 15;
/// Characters of one review in the window.
const WINDOW_TEXT: usize = 1000;
const SUB: &str = "reviews";
const HOST: &str = "manti.vendicated.dev";
const PER_PAGE: u64 = 50;
/// Vencord's `WarningFlag`: leave out the "be respectful" notice.
const WARNING_FLAG: i64 = 0b10;
/// Review type of ReviewDB's own notices.
const SYSTEM: i64 = 3;
/// Relationship type "blocked".
const BLOCKED: i64 = 2;
const MAX_LEN: usize = 2000;
/// Users whose reviews [`Reviews`] keeps.
const KEPT_USERS: usize = 256;
/// How long a user's fetched reviews are not asked for again.
const FRESH: Duration = Duration::from_secs(10 * 60);
/// Timer tag of a profile fetch: `profile:<user id>`.
const PROFILE_TAG: &str = "profile:";

/// One review as the profile section shows it. `author` and `text` are other people's words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileReview {
    pub author: String,
    pub text: String,
}

#[derive(Default)]
struct Model {
    users: Option<Bounded<u64, (Instant, Vec<ProfileReview>)>>,
}

/// The reviews of the profiles the client opened, which the loader's profile hook reads.
#[derive(Default)]
pub struct Reviews(Mutex<Model>);

impl Reviews {
    fn lock(&self) -> MutexGuard<'_, Model> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `user`'s reviews: `None` while not fetched (or the fetch failed), an empty list for none.
    pub fn user(&self, user: u64) -> Option<Vec<ProfileReview>> {
        self.lock()
            .users
            .as_ref()?
            .get(&user)
            .map(|(_, r)| r.clone())
    }

    fn fresh(&self, user: u64) -> bool {
        self.lock()
            .users
            .as_ref()
            .and_then(|u| u.get(&user))
            .is_some_and(|(at, _)| at.elapsed() < FRESH)
    }

    /// Keeps `reviews` as `user`'s, fetched now.
    pub fn set(&self, user: u64, reviews: Vec<ProfileReview>) {
        self.lock()
            .users
            .get_or_insert_with(|| Bounded::new(KEPT_USERS))
            .insert(user, (Instant::now(), reviews));
    }
}

/// The model the built-in plugin fills, which a UI hook in the same process reads.
pub fn shared_reviews() -> Arc<Reviews> {
    static SHARED: OnceLock<Arc<Reviews>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

pub struct ReviewDb {
    manifest: Manifest,
    kept: Kept,
    model: Arc<Reviews>,
    /// Users you blocked, from the gateway, by account.
    blocked: Mutex<HashMap<Option<u64>, HashSet<u64>>>,
}

impl ReviewDb {
    pub fn new() -> ReviewDb {
        ReviewDb {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "ReviewDB",
                    env!("CARGO_PKG_VERSION"),
                    "Read the reviews people left on a user with /phoecord reviews",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("ReviewDB".into());
                m.fetch = vec![HOST.into()];
                m.menu = vec![
                    MenuEntry::new(MENU_REVIEWS, "review_db-menu")
                        .with_icon("WindowLaunch")
                        .in_menu(MenuKind::User),
                ];
                m
            },
            kept: Kept::default(),
            model: shared_reviews(),
            blocked: Mutex::default(),
        }
    }

    /// A plugin that fills `model` instead of the shared one (tests).
    pub fn with_model(model: Arc<Reviews>) -> ReviewDb {
        ReviewDb {
            model,
            ..ReviewDb::new()
        }
    }

    fn blocked(&self) -> MutexGuard<'_, HashMap<Option<u64>, HashSet<u64>>> {
        self.blocked.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn track(&self, me: Option<u64>, name: &str, d: &Val) {
        let user = |r: &Val| r.id_at(&["id"]).or_else(|| r.id_at(&["user", "id"]));
        let mut blocked = self.blocked();
        let blocked = blocked.entry(me).or_default();
        match name {
            "READY" => {
                blocked.clear();
                for r in d.get("relationships").map(Val::as_list).unwrap_or_default() {
                    if r.get("type").and_then(Val::as_i64) == Some(BLOCKED)
                        && let Some(u) = user(r)
                    {
                        blocked.insert(u);
                    }
                }
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
                if let Some(u) = user(d) {
                    if d.get("type").and_then(Val::as_i64) == Some(BLOCKED) {
                        blocked.insert(u);
                    } else {
                        blocked.remove(&u);
                    }
                }
            }
            "RELATIONSHIP_REMOVE" => {
                if let Some(u) = user(d) {
                    blocked.remove(&u);
                }
            }
            _ => {}
        }
    }

    /// "View Reviews": the first page of `user`'s reviews in a window, or why there is none.
    fn show(&self, host: &mut dyn Host, user: u64) {
        let kept = self.model.fresh(user).then(|| self.model.user(user));
        let reviews = match kept.flatten() {
            Some(reviews) => Ok(reviews),
            None => self
                .fetch_profile(host, user)
                .map(|()| self.model.user(user).unwrap_or_default()),
        };
        let title = host.t("review_db-menu", &[]);
        let mut window = Modal::new(WINDOW, title.clone());
        match &reviews {
            Err(why) => window = window.with(ModalItem::Alert(host.t(why, &[]))),
            Ok(none) if none.is_empty() => {
                window = window.with(ModalItem::Muted(host.t("review_db-none", &[])));
            }
            Ok(some) => {
                for r in some.iter().take(WINDOW_REVIEWS) {
                    window = window
                        .with(ModalItem::Muted(r.author.clone()))
                        .with(ModalItem::Text(
                            r.text.chars().take(WINDOW_TEXT).collect::<String>(),
                        ));
                }
                if some.len() > WINDOW_REVIEWS {
                    let count = (some.len() - WINDOW_REVIEWS).to_string();
                    window = window.with(ModalItem::Muted(host.t(
                        "review_db-more",
                        &[("count", &count), ("user", &user.to_string())],
                    )));
                }
            }
        }
        let window = window.button(ModalButton::new("close", host.t("review_db-close", &[])));
        // No window on this host: what it would say, short.
        let said = match &window.body[..] {
            [ModalItem::Alert(t) | ModalItem::Muted(t)] => t.clone(),
            _ => reviews
                .iter()
                .flatten()
                .take(3)
                .map(|r| format!("{}: {}", r.author, r.text))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        if host.open_modal(window).is_err() {
            host.notify(&title, &said);
        }
    }

    /// Reads the first page of `user`'s reviews into the model; the text that says why not, else.
    fn fetch_profile(&self, host: &mut dyn Host, user: u64) -> Result<(), &'static str> {
        let mut url = format!("https://{HOST}/api/reviewdb/users/{user}/reviews?limit={PER_PAGE}");
        if !flag(host, "showWarning", true) {
            url.push_str(&format!("&flags={WARNING_FLAG}"));
        }
        let data = match host.fetch_with("GET", &url, &[("Accept", "application/json")], None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(b),
                ..
            }) => b,
            Ok(HostResponse { status: 429, .. }) => return Err("review_db-too-fast"),
            _ => return Err("review_db-failed"),
        };
        let hide = flag(host, "hideBlockedUsers", true);
        let blocked = self
            .blocked()
            .get(&host.self_id())
            .cloned()
            .unwrap_or_default();
        let reviews = if data.get("hasOptedOut").and_then(Val::as_bool) == Some(true) {
            Vec::new()
        } else {
            data.get("reviews")
                .map(Val::as_list)
                .unwrap_or_default()
                .iter()
                .filter(|r| {
                    !hide
                        || r.get("sender")
                            .and_then(|s| s.id_at(&["discordID"]))
                            .is_none_or(|id| !blocked.contains(&id))
                })
                .map(|r| ProfileReview {
                    author: r
                        .str_at(&["sender", "username"])
                        .filter(|n| !n.is_empty())
                        .unwrap_or("?")
                        .to_string(),
                    text: r.str_at(&["comment"]).unwrap_or("").to_string(),
                })
                .collect()
        };
        self.model.set(user, reviews);
        Ok(())
    }

    /// `/phoecord reviews`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        kept_answer(
            PLUGIN_ID,
            SUB,
            "Read the ReviewDB reviews of a user",
            &self.kept,
        )
        .option("user", "User id or mention", true)
        .option("page", "Page, 50 reviews each (default 1)", false)
        .boxed()
    }
}

impl Default for ReviewDb {
    fn default() -> Self {
        Self::new()
    }
}

fn flag(host: &dyn Host, key: &str, default: bool) -> bool {
    host.setting(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

/// Ids of the users you blocked on Discord; empty when the list cannot be read.
fn blocked(host: &mut dyn Host) -> Vec<String> {
    match host.rest("GET", "/users/@me/relationships", None) {
        Ok(HostResponse {
            status: 200..=299,
            body: Some(list),
            ..
        }) => list
            .as_list()
            .iter()
            .filter(|r| r.get("type").and_then(Val::as_i64) == Some(BLOCKED))
            .filter_map(|r| crate::presence::text(r, "id"))
            .collect(),
        _ => Vec::new(),
    }
}

fn line(host: &dyn Host, review: &Val, timestamps: bool) -> String {
    let comment = review.str_at(&["comment"]).unwrap_or("").replace('\n', " ");
    if review.get("type").and_then(Val::as_i64) == Some(SYSTEM) {
        return host.t("review_db-notice", &[("text", &comment)]);
    }
    let who = review
        .get("sender")
        .and_then(|s| crate::presence::text(s, "discordID"))
        .filter(|id| !id.is_empty() && id != "0")
        .map(|id| format!("<@{id}>"))
        .or_else(|| review.str_at(&["sender", "username"]).map(str::to_string))
        .unwrap_or_else(|| "?".into());
    let when = review
        .get("timestamp")
        .and_then(Val::as_i64)
        .filter(|t| timestamps && *t > 0)
        .map(|t| format!(" <t:{t}:R>"))
        .unwrap_or_default();
    host.t(
        "review_db-line",
        &[("who", &who), ("when", &when), ("text", &comment)],
    )
}

fn run(host: &mut dyn Host, user: u64, page: u64) -> String {
    let mut url = format!("https://{HOST}/api/reviewdb/users/{user}/reviews?limit={PER_PAGE}");
    if !flag(host, "showWarning", true) {
        url.push_str(&format!("&flags={WARNING_FLAG}"));
    }
    if page > 1 {
        url.push_str(&format!("&offset={}", (page - 1) * PER_PAGE));
    }
    let data = match host.fetch_with("GET", &url, &[("Accept", "application/json")], None) {
        Ok(HostResponse {
            status: 200..=299,
            body: Some(b),
            ..
        }) => b,
        // Vencord's own words for these two.
        Ok(HostResponse { status: 429, .. }) => return host.t("review_db-too-fast", &[]),
        Ok(_) | Err(_) => return host.t("review_db-failed", &[]),
    };
    if data.get("hasOptedOut").and_then(Val::as_bool) == Some(true) {
        return host.t("review_db-opted-out", &[]);
    }
    let hide: Vec<String> = if flag(host, "hideBlockedUsers", true) {
        blocked(host)
    } else {
        Vec::new()
    };
    let timestamps = !flag(host, "hideTimestamps", false);
    let reviews: Vec<String> = data
        .get("reviews")
        .map(Val::as_list)
        .unwrap_or_default()
        .iter()
        .filter(|r| {
            r.get("sender")
                .and_then(|s| crate::presence::text(s, "discordID"))
                .is_none_or(|id| !hide.contains(&id))
        })
        .map(|r| line(host, r, timestamps))
        .collect();
    let count = data
        .get("reviewCount")
        .and_then(Val::as_i64)
        .unwrap_or(0)
        .to_string();
    let mut out = host.t(
        "review_db-header",
        &[("user", &format!("<@{user}>")), ("count", &count)],
    );
    if reviews.is_empty() {
        out.push('\n');
        out.push_str(&host.t("review_db-none", &[]));
    }
    let more = (data.get("hasNextPage").and_then(Val::as_bool) == Some(true)).then(|| {
        host.t(
            "review_db-next",
            &[
                ("user", &user.to_string()),
                ("page", &(page + 1).to_string()),
            ],
        )
    });
    let cut = host.t("review_db-cut", &[]);
    let tail = more.as_deref().unwrap_or("");
    for r in reviews {
        if out.chars().count() + r.chars().count() + tail.chars().count() + cut.chars().count() + 3
            > MAX_LEN
        {
            out.push('\n');
            out.push_str(&cut);
            break;
        }
        out.push('\n');
        out.push_str(&r);
    }
    if let Some(m) = more {
        out.push('\n');
        out.push_str(&m);
    }
    out
}

fn is_relationship(name: &str) -> bool {
    matches!(
        name,
        "READY" | "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" | "RELATIONSHIP_REMOVE"
    )
}

/// The user of `GET /users/{id}/profile` (any query string; not `@me`, your own reviews are in
/// your own profile's section only when opened by id).
fn profile_user(method: &str, route: &str) -> Option<u64> {
    if method != "GET" {
        return None;
    }
    route
        .trim_end_matches('/')
        .strip_prefix("/users/")?
        .strip_suffix("/profile")?
        .parse()
        .ok()
}

impl Plugin for ReviewDb {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => is_interaction(method, route),
            EventKind::RestResponse { method, route } => profile_user(method, route).is_some(),
            EventKind::Dispatch { name } => *name == TIMER_EVENT || is_relationship(name),
            EventKind::Ui { name } => *name == "user_menu_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_REVIEWS,
                user_id,
                ..
            }) => {
                self.show(host, user_id);
                return Verdict::Pass;
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                ..
            } => {
                if let Some(user) = profile_user(method, route)
                    && !self.model.fresh(user)
                {
                    let _ = host.schedule(0, &format!("{PROFILE_TAG}{user}"));
                }
                return Verdict::Pass;
            }
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                let user = payload
                    .str_at(&["d", "tag"])
                    .or_else(|| payload.str_at(&["tag"]))
                    .and_then(|t| t.strip_prefix(PROFILE_TAG))
                    .and_then(|u| u.parse().ok());
                if let Some(user) = user
                    && !self.model.fresh(user)
                {
                    // A profile without its reviews is asked for again when it is next opened.
                    let _ = self.fetch_profile(host, user);
                }
                return Verdict::Pass;
            }
            Event::Dispatch { name, payload, .. } => {
                self.track(host.self_id(), name, dispatch_data(payload));
                return Verdict::Pass;
            }
            _ => {}
        }
        if let Event::RestRequest {
            method,
            route,
            body: Some(body),
        } = event
            && is_interaction(method, route)
            && let Some(inv) = invocation(body)
            && inv.sub == SUB
        {
            let page = inv.get("page").and_then(|p| p.parse::<u64>().ok());
            let answer = match (
                inv.get("user").and_then(snowflake_arg),
                inv.get("page"),
                page,
            ) {
                (None, _, _) => host.t("review_db-bad-user", &[]),
                (Some(_), Some(_), None | Some(0)) => host.t("review_db-bad-page", &[]),
                (Some(user), _, page) => run(host, user, page.unwrap_or(1)),
            };
            *self.kept.lock() = Some(answer);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    const URL: &str = "https://manti.vendicated.dev/api/reviewdb/users/5/reviews?limit=50";
    const PAGE: &str = r#"{"reviewCount":3,"hasNextPage":true,"hasOptedOut":false,"reviews":[
        {"id":0,"type":3,"comment":"Be respectful.","timestamp":0,"sender":{"discordID":"1134864775000629298","username":"ReviewDB"}},
        {"id":1,"type":0,"comment":"nice\nperson","timestamp":1700000000,"sender":{"discordID":"7","username":"ann"}},
        {"id":2,"type":0,"comment":"spam","timestamp":1700000001,"sender":{"discordID":"8","username":"bob"}}]}"#;

    fn run(p: &ReviewDb, h: &mut Rec, opts: &str) -> String {
        let mut body = j(&format!(
            r#"{{"type":2,"channel_id":"9","data":{{"name":"phoecord","options":[{{"type":1,"name":"reviews","options":[{opts}]}}]}}}}"#
        ));
        p.on_event(
            h,
            Event::RestRequest {
                method: "POST",
                route: "/interactions",
                body: Some(&mut body),
            },
        );
        p.command().run(h, &Args { options: vec![] })
    }

    #[test]
    fn lists_reviews_without_blocked_authors() {
        let p = ReviewDb::new();
        let mut h = Rec::default().answer_fetch("GET", URL, 200, PAGE).answer(
            "GET",
            "/users/@me/relationships",
            200,
            r#"[{"id":"8","type":2},{"id":"7","type":1}]"#,
        );
        let out = run(&p, &mut h, r#"{"type":3,"name":"user","value":"<@5>"}"#);
        assert_eq!(
            out,
            "**Reviews of <@5>: 3**\n-# Be respectful.\n<@7> <t:1700000000:R>: nice person\n\
             More: `/phoecord reviews user:5 page:2`"
        );
        assert_eq!(
            h.fetch_calls[0].1,
            vec![("Accept".to_string(), "application/json".to_string())]
        );
    }

    #[test]
    fn settings_pages_and_opt_out() {
        let p = ReviewDb::new();
        let mut h = Rec::default()
            .with("showWarning", Val::Bool(false))
            .with("hideTimestamps", Val::Bool(true))
            .with("hideBlockedUsers", Val::Bool(false))
            .answer_fetch(
                "GET",
                &format!("{URL}&flags=2&offset=50"),
                200,
                r#"{"reviewCount":1,"reviews":[{"id":1,"comment":"ok","timestamp":5,"sender":{"discordID":"7"}}]}"#,
            );
        let out = run(
            &p,
            &mut h,
            r#"{"type":3,"name":"user","value":"5"},{"type":3,"name":"page","value":"2"}"#,
        );
        assert_eq!(out, "**Reviews of <@5>: 1**\n<@7>: ok");
        assert!(h.rest_calls.is_empty(), "no blocked list needed");
        let mut h = Rec::default().answer_fetch("GET", URL, 200, r#"{"hasOptedOut":true}"#);
        assert!(run(&p, &mut h, r#"{"type":3,"name":"user","value":"5"}"#).contains("opted out"));
    }

    #[test]
    fn errors_and_long_lists() {
        let p = ReviewDb::new();
        let mut h = Rec::default().answer_fetch("GET", URL, 429, "{}");
        assert!(run(&p, &mut h, r#"{"type":3,"name":"user","value":"5"}"#).contains("too fast"));
        assert!(run(&p, &mut h, r#"{"type":3,"name":"user","value":"bob"}"#).contains("user id"));
        assert!(
            run(
                &p,
                &mut h,
                r#"{"type":3,"name":"user","value":"5"},{"type":3,"name":"page","value":"0"}"#
            )
            .contains("page")
        );
        let many: Vec<String> = (0..60)
            .map(|i| {
                format!(
                    r#"{{"id":{i},"comment":"{}","timestamp":0,"sender":{{"discordID":"7"}}}}"#,
                    "x".repeat(60)
                )
            })
            .collect();
        let mut h = Rec::default().answer_fetch(
            "GET",
            URL,
            200,
            &format!(
                r#"{{"reviewCount":60,"hasNextPage":true,"reviews":[{}]}}"#,
                many.join(",")
            ),
        );
        let out = run(&p, &mut h, r#"{"type":3,"name":"user","value":"5"}"#);
        assert!(out.chars().count() <= MAX_LEN, "{}", out.len());
        assert!(out.contains("(cut") && out.ends_with("page:2`"), "{out}");
    }

    fn view(p: &ReviewDb, h: &mut Rec) {
        let click = UiEvent::UserMenuAction {
            entry: MENU_REVIEWS,
            user_id: 5,
            guild_id: None,
            channel_id: None,
        };
        assert!(p.wants(&EventKind::Ui { name: click.name() }));
        p.on_event(h, Event::Ui(click));
    }

    #[test]
    fn view_reviews_opens_a_window_and_reads_them_once() {
        let p = ReviewDb::with_model(Arc::default());
        let mut h = Rec {
            draws_modals: true,
            ..Rec::default()
        }
        .answer_fetch("GET", URL, 200, PAGE);
        view(&p, &mut h);
        let window = &h.modals[0];
        assert_eq!(
            (window.id.as_str(), window.title.as_str()),
            (WINDOW, "View Reviews")
        );
        assert_eq!(window.body.len(), 6, "an author and a text each");
        assert_eq!(window.body[2], ModalItem::Muted("ann".into()));
        assert_eq!(window.body[3], ModalItem::Text("nice\nperson".into()));
        view(&p, &mut h);
        assert_eq!((h.modals.len(), h.fetch_calls.len()), (2, 1), "kept");
        // Where no window is drawn, a notification says it.
        let mut h = Rec::default();
        view(&p, &mut h);
        assert!(h.notes[0].1.contains("ann: nice"), "{:?}", h.notes);
    }

    #[test]
    fn view_reviews_says_when_there_are_none_too_many_or_no_answer() {
        let window = |status, page: &str| {
            let mut h = Rec {
                draws_modals: true,
                ..Rec::default()
            }
            .answer_fetch("GET", URL, status, page);
            view(&ReviewDb::with_model(Arc::default()), &mut h);
            let window = h.modals.remove(0);
            window.check().unwrap();
            window
        };
        let none = window(200, r#"{"reviews":[]}"#);
        assert_eq!(none.body, [ModalItem::Muted("No reviews yet.".into())]);
        let busy = window(429, "{}");
        assert!(matches!(&busy.body[..], [ModalItem::Alert(t)] if t.contains("too fast")));
        let many: Vec<String> = (0..50)
            .map(|_| {
                let text = "x".repeat(5000);
                format!(r#"{{"comment":"{text}","sender":{{"username":"ann"}}}}"#)
            })
            .collect();
        let many = window(200, &format!(r#"{{"reviews":[{}]}}"#, many.join(",")));
        assert!(
            matches!(many.body.last(), Some(ModalItem::Muted(t)) if t.contains("35")),
            "{:?}",
            many.body.last()
        );
    }

    #[test]
    fn a_second_login_keeps_the_first_accounts_blocked() {
        let p = ReviewDb::with_model(Arc::new(Reviews::default()));
        for (me, theirs) in [(1, "8"), (2, "9")] {
            let ready = format!(r#"{{"relationships":[{{"id":"{theirs}","type":2}}]}}"#);
            p.track(Some(me), "READY", &j(&ready));
        }
        let blocked = p.blocked();
        assert_eq!(blocked[&Some(1)], HashSet::from([8]));
        assert_eq!(blocked[&Some(2)], HashSet::from([9]));
    }

    #[test]
    fn profiles_fill_the_model_on_a_timer() {
        let model = Arc::new(Reviews::default());
        let p = ReviewDb::with_model(model.clone());
        let mut h = Rec::default().answer_fetch("GET", URL, 200, PAGE);
        let mut ready = j(r#"{"op":0,"t":"READY","d":{"relationships":[{"id":"8","type":2}]}}"#);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "READY",
                payload: &mut ready,
                extra: &mut Vec::new(),
            },
        );
        let mut body = j(r#"{"user":{"id":"5"}}"#);
        p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/users/5/profile",
                status: 200,
                body: &mut body,
            },
        );
        assert!(h.fetch_calls.is_empty(), "not in the answer's path");
        assert_eq!(h.scheduled, vec![(0, "profile:5".to_string())]);
        assert_eq!(model.user(5), None);
        let mut timer = Rec::timer_frame("profile:5");
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut timer,
                extra: &mut Vec::new(),
            },
        );
        let got = model.user(5).unwrap();
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].author, "ReviewDB");
        assert_eq!(
            got[1],
            ProfileReview {
                author: "ann".into(),
                text: "nice\nperson".into()
            }
        );
        // Fresh: no second fetch within ten minutes.
        p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/users/5/profile",
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(h.scheduled.len(), 1);
        assert_eq!(profile_user("GET", "/users/@me/profile"), None);
        assert_eq!(profile_user("POST", "/users/5/profile"), None);
    }
}
