//! ValidReply: fix "Message could not be loaded" in replies.
//!
//! Ported from Vencord `src/plugins/validReply/index.ts` (GPL-3.0-or-later, Copyright (c) 2023
//! Vendicated and contributors; author newwares). Vencord waits until you hover the broken reply
//! preview, then loads the referenced message with `GET /channels/{id}/messages?limit=1&around={id}`
//! and, if the answer is a different message, marks the reply as deleted. Here the proxy does it
//! itself: a reply (`message_reference` set, `referenced_message` missing)
//! gets the referenced message filled in. If Discord says the message is gone (the closest message
//! has another id) `referenced_message` becomes `null`, which the client shows as "Original
//! message was deleted". Replies whose `referenced_message` is already there (even `null`) are left
//! alone. In a page of history the plugin first looks for the message in the same page, which costs
//! no request. A gateway message does not wait for the lookup: it goes on as it is and gets the
//! referenced message in a `MESSAGE_UPDATE` ([`crate::late`]).
//!
//! The `around` form is used because `GET /channels/{id}/messages/{id}` is closed to user accounts.
//!
//! Limits: `max_per_message` lookups per message (default 3), `max_per_minute` in total (default
//! 30); the host allows 5 Discord calls per 5 s per plugin, and the first refusal ends the
//! lookups of that message. A small in-memory cache (100 messages) answers repeated replies.
//!
//! Switching it on: `[plugins.valid_reply] enabled = true`, or `/phoecord toggle valid_reply`.
//!
//! Not ported: the hover trigger and the client's reply store (Phase 2).

use crate::late::{self, Late};
use crate::state::{Shared, dispatch_data_mut};
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DEFAULT_PER_MESSAGE: i64 = 3;
const DEFAULT_PER_MINUTE: i64 = 30;
const CACHE_CAP: usize = 100;
const PLUGIN_ID: &str = "valid_reply";
/// When the lookups go on after a limit stopped them.
const RETRY_MS: u64 = 5200;
/// Message type `REPLY`.
const TYPE_REPLY: i64 = 19;

#[derive(Default)]
struct Budget {
    start: Option<Instant>,
    used: i64,
}

impl Budget {
    fn take(&mut self, per_minute: i64) -> bool {
        let now = Instant::now();
        if self
            .start
            .is_none_or(|s| now.duration_since(s) >= Duration::from_secs(60))
        {
            self.start = Some(now);
            self.used = 0;
        }
        if self.used >= per_minute {
            return false;
        }
        self.used += 1;
        true
    }
}

/// What is known about a referenced message: its object, or `None` when it no longer exists.
#[derive(Default)]
struct State {
    cache: HashMap<u64, Option<Val>>,
    order: VecDeque<u64>,
    budget: Budget,
}

impl State {
    fn remember(&mut self, id: u64, msg: Option<Val>) {
        if self.cache.insert(id, msg).is_none() {
            self.order.push_back(id);
            while self.order.len() > CACHE_CAP {
                if let Some(old) = self.order.pop_front() {
                    self.cache.remove(&old);
                }
            }
        }
    }
}

pub struct ValidReply {
    manifest: Manifest,
    state: Shared<State>,
    late: Arc<Late>,
}

impl ValidReply {
    pub fn new() -> ValidReply {
        ValidReply {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "ValidReply",
                    env!("CARGO_PKG_VERSION"),
                    "Fix \"Message could not be loaded\" in replies",
                );
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("ValidReply".into());
                m
            },
            state: Shared::default(),
            late: late::shared(),
        }
    }
}

impl Default for ValidReply {
    fn default() -> Self {
        Self::new()
    }
}

fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or("");
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    method == "GET" && matches!(seg.as_slice(), ["channels", _, "messages"])
}

fn is_message_event(name: &str) -> bool {
    matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
}

fn limit(host: &dyn Host, key: &str, default: i64) -> i64 {
    host.setting(key)
        .and_then(|v| v.as_i64())
        .filter(|n| *n >= 0)
        .unwrap_or(default)
}

/// `(channel id, message id)` of a reply that needs its `referenced_message`.
fn needs_fill(msg: &Val) -> Option<(u64, u64)> {
    if msg.get("referenced_message").is_some() {
        return None;
    }
    msg.get("message_reference")?;
    // Type 1 is a forward, not a reply.
    if msg.at(&["message_reference", "type"]).and_then(Val::as_i64) == Some(1) {
        return None;
    }
    if msg
        .get("type")
        .and_then(Val::as_i64)
        .is_some_and(|t| t != TYPE_REPLY)
    {
        return None;
    }
    let mid = msg.id_at(&["message_reference", "message_id"])?;
    let cid = msg
        .id_at(&["message_reference", "channel_id"])
        .or_else(|| msg.id_at(&["channel_id"]))?;
    Some((cid, mid))
}

fn fill(msg: &mut Val, found: Option<Val>) {
    msg.set("referenced_message", found.unwrap_or(Val::Null));
}

/// Asks Discord for the referenced message, unless it is known: whether another try later may
/// help (a limit). Asks without holding `state`: the gateway must not wait for it.
fn ask(host: &mut dyn Host, state: &Shared<State>, cid: u64, mid: u64) -> bool {
    let per_minute = limit(host, "max_per_minute", DEFAULT_PER_MINUTE);
    {
        let mut st = state.lock();
        if st.cache.contains_key(&mid) {
            return false;
        }
        if !st.budget.take(per_minute) {
            return true;
        }
    }
    match host.rest(
        "GET",
        &format!("/channels/{cid}/messages?limit=1&around={mid}"),
        None,
    ) {
        Ok(r) if r.status == 200 => {
            let first = r.body.as_ref().and_then(|b| b.as_list().first().cloned());
            let found = first.filter(|m| m.id_at(&["id"]) == Some(mid));
            state.lock().remember(mid, found);
            false
        }
        // Without access to the channel (403, 404) the reply stays as the client has it.
        Ok(r) => r.status == 429,
        Err(e) => {
            host.log(&format!("reply lookup skipped: {e}"));
            e.starts_with("rate limited")
        }
    }
}

/// Fills in the referenced message if it is known. Whether `msg` changed.
fn fix_message(st: &State, msg: &mut Val) -> bool {
    let known = needs_fill(msg).and_then(|(_, mid)| st.cache.get(&mid).cloned());
    let Some(found) = known else {
        return false;
    };
    fill(msg, found);
    true
}

impl ValidReply {
    /// The timer: loads what the waiting replies answer, and gives it to the client.
    fn look_up_late(&self, host: &mut dyn Host) {
        let mut again = false;
        for (id, msg) in self.late.of(host, PLUGIN_ID) {
            let retry = needs_fill(&msg).is_some_and(|(cid, mid)| ask(host, &self.state, cid, mid));
            self.late.settle(PLUGIN_ID, id, |msg| {
                if fix_message(&self.state.lock(), msg) {
                    let keys = ["type", "message_reference", "referenced_message"];
                    host.emit_dispatch(late::update(msg, &keys));
                }
                let wait = retry && needs_fill(msg).is_some();
                again |= wait;
                wait
            });
        }
        if again {
            self.late.come_back(host, PLUGIN_ID, RETRY_MS);
        }
    }
}

impl Plugin for ValidReply {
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
        match event {
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                if self.late.is_due(host, PLUGIN_ID, name, payload) {
                    self.look_up_late(host);
                }
                Verdict::Pass
            }
            Event::Dispatch { name, payload, .. } if is_message_event(name) => {
                let msg = dispatch_data_mut(payload);
                if fix_message(&self.state.lock(), msg) {
                    return Verdict::Changed;
                }
                if needs_fill(msg).is_some() {
                    self.late.wait(host, PLUGIN_ID, msg, late::SOON_MS);
                }
                Verdict::Pass
            }
            Event::RestResponse {
                method,
                route,
                status: 200,
                body,
            } if is_history(method, route) => {
                let Some(list) = body.as_list_mut() else {
                    return Verdict::Pass;
                };
                let page: HashMap<u64, Val> = list
                    .iter()
                    .filter_map(|m| m.id_at(&["id"]).map(|id| (id, m.clone())))
                    .collect();
                let per_message = limit(host, "max_per_message", DEFAULT_PER_MESSAGE);
                let mut changed = false;
                let mut lookups = 0;
                for msg in list.iter_mut() {
                    let Some((cid, mid)) = needs_fill(msg) else {
                        continue;
                    };
                    if let Some(m) = page.get(&mid) {
                        fill(msg, Some(m.clone()));
                        changed = true;
                        continue;
                    }
                    // Lookups per page, not per message, so one page cannot fire dozens.
                    if !self.state.lock().cache.contains_key(&mid) {
                        if lookups >= per_message {
                            continue;
                        }
                        lookups += 1;
                        ask(host, &self.state, cid, mid);
                    }
                    changed |= fix_message(&self.state.lock(), msg);
                }
                if changed {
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
    use crate::testutil::{Rec, j};

    fn event(p: &ValidReply, h: &mut Rec, name: &str, payload: &mut Val) -> Verdict {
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

    fn tick(p: &ValidReply, h: &mut Rec) {
        event(p, h, TIMER_EVENT, &mut j(r#"{"d":{"tag":"late:0"}}"#));
    }

    /// The message as the client has it in the end: the event, then its late update.
    fn create(p: &ValidReply, h: &mut Rec, payload: &mut Val) -> Verdict {
        let asked = h.rest_calls.len();
        let verdict = event(p, h, "MESSAGE_CREATE", payload);
        assert_eq!(h.rest_calls.len(), asked, "the gateway does not wait");
        tick(p, h);
        let Some(update) = h.dispatched.pop() else {
            return verdict;
        };
        let d = update.get("d").unwrap();
        assert!(d.get("content").is_none(), "only the reply");
        payload.set(
            "referenced_message",
            d.get("referenced_message").unwrap().clone(),
        );
        Verdict::Changed
    }

    #[test]
    fn a_limit_is_waited_out_and_a_deleted_reply_is_not_updated() {
        let p = ValidReply::new();
        let route = "/channels/7/messages?limit=1&around=50";
        let mut h = Rec::default().answer("GET", route, 429, "{}");
        event(&p, &mut h, "MESSAGE_CREATE", &mut j(REPLY));
        tick(&p, &mut h);
        assert_eq!(h.scheduled.last().unwrap().0, RETRY_MS);
        let mut h = h.answer("GET", route, 200, r#"[{"id":"50"}]"#);
        tick(&p, &mut h);
        assert_eq!(h.dispatched.len(), 1);
        let mut other = j(REPLY);
        other.set("id", Val::Str("101".into()));
        other.set("message_reference", j(r#"{"message_id":"60"}"#));
        event(&p, &mut h, "MESSAGE_CREATE", &mut other);
        p.late.saw("MESSAGE_DELETE", &j(r#"{"id":"101"}"#));
        tick(&p, &mut h);
        assert_eq!((h.dispatched.len(), h.rest_calls.len()), (1, 2));
    }

    const REPLY: &str = r#"{"id":"100","channel_id":"7","type":19,"content":"yes",
        "message_reference":{"channel_id":"7","message_id":"50"}}"#;

    #[test]
    fn missing_referenced_message_is_fetched() {
        let p = ValidReply::new();
        let mut h = Rec::default().answer(
            "GET",
            "/channels/7/messages?limit=1&around=50",
            200,
            r#"[{"id":"50","content":"original"}]"#,
        );
        let mut msg = j(REPLY);
        assert_eq!(create(&p, &mut h, &mut msg), Verdict::Changed);
        assert_eq!(
            msg.str_at(&["referenced_message", "content"]),
            Some("original")
        );
        // The cache answers the second reply to the same message.
        let mut again = j(REPLY);
        assert_eq!(create(&p, &mut h, &mut again), Verdict::Changed);
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn missing_referenced_message_is_fetched_in_a_real_gateway_frame() {
        use phoecord_plugin_runtime::{Chain, Outcome};
        let chain = Chain::new(vec![Box::new(ValidReply::new())]);
        let mut h = Rec::default().answer(
            "GET",
            "/channels/7/messages?limit=1&around=50",
            200,
            r#"[{"id":"50","content":"original"}]"#,
        );
        let mut frame = j(&format!(
            r#"{{"op":0,"t":"MESSAGE_CREATE","s":1,"d":{REPLY}}}"#
        ));
        let out = chain.dispatch(&mut h, "MESSAGE_CREATE", &mut frame, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched, "it goes on at once");
        let mut tick = j(r#"{"op":0,"d":{"tag":"late:0"}}"#);
        chain.dispatch(&mut h, TIMER_EVENT, &mut tick, &mut Vec::new());
        assert_eq!(
            h.dispatched[0].str_at(&["d", "referenced_message", "content"]),
            Some("original")
        );
    }

    #[test]
    fn deleted_message_becomes_null() {
        let p = ValidReply::new();
        let mut h = Rec::default().answer(
            "GET",
            "/channels/7/messages?limit=1&around=50",
            200,
            r#"[{"id":"49","content":"neighbour"}]"#,
        );
        let mut msg = j(REPLY);
        assert_eq!(create(&p, &mut h, &mut msg), Verdict::Changed);
        assert_eq!(msg.get("referenced_message"), Some(&Val::Null));
    }

    #[test]
    fn complete_and_foreign_messages_are_left_alone() {
        let p = ValidReply::new();
        let mut h = Rec::default();
        for json in [
            r#"{"id":"1","type":19,"referenced_message":null,"message_reference":{"message_id":"2","channel_id":"7"}}"#,
            r#"{"id":"1","type":0,"content":"plain"}"#,
            r#"{"id":"1","type":19,"message_reference":{"channel_id":"7"}}"#,
            r#"{"id":"1","type":19,"message_reference":"junk"}"#,
        ] {
            let mut m = j(json);
            assert_eq!(create(&p, &mut h, &mut m), Verdict::Pass, "{json}");
        }
        assert!(h.rest_calls.is_empty());
        // Access denied: the reply stays as it was.
        let mut h =
            Rec::default().answer("GET", "/channels/7/messages?limit=1&around=50", 403, "{}");
        let mut m = j(REPLY);
        assert_eq!(create(&p, &mut h, &mut m), Verdict::Pass);
        assert!(m.get("referenced_message").is_none());
    }

    #[test]
    fn history_uses_the_page_before_asking() {
        let p = ValidReply::new();
        let mut h = Rec::default();
        let mut body = j(
            r#"[{"id":"100","type":19,"message_reference":{"channel_id":"7","message_id":"50"}},
                {"id":"50","content":"orig"}]"#,
        );
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/channels/7/messages?limit=50",
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(v, Verdict::Changed);
        assert_eq!(
            body.as_list()[0].str_at(&["referenced_message", "content"]),
            Some("orig")
        );
        assert!(h.rest_calls.is_empty());
    }
}
