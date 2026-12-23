//! NoBlockedMessages: messages from users you blocked (or ignored) never reach the client
//! (Vencord: NoBlockedMessages).
//!
//! Ported from Vencord `src/plugins/NoBlockedMessages/index.ts` (GPL-3.0-or-later, Copyright (c)
//! Vendicated, rushii, Samu, jamesbt365 and contributors). Vencord hides the "N blocked messages"
//! placeholder in the chat view and, with `ignoreMessages`, makes the message and read-state stores
//! skip `MESSAGE_CREATE` from blocked or ignored users (`RelationshipStore.isBlocked` /
//! `isIgnored`). On the wire that is: learn who is blocked (relationship type 2) or ignored
//! (`user_ignored`) from `READY` and the `RELATIONSHIP_*` events, then drop `MESSAGE_CREATE` and
//! `MESSAGE_UPDATE` from them and, if `filter_history` is on, remove their messages from
//! message-history answers.
//!
//! Settings (`[plugins.no_blocked_messages]`):
//! - `apply_to_ignored_users` (default `true`), as in Vencord.
//! - `filter_history` (default `false`). When `false`, `GET /channels/{id}/messages` answers are
//!   left untouched and only live messages are dropped, so old messages from blocked users still
//!   show when you scroll back. When `true`, history is filtered too, and a filtered page is
//!   topped up from the next pages in the same direction (`crate::history::refill`, at most three
//!   more `GET`s through `Host::rest`), so the client does not take a short page for the end of
//!   the channel. A page that still comes back short (a long run of blocked messages, or the
//!   extra `GET`s refused) can still stop the client loading further back. The refill's filter
//!   combines this plugin's own with BlockKeywords' (the other history-filtering plugin,
//!   [`State::hides_in_history`]), so a short page from one does not stop the other's refill and
//!   a message the other hides does not come back in the extra pages (follow-up of PR #295,
//!   ruling 2026-12-05).
//!
//! Vencord's `ignoreMessages` has no separate switch here: dropping the live message is always on.

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Relationship type of a blocked user.
pub(crate) const BLOCKED: i64 = 2;

/// Whom one account blocks and ignores.
#[derive(Default)]
struct Lists {
    blocked: HashSet<u64>,
    ignored: HashSet<u64>,
}

/// Each account's `blocked`/`ignored` plus the two settings this plugin's own history filter needs, cached here
/// (updated from `Host::setting` only while this plugin's own events run) so `block_keywords`'s
/// combined filter can read them too without a `Host` of its own ([`State::hides_in_history`]).
pub(crate) struct State {
    lists: HashMap<Option<u64>, Lists>,
    filter_history: bool,
    with_ignored: bool,
}

impl Default for State {
    fn default() -> State {
        State {
            lists: HashMap::new(),
            filter_history: false,
            with_ignored: true,
        }
    }
}

pub struct NoBlockedMessages {
    manifest: Manifest,
    state: Arc<Mutex<State>>,
    /// `block_keywords`'s shared state, read only, to combine both plugins' history filters
    /// (`combined_hide`); wired to the real instance in `builtin()`, a fresh default in tests.
    block_keywords: Arc<Mutex<crate::block_keywords::State>>,
}

impl NoBlockedMessages {
    pub fn new() -> NoBlockedMessages {
        NoBlockedMessages::with_store(Arc::default(), Arc::default())
    }

    /// `state` and `block_keywords` are shared with the live `BlockKeywords` plugin instance so
    /// each plugin's `GET /channels/{id}/messages` handler sees the other's current filter
    /// (`builtin()` wires both together; a test instance gets its own, so it sees neither).
    pub(crate) fn with_store(
        state: Arc<Mutex<State>>,
        block_keywords: Arc<Mutex<crate::block_keywords::State>>,
    ) -> NoBlockedMessages {
        NoBlockedMessages {
            manifest: {
                let mut m = Manifest::new(
                    "no_blocked_messages",
                    "NoBlockedMessages",
                    env!("CARGO_PKG_VERSION"),
                    "Hide all blocked/ignored messages from chat completely",
                );
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("NoBlockedMessages".into());
                m
            },
            state,
            block_keywords,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `message` is hidden from history by this plugin or by `block_keywords` (the other
    /// history-filtering plugin): both run on the same event, in some order, and only cover each
    /// other's criteria when combined like this — otherwise a short page from one stops the
    /// other's `history::refill` too early, and a user or keyword match the other plugin hides
    /// reappears in the extra pages it fetches (follow-up of PR #295, ruling 2026-12-05).
    /// `other` is whether that plugin runs ([`crate::history::runs`]): its keywords stay in memory
    /// after it is switched off.
    fn combined_hide(&self, message: &Val, me: Option<u64>, other: bool) -> bool {
        let own = self
            .lock()
            .hides_in_history(me, message.id_at(&["author", "id"]));
        own || other && {
            let mut bk = self
                .block_keywords
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            bk.hides(message, me)
        }
    }
}

impl Default for NoBlockedMessages {
    fn default() -> Self {
        Self::new()
    }
}

fn dispatch_matches(name: &str) -> bool {
    matches!(
        name,
        "READY"
            | "RELATIONSHIP_ADD"
            | "RELATIONSHIP_UPDATE"
            | "RELATIONSHIP_REMOVE"
            | "MESSAGE_CREATE"
            | "MESSAGE_UPDATE"
    )
}

/// `GET /channels/{id}/messages`: message history.
fn is_history(method: &str, route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    method == "GET" && matches!(seg.as_slice(), ["channels", _, "messages"])
}

/// The user a relationship entry is about: `id`, else `user_id`, else `user.id`.
pub(crate) fn relationship_user(r: &Val) -> Option<u64> {
    r.id_at(&["id"])
        .or_else(|| r.id_at(&["user_id"]))
        .or_else(|| r.id_at(&["user", "id"]))
}

impl Lists {
    fn set(&mut self, r: &Val) {
        let Some(id) = relationship_user(r) else {
            return;
        };
        if r.at(&["type"]).and_then(Val::as_i64) == Some(BLOCKED) {
            self.blocked.insert(id);
        } else {
            self.blocked.remove(&id);
        }
        if r.at(&["user_ignored"]).and_then(Val::as_bool) == Some(true) {
            self.ignored.insert(id);
        } else {
            self.ignored.remove(&id);
        }
    }

    fn remove(&mut self, r: &Val) {
        if let Some(id) = relationship_user(r) {
            self.blocked.remove(&id);
            self.ignored.remove(&id);
        }
    }
}

impl State {
    /// `account` is the one the event came for.
    fn track(&mut self, name: &str, d: &Val, account: Option<u64>) {
        match name {
            "READY" => {
                let account = d.id_at(&["user", "id"]).or(account);
                let lists = self.lists.entry(account).or_default();
                *lists = Lists::default();
                for r in d.get("relationships").map(Val::as_list).unwrap_or_default() {
                    lists.set(r);
                }
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
                self.lists.entry(account).or_default().set(d)
            }
            "RELATIONSHIP_REMOVE" => self.lists.entry(account).or_default().remove(d),
            _ => {}
        }
    }

    /// Whether `account` does not want to see `author`.
    fn hides(&self, account: Option<u64>, author: Option<u64>, with_ignored: bool) -> bool {
        let (Some(author), Some(lists)) = (author, self.lists.get(&account)) else {
            return false;
        };
        lists.blocked.contains(&author) || (with_ignored && lists.ignored.contains(&author))
    }

    /// [`State::hides`] with this plugin's own cached settings; `false` for everyone while
    /// `filter_history` is off, so `block_keywords`'s combined filter sees nothing from a
    /// disabled or history-untouched NoBlockedMessages.
    pub(crate) fn hides_in_history(&self, account: Option<u64>, author: Option<u64>) -> bool {
        self.filter_history && self.hides(account, author, self.with_ignored)
    }
}

fn filter_history(host: &dyn Host) -> bool {
    host.setting("filter_history")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

fn with_ignored(host: &dyn Host) -> bool {
    host.setting("apply_to_ignored_users")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

impl Plugin for NoBlockedMessages {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => dispatch_matches(name),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if dispatch_matches(name) => {
                let Some(d) = payload.get("d") else {
                    return Verdict::Pass;
                };
                let mut st = self.lock();
                match name {
                    "MESSAGE_CREATE" | "MESSAGE_UPDATE" => {
                        if st.hides(
                            host.self_id(),
                            d.id_at(&["author", "id"]),
                            with_ignored(host),
                        ) {
                            Verdict::Drop
                        } else {
                            Verdict::Pass
                        }
                    }
                    _ => {
                        st.track(name, d, host.self_id());
                        Verdict::Pass
                    }
                }
            }
            Event::RestResponse {
                method,
                route,
                body,
                ..
            } if is_history(method, route) => {
                {
                    let mut st = self.lock();
                    st.filter_history = filter_history(host);
                    st.with_ignored = with_ignored(host);
                }
                let me = host.self_id();
                let other = crate::history::runs(host, crate::block_keywords::PLUGIN_ID);
                let Some(list) = body.as_list_mut() else {
                    return Verdict::Pass;
                };
                let kept: Vec<Val> = list
                    .iter()
                    .filter(|m| !self.combined_hide(m, me, other))
                    .cloned()
                    .collect();
                if kept.len() == list.len() {
                    return Verdict::Pass;
                }
                let query = host.request_query();
                let mut hide = |m: &Val| self.combined_hide(m, me, other);
                *list =
                    crate::history::refill(host, route, query.as_deref(), list, kept, &mut hide);
                Verdict::Changed
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugin_runtime::{Chain, Outcome};
    use std::collections::HashMap;

    fn j(s: &str) -> Val {
        Val::from_json(serde_json::from_str(s).unwrap())
    }

    /// A host with settings.
    #[derive(Default)]
    struct Cfg(HashMap<String, Val>);

    impl Host for Cfg {
        fn setting(&self, key: &str) -> Option<Val> {
            self.0.get(key).cloned()
        }
        fn kv_get(&self, k: &str) -> Option<Val> {
            {
                let _ = k;
                None
            }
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
    }

    impl phoecord_core::ChainHost for Cfg {}

    const READY: &str = r#"{"op":0,"t":"READY","d":{"relationships":[
        {"id":"10","type":2},{"id":"11","type":1},{"id":"12","type":1,"user_ignored":true}]}}"#;

    fn dispatch(chain: &Chain, host: &mut dyn phoecord_core::ChainHost, frame: &str) -> Outcome {
        let mut v = j(frame);
        let name = v.str_at(&["t"]).unwrap().to_string();
        chain.dispatch(host, &name, &mut v, &mut Vec::new())
    }

    fn msg(t: &str, author: &str) -> String {
        format!(
            r#"{{"op":0,"t":"{t}","d":{{"id":"50","channel_id":"9","author":{{"id":"{author}"}}}}}}"#
        )
    }

    #[test]
    fn matching_rules() {
        assert!(dispatch_matches("READY"));
        assert!(dispatch_matches("MESSAGE_CREATE"));
        assert!(!dispatch_matches("MESSAGE_DELETE"));
        assert!(is_history("GET", "/channels/9/messages"));
        assert!(!is_history("GET", "/channels/9/pins"));
        let p = NoBlockedMessages::new();
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/9/messages"
        }));
        assert!(!p.wants(&EventKind::RestRequest {
            method: "GET",
            route: "/channels/9/messages"
        }));
    }

    #[test]
    fn learns_blocked_and_ignored_from_ready_and_events() {
        let p = NoBlockedMessages::new();
        let mut h = Cfg::default();
        let ready = j(READY);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "READY",
                payload: &mut ready.clone(),
                extra: &mut Vec::new(),
            },
        );
        {
            let st = p.state.lock().unwrap();
            assert!(st.hides(None, Some(10), false) && !st.hides(None, Some(11), true));
            assert!(st.hides(None, Some(12), true) && !st.hides(None, Some(12), false));
        }
        let mut add = j(r#"{"d":{"id":"11","type":2}}"#);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "RELATIONSHIP_ADD",
                payload: &mut add,
                extra: &mut Vec::new(),
            },
        );
        assert!(p.state.lock().unwrap().hides(None, Some(11), false));
        let mut rm = j(r#"{"d":{"id":"10","type":2}}"#);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "RELATIONSHIP_REMOVE",
                payload: &mut rm,
                extra: &mut Vec::new(),
            },
        );
        assert!(!p.state.lock().unwrap().hides(None, Some(10), false));
    }

    /// Two accounts are signed in: each hides whom it blocked itself, also after the other one
    /// signed in.
    #[test]
    fn each_account_has_its_own_blocked_people() {
        let p = NoBlockedMessages::new();
        let mut h = crate::testutil::Rec::default();
        let mut send = |me: u64, frame: &str| {
            h.self_id = Some(me);
            let mut payload = j(frame);
            let name = payload.str_at(&["t"]).unwrap().to_string();
            p.on_event(
                &mut h,
                Event::Dispatch {
                    name: &name,
                    payload: &mut payload,
                    extra: &mut Vec::new(),
                },
            )
        };
        for (me, blocked) in [(1, 10), (2, 20)] {
            send(
                me,
                &format!(
                    r#"{{"t":"READY","d":{{"user":{{"id":"{me}"}},"relationships":[{{"id":"{blocked}","type":2}}]}}}}"#
                ),
            );
        }
        assert_eq!(send(1, &msg("MESSAGE_CREATE", "10")), Verdict::Drop);
        assert_eq!(send(1, &msg("MESSAGE_CREATE", "20")), Verdict::Pass);
        assert_eq!(send(2, &msg("MESSAGE_CREATE", "20")), Verdict::Drop);
        assert_eq!(send(2, &msg("MESSAGE_CREATE", "10")), Verdict::Pass);
    }

    #[test]
    fn chain_drops_blocked_messages_and_filters_history() {
        let chain = Chain::new(vec![Box::new(NoBlockedMessages::new())]);
        let mut h = Cfg::default();
        h.0.insert("filter_history".into(), Val::Bool(true));
        dispatch(&chain, &mut h, READY);

        assert!(matches!(
            dispatch(&chain, &mut h, &msg("MESSAGE_CREATE", "10")),
            Outcome::Dropped { .. }
        ));
        assert!(matches!(
            dispatch(&chain, &mut h, &msg("MESSAGE_UPDATE", "12")),
            Outcome::Dropped { .. }
        ));
        assert_eq!(
            dispatch(&chain, &mut h, &msg("MESSAGE_CREATE", "11")),
            Outcome::Untouched
        );

        let mut history = j(
            r#"[{"id":"1","author":{"id":"10"}},{"id":"2","author":{"id":"11"}},{"id":"3","author":{"id":"12"}}]"#,
        );
        let out = chain.rest_response(&mut h, "GET", "/channels/9/messages", 200, &mut history);
        assert_eq!(out, Outcome::Changed);
        assert_eq!(history.as_list().len(), 1);
        assert_eq!(history.as_list()[0].str_at(&["id"]), Some("2"));

        let mut other = j(r#"[{"id":"1","author":{"id":"10"}}]"#);
        let out = chain.rest_response(&mut h, "GET", "/channels/9/pins", 200, &mut other);
        assert_eq!(out, Outcome::Untouched);
    }

    #[test]
    fn a_filtered_full_page_is_topped_up_from_the_next_one() {
        use crate::testutil::Rec;
        let chain = Chain::new(vec![Box::new(NoBlockedMessages::new())]);
        let item = |i: u64| {
            let author = if i.is_multiple_of(5) { 10 } else { 11 };
            format!(r#"{{"id":"{i}","author":{{"id":"{author}"}}}}"#)
        };
        let list = |ids: &mut dyn Iterator<Item = u64>| {
            format!("[{}]", ids.map(item).collect::<Vec<_>>().join(","))
        };
        let mut h = Rec::default()
            .with("filter_history", Val::Bool(true))
            .answer(
                "GET",
                "/channels/9/messages?limit=100&before=101",
                200,
                &list(&mut (1..=100).rev()),
            );
        h.query = Some("limit=50&before=151".into());
        dispatch(&chain, &mut h, READY);
        let mut history = j(&list(&mut (101..=150).rev()));
        let out = chain.rest_response(&mut h, "GET", "/channels/9/messages", 200, &mut history);
        assert_eq!(out, Outcome::Changed);
        let ids: Vec<u64> = history
            .as_list()
            .iter()
            .filter_map(|m| m.id_at(&["id"]))
            .collect();
        assert_eq!(ids.len(), 50);
        assert!(ids.iter().all(|i| !i.is_multiple_of(5)));
        assert_eq!((ids[0], ids[49]), (149, 88));
    }

    /// Follow-up of PR #295 (ruling 2026-12-05): with both NoBlockedMessages (`filter_history`)
    /// and BlockKeywords on, each plugin's `history::refill` must cover the other's criteria
    /// too, whichever one runs first in the chain — otherwise a blocked author or a keyword
    /// match the other plugin alone would have removed comes back in the extra pages, and a
    /// page the other plugin already shortened makes this one skip its own refill.
    #[test]
    fn combines_with_block_keywords_so_neither_misses_the_others_filter() {
        use crate::block_keywords::BlockKeywords;
        use crate::testutil::Rec;

        // Shared the same way `builtin()` wires the two live instances together.
        let nb_state = Arc::<Mutex<State>>::default();
        let bk_state = Arc::<Mutex<crate::block_keywords::State>>::default();
        let chain = Chain::new(vec![
            Box::new(NoBlockedMessages::with_store(
                nb_state.clone(),
                bk_state.clone(),
            )),
            Box::new(BlockKeywords::with_store(bk_state, nb_state)),
        ]);

        // Every 5th author is blocked, every 3rd message says "spam".
        let item = |i: u64| {
            let author = if i.is_multiple_of(5) { 10 } else { 11 };
            let text = if i.is_multiple_of(3) { "spam" } else { "ok" };
            format!(r#"{{"id":"{i}","author":{{"id":"{author}"}},"content":"{text}"}}"#)
        };
        let list = |ids: &mut dyn Iterator<Item = u64>| {
            format!("[{}]", ids.map(item).collect::<Vec<_>>().join(","))
        };
        let mut h = Rec::default()
            .with("filter_history", Val::Bool(true))
            .with("blockedWords", Val::Str("spam".into()))
            .answer(
                "GET",
                "/channels/9/messages?limit=100&before=101",
                200,
                &list(&mut (1..=100).rev()),
            );
        h.self_id = Some(999);
        h.query = Some("limit=50&before=151".into());
        dispatch(&chain, &mut h, READY); // declares author "10" blocked (type 2)
        // A live message first, as in a running client, so BlockKeywords' own matchers are
        // already warm before the history page: each plugin only ever refreshes itself from a
        // correctly-scoped `Host`, so one plugin cannot warm the other's settings on its behalf.
        dispatch(&chain, &mut h, &msg("MESSAGE_CREATE", "11"));

        let mut history = j(&list(&mut (101..=150).rev()));
        let out = chain.rest_response(&mut h, "GET", "/channels/9/messages", 200, &mut history);
        assert_eq!(out, Outcome::Changed);

        let kept = history.as_list();
        assert_eq!(
            kept.len(),
            50,
            "a short page from one plugin must not stop the other's refill: {kept:?}"
        );
        for m in kept {
            assert_ne!(
                m.id_at(&["author", "id"]),
                Some(10),
                "blocked author back: {m:?}"
            );
            assert_ne!(
                m.str_at(&["content"]),
                Some("spam"),
                "keyword match back: {m:?}"
            );
        }
        // Whichever plugin ran first did the whole job; the other saw nothing left to do.
        assert_eq!(
            h.rest_calls.len(),
            1,
            "fetched the extra page twice: {:?}",
            h.rest_calls
        );
    }

    #[test]
    fn one_switched_off_no_longer_filters_through_the_other() {
        use crate::block_keywords::{BlockKeywords, PLUGIN_ID as KEYWORDS};
        use crate::testutil::Rec;
        const BLOCKED: &str = "no_blocked_messages";
        let nb_state = Arc::<Mutex<State>>::default();
        let bk_state = Arc::<Mutex<crate::block_keywords::State>>::default();
        let chain = Chain::new(vec![
            Box::new(NoBlockedMessages::with_store(
                nb_state.clone(),
                bk_state.clone(),
            )),
            Box::new(BlockKeywords::with_store(bk_state, nb_state)),
        ]);
        let mut h = Rec::default()
            .with("filter_history", Val::Bool(true))
            .with("blockedWords", Val::Str("spam".into()));
        h.self_id = Some(999);
        let shown = |h: &mut Rec| {
            let mut page = j(r#"[{"id":"3","author":{"id":"10"},"content":"a"},
                {"id":"2","author":{"id":"11"},"content":"spam"},
                {"id":"1","author":{"id":"11"},"content":"b"}]"#);
            chain.rest_response(h, "GET", "/channels/9/messages", 200, &mut page);
            let ids = page.as_list().iter().filter_map(|m| m.id_at(&["id"]));
            ids.collect::<Vec<_>>()
        };
        // Both on: both filters are in memory.
        dispatch(&chain, &mut h, READY);
        assert_eq!(shown(&mut h), [1]);
        for (off, on, left) in [(KEYWORDS, BLOCKED, [2, 1]), (BLOCKED, KEYWORDS, [3, 1])] {
            chain.set_enabled([on.to_string()]);
            h.plugins = HashMap::from([(off.to_string(), false), (on.to_string(), true)]);
            assert_eq!(shown(&mut h), left, "{off} is off");
        }
    }

    #[test]
    fn history_is_left_alone_unless_filter_history_is_on() {
        let chain = Chain::new(vec![Box::new(NoBlockedMessages::new())]);
        let mut h = Cfg::default();
        dispatch(&chain, &mut h, READY);
        let json = r#"[{"id":"1","author":{"id":"10"}},{"id":"2","author":{"id":"11"}}]"#;
        let mut history = j(json);
        let out = chain.rest_response(&mut h, "GET", "/channels/9/messages", 200, &mut history);
        assert_eq!(out, Outcome::Untouched);
        assert_eq!(history, j(json));
        // Live messages are dropped either way.
        assert!(matches!(
            dispatch(&chain, &mut h, &msg("MESSAGE_CREATE", "10")),
            Outcome::Dropped { .. }
        ));
        h.0.insert("filter_history".into(), Val::Bool(false));
        let mut history = j(json);
        let out = chain.rest_response(&mut h, "GET", "/channels/9/messages", 200, &mut history);
        assert_eq!(out, Outcome::Untouched);
    }

    #[test]
    fn apply_to_ignored_users_can_be_switched_off() {
        let chain = Chain::new(vec![Box::new(NoBlockedMessages::new())]);
        let mut h = Cfg::default();
        h.0.insert("apply_to_ignored_users".into(), Val::Bool(false));
        dispatch(&chain, &mut h, READY);
        assert_eq!(
            dispatch(&chain, &mut h, &msg("MESSAGE_CREATE", "12")),
            Outcome::Untouched
        );
        assert!(matches!(
            dispatch(&chain, &mut h, &msg("MESSAGE_CREATE", "10")),
            Outcome::Dropped { .. }
        ));
    }

    #[test]
    fn works_on_etf_integers() {
        // ETF: atom keys, integer ids.
        let k = |s: &str| Val::Atom(s.into());
        let rel = Val::Map(vec![(k("id"), Val::Int(10)), (k("type"), Val::Int(2))]);
        let ready_d = Val::Map(vec![(k("relationships"), Val::List(vec![rel]))]);
        let mut ready = Val::Map(vec![(k("t"), k("READY")), (k("d"), ready_d)]);
        let chain = Chain::new(vec![Box::new(NoBlockedMessages::new())]);
        let mut h = Cfg::default();
        chain.dispatch(&mut h, "READY", &mut ready, &mut Vec::new());

        let author = Val::Map(vec![(k("id"), Val::Int(10))]);
        let d = Val::Map(vec![(k("id"), Val::Int(50)), (k("author"), author)]);
        let mut frame = Val::Map(vec![(k("t"), k("MESSAGE_CREATE")), (k("d"), d)]);
        let out = chain.dispatch(&mut h, "MESSAGE_CREATE", &mut frame, &mut Vec::new());
        assert!(matches!(out, Outcome::Dropped { .. }));
    }

    #[test]
    fn a_new_ready_forgets_old_blocks() {
        let chain = Chain::new(vec![Box::new(NoBlockedMessages::new())]);
        let mut h = Cfg::default();
        dispatch(&chain, &mut h, READY);
        dispatch(
            &chain,
            &mut h,
            r#"{"op":0,"t":"READY","d":{"relationships":[]}}"#,
        );
        assert_eq!(
            dispatch(&chain, &mut h, &msg("MESSAGE_CREATE", "10")),
            Outcome::Untouched
        );
    }
}
