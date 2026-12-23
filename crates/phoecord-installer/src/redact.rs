//! Removes secrets and personal data from log text before a user sends it to someone else.
//!
//! It errs on the side of masking: a lost detail in a log costs a question, a leaked token costs
//! the account. Discord IDs become stable labels (`<id:1>`), so lines about the same server or
//! person can still be matched within one report.

use regex::{Captures, Regex};
use std::collections::HashMap;

/// Keys whose value is an identifier of the machine in a macOS crash report.
const CRASH_IDS: &str =
    "crashReporterKey|deviceIdentifierForVendor|sleepWakeUUID|bootSessionUUID|userID";

pub struct Redactor {
    rules: Vec<(Regex, &'static str)>,
    /// `(text, replacement)`: the home folder first, then names matched as whole words.
    home: Option<String>,
    names: Vec<(Regex, &'static str)>,
    snowflake: Regex,
    ids: HashMap<String, usize>,
}

fn rule(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a fixed pattern")
}

impl Redactor {
    /// `home`, `user` and `host`: this machine's home folder, account name and host name.
    pub fn new(home: Option<&str>, user: Option<&str>, host: Option<&str>) -> Redactor {
        let crash_ids = format!(r#""({CRASH_IDS})"(\s*:\s*)("[^"]*"|\d+)"#);
        let rules = vec![
            // Discord tokens, wherever they stand.
            (rule(r"mfa\.[A-Za-z0-9_-]{20,}"), "<token>"),
            (
                rule(r"[A-Za-z0-9_-]{23,}\.[A-Za-z0-9_-]{6,7}\.[A-Za-z0-9_-]{25,}"),
                "<token>",
            ),
            // Headers: the rest of the line.
            (
                rule(
                    r#"(?i)\b(authorization|set-cookie|cookie|x-super-properties|x-fingerprint)\b("?\s*[:=]).*"#,
                ),
                "$1$2 <hidden>",
            ),
            (
                rule(
                    r#"(?i)\b([a-z_]*token|password|passwd|secret|api[_-]?key|session[_-]?id|ticket)\b(\\*"?\s*[:=]\s*\\*"?)[^\s"'\\,&;}<]+"#,
                ),
                "$1$2<hidden>",
            ),
            (rule(r"[\w.+-]+@[\w-]+(\.[\w-]+)*\.[A-Za-z]{2,}"), "<email>"),
            // `scheme://user:password@host`
            (rule(r#"([a-z][a-z0-9+.-]*://)[^/\s"@]+@"#), "$1<hidden>@"),
            (
                rule(r#"((?:https?|wss?)://[^\s"'?]+)\?[^\s"')]+"#),
                "$1?<query>",
            ),
            (rule(r"(webhooks/\d+/)[A-Za-z0-9_-]+"), "$1<token>"),
            (
                rule(r"(discord\.gg/|discord\.com/invite/|/invites/)[A-Za-z0-9-]+"),
                "$1<invite>",
            ),
            // What the client's own UI sent: may quote what the user typed.
            (
                rule(
                    r"(loader (?:ui\.event \S+|modal_event not run|menu_action without its fields):).*",
                ),
                "$1 <payload>",
            ),
            // A replacement rule the user wrote, with the parser's quote of it.
            (
                rule(
                    r"(?s)(TextReplace: invalid regex )`.*?` skipped: (?:regex parse error:.*?\nerror: )?",
                ),
                "$1<rule> skipped: ",
            ),
            (rule(&crash_ids), r#""$1"$2"<hidden>""#),
            (
                rule(r"\b(?:[0-9a-fA-F]{1,4}:){5,7}[0-9a-fA-F]{1,4}\b"),
                "<ip>",
            ),
            (
                rule(r"\b(?:[23][0-9a-fA-F]{3}|fe80):[0-9a-fA-F]{0,4}:[0-9a-fA-F:]*"),
                "<ip>",
            ),
        ];
        let word = |s: Option<&str>, to: &'static str| {
            s.filter(|s| s.chars().count() >= 3)
                .map(|s| (rule(&format!(r"(?i)\b{}\b", regex::escape(s))), to))
        };
        Redactor {
            rules,
            home: home.filter(|h| h.len() > 1).map(str::to_string),
            names: [word(host, "<host>"), word(user, "<user>")]
                .into_iter()
                .flatten()
                .collect(),
            snowflake: rule(r"\b\d{17,20}\b"),
            ids: HashMap::new(),
        }
    }

    pub fn redact(&mut self, text: &str) -> String {
        let mut out = match &self.home {
            // In JSON (`install.log`) and debug output a Windows path has its `\` doubled.
            Some(h) => text
                .replace(h.as_str(), "~")
                .replace(&h.replace('\\', r"\\"), "~"),
            None => text.to_string(),
        };
        for (re, to) in &self.rules {
            out = re.replace_all(&out, *to).into_owned();
        }
        // Someone else's home folder (a path from a build machine or another account).
        out = rule(r"(/Users/|/home/)[^/\s\x22']+")
            .replace_all(&out, "$1<user>")
            .into_owned();
        // The same on Windows, also with the doubled backslashes of JSON. A name may have spaces:
        // up to the next backslash when there is one, else one word.
        out = rule(r#"(?i)(\\+Users\\+)(?:[^\\/:*?"'<>|\r\n]+(\\)|[^\\/\s"'<]+)"#)
            .replace_all(&out, "$1<user>$2")
            .into_owned();
        out = rule(r"\b(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\b")
            .replace_all(&out, |c: &Captures| {
                let local = &c[1] == "127" || &c[0] == "0.0.0.0";
                let ip = (1..5).all(|i| c[i].parse::<u8>().is_ok());
                if ip && !local {
                    "<ip>".to_string()
                } else {
                    c[0].to_string()
                }
            })
            .into_owned();
        for (re, to) in &self.names {
            out = re.replace_all(&out, *to).into_owned();
        }
        let ids = &mut self.ids;
        self.snowflake
            .replace_all(&out, |c: &Captures| {
                let next = ids.len() + 1;
                let n = *ids.entry(c[0].to_string()).or_insert(next);
                format!("<id:{n}>")
            })
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(s: &str) -> String {
        Redactor::new(Some("/Users/anna"), Some("anna"), Some("Annas-Mac")).redact(s)
    }

    /// Put together at run time, so no scanner takes the source for a real token.
    fn fake_token() -> String {
        [&"A".repeat(24), &"b".repeat(6), &"c".repeat(38)]
            .map(String::as_str)
            .join(".")
    }

    #[test]
    fn tokens_cookies_and_passwords_are_hidden() {
        let t = fake_token();
        assert_eq!(clean(&format!("sent {t} on")), "sent <token> on");
        assert_eq!(clean("mfa.abcdefghijklmnopqrstuvwxyz"), "<token>");
        assert_eq!(
            clean("Authorization: Bot abc def"),
            "Authorization: <hidden>"
        );
        assert_eq!(clean("cookie: a=1; b=2"), "cookie: <hidden>");
        assert_eq!(
            clean(r#"{"access_token":"abc123","x":1}"#),
            r#"{"access_token":"<hidden>","x":1}"#
        );
        assert_eq!(clean("password=hunter2 ok"), "password=<hidden> ok");
        assert_eq!(
            clean("upstream socks5://bob:pw@10.1.2.3:1080"),
            "upstream socks5://<hidden>@<ip>:1080"
        );
    }

    #[test]
    fn a_windows_home_folder_is_hidden_in_json_too() {
        // The account name need not be the folder's name.
        let mut r = Redactor::new(Some(r"C:\Users\anna_000"), Some("Anna K"), None);
        assert_eq!(r.redact(r"C:\Users\anna_000\x.log"), r"~\x.log");
        assert_eq!(
            r.redact(r#"{"path":"C:\\Users\\anna_000\\x.log"}"#),
            r#"{"path":"~\\x.log"}"#
        );
    }

    #[test]
    fn personal_data_is_hidden() {
        assert_eq!(clean("mail a.b+c@example.co.uk."), "mail <email>.");
        assert_eq!(
            clean("/Users/anna/Library/x and /Users/bob/y"),
            "~/Library/x and /Users/<user>/y"
        );
        assert_eq!(clean("Anna on Annas-Mac"), "<user> on <host>");
        assert_eq!(
            clean("https://cdn.discordapp.com/a.png?ex=1&hm=2 discord.gg/AbC12"),
            "https://cdn.discordapp.com/a.png?<query> discord.gg/<invite>"
        );
        assert_eq!(
            clean("loader ui.event modal_submit: {\"text\":\"hi\"}"),
            "loader ui.event modal_submit: <payload>"
        );
        assert_eq!(clean("2a02:6b8::feed:ff from 95.24.1.7"), "<ip> from <ip>");
        assert_eq!(
            clean(r#""crashReporterKey" : "AB-12", "userID" : 501"#),
            r#""crashReporterKey" : "<hidden>", "userID" : "<hidden>""#
        );
    }

    #[test]
    fn a_users_own_replacement_rule_is_hidden() {
        assert_eq!(
            clean(
                "TextReplace: invalid regex `(my name` skipped: regex parse error:\n    (my name\n    ^\nerror: unclosed group\nnext"
            ),
            "TextReplace: invalid regex <rule> skipped: unclosed group\nnext"
        );
        assert_eq!(
            clean("TextReplace: invalid regex `/a/x` skipped: flag `x` is not supported"),
            "TextReplace: invalid regex <rule> skipped: flag `x` is not supported"
        );
    }

    #[test]
    fn json_inside_json_is_masked_too() {
        assert_eq!(
            clean(r#"{"msg":"{\"token\":\"abc123\",\"session_id\":\"0f9e\"}"}"#),
            r#"{"msg":"{\"token\":\"<hidden>\",\"session_id\":\"<hidden>\"}"}"#
        );
    }

    #[test]
    fn a_windows_home_folder_is_hidden_however_it_is_written() {
        // The account's name is not always the folder's.
        let mut r = Redactor::new(Some(r"C:\Users\annap"), Some("Anna Petrova"), None);
        let mut clean = |s: &str| r.redact(s);
        assert_eq!(clean(r"C:\Users\annap\x.log"), r"~\x.log");
        assert_eq!(
            clean(r#"{"path":"C:\\Users\\annap\\x.log"}"#),
            r#"{"path":"~\\x.log"}"#
        );
        assert_eq!(
            clean(r"C:\Users\Bob Smith\y and D:\Users\bob"),
            r"C:\Users\<user>\y and D:\Users\<user>"
        );
    }

    #[test]
    fn ids_get_stable_labels() {
        let mut r = Redactor::new(None, None, None);
        assert_eq!(
            r.redact("pick:157550539830618535 in 157216407552838873"),
            "pick:<id:1> in <id:2>"
        );
        assert_eq!(r.redact("again 157216407552838873"), "again <id:2>");
    }

    #[test]
    fn what_a_fix_needs_stays() {
        for s in [
            "[1797366033.235] [pid 40571] proxy on 127.0.0.1:18463",
            "access_gate: patched (rva 0x36a9778) on 2.0.101321",
            "structural http_send: missed (core::fmt::Write) at 22:06:01",
            "client build: code sha256 870a9c31dce1a92f26b34d5484ad1177616762b20e27870493116172742aa0c4",
        ] {
            assert_eq!(clean(s), s);
        }
    }
}
