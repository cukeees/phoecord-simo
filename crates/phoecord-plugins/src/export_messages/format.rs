//! What ExportMessages writes: one message, and the start and end of a file, as HTML, plain text
//! or JSON. Pure. The labels in a file are English, as in Equicord's.
//!
//! **HTML.** Everything that comes from Discord goes through [`escape`], and a link only becomes
//! one when it is a plain `http(s)` address ([`link`]). The page has no script, and its content
//! security policy allows none, nor anything from the network: only its own style. So a message
//! cannot do anything in the file, and opening it tells nobody.

use crate::rmcord::local_offset;
use phoecord_core::Val;

/// Discord's epoch, ms.
pub const EPOCH_MS: i64 = 1_420_070_400_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Html,
    Text,
    Json,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Html, Format::Text, Format::Json];

    /// The name in the command and the window's buttons.
    pub fn name(self) -> &'static str {
        match self {
            Format::Html => "html",
            Format::Text => "text",
            Format::Json => "json",
        }
    }

    pub fn from_name(name: &str) -> Option<Format> {
        match name.trim().to_ascii_lowercase().as_str() {
            "html" => Some(Format::Html),
            "text" | "txt" => Some(Format::Text),
            "json" => Some(Format::Json),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Html => "html",
            Format::Text => "txt",
            Format::Json => "json",
        }
    }

    /// What stands between two messages.
    pub fn between(self) -> &'static str {
        match self {
            Format::Json => ",\n",
            _ => "\n",
        }
    }
}

/// The channel a file is of.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Channel {
    pub id: u64,
    pub guild: Option<u64>,
    /// `general`, or who the DM is with.
    pub name: String,
    /// Whether `name` is a server channel's (shown with a `#`).
    pub server: bool,
}

impl Channel {
    pub fn title(&self) -> String {
        if self.server {
            format!("#{}", self.name)
        } else {
            self.name.clone()
        }
    }
}

/// `text` for HTML, in an element or a quoted attribute; control characters but a line break and
/// a tab are left out.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Whether `url` may be a link in the file: `http` or `https`, no spaces, quotes, angle brackets,
/// backslashes or control characters.
fn plain_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|r| !r.is_empty())
        && !url.chars().any(|c| {
            c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`')
        })
}

/// `label` linking to `url`, or, when `url` may not be a link, both as text.
pub fn link(url: &str, label: &str) -> String {
    if plain_url(url) {
        format!(
            "<a href=\"{}\" rel=\"noopener noreferrer\" target=\"_blank\">{}</a>",
            escape(url),
            escape(label)
        )
    } else if url == label || url.is_empty() {
        escape(label)
    } else {
        format!("{} ({})", escape(label), escape(url))
    }
}

/// `text` escaped, with its plain addresses made links.
pub fn linked(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = ["https://", "http://"]
        .iter()
        .filter_map(|p| rest.find(p))
        .min()
    {
        out.push_str(&escape(&rest[..at]));
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`' | '\\'))
            .unwrap_or(tail.len());
        // A full stop or a bracket after an address belongs to the sentence.
        let url = tail[..end].trim_end_matches(['.', ',', ')', ']', '!', '?', ';', ':', '*', '|']);
        // "https://" and nothing more: past it, so the search goes on.
        let url = if plain_url(url) { url } else { &tail[..end] };
        out.push_str(&link(url, url));
        rest = &tail[url.len()..];
    }
    out.push_str(&escape(rest));
    out
}

/// The moment a snowflake was made, unix ms.
pub fn time_of(id: u64) -> i64 {
    (id >> 22) as i64 + EPOCH_MS
}

/// `YYYY-MM-DD HH:MM:SS` in local time.
pub fn local_time(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let Ok(t) = time::OffsetDateTime::from_unix_timestamp(secs + local_offset(secs)) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.year(),
        u8::from(t.month()),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    )
}

fn str<'a>(v: &'a Val, path: &[&str]) -> &'a str {
    v.str_at(path).unwrap_or("")
}

fn list<'a>(v: &'a Val, key: &str) -> &'a [Val] {
    v.get(key).map(Val::as_list).unwrap_or(&[])
}

/// A user as Equicord writes one: the name, with the old number where there still is one.
fn user(u: &Val) -> String {
    let name = str(u, &["username"]);
    match str(u, &["discriminator"]) {
        "" | "0" | "0000" => name.to_string(),
        n => format!("{name}#{n}"),
    }
}

/// `content` with the mentions of users that the message names (`mentions`) as `@name`.
fn content(m: &Val) -> String {
    let mut text = str(m, &["content"]).to_string();
    for u in list(m, "mentions") {
        if let Some(id) = u.id_at(&["id"]) {
            let name = format!("@{}", str(u, &["username"]));
            text = text
                .replace(&format!("<@{id}>"), &name)
                .replace(&format!("<@!{id}>"), &name);
        }
    }
    text
}

/// What a message of Discord's own says; `None` for one a person wrote (a message, a reply, a
/// command's answer) or a kind not known.
fn notice(m: &Val) -> Option<&'static str> {
    Some(match m.get("type").and_then(Val::as_i64).unwrap_or(0) {
        1 => "added someone to the group",
        2 => "removed someone from the group, or left it",
        3 => "started a call",
        4 => "changed the channel's name",
        5 => "changed the channel's icon",
        6 => "pinned a message",
        7 => "joined the server",
        8..=11 => "boosted the server",
        12 => "followed a channel",
        18 => "started a thread",
        21 => "started this thread",
        46 => "a poll ended",
        _ => return None,
    })
}

/// A line or a file under a message: what it is, its text, its address.
struct Extra {
    kind: &'static str,
    text: String,
    url: String,
}

fn extras(m: &Val) -> Vec<Extra> {
    let mut out = Vec::new();
    let mut add = |kind, text: &str, url: &str| {
        out.push(Extra {
            kind,
            text: text.to_string(),
            url: url.to_string(),
        })
    };
    for a in list(m, "attachments") {
        add("Attachment", str(a, &["filename"]), str(a, &["url"]));
    }
    for e in list(m, "embeds") {
        let title = str(e, &["title"]);
        let about = str(e, &["description"]);
        let url = str(e, &["url"]);
        let parts: Vec<&str> = [title, about]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        let text = parts.join("\n");
        if !text.is_empty() || !url.is_empty() {
            add("Embed", if text.is_empty() { url } else { &text }, url);
        }
        for f in list(e, "fields") {
            let field = format!("{}: {}", str(f, &["name"]), str(f, &["value"]));
            add("Embed field", &field, "");
        }
    }
    for s in list(m, "sticker_items") {
        add("Sticker", str(s, &["name"]), "");
    }
    if let Some(poll) = m.get("poll") {
        add("Poll", str(poll, &["question", "text"]), "");
        for a in list(poll, "answers") {
            add("Poll answer", str(a, &["poll_media", "text"]), "");
        }
    }
    let reactions: Vec<String> = list(m, "reactions")
        .iter()
        .map(|r| {
            let count = r.get("count").and_then(Val::as_i64).unwrap_or(1);
            format!("{} {count}", str(r, &["emoji", "name"]))
        })
        .collect();
    if !reactions.is_empty() {
        add("Reactions", &reactions.join(", "), "");
    }
    out
}

/// Whose message this one answers, and its first words.
fn answered(m: &Val) -> Option<(Option<u64>, String)> {
    let r = m
        .get("referenced_message")
        .filter(|r| r.get("author").is_some())?;
    let words = content(r);
    let mut short: String = words.chars().take(80).collect();
    if short.len() < words.len() {
        short.push('…');
    }
    let line = format!("{}: {}", user(r.get("author")?), short.replace('\n', " "));
    Some((r.id_at(&["id"]), line))
}

/// One message.
pub fn message(m: &Val, format: Format) -> String {
    match format {
        Format::Json => m.to_json().to_string(),
        Format::Text => text(m),
        Format::Html => html(m),
    }
}

/// Equicord's text: `[time] name: content`, then its attachments and the rest, indented.
fn text(m: &Val) -> String {
    let id = m.id_at(&["id"]).unwrap_or(0);
    let author = m.get("author").map(user).unwrap_or_default();
    let mut out = format!("[{}] {author}", local_time(time_of(id)));
    match notice(m) {
        Some(n) => {
            out.push_str(&format!(" {n}"));
            let words = content(m);
            if !words.is_empty() {
                out.push_str(&format!(": {words}"));
            }
        }
        None => out.push_str(&format!(": {}", content(m))),
    }
    if m.str_at(&["edited_timestamp"]).is_some() {
        out.push_str(" (edited)");
    }
    if let Some((_, line)) = answered(m) {
        out.push_str(&format!("\n  Reply to {line}"));
    }
    let forwards = list(m, "message_snapshots")
        .iter()
        .filter_map(|s| s.get("message"));
    let mut extra = extras(m);
    for f in forwards {
        out.push_str(&format!("\n  Forwarded: {}", content(f)));
        extra.extend(extras(f));
    }
    for e in extra {
        let url = match e.url.as_str() {
            "" => String::new(),
            u if u == e.text => String::new(),
            u => format!(" ({u})"),
        };
        out.push_str(&format!("\n  {}: {}{url}", e.kind, e.text));
    }
    out
}

fn extras_html(m: &Val) -> String {
    extras(m)
        .iter()
        .map(|e| {
            let body = if e.url.is_empty() {
                linked(&e.text)
            } else {
                link(&e.url, &e.text)
            };
            format!("<div class=\"x\"><b>{}</b> {body}</div>", e.kind)
        })
        .collect()
}

fn html(m: &Val) -> String {
    let id = m.id_at(&["id"]).unwrap_or(0);
    let name = m.get("author").map(user).unwrap_or_default();
    let shown = match str(m, &["author", "global_name"]) {
        "" => name.as_str(),
        n => n,
    };
    let bot = m.at(&["author", "bot"]).and_then(Val::as_bool) == Some(true);
    let mut out = format!(
        "<div class=\"m\" id=\"m{id}\"><b class=\"a\" title=\"{}\">{}</b>{} <time>{}</time>",
        escape(&name),
        escape(shown),
        if bot { " <i>app</i>" } else { "" },
        local_time(time_of(id))
    );
    if m.str_at(&["edited_timestamp"]).is_some() {
        out.push_str(" <i>edited</i>");
    }
    if let Some((to, line)) = answered(m) {
        let line = escape(&line);
        out.push_str(&match to {
            Some(to) => format!("<div class=\"r\"><a href=\"#m{to}\">↪ {line}</a></div>"),
            None => format!("<div class=\"r\">↪ {line}</div>"),
        });
    }
    if let Some(n) = notice(m) {
        out.push_str(&format!(" <i>{n}</i>"));
    }
    let words = content(m);
    if !words.is_empty() {
        out.push_str(&format!("<div class=\"c\">{}</div>", linked(&words)));
    }
    out.push_str(&extras_html(m));
    for f in list(m, "message_snapshots")
        .iter()
        .filter_map(|s| s.get("message"))
    {
        out.push_str(&format!(
            "<div class=\"f\"><i>Forwarded</i><div class=\"c\">{}</div>{}</div>",
            linked(&content(f)),
            extras_html(f)
        ));
    }
    out.push_str("</div>");
    out
}

const STYLE: &str = "body{margin:0 auto;padding:24px;max-width:900px;background:#313338;\
color:#dbdee1;font:15px/1.4 'gg sans','Segoe UI',sans-serif}h1{font-size:22px;margin:0}\
p,time,i{color:#949ba4;font-size:12px}.m{padding:6px 0;border-top:1px solid #3f4147;\
overflow-wrap:anywhere;unicode-bidi:isolate}.a{color:#f2f3f5;unicode-bidi:isolate}\
.c{white-space:pre-wrap;unicode-bidi:isolate}.x{font-size:13px;white-space:pre-wrap;\
unicode-bidi:isolate}.r{font-size:13px;opacity:.8}.f{border-left:3px solid #4e5058;\
padding-left:8px}a{color:#00a8fc;text-decoration:none}.m:target{background:#3a3c43}";

/// The start and the end of a file of `count` messages of `channel`, made at `now` (unix ms).
pub fn ends(format: Format, channel: &Channel, count: u64, now: i64) -> (String, String) {
    let title = channel.title();
    let when = local_time(now);
    match format {
        Format::Html => (
            format!(
                "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\
                 <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
                 style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">\
                 <meta name=\"referrer\" content=\"no-referrer\">\
                 <title>{0}</title><style>{STYLE}</style></head><body>\n<h1>{0}</h1>\
                 <p>{count} messages, exported {when}. Discord's links to attachments stop working \
                 after about a day.</p>\n",
                escape(&title)
            ),
            "\n</body></html>\n".to_string(),
        ),
        Format::Text => (
            format!("{title}\n{count} messages, exported {when}\n\n"),
            "\n".to_string(),
        ),
        Format::Json => {
            let name = serde_json::Value::String(channel.name.clone());
            let guild = match channel.guild {
                Some(g) => format!("\"{g}\""),
                None => "null".to_string(),
            };
            (
                format!(
                    "{{\"channel\":{{\"id\":\"{}\",\"name\":{name},\"guild_id\":{guild}}},\
                     \"exported\":{now},\"count\":{count},\"messages\":[\n",
                    channel.id
                ),
                "\n]}\n".to_string(),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    /// Every `<` of the page starts one of the tags this file writes.
    fn only_our_tags(page: &str) {
        const TAGS: &[&str] = &[
            "!DOCTYPE html",
            "html",
            "head",
            "meta ",
            "title",
            "style",
            "body",
            "h1",
            "p",
            "div ",
            "div",
            "b ",
            "b",
            "i",
            "time",
            "a ",
            "a",
        ];
        for (at, _) in page.match_indices('<') {
            let tag = page[at + 1..].trim_start_matches('/');
            assert!(
                TAGS.iter().any(|t| tag
                    .strip_prefix(t)
                    .is_some_and(|r| t.ends_with(' ') || r.starts_with('>'))),
                "{}",
                &page[at..page.len().min(at + 40)]
            );
        }
    }

    #[test]
    fn nothing_in_a_message_becomes_markup_or_script() {
        const EVIL: &str = r#"\"><script>alert(1)</script><img src=x onerror=alert(1)>'"#;
        let all = j(&format!(
            r#"{{"id":"175928847299117063","type":0,"content":"{EVIL} javascript:alert(1) https://x.example/\"onmouseover=alert(1) &lt;",
            "edited_timestamp":"x",
            "author":{{"id":"1","username":"{EVIL}","global_name":"{EVIL}","discriminator":"{EVIL}","bot":true}},
            "mentions":[{{"id":"5","username":"{EVIL}"}}],
            "attachments":[{{"filename":"{EVIL}","url":"javascript:alert(1)"}},{{"filename":"a","url":"https://x.example/{EVIL}"}},{{"filename":"b","url":"data:text/html,{EVIL}"}}],
            "embeds":[{{"title":"{EVIL}","description":"{EVIL}","url":"JaVaScRiPt:alert(1)","fields":[{{"name":"{EVIL}","value":"{EVIL}"}}]}}],
            "sticker_items":[{{"name":"{EVIL}"}}],
            "poll":{{"question":{{"text":"{EVIL}"}},"answers":[{{"poll_media":{{"text":"{EVIL}"}}}}]}},
            "reactions":[{{"count":2,"emoji":{{"name":"{EVIL}"}}}}],
            "referenced_message":{{"id":"3","content":"<@5> {EVIL}","author":{{"username":"{EVIL}"}},"mentions":[]}},
            "message_snapshots":[{{"message":{{"content":"{EVIL}","attachments":[{{"filename":"{EVIL}","url":"{EVIL}"}}]}}}}]}}"#
        ));
        let channel = Channel {
            id: 9,
            guild: None,
            name: EVIL.replace("\\\"", "\""),
            server: false,
        };
        let (head, tail) = ends(Format::Html, &channel, 1, EPOCH_MS);
        let page = format!("{head}{}{tail}", message(&all, Format::Html));
        only_our_tags(&page);
        for href in page.split("href=\"").skip(1) {
            let href = &href[..href.find('"').unwrap()];
            assert!(
                href.starts_with("https://") || href.starts_with("#m"),
                "{href}"
            );
        }
        assert!(page.contains("default-src 'none'"));
        assert!(!page.contains("script-src"));
        // An attribute never ends early: no quote of a message is left as one.
        assert!(!page.contains("\"onmouseover"));
        assert!(!page.contains("\u{0}"));
    }

    #[test]
    fn links_are_made_of_plain_addresses_only() {
        assert_eq!(escape("a<b>&\"'\u{1b}\n"), "a&lt;b&gt;&amp;&quot;&#39;\n");
        let l = linked("see https://a.example/x?y=1&z=2. And (http://b.example/) https://");
        assert!(
            l.contains("href=\"https://a.example/x?y=1&amp;z=2\""),
            "{l}"
        );
        assert!(l.contains(">http://b.example/</a>)"), "{l}");
        assert!(l.ends_with(" https://"), "{l}");
        assert_eq!(l.matches("<a ").count(), 2);
        assert_eq!(link("ftp://a", "b"), "b (ftp://a)");
        assert_eq!(link("", "b"), "b");
        assert_eq!(
            linked("https:// https://é.example/ü")
                .matches("<a ")
                .count(),
            1
        );
    }

    #[test]
    fn text_reads_as_equicords() {
        let m = j(
            r#"{"id":"175928847299117063","type":0,"content":"hi <@5>","author":{"username":"ann","discriminator":"0"},
            "mentions":[{"id":"5","username":"bob"}],
            "attachments":[{"filename":"a.png","url":"https://cdn.discordapp.com/a.png"}],
            "embeds":[{"title":"T","description":"D","url":"https://e.example/"}]}"#,
        );
        let t = message(&m, Format::Text);
        let time = local_time(time_of(175_928_847_299_117_063));
        assert_eq!(
            t,
            format!(
                "[{time}] ann: hi @bob\n  Attachment: a.png (https://cdn.discordapp.com/a.png)\n  \
                 Embed: T\nD (https://e.example/)"
            )
        );
        let join = j(
            r#"{"id":"1","type":7,"content":"","author":{"username":"ann","discriminator":"1234"}}"#,
        );
        assert!(message(&join, Format::Text).ends_with("] ann#1234 joined the server"));
    }

    #[test]
    fn json_is_json_with_the_messages_as_discord_sent_them() {
        let m = j(r#"{"id":"2","content":"a\"</script>","flags":0}"#);
        let channel = Channel {
            id: 9,
            guild: Some(7),
            name: "ge\"n".into(),
            server: true,
        };
        let (head, tail) = ends(Format::Json, &channel, 2, 5);
        let one = message(&m, Format::Json);
        let file = format!("{head}{one}{}{one}{tail}", Format::Json.between());
        let v: serde_json::Value = serde_json::from_str(&file).unwrap();
        assert_eq!(v["messages"][1]["content"], "a\"</script>");
        assert_eq!(v["channel"]["guild_id"], "7");
        assert_eq!(v["channel"]["name"], "ge\"n");
        let (head, tail) = ends(Format::Json, &Channel::default(), 0, 5);
        assert!(serde_json::from_str::<serde_json::Value>(&format!("{head}{tail}")).is_ok());
    }
}
