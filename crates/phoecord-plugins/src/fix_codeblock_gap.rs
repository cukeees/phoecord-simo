//! FixCodeblockGap: no empty line between a code block and the text under it (Vencord:
//! FixCodeblockGap).
//!
//! Ported from Vencord `src/plugins/fixCodeblockGap/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author Grzesiek11). Discord's code block rule is
//! `/^```(?:([a-z0-9_+\-.#]+?)\n)?\n*([^\n][^]*?)\n*```/i`: it ends at the closing fence and
//! leaves the line break after it to the text that follows, which then starts with an empty
//! line. Vencord appends `\n?` to the rule, so the block takes one line break after its fence.
//!
//! Phoenix parses markdown in native code, with no rule to patch. Here the line break is taken
//! out of the message itself, before the client reads it: one `\n` right after every closing
//! fence that [`code_blocks`] finds the way the rule above does, in the `content` of new and
//! edited messages, of forwarded ones (`message_snapshots`) and of loaded history. The client
//! then parses what Vencord's patched rule would have parsed.
//!
//! The text changes only for this client: editing one of your own messages starts from the text
//! without that line break, which renders the same everywhere. No settings.

use crate::state::dispatch_data_mut;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

pub const PLUGIN_ID: &str = "fix_codeblock_gap";

const EVENTS: &[&str] = &["MESSAGE_CREATE", "MESSAGE_UPDATE"];

pub struct FixCodeblockGap {
    manifest: Manifest,
}

impl FixCodeblockGap {
    pub fn new() -> FixCodeblockGap {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "FixCodeblockGap",
            env!("CARGO_PKG_VERSION"),
            "Removes the gap between codeblocks and text below it",
        );
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("FixCodeblockGap".into());
        FixCodeblockGap { manifest: m }
    }
}

impl Default for FixCodeblockGap {
    fn default() -> Self {
        Self::new()
    }
}

/// A character of the language name Discord's rule takes (`[a-z0-9_+\-.#]`, case ignored).
fn is_lang(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'.' | b'#')
}

/// Where the body of a block opened at `open` (the first backtick) can start: past the fence,
/// a language line if `with_lang` and there is one, and any empty lines; `None` when nothing but
/// line breaks follow (the rule's `[^\n]`).
fn body_start(text: &[u8], open: usize, with_lang: bool) -> Option<usize> {
    let mut at = open + 3;
    if with_lang {
        let lang = text[at..].iter().take_while(|&&b| is_lang(b)).count();
        if lang > 0 && text.get(at + lang) == Some(&b'\n') {
            at += lang + 1;
        }
    }
    while text.get(at) == Some(&b'\n') {
        at += 1;
    }
    (at < text.len()).then_some(at)
}

/// The first closing fence of a block whose body starts at `body`: the rule's lazy `[^]*?` takes
/// at least the body's first character.
fn closing(text: &[u8], body: usize) -> Option<usize> {
    let from = body + 1;
    text.get(from..)?
        .windows(3)
        .position(|w| w == b"```")
        .map(|i| from + i)
}

/// The code blocks of `content` as Discord's rule finds them, scanning from the start: for each,
/// the index just past its closing fence.
pub fn code_blocks(content: &str) -> Vec<usize> {
    let text = content.as_bytes();
    let mut ends = Vec::new();
    let mut from = 0;
    while let Some(i) = text
        .get(from..)
        .and_then(|t| t.windows(3).position(|w| w == b"```"))
    {
        let open = from + i;
        // With the language line first, as the rule tries it; without, when that leaves no body.
        let close = [true, false].into_iter().find_map(|with_lang| {
            body_start(text, open, with_lang).and_then(|body| closing(text, body))
        });
        let Some(close) = close else {
            break;
        };
        ends.push(close + 3);
        from = close + 3;
    }
    ends
}

/// `content` without the line break right after each code block's closing fence; `None` when
/// there is none to take out.
pub fn without_gaps(content: &str) -> Option<String> {
    let text = content.as_bytes();
    let cuts: Vec<usize> = code_blocks(content)
        .into_iter()
        .filter(|&end| text.get(end) == Some(&b'\n'))
        .collect();
    if cuts.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(content.len());
    let mut last = 0;
    for cut in cuts {
        // A cut is at an ASCII `\n`, so both halves stay valid UTF-8.
        out.push_str(&content[last..cut]);
        last = cut + 1;
    }
    out.push_str(&content[last..]);
    Some(out)
}

/// Fixes `message`'s own content and its forwarded snapshots'; true if anything changed.
fn fix_message(message: &mut Val) -> bool {
    let mut changed = fix_content(message);
    if let Some(snapshots) = message
        .get_mut("message_snapshots")
        .and_then(Val::as_list_mut)
    {
        for s in snapshots {
            if let Some(m) = s.get_mut("message") {
                changed |= fix_content(m);
            }
        }
    }
    changed
}

fn fix_content(message: &mut Val) -> bool {
    let Some(fixed) = message
        .get("content")
        .and_then(Val::as_str)
        .and_then(without_gaps)
    else {
        return false;
    };
    message.set("content", Val::Str(fixed));
    true
}

/// `GET /channels/{id}/messages`: a page of history.
fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or(route);
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    method == "GET" && matches!(seg.as_slice(), ["channels", _, "messages"])
}

impl Plugin for FixCodeblockGap {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => EVENTS.contains(name),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, _: &mut dyn Host, event: Event<'_>) -> Verdict {
        let changed = match event {
            Event::Dispatch { name, payload, .. } if EVENTS.contains(&name) => {
                fix_message(dispatch_data_mut(payload))
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if is_history(method, route) => body
                .as_list_mut()
                .map(|list| list.iter_mut().fold(false, |c, m| fix_message(m) | c))
                .unwrap_or(false),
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
    use crate::testutil::{Cfg, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    #[test]
    fn the_line_break_after_a_closing_fence_goes() {
        assert_eq!(
            without_gaps("```rust\nfn main() {}\n```\nbelow").as_deref(),
            Some("```rust\nfn main() {}\n```below")
        );
        assert_eq!(
            without_gaps("above\n```\ncode\n```\n\ntwo lines below").as_deref(),
            Some("above\n```\ncode\n```\ntwo lines below")
        );
        // Two blocks, each fixed; text before a block is left alone.
        assert_eq!(
            without_gaps("a\n```x```\nb\n```y```\nc").as_deref(),
            Some("a\n```x```b\n```y```c")
        );
        // Multi-byte text around the blocks.
        assert_eq!(
            without_gaps("привет\n```\nкод\n```\nпока").as_deref(),
            Some("привет\n```\nкод\n```пока")
        );
    }

    #[test]
    fn nothing_changes_without_a_closed_block_followed_by_a_line_break() {
        for text in [
            "",
            "plain text\nover lines",
            "```never closed\n",
            "```rust\nfn main() {}\n```",
            "```code``` same line",
            "``````",
            "```\n\n\n```",
            "`inline` code\n",
        ] {
            assert_eq!(without_gaps(text), None, "{text:?}");
        }
    }

    #[test]
    fn blocks_are_found_as_discords_rule_finds_them() {
        // The body takes at least one character, so ```` ```` ```` closes at the second fence.
        assert_eq!(code_blocks("```a```"), vec![7]);
        assert_eq!(code_blocks("```````"), vec![7]);
        // A language line with nothing after it is code itself.
        assert_eq!(code_blocks("```rust\n```"), vec![11]);
        assert_eq!(code_blocks("```js\nx\n```\n```y```"), vec![11, 19]);
        assert!(code_blocks("```\n\n").is_empty());
    }

    #[test]
    fn messages_in_events_and_history_are_fixed() {
        let chain = Chain::new(vec![Box::new(FixCodeblockGap::new())]);
        let mut host = Cfg::default();
        let mut payload = j(
            r#"{"op":0,"t":"MESSAGE_CREATE","d":{"id":"1","content":"```\nx\n```\nafter",
               "message_snapshots":[{"message":{"content":"```y```\nz"}}]}}"#,
        );
        let out = chain.dispatch(&mut host, "MESSAGE_CREATE", &mut payload, &mut Vec::new());
        assert_eq!(out, Outcome::Changed);
        assert_eq!(payload.str_at(&["d", "content"]), Some("```\nx\n```after"));
        let snap = payload.at(&["d", "message_snapshots"]).unwrap().as_list()[0].clone();
        assert_eq!(snap.str_at(&["message", "content"]), Some("```y```z"));

        let mut plain = j(r#"{"op":0,"t":"MESSAGE_UPDATE","d":{"id":"1","content":"hi"}}"#);
        let out = chain.dispatch(&mut host, "MESSAGE_UPDATE", &mut plain, &mut Vec::new());
        assert_eq!(out, Outcome::Untouched);

        let mut page = j(r#"[{"content":"```a```\nb"},{"content":"no code"}]"#);
        let out = chain.rest_response(
            &mut host,
            "GET",
            "/channels/9/messages?limit=50",
            200,
            &mut page,
        );
        assert_eq!(out, Outcome::Changed);
        assert_eq!(page.as_list()[0].str_at(&["content"]), Some("```a```b"));
        assert_eq!(page.as_list()[1].str_at(&["content"]), Some("no code"));
    }

    #[test]
    fn wants_messages_only() {
        let p = FixCodeblockGap::new();
        assert!(p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "GUILD_CREATE"
        }));
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/9/messages"
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "POST",
            route: "/channels/9/messages"
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/9/pins"
        }));
    }
}
