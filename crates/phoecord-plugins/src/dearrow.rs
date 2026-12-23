//! Dearrow: calmer titles and thumbnails on YouTube embeds, from DeArrow (Vencord: Dearrow).
//!
//! Ported from Vencord `src/plugins/dearrow/index.tsx` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; author Ven). Vencord rewrites the embed when it is shown; here the
//! message is rewritten on its way to the client: `MESSAGE_CREATE` / `MESSAGE_UPDATE` and the
//! answer of `GET /channels/{id}/messages`. For an embed of provider `YouTube` whose video URL is
//! `https://www.youtube.com/embed/<id>`, `https://sponsor.ajay.app/api/branding?videoID=<id>` is
//! asked; the first title (if its votes are not negative) replaces `title`, and the first
//! thumbnail (votes not negative, not the original) replaces `thumbnail.proxy_url`.
//!
//! Settings, with Vencord's names: `replaceElements` (`0` titles and thumbnails, `3` on the settings
//! page; `1` titles only, the default here; `2` thumbnails only) and `dearrowByDefault` (default `true`). Vencord's toggle
//! button is Phase 2, so with `dearrowByDefault = false` there is nothing to switch with and
//! embeds are left alone. `hideButton` has nothing to hide.
//!
//! Privacy and cost: DeArrow learns the ids of the videos in the messages you receive. Answers are
//! kept in memory, and at most [`MAX_LOOKUPS`] new videos are asked about per event, because the
//! event waits for them. A gateway message does not wait: it goes on as it is and gets its title in
//! a `MESSAGE_UPDATE` once DeArrow has answered ([`crate::late`]). After a failed lookup DeArrow is not asked again for [`PAUSE`], so an
//! unreachable service does not hold up every message with a YouTube link.
//!
//! Unlike Vencord, the default of `replaceElements` is `1`: thumbnails come from
//! `dearrow-thumb.ajay.app`, which Vencord allows in the client's content security policy and
//! PhoeCord does not, so they may not show. Unverified against a live client; set
//! `replaceElements = 0` to try.

use crate::late::{self, Late};
use crate::state::{Shared, dispatch_data_mut};
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const API_HOST: &str = "sponsor.ajay.app";
/// New videos looked up for one event.
const MAX_LOOKUPS: usize = 3;
/// Videos whose answer is remembered.
const CACHE_LIMIT: usize = 500;
/// The pause between two rounds of [`MAX_LOOKUPS`] for the messages that wait.
const NEXT_MS: u64 = 1000;
const PLUGIN_ID: &str = "dearrow";
/// How long DeArrow is left alone after a failed lookup.
const PAUSE: Duration = Duration::from_secs(5 * 60);

/// What DeArrow offers for a video.
#[derive(Clone, Debug, Default, PartialEq)]
struct Branding {
    title: Option<String>,
    thumbnail: Option<String>,
}

#[derive(Default)]
struct Cache {
    by_id: HashMap<String, Branding>,
    order: VecDeque<String>,
    /// No lookups until then: the last one failed.
    paused_until: Option<Instant>,
}

impl Cache {
    fn insert(&mut self, id: String, branding: Branding) {
        if self.by_id.insert(id.clone(), branding).is_none() {
            self.order.push_back(id);
        }
        while self.order.len() > CACHE_LIMIT {
            if let Some(old) = self.order.pop_front() {
                self.by_id.remove(&old);
            }
        }
    }
}

pub struct Dearrow {
    manifest: Manifest,
    cache: Shared<Cache>,
    late: Arc<Late>,
}

impl Dearrow {
    pub fn new() -> Dearrow {
        Dearrow {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "Dearrow",
                    env!("CARGO_PKG_VERSION"),
                    "Less sensational YouTube embed titles and thumbnails (DeArrow)",
                );
                m.authors = vec!["Ven".into()];
                m.vencord = Some("Dearrow".into());
                m.fetch = vec![API_HOST.into()];
                m
            },
            cache: Shared::default(),
            late: late::shared(),
        }
    }
}

impl Default for Dearrow {
    fn default() -> Self {
        Self::new()
    }
}

fn is_history(method: &str, route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    method == "GET" && matches!(seg.as_slice(), ["channels", _, "messages"])
}

fn is_message_event(name: &str) -> bool {
    matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
}

/// A string in any gateway shape (JSON string, ETF atom or binary).
fn text(v: &Val) -> Option<&str> {
    match v {
        Val::Bin(b) | Val::Charlist(b) => std::str::from_utf8(b).ok(),
        v => v.as_str(),
    }
}

/// A new string shaped like the one it replaces.
fn shaped(old: &Val, new: &str) -> Val {
    match old {
        Val::Bin(_) => Val::Bin(new.as_bytes().to_vec()),
        v => v.str_like(new),
    }
}

/// The video id of a YouTube embed, as Vencord's regex finds it.
fn video_id(embed: &Val) -> Option<String> {
    if text(embed.at(&["provider", "name"])?)? != "YouTube" {
        return None;
    }
    let url = text(embed.at(&["video", "url"])?)?;
    let rest = url.split("https://www.youtube.com/embed/").nth(1)?;
    let id: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        .take(11)
        .collect();
    (id.len() == 11).then_some(id)
}

/// The YouTube videos in the embeds of `message`.
fn videos(message: &Val) -> impl Iterator<Item = String> + '_ {
    let embeds = message.get("embeds").map(Val::as_list).unwrap_or_default();
    embeds.iter().filter_map(video_id)
}

/// DeArrow marks words it must not re-capitalise with `>`; Vencord removes the mark:
/// `/(^|\s)>(\S)/g` becomes `$1$2`.
fn clean_title(title: &str) -> String {
    let chars: Vec<char> = title.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let at_word_start = i == 0 || chars[i - 1].is_whitespace();
        let marks_a_word = chars.get(i + 1).is_some_and(|n| !n.is_whitespace());
        if !(c == '>' && at_word_start && marks_a_word) {
            out.push(c);
        }
    }
    out
}

/// What the branding answer offers, by Vencord's rules.
fn branding(video: &str, answer: &Val) -> Branding {
    let first = |key: &str| answer.get(key).and_then(|l| l.as_list().first());
    let voted = |v: &&Val| v.get("votes").and_then(Val::as_i64).is_some_and(|n| n >= 0);
    let title = first("titles")
        .filter(voted)
        .and_then(|t| t.str_at(&["title"]))
        .map(clean_title);
    let thumbnail = first("thumbnails")
        .filter(voted)
        .filter(|t| t.get("original").and_then(Val::as_bool) != Some(true))
        .and_then(|t| match t.get("timestamp")? {
            Val::Int(n) => Some(n.to_string()),
            Val::Float(f) if f.is_finite() => Some(f.to_string()),
            _ => None,
        })
        .map(|time| {
            format!(
                "https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID={video}&time={time}"
            )
        });
    Branding { title, thumbnail }
}

#[derive(Clone, Copy)]
struct Replace {
    titles: bool,
    thumbnails: bool,
}

fn what_to_replace(host: &dyn Host) -> Option<Replace> {
    if host.setting("dearrowByDefault").and_then(|v| v.as_bool()) == Some(false) {
        return None;
    }
    let choice = host
        .setting("replaceElements")
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    Some(Replace {
        titles: choice != 2,
        thumbnails: choice != 1,
    })
}

impl Dearrow {
    /// The cached or fetched branding; `None` when it could not be had (not remembered, but
    /// DeArrow is paused for [`PAUSE`]).
    fn lookup(&self, host: &mut dyn Host, id: &str, budget: &mut usize) -> Option<Branding> {
        {
            let cache = self.cache.lock();
            if let Some(known) = cache.by_id.get(id) {
                return Some(known.clone());
            }
            if cache.paused_until.is_some_and(|t| Instant::now() < t) {
                return None;
            }
        }
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let url = format!("https://{API_HOST}/api/branding?videoID={id}");
        let found = match host.fetch("GET", &url, None) {
            Ok(r) if r.status == 200 => branding(id, r.body.as_ref()?),
            // DeArrow knows nothing about this video.
            Ok(r) if r.status == 404 => Branding::default(),
            Ok(r) => {
                host.log(&format!("DeArrow answered {}", r.status));
                self.pause();
                *budget = 0;
                return None;
            }
            Err(e) => {
                host.log(&format!("DeArrow: {e}"));
                // Do not wait for an unreachable service once per video.
                self.pause();
                *budget = 0;
                return None;
            }
        };
        self.cache.lock().insert(id.to_string(), found.clone());
        Some(found)
    }

    fn pause(&self) {
        self.cache.lock().paused_until = Some(Instant::now() + PAUSE);
    }

    /// Whether DeArrow can be asked about a video of `message` now.
    fn has_unknown(&self, message: &Val) -> bool {
        let cache = self.cache.lock();
        cache.paused_until.is_none_or(|t| Instant::now() >= t)
            && videos(message).any(|id| !cache.by_id.contains_key(&id))
    }

    /// The timer: asks for the videos of the messages that wait, and gives the client what came.
    fn look_up_late(&self, host: &mut dyn Host) {
        let replace = what_to_replace(host);
        let mut budget = MAX_LOOKUPS;
        let mut left = false;
        // All lookups first: what is sent leaves only after this whole round, and by then the
        // client may have got a newer version of a message settled before a slow lookup.
        let waiting = self.late.of(host, PLUGIN_ID);
        if replace.is_some() {
            for video in waiting.iter().flat_map(|(_, message)| videos(message)) {
                self.lookup(host, &video, &mut budget);
            }
        }
        for (id, _) in waiting {
            self.late.settle(PLUGIN_ID, id, |message| {
                let Some(replace) = replace else { return false };
                // No budget: only what is known by now.
                if self.message(host, message, replace, &mut 0) {
                    host.emit_dispatch(late::update(message, &["embeds"]));
                }
                let more = self.has_unknown(message);
                left |= more;
                more
            });
        }
        if left {
            self.late.come_back(host, PLUGIN_ID, NEXT_MS);
        }
    }

    /// Rewrite the YouTube embeds of one message.
    fn message(
        &self,
        host: &mut dyn Host,
        message: &mut Val,
        replace: Replace,
        budget: &mut usize,
    ) -> bool {
        let Some(embeds) = message.get_mut("embeds").and_then(Val::as_list_mut) else {
            return false;
        };
        let mut changed = false;
        for embed in embeds {
            let Some(id) = video_id(embed) else {
                continue;
            };
            let Some(found) = self.lookup(host, &id, budget) else {
                continue;
            };
            if replace.titles
                && let Some(title) = &found.title
                && let Some(slot) = embed.get_mut("title")
            {
                *slot = shaped(slot, title);
                changed = true;
            }
            if replace.thumbnails
                && let Some(url) = &found.thumbnail
                && let Some(slot) = embed
                    .get_mut("thumbnail")
                    .and_then(|t| t.get_mut("proxy_url"))
            {
                *slot = shaped(slot, url);
                changed = true;
            }
        }
        changed
    }
}

impl Plugin for Dearrow {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_message_event(name) || *name == TIMER_EVENT,
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let mut budget = MAX_LOOKUPS;
        let changed = match event {
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                if self.late.is_due(host, PLUGIN_ID, name, payload) {
                    self.look_up_late(host);
                }
                false
            }
            Event::Dispatch { name, payload, .. } if is_message_event(name) => {
                let Some(replace) = what_to_replace(host) else {
                    return Verdict::Pass;
                };
                let message = dispatch_data_mut(payload);
                let changed = self.message(host, message, replace, &mut 0);
                if self.has_unknown(message) {
                    self.late.wait(host, PLUGIN_ID, message, late::SOON_MS);
                }
                changed
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } if is_history(method, route) => {
                let Some(replace) = what_to_replace(host) else {
                    return Verdict::Pass;
                };
                let mut any = false;
                for message in body.as_list_mut().into_iter().flatten() {
                    any |= self.message(host, message, replace, &mut budget);
                }
                any
            }
            _ => false,
        };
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
    use crate::testutil::{Cfg, OnCall, j};
    use phoecord_core::plugin::HostResponse;
    use phoecord_plugin_runtime::{Chain, Outcome};

    /// [`Cfg`] plus a `fetch` that answers every call the same way and records the URLs.
    struct Net {
        cfg: Cfg,
        answer: Result<(u16, &'static str), &'static str>,
        urls: Vec<String>,
        sent: Vec<Val>,
        timers: Vec<u64>,
        /// Called with the URL while the answer is awaited.
        on_fetch: Option<OnCall>,
    }

    impl Net {
        fn new(answer: Result<(u16, &'static str), &'static str>) -> Net {
            Net {
                cfg: Cfg::default(),
                answer,
                urls: Vec::new(),
                sent: Vec::new(),
                timers: Vec::new(),
                on_fetch: None,
            }
        }
    }

    impl Host for Net {
        fn setting(&self, key: &str) -> Option<Val> {
            self.cfg.setting(key)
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
        fn emit_dispatch(&mut self, payload: Val) {
            self.sent.push(payload);
        }
        fn schedule(&mut self, after_ms: u64, _: &str) -> Result<(), String> {
            self.timers.push(after_ms);
            Ok(())
        }
        fn guild_emojis(&self, _: u64) -> Vec<u64> {
            Vec::new()
        }
        fn channel_guild(&self, _: u64) -> Option<u64> {
            None
        }
        fn fetch(&mut self, _: &str, url: &str, _: Option<&Val>) -> Result<HostResponse, String> {
            self.urls.push(url.into());
            if let Some(f) = &self.on_fetch {
                f(url);
            }
            let (status, body) = self.answer.map_err(str::to_string)?;
            Ok({
                let mut r = HostResponse::new(status);
                r.body = (!body.is_empty()).then(|| j(body));
                r
            })
        }
    }

    impl phoecord_core::ChainHost for Net {}

    const BRANDING: &str = r#"{"titles":[{"title":">iPhone is a >phone > ok","votes":0}],
        "thumbnails":[{"timestamp":12.5,"votes":1,"original":false}]}"#;

    fn message(id: &str) -> String {
        format!(
            r#"{{"id":"1","channel_id":"7","content":"look","embeds":[{{"provider":{{"name":"YouTube"}},"title":"WOW",
            "video":{{"url":"https://www.youtube.com/embed/{id}?x=1"}},
            "thumbnail":{{"url":"u","proxy_url":"p"}}}}]}}"#
        )
    }

    fn frame(id: &str) -> Val {
        j(&format!(
            r#"{{"op":0,"t":"MESSAGE_CREATE","d":{}}}"#,
            message(id)
        ))
    }

    fn event(p: &Dearrow, h: &mut Net, name: &str, payload: &mut Val) -> Verdict {
        let mut extra = Vec::new();
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload,
                extra: &mut extra,
            },
        )
    }

    fn tick(p: &Dearrow, h: &mut Net) {
        event(p, h, TIMER_EVENT, &mut j(r#"{"d":{"tag":"late:0"}}"#));
    }

    /// The message as the client has it in the end: the event, then its late update.
    fn dispatch(p: &Dearrow, h: &mut Net, payload: &mut Val) -> Verdict {
        let asked = h.urls.len();
        let verdict = event(p, h, "MESSAGE_CREATE", payload);
        assert_eq!(h.urls.len(), asked, "the gateway does not wait for DeArrow");
        tick(p, h);
        let Some(update) = h.sent.pop() else {
            return verdict;
        };
        let d = update.get("d").unwrap();
        assert!(d.get("content").is_none(), "only the embeds");
        dispatch_data_mut(payload).set("embeds", d.get("embeds").unwrap().clone());
        Verdict::Changed
    }

    fn embed(frame: &Val) -> &Val {
        &frame.at(&["d", "embeds"]).unwrap().as_list()[0]
    }

    #[test]
    fn matching_rules() {
        let p = Dearrow::new();
        assert!(p.wants(&EventKind::Dispatch {
            name: "MESSAGE_UPDATE"
        }));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_DELETE"
        }));
        assert!(is_history("GET", "/channels/1/messages"));
        assert!(!is_history("POST", "/channels/1/messages"));
        assert!(!is_history("GET", "/channels/1/messages/2"));
        assert_eq!(p.manifest().fetch, ["sponsor.ajay.app"]);
    }

    #[test]
    fn title_marks_are_removed_like_vencords_regex() {
        assert_eq!(
            clean_title(">iPhone is >a > b a>b >"),
            "iPhone is a > b a>b >"
        );
    }

    #[test]
    fn replaces_title_and_thumbnail_and_remembers_the_answer() {
        let p = Dearrow::new();
        let mut h = Net::new(Ok((200, BRANDING)));
        h.cfg = Cfg::default().with("replaceElements", Val::Int(0));
        let mut f = frame("dQw4w9WgXcQ");
        assert_eq!(dispatch(&p, &mut h, &mut f), Verdict::Changed);
        assert_eq!(embed(&f).str_at(&["title"]), Some("iPhone is a phone > ok"));
        assert_eq!(
            embed(&f).str_at(&["thumbnail", "proxy_url"]),
            Some(
                "https://dearrow-thumb.ajay.app/api/v1/getThumbnail?videoID=dQw4w9WgXcQ&time=12.5"
            )
        );
        assert_eq!(embed(&f).str_at(&["thumbnail", "url"]), Some("u"));
        dispatch(&p, &mut h, &mut frame("dQw4w9WgXcQ"));
        assert_eq!(
            h.urls,
            ["https://sponsor.ajay.app/api/branding?videoID=dQw4w9WgXcQ"]
        );
    }

    #[test]
    fn a_message_edited_or_deleted_meanwhile_keeps_its_newer_embeds() {
        let p = Dearrow::new();
        let mut h = Net::new(Ok((200, BRANDING)));
        event(&p, &mut h, "MESSAGE_CREATE", &mut frame("dQw4w9WgXcQ"));
        p.late
            .saw("MESSAGE_UPDATE", &j(r#"{"id":"1","embeds":[]}"#));
        tick(&p, &mut h);
        assert!(h.sent.is_empty() && p.late.is_empty());
        event(&p, &mut h, "MESSAGE_CREATE", &mut frame("dQw4w9WgXcX"));
        p.late.saw("MESSAGE_DELETE", &j(r#"{"id":"1"}"#));
        tick(&p, &mut h);
        assert!(h.sent.is_empty());
    }

    #[test]
    fn embeds_edited_while_another_message_is_looked_up_stay_as_edited() {
        let p = Dearrow::new();
        let mut h = Net::new(Ok((200, BRANDING)));
        let late = p.late.clone();
        h.on_fetch = Some(Box::new(move |url| {
            if url.ends_with("video_____2") {
                late.saw("MESSAGE_UPDATE", &j(r#"{"id":"1","embeds":[]}"#));
            }
        }));
        for i in 1..3 {
            let mut m = j(&message(&format!("video_____{i}")));
            m.set("id", Val::Str(i.to_string()));
            event(&p, &mut h, "MESSAGE_CREATE", &mut m);
        }
        tick(&p, &mut h);
        assert_eq!((h.urls.len(), h.sent.len()), (2, 1));
        assert_eq!(h.sent[0].str_at(&["d", "id"]), Some("2"));
    }

    #[test]
    fn more_videos_than_one_round_asks_for_come_in_the_next() {
        let p = Dearrow::new();
        let mut h = Net::new(Ok((200, BRANDING)));
        let many: Vec<String> = (0..5).map(|i| message(&format!("video_____{i}"))).collect();
        for (i, m) in many.iter().enumerate() {
            let mut m = j(m);
            m.set("id", Val::Str((i + 1).to_string()));
            event(&p, &mut h, "MESSAGE_CREATE", &mut m);
        }
        tick(&p, &mut h);
        assert_eq!((h.urls.len(), h.sent.len()), (MAX_LOOKUPS, MAX_LOOKUPS));
        assert_eq!(h.timers.last(), Some(&NEXT_MS));
        tick(&p, &mut h);
        assert_eq!((h.urls.len(), h.sent.len()), (5, 5));
        assert!(p.late.is_empty());
    }

    #[test]
    fn settings_choose_what_changes() {
        for (choice, title, thumb) in [
            (0, true, true),
            (1, true, false),
            (2, false, true),
            (3, true, true),
        ] {
            let p = Dearrow::new();
            let mut h = Net::new(Ok((200, BRANDING)));
            h.cfg = Cfg::default().with("replaceElements", Val::Int(choice));
            let mut f = frame("dQw4w9WgXcQ");
            dispatch(&p, &mut h, &mut f);
            assert_eq!(embed(&f).str_at(&["title"]) != Some("WOW"), title);
            assert_eq!(
                embed(&f).str_at(&["thumbnail", "proxy_url"]) != Some("p"),
                thumb
            );
        }
        let mut h = Net::new(Ok((200, BRANDING)));
        h.cfg = Cfg::default().with("dearrowByDefault", Val::Bool(false));
        let v = dispatch(&Dearrow::new(), &mut h, &mut frame("dQw4w9WgXcQ"));
        assert_eq!(v, Verdict::Pass);
        assert!(h.urls.is_empty());
    }

    #[test]
    fn the_settings_pages_choices_are_named_for_what_they_do() {
        for (lang, titles) in [
            ("en", "titles"),
            ("ru", "названия"),
            ("pl", "tytuły"),
            ("es", "títulos"),
            ("tr", "başlıklar"),
        ] {
            let name = |n: i64| {
                let key = format!("setting-replace-elements-option-{n}");
                crate::testutil::tr(lang, &key, &[]).to_lowercase()
            };
            assert!(name(1).contains(titles) && name(1).len() < name(3).len());
            assert!(name(3).contains(titles), "{lang}");
            assert!(!name(2).contains(titles), "{lang}");
        }
    }

    #[test]
    fn downvoted_original_and_unknown_videos_stay() {
        let bad = r#"{"titles":[{"title":"t","votes":-1}],
            "thumbnails":[{"timestamp":1,"votes":3,"original":true}]}"#;
        for answer in [
            (200, bad),
            (200, r#"{"titles":[],"thumbnails":[]}"#),
            (404, ""),
        ] {
            let mut h = Net::new(Ok(answer));
            let mut f = frame("dQw4w9WgXcQ");
            assert_eq!(dispatch(&Dearrow::new(), &mut h, &mut f), Verdict::Pass);
            assert_eq!(embed(&f).str_at(&["title"]), Some("WOW"));
        }
    }

    #[test]
    fn other_embeds_ask_nothing_and_a_failure_pauses_lookups() {
        for answer in [Err("offline"), Ok((503, ""))] {
            let mut h = Net::new(answer);
            let p = Dearrow::new();
            let mut short = frame("short");
            dispatch(&p, &mut h, &mut short);
            assert!(h.urls.is_empty());
            dispatch(&p, &mut h, &mut frame("dQw4w9WgXcQ"));
            dispatch(&p, &mut h, &mut frame("dQw4w9WgXcQ"));
            assert_eq!(h.urls.len(), 1);
            // The failure itself is not remembered: once the pause is over, it is asked again.
            p.cache.lock().paused_until = None;
            dispatch(&p, &mut h, &mut frame("dQw4w9WgXcQ"));
            assert_eq!(h.urls.len(), 2);
        }
    }

    #[test]
    fn history_is_rewritten_through_a_chain_with_a_lookup_limit() {
        let chain = Chain::new(vec![Box::new(Dearrow::new())]);
        let mut h = Net::new(Ok((200, BRANDING)));
        let list: Vec<String> = (0..5).map(|i| message(&format!("video_____{i}"))).collect();
        let mut body = j(&format!("[{}]", list.join(",")));
        let out = chain.rest_response(&mut h, "GET", "/channels/1/messages", 200, &mut body);
        assert_eq!(out, Outcome::Changed);
        assert_eq!(h.urls.len(), MAX_LOOKUPS);
    }

    #[test]
    fn etf_binaries_keep_their_shape() {
        let old = Val::Bin(b"x".to_vec());
        assert_eq!(shaped(&old, "y"), Val::Bin(b"y".to_vec()));
        assert_eq!(text(&old), Some("x"));
    }
}
