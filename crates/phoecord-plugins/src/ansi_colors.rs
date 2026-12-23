//! AnsiColors: coloured text in `ansi` code blocks works in the messages you send (PhoeCord's
//! own, not a Vencord plugin).
//!
//! Discord colours a ```` ```ansi ```` block by its SGR codes: the ESC character (U+001B), then
//! `[0;31m`. Phoenix draws such blocks in colour itself, but its message box drops ESC from what
//! is typed or pasted, so the message goes out with a bare `[0;31m`; editing a coloured message
//! drops them too. This plugin puts ESC back in front of each code, inside `ansi` blocks only,
//! when a message is sent or edited. A code that still has its ESC is left alone, so nothing
//! doubles once Discord fixes the box.

use crate::clear_urls::is_message_send;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use regex::{Captures, Regex};
use std::sync::LazyLock;

const ESC: char = '\u{1b}';
const FENCE: &str = "```";

/// Discord's message limits, in UTF-16 units: without Nitro and with it.
const LIMITS: [usize; 2] = [2000, 4000];

/// An SGR code, with the ESC before it when there is one.
static CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\x1b?\[(?:\d{1,3}(?:;\d{1,3})*)?m").expect("a constant pattern"));

/// `text` with ESC back before the codes of its `ansi` blocks; `None` when nothing is missing.
pub fn restore(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find(FENCE) {
        let inner = open + FENCE.len();
        // A fence that never closes is no code block.
        let Some(len) = rest[inner..].find(FENCE) else {
            break;
        };
        let block = &rest[inner..inner + len];
        out.push_str(&rest[..inner]);
        match block.split_once('\n') {
            Some((lang, code)) if lang.eq_ignore_ascii_case("ansi") => {
                out.push_str(lang);
                out.push('\n');
                out.push_str(&CODE.replace_all(code, |c: &Captures<'_>| {
                    format!("{ESC}{}", c[0].trim_start_matches(ESC))
                }));
            }
            _ => out.push_str(block),
        }
        out.push_str(FENCE);
        rest = &rest[inner + len + FENCE.len()..];
    }
    out.push_str(rest);
    (out != text).then_some(out)
}

/// How far the added characters take the message over the limit it was under; `None` when they
/// do not (Discord would refuse a longer one).
fn over(old: &str, new: &str) -> Option<usize> {
    let units = |s: &str| s.encode_utf16().count();
    let (old, new) = (units(old), units(new));
    LIMITS
        .into_iter()
        .find(|limit| old <= *limit)
        .and_then(|limit| new.checked_sub(limit))
        .filter(|n| *n > 0)
}

pub struct AnsiColors {
    manifest: Manifest,
}

impl AnsiColors {
    pub fn new() -> AnsiColors {
        let mut manifest = Manifest::new(
            "ansi_colors",
            "AnsiColors",
            env!("CARGO_PKG_VERSION"),
            "Coloured text in the ansi code blocks you send",
        );
        manifest.authors = vec!["Cheterin Group".into()];
        AnsiColors { manifest }
    }
}

impl Default for AnsiColors {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for AnsiColors {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method, route } if is_message_send(method, route))
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::RestRequest {
            method,
            route,
            body: Some(body),
        } = event
        else {
            return Verdict::Pass;
        };
        if !is_message_send(method, route) {
            return Verdict::Pass;
        }
        let Some(content) = body.get_mut("content") else {
            return Verdict::Pass;
        };
        let Some(old) = content.as_str() else {
            return Verdict::Pass;
        };
        let Some(new) = restore(old) else {
            return Verdict::Pass;
        };
        if let Some(n) = over(old, &new) {
            let body = host.t("ansi-colors-too-long", &[("count", &n.to_string())]);
            host.notify("AnsiColors", &body);
            return Verdict::Pass;
        }
        *content = content.str_like(&new);
        Verdict::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::Val;
    use phoecord_plugin_runtime::{Chain, Outcome};

    #[test]
    fn codes_of_ansi_blocks_get_their_esc_back() {
        assert_eq!(
            restore("hi\n```ansi\n[0;31mred[0m [1;4;38;2;1;2;3mx[m\n```\nbye").as_deref(),
            Some("hi\n```ansi\n\u{1b}[0;31mred\u{1b}[0m \u{1b}[1;4;38;2;1;2;3mx\u{1b}[m\n```\nbye")
        );
        // Each block for itself, and a code that kept its ESC is not doubled.
        assert_eq!(
            restore("```ANSI\n\u{1b}[31ma[0m```[31m```js\nx[1m```||```ansi\n[32mb```||").as_deref(),
            Some("```ANSI\n\u{1b}[31ma\u{1b}[0m```[31m```js\nx[1m```||```ansi\n\u{1b}[32mb```||")
        );
    }

    #[test]
    fn other_text_is_never_touched() {
        for text in [
            "[0;31mred[0m",
            "```\n[0;31mred\n```",
            "```rust\na[0m]\n```",
            "```ansi [31mred```",
            "```ansi\n[31mnever closed",
            "```ansi\nlist[0] [a;b]m [1234m\n```",
            "```ansi\n\u{1b}[31mred\u{1b}[0m\n```",
            "",
        ] {
            assert_eq!(restore(text), None, "{text:?}");
        }
    }

    #[test]
    fn a_message_that_would_get_too_long_is_sent_as_it_is_and_said() {
        let chain = Chain::new(vec![Box::new(AnsiColors::new())]);
        let head = "```ansi\n[31m";
        for (limit, over) in [(2000, true), (1999, false), (4000, true), (2001, false)] {
            let mut host = Rec::default();
            let text = format!("{head}{}```", "é".repeat(limit - head.len() - 3));
            let mut body = Val::map();
            body.set("content", Val::Str(text.clone()));
            let out =
                chain.rest_request(&mut host, "POST", "/channels/9/messages", Some(&mut body));
            assert_eq!(out == Outcome::Untouched, over, "{limit}");
            assert_eq!(body.str_at(&["content"]) == Some(&text), over);
            assert_eq!(host.notes.len(), usize::from(over));
        }
    }

    #[test]
    fn sends_and_edits_change_and_an_off_plugin_does_nothing() {
        let chain = Chain::new(vec![Box::new(AnsiColors::new())]);
        let run = |method, route| {
            let mut body = j(r#"{"content":"```ansi\n[31mx```","nonce":"1"}"#);
            let out = chain.rest_request(&mut Rec::default(), method, route, Some(&mut body));
            (out, body)
        };
        for (method, route) in [
            ("POST", "/channels/9/messages"),
            ("PATCH", "/channels/9/messages/5"),
        ] {
            let (out, body) = run(method, route);
            assert_eq!(out, Outcome::Changed);
            assert_eq!(body.str_at(&["content"]), Some("```ansi\n\u{1b}[31mx```"));
        }
        assert_eq!(run("GET", "/channels/9/messages").0, Outcome::Untouched);
        chain.set_enabled(Vec::<String>::new());
        assert_eq!(run("POST", "/channels/9/messages").0, Outcome::Untouched);
    }
}
