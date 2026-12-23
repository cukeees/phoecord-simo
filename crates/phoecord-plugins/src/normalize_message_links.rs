//! NormalizeMessageLinks: message links you send point to `discord.com`, not to the `canary.` or
//! `ptb.` site (Equicord: NormalizeMessageLinks, not in Vencord).
//!
//! Adapted from Equicord `src/equicordplugins/normalizeMessageLinks/index.ts`
//! (GPL-3.0-or-later, Copyright (c) 2023 Vendicated and contributors; author bb010g). Equicord
//! changes the host that "Copy Message Link" writes. Here the link is changed in the message
//! itself, when it is sent or edited, so links copied elsewhere are covered too. A link to
//! anything but a message, and all other text, stays as it is.

use crate::clear_urls::is_message_send;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};
use regex::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

/// `(before)(https://)canary.(discord.com/channels/<server or @me>/<channel>/<message>)`. A link
/// that is part of another address (`…?url=https://canary…`) is not one of its own.
static LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(^|[^\w/=&?%])(https?://)(?:canary|ptb)\.(discord(?:app)?\.com/channels/(?:@me|\d+)/\d+/\d+)",
    )
    .expect("a constant pattern")
});

/// `text` with its message links on the plain host; `None` when there is nothing to change.
pub fn normalize(text: &str) -> Option<String> {
    match LINK.replace_all(text, "$1$2$3") {
        Cow::Borrowed(_) => None,
        Cow::Owned(new) => Some(new),
    }
}

pub struct NormalizeMessageLinks {
    manifest: Manifest,
}

impl NormalizeMessageLinks {
    pub fn new() -> NormalizeMessageLinks {
        let mut manifest = Manifest::new(
            "normalize_message_links",
            "NormalizeMessageLinks",
            env!("CARGO_PKG_VERSION"),
            "Remove canary. and ptb. from the message links you send",
        );
        manifest.authors = vec!["bb010g".into()];
        NormalizeMessageLinks { manifest }
    }
}

impl Default for NormalizeMessageLinks {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for NormalizeMessageLinks {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method, route } if is_message_send(method, route))
    }

    fn on_event(&self, _: &mut dyn Host, event: Event<'_>) -> Verdict {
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
        let Some(new) = content.as_str().and_then(normalize) else {
            return Verdict::Pass;
        };
        *content = content.str_like(&new);
        Verdict::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    #[test]
    fn canary_and_ptb_leave_message_links() {
        for (text, want) in [
            (
                "see https://canary.discord.com/channels/1/2/3 ok",
                "see https://discord.com/channels/1/2/3 ok",
            ),
            (
                "<https://ptb.discord.com/channels/@me/2/3>",
                "<https://discord.com/channels/@me/2/3>",
            ),
            (
                "[x](https://Canary.discordapp.com/channels/1/2/3)",
                "[x](https://discordapp.com/channels/1/2/3)",
            ),
            (
                "https://canary.discord.com/channels/1/2/3 https://ptb.discord.com/channels/4/5/6\nhttps://canary.discord.com/channels/7/8/9",
                "https://discord.com/channels/1/2/3 https://discord.com/channels/4/5/6\nhttps://discord.com/channels/7/8/9",
            ),
        ] {
            assert_eq!(normalize(text).as_deref(), Some(want));
        }
    }

    #[test]
    fn everything_else_stays() {
        for text in [
            "https://discord.com/channels/1/2/3",
            "canary.discord.com",
            "https://canary.discord.com/channels/1/2",
            "https://canary.discord.com/developers/applications",
            "https://canary.discord.com.evil.example/channels/1/2/3",
            "https://notcanary.discord.com/channels/1/2/3",
            "https://e.example/?u=https://canary.discord.com/channels/1/2/3",
        ] {
            assert_eq!(normalize(text), None, "{text}");
        }
    }

    #[test]
    fn sends_and_edits_change_and_an_off_plugin_does_nothing() {
        let chain = Chain::new(vec![Box::new(NormalizeMessageLinks::new())]);
        let text = r#"{"content":"https://ptb.discord.com/channels/1/2/3","nonce":"1"}"#;
        let run = |method, route| {
            let mut body = j(text);
            let out = chain.rest_request(&mut Cfg::default(), method, route, Some(&mut body));
            (out, body)
        };
        for (method, route) in [
            ("POST", "/channels/9/messages"),
            ("PATCH", "/channels/9/messages/5"),
        ] {
            let (out, body) = run(method, route);
            assert_eq!(out, Outcome::Changed);
            assert_eq!(
                body.str_at(&["content"]),
                Some("https://discord.com/channels/1/2/3")
            );
            assert_eq!(body.str_at(&["nonce"]), Some("1"));
        }
        assert_eq!(run("POST", "/channels/9/threads").0, Outcome::Untouched);
        chain.set_enabled(Vec::<String>::new());
        assert_eq!(run("POST", "/channels/9/messages").0, Outcome::Untouched);
    }
}
