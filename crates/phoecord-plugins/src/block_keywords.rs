//! BlockKeywords: hide messages that contain words or patterns you choose.
//!
//! No Vencord original in its official list; PhoeCord's own plugin, written for 2.4.23. Messages
//! are taken out on the way in:
//! - a matching `MESSAGE_CREATE` is dropped, so the client never sees it;
//! - a matching `MESSAGE_UPDATE` is turned into a `MESSAGE_DELETE` for the same id instead of
//!   dropped: the client already shows the message from before the edit, so dropping only the
//!   update would leave the old text on screen (follow-up of PR #295, ruling 2026-12-05);
//! - `GET /channels/{id}/messages` answers lose the matching messages, and a full page is topped
//!   up from the next pages (`crate::history::refill`), combined with NoBlockedMessages' own
//!   filter so a short page from one does not stop the other's refill and a message the other
//!   hides does not come back in the extra pages (same follow-up), so scrolling back does not
//!   stop early.
//!
//! What is searched: the message text, with `checkEmbeds` also the embeds' title, description,
//! author name, footer and fields, and the same parts of a forwarded message
//! (`message_snapshots`). Your own messages are never hidden, and neither is an embed-only update
//! (no `author`) of one of your messages seen before.
//!
//! Settings (`[plugins.block_keywords]`, off by default):
//! - `blockedWords` (`""`): one entry per line. Without `useRegex` a comma also splits entries and
//!   an entry matches as a whole word: "cat" hides "a cat!" but not "concat".
//! - `useRegex` (`false`): every line is a regular expression (Rust `regex` syntax: no look-around
//!   or back-references), matched anywhere; commas stay part of the pattern (`a{2,4}`).
//! - `caseSensitive` (`false`).
//! - `checkEmbeds` (`true`).
//! - `notifyInvalidRegex` (`true`): a notification names how many lines do not compile, once per
//!   change of the list; the other lines still work.
//!
//! Traffic to Discord is never changed; only what the client receives.

use crate::state::{Bounded, dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use regex::{Regex, RegexBuilder};
use std::sync::{Arc, Mutex};

pub(crate) const PLUGIN_ID: &str = "block_keywords";
const EVENTS: &[&str] = &["MESSAGE_CREATE", "MESSAGE_UPDATE"];
/// Your own message ids remembered, for embed-only updates without an author.
const OWN_MESSAGES: usize = 512;
/// The longest pattern compiled, in bytes; a longer line is reported as invalid.
const MAX_PATTERN: usize = 1000;
/// The most entries compiled.
const MAX_ENTRIES: usize = 500;

/// What the settings say, compared to see whether the matchers must be rebuilt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Options {
    words: String,
    use_regex: bool,
    case_sensitive: bool,
    check_embeds: bool,
    notify_invalid: bool,
}

impl Options {
    fn read(host: &dyn Host) -> Options {
        let flag = |key: &str, default: bool| {
            host.setting(key)
                .and_then(|v| v.as_bool())
                .unwrap_or(default)
        };
        Options {
            words: host
                .setting("blockedWords")
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            use_regex: flag("useRegex", false),
            case_sensitive: flag("caseSensitive", false),
            check_embeds: flag("checkEmbeds", true),
            notify_invalid: flag("notifyInvalidRegex", true),
        }
    }

    /// The entries of `blockedWords`, trimmed, without empty ones.
    fn entries(&self) -> Vec<&str> {
        let split: Vec<&str> = if self.use_regex {
            self.words.lines().collect()
        } else {
            self.words.split(['\n', ',']).collect()
        };
        split
            .into_iter()
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .take(MAX_ENTRIES)
            .collect()
    }
}

/// One compiled entry. A literal word is a regex of its escaped text, and its matches are
/// checked for word boundaries by hand (the `regex` crate has no look-around).
pub(crate) struct Matcher {
    pub(crate) regex: Regex,
    pub(crate) whole_word: bool,
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Matcher {
    pub(crate) fn compile(
        entry: &str,
        use_regex: bool,
        case_sensitive: bool,
    ) -> Result<Matcher, String> {
        if entry.len() > MAX_PATTERN {
            return Err("too long".into());
        }
        let source = if use_regex {
            entry.to_string()
        } else {
            regex::escape(entry)
        };
        let regex = RegexBuilder::new(&source)
            .case_insensitive(!case_sensitive)
            .size_limit(1 << 20)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Matcher {
            regex,
            whole_word: !use_regex,
        })
    }

    pub(crate) fn is_match(&self, text: &str) -> bool {
        self.find(text).is_some()
    }

    /// The first match (a whole word for a literal), as a byte range of `text`.
    pub(crate) fn find(&self, text: &str) -> Option<std::ops::Range<usize>> {
        if !self.whole_word {
            return self.regex.find(text).map(|m| m.range());
        }
        let mut from = 0;
        while let Some(m) = self.regex.find_at(text, from) {
            let before = text[..m.start()].chars().next_back();
            let after = text[m.end()..].chars().next();
            if !before.is_some_and(word_char) && !after.is_some_and(word_char) {
                return Some(m.range());
            }
            // Try again one character later: "aa" in "aaa aa" matches at the second word.
            match text[m.start()..].chars().next() {
                Some(c) => from = m.start() + c.len_utf8(),
                None => break,
            }
        }
        None
    }
}

/// `block_keywords`'s matchers and own-message cache, shared read-only with `no_blocked_messages`
/// so its combined history filter can check them too ([`State::hides`]).
pub(crate) struct State {
    options: Option<Options>,
    matchers: Vec<Matcher>,
    own: Bounded<u64, ()>,
}

impl Default for State {
    fn default() -> State {
        State {
            options: None,
            matchers: Vec::new(),
            own: Bounded::new(OWN_MESSAGES),
        }
    }
}

impl State {
    /// Rebuilds the matchers when the settings changed; the invalid lines, when a notification
    /// is due.
    fn refresh(&mut self, options: Options) -> Option<usize> {
        if self.options.as_ref() == Some(&options) {
            return None;
        }
        let mut invalid = 0;
        self.matchers = options
            .entries()
            .into_iter()
            .filter_map(
                |e| match Matcher::compile(e, options.use_regex, options.case_sensitive) {
                    Ok(m) => Some(m),
                    Err(_) => {
                        invalid += 1;
                        None
                    }
                },
            )
            .collect();
        let due = (invalid > 0 && options.use_regex && options.notify_invalid).then_some(invalid);
        self.options = Some(options);
        due
    }

    /// Whether `message` is hidden; `me` is the signed-in user.
    pub(crate) fn hides(&mut self, message: &Val, me: Option<u64>) -> bool {
        // Until "me" is known nothing is hidden, so your own messages never are.
        let Some(me) = me else {
            return false;
        };
        let id = message.id_at(&["id"]);
        match message.id_at(&["author", "id"]) {
            Some(author) if author == me => {
                if let Some(id) = id {
                    self.own.insert(id, ());
                }
                return false;
            }
            None if id.is_some_and(|id| self.own.get(&id).is_some()) => return false,
            _ => {}
        }
        if self.matchers.is_empty() {
            return false;
        }
        let embeds = self.options.as_ref().is_some_and(|o| o.check_embeds);
        let text = searchable(message, embeds);
        !text.is_empty() && self.matchers.iter().any(|m| m.is_match(&text))
    }
}

fn push(parts: &mut Vec<String>, v: Option<&Val>) {
    if let Some(s) = v.and_then(Val::as_str).filter(|s| !s.is_empty()) {
        parts.push(s.to_string());
    }
}

fn content_and_embeds(message: &Val, embeds: bool, parts: &mut Vec<String>) {
    push(parts, message.get("content"));
    if !embeds {
        return;
    }
    for e in message.get("embeds").map(Val::as_list).unwrap_or_default() {
        push(parts, e.get("title"));
        push(parts, e.get("description"));
        push(parts, e.at(&["author", "name"]));
        push(parts, e.at(&["footer", "text"]));
        for f in e.get("fields").map(Val::as_list).unwrap_or_default() {
            push(parts, f.get("name"));
            push(parts, f.get("value"));
        }
    }
}

/// Everything of `message` the keywords are matched against, one part per line.
fn searchable(message: &Val, embeds: bool) -> String {
    let mut parts = Vec::new();
    content_and_embeds(message, embeds, &mut parts);
    for s in message
        .get("message_snapshots")
        .map(Val::as_list)
        .unwrap_or_default()
    {
        if let Some(inner) = s.get("message") {
            content_and_embeds(inner, embeds, &mut parts);
        }
    }
    parts.join("\n")
}

/// Replaces the event name and data of a gateway frame, keeping everything else (`s`, `op`).
fn rewrite(payload: &mut Val, name: &str, data: Val) {
    let t = payload
        .get("t")
        .map(|v| v.str_like(name))
        .unwrap_or_else(|| Val::Str(name.into()));
    payload.set("t", t);
    payload.set("d", data);
}

/// `GET /channels/{id}/messages`.
fn is_history(method: &str, route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    method == "GET" && matches!(seg.as_slice(), ["channels", _, "messages"])
}

pub struct BlockKeywords {
    manifest: Manifest,
    state: Arc<Mutex<State>>,
    /// `no_blocked_messages`'s shared state, read only, to combine both plugins' history
    /// filters (`combined_hide`); wired to the real instance in `builtin()`, a fresh default in
    /// tests.
    no_blocked: Arc<Mutex<crate::no_blocked_messages::State>>,
}

impl BlockKeywords {
    pub fn new() -> BlockKeywords {
        BlockKeywords::with_store(Arc::default(), Arc::default())
    }

    /// `state` and `no_blocked` are shared with the live `NoBlockedMessages` plugin instance so
    /// each plugin's `GET /channels/{id}/messages` handler sees the other's current filter
    /// (`builtin()` wires both together; a test instance gets its own, so it sees neither).
    pub(crate) fn with_store(
        state: Arc<Mutex<State>>,
        no_blocked: Arc<Mutex<crate::no_blocked_messages::State>>,
    ) -> BlockKeywords {
        BlockKeywords {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "BlockKeywords",
                    env!("CARGO_PKG_VERSION"),
                    "Hide messages that contain words or patterns you choose",
                );
                m.authors = vec!["Cheterin Group".into()];
                m
            },
            state,
            no_blocked,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `message` is hidden from history by this plugin or by `no_blocked_messages` (the
    /// other history-filtering plugin): see the identical method there for why both must combine.
    /// `other` is whether that plugin runs ([`crate::history::runs`]): its filter stays in memory
    /// after it is switched off.
    fn combined_hide(&self, message: &Val, me: Option<u64>, other: bool) -> bool {
        self.lock().hides(message, me)
            || other && {
                let author = message.id_at(&["author", "id"]);
                self.no_blocked
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .hides_in_history(me, author)
            }
    }

    /// The state with matchers for the current settings; a notification when lines are invalid.
    fn refreshed(&self, host: &mut dyn Host) -> std::sync::MutexGuard<'_, State> {
        let options = Options::read(host);
        let mut st = self.lock();
        if let Some(invalid) = st.refresh(options) {
            let n = invalid.to_string();
            let title = host.t("block_keywords-title", &[]);
            let body = host.t("block_keywords-invalid", &[("count", &n)]);
            host.notify(&title, &body);
        }
        st
    }
}

impl Default for BlockKeywords {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BlockKeywords {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, EVENTS),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if is_one_of(name, EVENTS) => {
                let me = host.self_id();
                let hidden = self.refreshed(host).hides(dispatch_data(payload), me);
                if !hidden {
                    return Verdict::Pass;
                }
                if name == "MESSAGE_CREATE" {
                    return Verdict::Drop;
                }
                // A MESSAGE_UPDATE that newly matches: the client already shows the message
                // from before the edit, so dropping only the update would leave the old text
                // on screen. Turn it into a MESSAGE_DELETE for the same id, as NoBlockedMessages
                // and MessageLogger already do for their own kind of removal.
                let d = dispatch_data(payload);
                let (Some(id), Some(channel_id)) = (d.id_at(&["id"]), d.id_at(&["channel_id"]))
                else {
                    return Verdict::Drop;
                };
                let data = Val::Map(vec![
                    (Val::Str("id".into()), Val::Str(id.to_string())),
                    (
                        Val::Str("channel_id".into()),
                        Val::Str(channel_id.to_string()),
                    ),
                ]);
                rewrite(payload, "MESSAGE_DELETE", data);
                Verdict::Changed
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if is_history(method, route) => {
                let me = host.self_id();
                drop(self.refreshed(host));
                let other = crate::history::runs(host, "no_blocked_messages");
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
    use crate::testutil::{Rec, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    const ME: u64 = 1;

    fn host(words: &str) -> Rec {
        let mut h = Rec::default().with("blockedWords", Val::Str(words.into()));
        h.self_id = Some(ME);
        h
    }

    fn frame(t: &str, d: &str) -> Val {
        j(&format!(r#"{{"op":0,"t":"{t}","d":{d}}}"#))
    }

    fn dispatch(chain: &Chain, h: &mut Rec, t: &str, d: &str) -> Outcome {
        chain.dispatch(h, t, &mut frame(t, d), &mut Vec::new())
    }

    fn dropped(o: Outcome) -> bool {
        matches!(o, Outcome::Dropped { .. })
    }

    #[test]
    fn whole_words_any_case_and_commas() {
        let chain = Chain::new(vec![Box::new(BlockKeywords::new())]);
        let mut h = host("cat, spoiler\nбот");
        let msg = |text: &str| {
            format!(r#"{{"id":"5","channel_id":"9","author":{{"id":"2"}},"content":"{text}"}}"#)
        };
        assert!(dropped(dispatch(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            &msg("a CAT!")
        )));
        assert!(dropped(dispatch(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            &msg("no spoiler")
        )));
        // An update that newly matches turns into a delete, not a drop: the client already
        // shows the pre-edit text, which a plain drop would leave on screen.
        let mut update = frame("MESSAGE_UPDATE", &msg("это Бот"));
        let out = chain.dispatch(&mut h, "MESSAGE_UPDATE", &mut update, &mut Vec::new());
        assert_eq!(out, Outcome::Changed);
        assert_eq!(update.str_at(&["t"]), Some("MESSAGE_DELETE"));
        assert_eq!(update.str_at(&["d", "id"]), Some("5"));
        assert_eq!(update.str_at(&["d", "channel_id"]), Some("9"));
        for clean in ["concat", "cats", "spoilers", "роботы", "nothing"] {
            assert_eq!(
                dispatch(&chain, &mut h, "MESSAGE_CREATE", &msg(clean)),
                Outcome::Untouched,
                "{clean}"
            );
        }
        // A later occurrence counts when the first is inside a word.
        assert!(dropped(dispatch(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            &msg("concat cat")
        )));
    }

    #[test]
    fn regex_case_and_invalid_lines() {
        let chain = Chain::new(vec![Box::new(BlockKeywords::new())]);
        let mut h = host("^a{2,4}$\n(unclosed\nfoo\\d+")
            .with("useRegex", Val::Bool(true))
            .with("caseSensitive", Val::Bool(true));
        let msg = |text: &str| format!(r#"{{"id":"5","author":{{"id":"2"}},"content":"{text}"}}"#);
        assert!(dropped(dispatch(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            &msg("aaa")
        )));
        assert!(dropped(dispatch(
            &chain,
            &mut h,
            "MESSAGE_CREATE",
            &msg("xfoo12")
        )));
        assert_eq!(
            dispatch(&chain, &mut h, "MESSAGE_CREATE", &msg("FOO12")),
            Outcome::Untouched
        );
        // One notification for the one bad line, not one per message.
        assert_eq!(h.notes.len(), 1);
        assert!(h.notes[0].1.contains('1'), "{:?}", h.notes);
        h.settings
            .insert("notifyInvalidRegex".into(), Val::Bool(false));
        dispatch(&chain, &mut h, "MESSAGE_CREATE", &msg("x"));
        assert_eq!(h.notes.len(), 1);
    }

    #[test]
    fn embeds_forwards_and_own_messages() {
        let chain = Chain::new(vec![Box::new(BlockKeywords::new())]);
        let mut h = host("secret");
        let embed = r#"{"id":"5","author":{"id":"2"},"content":"","embeds":[{"fields":[{"name":"x","value":"the secret"}]}]}"#;
        assert!(dropped(dispatch(&chain, &mut h, "MESSAGE_CREATE", embed)));
        let forward = r#"{"id":"6","author":{"id":"2"},"message_snapshots":[{"message":{"content":"a secret"}}]}"#;
        assert!(dropped(dispatch(&chain, &mut h, "MESSAGE_CREATE", forward)));
        h.settings.insert("checkEmbeds".into(), Val::Bool(false));
        assert_eq!(
            dispatch(&chain, &mut h, "MESSAGE_CREATE", embed),
            Outcome::Untouched
        );
        // Own messages, and later author-less updates of them, stay.
        let own = r#"{"id":"7","author":{"id":"1"},"content":"my secret"}"#;
        assert_eq!(
            dispatch(&chain, &mut h, "MESSAGE_CREATE", own),
            Outcome::Untouched
        );
        assert_eq!(
            dispatch(
                &chain,
                &mut h,
                "MESSAGE_UPDATE",
                r#"{"id":"7","content":"my secret"}"#
            ),
            Outcome::Untouched
        );
        // Nothing is hidden before the signed-in user is known.
        h.self_id = None;
        assert_eq!(
            dispatch(
                &chain,
                &mut h,
                "MESSAGE_CREATE",
                r#"{"id":"8","author":{"id":"2"},"content":"secret"}"#
            ),
            Outcome::Untouched
        );
    }

    #[test]
    fn history_is_filtered_and_topped_up() {
        let chain = Chain::new(vec![Box::new(BlockKeywords::new())]);
        let item = |i: u64| {
            let text = if i.is_multiple_of(4) { "spam" } else { "ok" };
            format!(r#"{{"id":"{i}","author":{{"id":"2"}},"content":"{text}"}}"#)
        };
        let list = |ids: &mut dyn Iterator<Item = u64>| {
            format!("[{}]", ids.map(item).collect::<Vec<_>>().join(","))
        };
        let mut h = host("spam").answer(
            "GET",
            "/channels/9/messages?limit=100&before=51",
            200,
            &list(&mut (1..=50).rev()),
        );
        let mut page = j(&list(&mut (51..=100).rev()));
        let out = chain.rest_response(&mut h, "GET", "/channels/9/messages", 200, &mut page);
        assert_eq!(out, Outcome::Changed);
        assert_eq!(page.as_list().len(), 50);
        assert!(
            page.as_list()
                .iter()
                .all(|m| m.str_at(&["content"]) == Some("ok"))
        );
        // Other routes and errors are left alone.
        let mut pins = j(&list(&mut (1..=4).rev()));
        let out = chain.rest_response(&mut h, "GET", "/channels/9/pins", 200, &mut pins);
        assert_eq!(out, Outcome::Untouched);
    }

    #[test]
    fn empty_list_and_odd_payloads_pass() {
        let chain = Chain::new(vec![Box::new(BlockKeywords::new())]);
        let mut h = host(" , \n ");
        for d in [
            r#"{"id":"5","author":{"id":"2"},"content":"anything"}"#,
            "null",
            r#"{"embeds":5,"message_snapshots":"x"}"#,
        ] {
            assert_eq!(
                dispatch(&chain, &mut h, "MESSAGE_CREATE", d),
                Outcome::Untouched
            );
        }
    }
}
