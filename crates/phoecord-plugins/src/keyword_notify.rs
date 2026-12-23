//! KeywordNotify: a notification when someone says one of your keywords in a server you watch.
//!
//! No Vencord original in its official list; PhoeCord's own plugin, written for 2.4.23. Every
//! `MESSAGE_CREATE` in a watched server is matched against your keywords; the first hit gives a
//! desktop notification ("keyword" in Server · #channel, author: text) and goes into a list of the
//! last 50 matches, kept across restarts in the plugin's store. `/phoecord keywords` shows that
//! list with a link to each message. Your own messages, bots' messages, DMs and a message seen
//! before are skipped. Traffic is never changed.
//!
//! Settings (`[plugins.keyword_notify]`, off by default):
//! - `keywords` (list of strings, `[]`): one keyword per entry; an entry with line breaks is split
//!   into lines. Matched in any case. An entry written `/source/flags` is a regular expression
//!   (Rust `regex` syntax; flags `i`, `m`, `s`, and `g`, `y`, `u`, which change nothing here); an
//!   entry that starts and later has a `/` but whose "flags" half is not one of those letters
//!   (`/r/rust`) is kept as its own literal text instead. A notification names how many entries
//!   are not valid regular expressions, once per change of the list (the other entries still
//!   work). Entries starting with `#` are skipped.
//! - `wholeWords` (`true`): "bird" matches "bird" but not "bluebird"; regexes match as written.
//! - `scope` (`picked` or `all`; default `picked`): only the servers in `servers`, or every one.
//! - `servers` (list of server ids, `[]`).
//!
//! Not ported: catching up on missed messages through Discord's search (an automated search as
//! your account, which the original also left off by default), and the clickable list in the
//! settings page (the command shows it).

use crate::block_keywords::Matcher;
use crate::commands::{Args, FnCmd, Subcommand};
use crate::state::{Guilds, Shared, dispatch_data, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use regex::RegexBuilder;
use std::collections::VecDeque;

const PLUGIN_ID: &str = "keyword_notify";
const HISTORY: usize = 50;
const SEEN: usize = 2000;
const SNIPPET: usize = 140;
const MAX_KEYWORDS: usize = 500;
const KV_HISTORY: &str = "history";

/// One match.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Found {
    keyword: String,
    text: String,
    guild: u64,
    channel: u64,
    message: u64,
    place: String,
    author: String,
    snippet: String,
}

impl Found {
    fn to_val(&self) -> Val {
        let mut v = Val::map();
        for (k, s) in [
            ("keyword", &self.keyword),
            ("text", &self.text),
            ("place", &self.place),
            ("author", &self.author),
            ("snippet", &self.snippet),
        ] {
            v.set(k, Val::Str(s.clone()));
        }
        for (k, n) in [
            ("guild", self.guild),
            ("channel", self.channel),
            ("message", self.message),
        ] {
            v.set(k, Val::Str(n.to_string()));
        }
        v
    }

    fn from_val(v: &Val) -> Option<Found> {
        let s = |k: &str| v.str_at(&[k]).map(str::to_string);
        Some(Found {
            keyword: s("keyword")?,
            text: s("text")?,
            guild: v.id_at(&["guild"])?,
            channel: v.id_at(&["channel"])?,
            message: v.id_at(&["message"])?,
            place: s("place")?,
            author: s("author")?,
            snippet: s("snippet")?,
        })
    }

    fn link(&self) -> String {
        format!(
            "https://discord.com/channels/{}/{}/{}",
            self.guild, self.channel, self.message
        )
    }
}

struct Keyword {
    line: String,
    matcher: Matcher,
}

/// Every letter a `/source/flags` entry's `flags` half may hold (doc comment above).
fn known_flags(flags: &str) -> bool {
    flags
        .bytes()
        .all(|b| matches!(b, b'i' | b'm' | b's' | b'g' | b'y' | b'u'))
}

/// `flags` of a `/source/flags` entry turned into a builder; `None` for an unknown letter.
fn regex_entry(source: &str, flags: &str) -> Option<Result<Matcher, String>> {
    let mut b = RegexBuilder::new(source);
    b.size_limit(1 << 20);
    for f in flags.chars() {
        match f {
            'i' => {
                b.case_insensitive(true);
            }
            'm' => {
                b.multi_line(true);
            }
            's' => {
                b.dot_matches_new_line(true);
            }
            'g' | 'y' | 'u' => {}
            _ => return Some(Err(format!("unsupported flag '{f}'"))),
        }
    }
    Some(b.build().map_err(|e| e.to_string()).map(|regex| Matcher {
        regex,
        whole_word: false,
    }))
}

/// The keywords that compiled, and how many entries did not (a bad regex): the caller notifies
/// once per settings change, as `notifyInvalidRegex` does for BlockKeywords.
fn parse(lines: &[String], whole_words: bool) -> (Vec<Keyword>, usize) {
    let mut invalid = 0;
    let keywords = lines
        .iter()
        .flat_map(|l| l.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .take(MAX_KEYWORDS)
        .filter_map(|line| {
            // `flags` must be letters this plugin understands: a non-regex entry that merely
            // starts and has a later '/' (a path, a URL fragment, "/r/rust") is otherwise taken
            // for a regex with an unsupported flag and silently dropped instead of matched as
            // the plain text it is (follow-up of PR #295, ruling 2026-12-05).
            let as_regex = line
                .strip_prefix('/')
                .and_then(|r| r.rsplit_once('/'))
                .filter(|(src, flags)| !src.is_empty() && known_flags(flags));
            let result = match as_regex {
                Some((src, flags)) => regex_entry(src, flags)?,
                None => Matcher::compile(line, false, false).map(|mut m| {
                    m.whole_word = whole_words;
                    m
                }),
            };
            match result {
                Ok(matcher) => Some(Keyword {
                    line: line.to_string(),
                    matcher,
                }),
                Err(_) => {
                    invalid += 1;
                    None
                }
            }
        })
        .collect();
    (keywords, invalid)
}

#[derive(Default)]
struct State {
    guilds: Guilds,
    seen: VecDeque<u64>,
    history: Vec<Found>,
    loaded: bool,
    /// The keywords and the settings they were built from.
    keywords: Vec<Keyword>,
    built_from: Option<(Vec<String>, bool)>,
}

/// `key`'s list setting, a `Val::List` as itself or a `Val::Str` split on `split_on`. A plain id
/// list (`servers`) reads naturally with commas as well as newlines; `keywords` must split on
/// newlines only, since a comma can be part of an entry's own text or regex (`/a{2,4}/`) and
/// splitting on it there breaks the entry in two (follow-up of PR #295, ruling 2026-12-05).
fn list_setting(host: &dyn Host, key: &str, split_on: &[char]) -> Vec<String> {
    match host.setting(key) {
        Some(Val::List(items)) => items
            .iter()
            .filter_map(|i| {
                i.as_str()
                    .map(str::to_string)
                    .or_else(|| i.as_i64().map(|n| n.to_string()))
            })
            .collect(),
        Some(Val::Str(s)) => s.split(split_on).map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

fn watched(host: &dyn Host, guild: u64) -> bool {
    host.setting("scope")
        .and_then(|v| v.as_str().map(|s| s == "all"))
        .unwrap_or(false)
        || list_setting(host, "servers", &[',', '\n'])
            .iter()
            .any(|s| s.trim().parse::<u64>() == Ok(guild))
}

fn snippet(content: &str) -> String {
    let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(SNIPPET) {
        Some((cut, _)) => format!("{}…", &flat[..cut]),
        None => flat,
    }
}

impl State {
    fn refresh(&mut self, host: &mut dyn Host) {
        let from = (
            list_setting(host, "keywords", &['\n']),
            host.setting("wholeWords")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
        );
        if self.built_from.as_ref() != Some(&from) {
            let (keywords, invalid) = parse(&from.0, from.1);
            self.keywords = keywords;
            self.built_from = Some(from);
            if invalid > 0 {
                let n = invalid.to_string();
                let title = host.t("keyword_notify-plugin-title", &[]);
                let body = host.t("keyword_notify-invalid", &[("count", &n)]);
                host.notify(&title, &body);
            }
        }
        if !self.loaded {
            self.loaded = true;
            if let Some(Val::List(items)) = host.kv_get(KV_HISTORY) {
                self.history = items.iter().filter_map(Found::from_val).collect();
            }
        }
    }

    /// The match `d` (a `MESSAGE_CREATE`) gives, if any.
    fn check(&mut self, host: &dyn Host, d: &Val) -> Option<Found> {
        let guild = d.id_at(&["guild_id"])?;
        let id = d.id_at(&["id"])?;
        let channel = d.id_at(&["channel_id"])?;
        let content = d.str_at(&["content"]).filter(|c| !c.is_empty())?;
        let author = d.get("author")?;
        if author.get("bot").and_then(Val::as_bool) == Some(true)
            // Any of your accounts: with two signed in, each sees what the other writes.
            || author
                .id_at(&["id"])
                .is_some_and(|a| host.self_ids().contains(&a))
            || self.keywords.is_empty()
            || !watched(host, guild)
            || self.seen.contains(&id)
        {
            return None;
        }
        let (keyword, range) = self
            .keywords
            .iter()
            .find_map(|k| Some((k.line.clone(), k.matcher.find(content)?)))?;
        self.seen.push_back(id);
        if self.seen.len() > SEEN {
            self.seen.pop_front();
        }
        let server = self
            .guilds
            .guild(guild)
            .map(|g| g.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| guild.to_string());
        let place = match self.guilds.channel(channel) {
            Some(c) if !c.name.is_empty() => format!("{server} · #{}", c.name),
            _ => server,
        };
        let name = |k: &str| author.str_at(&[k]).filter(|s| !s.is_empty());
        let found = Found {
            keyword,
            text: content[range].to_string(),
            guild,
            channel,
            message: id,
            place,
            author: name("global_name")
                .or_else(|| name("username"))
                .unwrap_or("?")
                .to_string(),
            snippet: snippet(content),
        };
        self.history.insert(0, found.clone());
        self.history.truncate(HISTORY);
        Some(found)
    }

    fn report(&self, host: &dyn Host) -> String {
        if self.history.is_empty() {
            return host.t("keyword_notify-none", &[]);
        }
        let mut out = host.t("keyword_notify-header", &[]);
        for f in self.history.iter().take(15) {
            let line = host.t(
                "keyword_notify-line",
                &[
                    ("text", &f.text),
                    ("place", &f.place),
                    ("author", &f.author),
                    ("link", &f.link()),
                ],
            );
            if out.chars().count() + line.chars().count() + 1 > 2000 {
                break;
            }
            out.push('\n');
            out.push_str(&line);
        }
        out
    }
}

pub struct KeywordNotify {
    manifest: Manifest,
    state: Shared<State>,
}

impl KeywordNotify {
    pub fn new() -> KeywordNotify {
        KeywordNotify {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "KeywordNotify",
                    env!("CARGO_PKG_VERSION"),
                    "Notify you when someone says one of your keywords",
                );
                m.authors = vec!["Cheterin Group".into()];
                m
            },
            state: Shared::default(),
        }
    }

    /// `/phoecord keywords`. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "keywords",
            "Show the last keyword matches",
            move |host: &mut dyn Host, _: &Args| state.lock().report(host),
        )
        .boxed()
    }
}

impl Default for KeywordNotify {
    fn default() -> Self {
        Self::new()
    }
}

fn wanted(name: &str) -> bool {
    name == "MESSAGE_CREATE" || is_one_of(name, Guilds::EVENTS)
}

impl Plugin for KeywordNotify {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Dispatch { name } if wanted(name))
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::Dispatch { name, payload, .. } = event else {
            return Verdict::Pass;
        };
        let d = dispatch_data(payload);
        let found = {
            let mut st = self.state.lock();
            if is_one_of(name, Guilds::EVENTS) {
                st.guilds.observe(name, d);
            }
            if name != "MESSAGE_CREATE" {
                return Verdict::Pass;
            }
            st.refresh(host);
            st.check(host, d)
                .map(|f| (f, st.history.iter().map(Found::to_val).collect()))
        };
        if let Some((f, history)) = found {
            host.kv_set(KV_HISTORY, Val::List(history));
            let title = host.t(
                "keyword_notify-title",
                &[("text", &f.text), ("place", &f.place)],
            );
            let body = format!("{}: {}", f.author, f.snippet);
            host.notify(&title, &body);
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn list(items: &[&str]) -> Val {
        Val::List(items.iter().map(|s| Val::Str((*s).into())).collect())
    }

    fn host(keywords: &[&str]) -> Rec {
        let mut h = Rec::default()
            .with("keywords", list(keywords))
            .with("servers", list(&["1"]));
        h.self_id = Some(99);
        h
    }

    fn send(p: &KeywordNotify, h: &mut Rec, t: &str, d: &str) {
        let mut frame = j(&format!(r#"{{"op":0,"t":"{t}","d":{d}}}"#));
        p.on_event(
            h,
            Event::Dispatch {
                name: t,
                payload: &mut frame,
                extra: &mut Vec::new(),
            },
        );
    }

    fn msg(id: u64, guild: u64, author: u64, text: &str) -> String {
        format!(
            r#"{{"id":"{id}","guild_id":"{guild}","channel_id":"10","content":"{text}","author":{{"id":"{author}","username":"ann"}}}}"#
        )
    }

    #[test]
    fn notifies_once_per_match_in_watched_servers() {
        let p = KeywordNotify::new();
        let mut h = host(&["phoecord\n# a comment", "/nix(os)?-rebuild/i"]);
        send(
            &p,
            &mut h,
            "GUILD_CREATE",
            r#"{"id":"1","name":"Home","channels":[{"id":"10","name":"general","type":0}]}"#,
        );
        send(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            &msg(5, 1, 2, "I love PhoeCord!"),
        );
        assert_eq!(h.notes.len(), 1);
        assert!(h.notes[0].0.contains("PhoeCord"), "{:?}", h.notes);
        assert!(h.notes[0].0.contains("Home · #general"), "{:?}", h.notes);
        assert_eq!(h.notes[0].1, "ann: I love PhoeCord!");
        // The same message again, another server, your own, a bot, a part of a word, a comment.
        send(&p, &mut h, "MESSAGE_CREATE", &msg(5, 1, 2, "PhoeCord"));
        send(&p, &mut h, "MESSAGE_CREATE", &msg(6, 2, 2, "phoecord"));
        send(&p, &mut h, "MESSAGE_CREATE", &msg(7, 1, 99, "phoecord"));
        send(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            r#"{"id":"8","guild_id":"1","channel_id":"10","content":"phoecord","author":{"id":"3","bot":true}}"#,
        );
        send(&p, &mut h, "MESSAGE_CREATE", &msg(9, 1, 2, "phoecords"));
        send(&p, &mut h, "MESSAGE_CREATE", &msg(10, 1, 2, "a comment"));
        assert_eq!(h.notes.len(), 1);
        send(
            &p,
            &mut h,
            "MESSAGE_CREATE",
            &msg(11, 1, 2, "run NixOS-Rebuild now"),
        );
        assert_eq!(h.notes.len(), 2);
        assert!(h.notes[1].0.contains("NixOS-Rebuild"));
        // Kept in the store, newest first.
        let Some(Val::List(saved)) = h.kv.get(KV_HISTORY) else {
            panic!("no history");
        };
        assert_eq!(saved.len(), 2);
        assert_eq!(saved[0].id_at(&["message"]), Some(11));
    }

    #[test]
    fn a_message_of_your_other_account_is_yours_too() {
        let p = KeywordNotify::new();
        let mut h = host(&["phoecord"]);
        h.other_accounts = vec![98];
        send(&p, &mut h, "MESSAGE_CREATE", &msg(5, 1, 98, "phoecord"));
        assert!(h.notes.is_empty(), "{:?}", h.notes);
        send(&p, &mut h, "MESSAGE_CREATE", &msg(6, 1, 2, "phoecord"));
        assert_eq!(h.notes.len(), 1);
    }

    #[test]
    fn scope_all_partial_words_and_the_command() {
        let p = KeywordNotify::new();
        let cmd = p.command();
        let mut h = host(&["bird"])
            .with("scope", Val::Str("all".into()))
            .with("wholeWords", Val::Bool(false));
        assert!(cmd.run(&mut h, &Args { options: vec![] }).contains("No"));
        send(&p, &mut h, "MESSAGE_CREATE", &msg(5, 7, 2, "a bluebird"));
        assert_eq!(h.notes.len(), 1);
        let out = cmd.run(&mut h, &Args { options: vec![] });
        assert!(out.contains("https://discord.com/channels/7/10/5"), "{out}");
    }

    #[test]
    fn history_survives_a_restart() {
        let p = KeywordNotify::new();
        let mut h = host(&["cat"]);
        send(&p, &mut h, "MESSAGE_CREATE", &msg(5, 1, 2, "a cat"));
        let kv = h.kv.clone();
        let p = KeywordNotify::new();
        let cmd = p.command();
        let mut h = host(&["cat"]);
        h.kv = kv;
        send(&p, &mut h, "MESSAGE_CREATE", &msg(6, 1, 2, "nothing"));
        assert!(
            cmd.run(&mut h, &Args { options: vec![] })
                .contains("channels/1/10/5")
        );
    }

    #[test]
    fn bad_regexes_and_odd_payloads_are_skipped() {
        let p = KeywordNotify::new();
        // "/(unclosed/" does not compile (reported, once); "/x/q" has an unknown flag and is
        // kept as its own literal text instead (follow-up of PR #295, ruling 2026-12-05).
        let mut h = host(&["/(unclosed/", "/x/q", "ok"]);
        for d in ["null", r#"{"id":"5","guild_id":"1","content":5}"#] {
            send(&p, &mut h, "MESSAGE_CREATE", d);
        }
        send(&p, &mut h, "MESSAGE_CREATE", &msg(6, 1, 2, "ok"));
        assert_eq!(h.notes.len(), 2, "{:?}", h.notes);
        assert_eq!(h.notes[0].0, "KeywordNotify");
        assert!(h.notes[0].1.contains('1'), "{:?}", h.notes[0]);
    }

    /// Follow-up of PR #295 (ruling 2026-12-05): a keyword that does not compile as a regex is
    /// reported once, by count, the same as BlockKeywords' `notifyInvalidRegex`, instead of
    /// being silently dropped.
    #[test]
    fn an_invalid_regex_is_reported_once_per_change_not_per_message() {
        let p = KeywordNotify::new();
        let mut h = host(&["/(unclosed/", "/also(bad/"]);
        send(&p, &mut h, "MESSAGE_CREATE", &msg(1, 1, 2, "anything"));
        send(&p, &mut h, "MESSAGE_CREATE", &msg(2, 1, 2, "anything else"));
        assert_eq!(
            h.notes,
            vec![(
                "KeywordNotify".to_string(),
                "2 keyword(s) are not valid regular expressions and are skipped.".to_string()
            )]
        );
    }

    /// Follow-up of PR #295 (ruling 2026-12-05): a line that merely starts and later has a `/`
    /// but is not meant as a regex (a subreddit name, a path) must still be kept, matched as its
    /// own literal text, not silently dropped for looking like a regex with a bad flag.
    #[test]
    fn a_slash_delimited_entry_with_an_unknown_flag_is_kept_as_its_own_literal_text() {
        let (kws, invalid) = parse(&["/r/rust".to_string()], true);
        assert_eq!(kws.len(), 1);
        assert_eq!(invalid, 0);
        assert!(kws[0].matcher.is_match("check out /r/rust today"));
        assert!(!kws[0].matcher.is_match("rust"));
    }

    /// Follow-up of PR #295 (ruling 2026-12-05): `keywords` typed as one string must split only
    /// on newlines, never commas, since a comma can be part of an entry's own regex
    /// (`/a{2,4}/`); splitting on it there breaks the entry into two invalid halves.
    #[test]
    fn keywords_given_as_one_string_split_only_on_newlines() {
        let h = Rec::default().with("keywords", Val::Str("/a{2,4}/\ncat,dog".into()));
        assert_eq!(
            list_setting(&h, "keywords", &['\n']),
            vec!["/a{2,4}/", "cat,dog"]
        );
        let (kws, invalid) = parse(&list_setting(&h, "keywords", &['\n']), true);
        assert_eq!(kws.len(), 2);
        assert_eq!(invalid, 0);
        assert!(kws[0].matcher.is_match("aaaa"));
        assert!(!kws[0].matcher.is_match("a"));
    }
}
