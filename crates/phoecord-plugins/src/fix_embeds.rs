//! FixEmbeds: rewrite X / Twitter, Instagram, TikTok and your own sites' links in the messages you
//! send to mirrors that give Discord a working embed.
//!
//! No Vencord original in its official list; PhoeCord's own plugin, written for 2.4.23. Not the
//! same as FixImagesQuality (which changes how pictures are loaded, not links): this one changes
//! the text you send. On `POST /channels/{id}/messages` and `PATCH /channels/{id}/messages/{id}`
//! the host of every `http(s)://` link in `content` is replaced when a rule matches; the path,
//! query and everything else stay as typed:
//! - `x.com`, `twitter.com` (with `www.` or `mobile.`) → `twitterDomain`;
//! - `instagram.com` (with `www.` or `m.`) → `instagramDomain`;
//! - `tiktok.com` (with `www.`, `m.`, `vm.` or `vt.`, which is kept) → `tiktokDomain`;
//! - `customRules`: comma-separated `from=to` pairs (`reddit.com=rxddit.com, bsky.app=bskx.app`);
//!   `from` matches the host with or without `www.`, `m.` or `mobile.`.
//!
//! The mirrors are other people's servers: whoever opens the link, and Discord when it builds the
//! embed, asks them instead of the original site.
//!
//! Settings (`[plugins.fix_embeds]`, off by default): `twitter`, `instagram`, `tiktok` (each
//! `true`), `twitterDomain` (`fixupx.com`, `fxtwitter.com`, `vxtwitter.com` or `custom`; default
//! `fixupx.com`), `instagramDomain` (`kkinstagram.com`, `kirkstagram.com`, `eeinstagram.com`,
//! `vxinstagram.com`, `instagramez.com` or `custom`; default `kkinstagram.com`), `tiktokDomain`
//! (`tnktok.com`, `vxtiktok.com`, `tfxktok.com` or `custom`; default `tnktok.com`),
//! `customTwitterDomain`, `customInstagramDomain`, `customTiktokDomain` (a host that, when not
//! empty, wins over the preset; `custom` with none set falls back to the default), `customRules`
//! (`""`).

use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "fix_embeds";

/// The presets of each site: the setting's choices, the first one the default.
pub const TWITTER_MIRRORS: &[&str] = &["fixupx.com", "fxtwitter.com", "vxtwitter.com", "custom"];
pub const INSTAGRAM_MIRRORS: &[&str] = &[
    "kkinstagram.com",
    "kirkstagram.com",
    "eeinstagram.com",
    "vxinstagram.com",
    "instagramez.com",
    "custom",
];
pub const TIKTOK_MIRRORS: &[&str] = &["tnktok.com", "vxtiktok.com", "tfxktok.com", "custom"];

/// The bare host of a domain setting: no scheme, no path, no spaces.
fn clean_host(value: &str) -> String {
    let t = value.trim();
    let lower = t.to_ascii_lowercase();
    let start = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else {
        0
    };
    let rest = &t[start..];
    rest[..rest.find('/').unwrap_or(rest.len())].to_string()
}

/// The mirror for one site: the custom host when set, else the preset (the default for `custom`).
fn pick(custom: &str, preset: &str, presets: &[&str]) -> String {
    let custom = clean_host(custom);
    if !custom.is_empty() {
        return custom;
    }
    if preset == "custom" || !presets.contains(&preset) {
        presets[0].to_string()
    } else {
        preset.to_string()
    }
}

struct Options {
    twitter: Option<String>,
    instagram: Option<String>,
    tiktok: Option<String>,
    rules: Vec<(String, String)>,
}

impl Options {
    fn read(host: &dyn Host) -> Options {
        let flag = |key: &str| host.setting(key).and_then(|v| v.as_bool()).unwrap_or(true);
        let text = |key: &str| {
            host.setting(key)
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default()
        };
        let site = |on: &str, preset: &str, custom: &str, presets: &[&str]| {
            flag(on).then(|| pick(&text(custom), &text(preset), presets))
        };
        Options {
            twitter: site(
                "twitter",
                "twitterDomain",
                "customTwitterDomain",
                TWITTER_MIRRORS,
            ),
            instagram: site(
                "instagram",
                "instagramDomain",
                "customInstagramDomain",
                INSTAGRAM_MIRRORS,
            ),
            tiktok: site(
                "tiktok",
                "tiktokDomain",
                "customTiktokDomain",
                TIKTOK_MIRRORS,
            ),
            rules: parse_rules(&text("customRules")),
        }
    }
}

fn parse_rules(raw: &str) -> Vec<(String, String)> {
    raw.split(',')
        .filter_map(|part| {
            let (from, to) = part.split_once('=')?;
            let (from, to) = (clean_host(from).to_ascii_lowercase(), clean_host(to));
            (!from.is_empty() && !to.is_empty()).then_some((from, to))
        })
        .collect()
}

/// `host` without one of `prefixes`, lower case; `None` when it has none of them.
fn strip<'a>(lower: &'a str, prefixes: &[&'a str]) -> (&'a str, &'a str) {
    for p in prefixes {
        if let Some(rest) = lower.strip_prefix(p) {
            return (p, rest);
        }
    }
    ("", lower)
}

/// The new host for `host`, or `None` when no rule matches.
fn rewrite_host(host: &str, o: &Options) -> Option<String> {
    let lower = host.to_ascii_lowercase();
    if let Some(to) = &o.twitter
        && matches!(
            strip(&lower, &["www.", "mobile."]).1,
            "twitter.com" | "x.com"
        )
    {
        return Some(to.clone());
    }
    if let Some(to) = &o.instagram
        && strip(&lower, &["www.", "m."]).1 == "instagram.com"
    {
        return Some(to.clone());
    }
    if let Some(to) = &o.tiktok {
        let (prefix, rest) = strip(&lower, &["www.", "m.", "vm.", "vt."]);
        if rest == "tiktok.com" {
            return Some(format!("{prefix}{to}"));
        }
    }
    let bare = strip(&lower, &["www.", "m.", "mobile."]).1;
    o.rules
        .iter()
        .find(|(from, _)| *from == lower || from == bare)
        .map(|(_, to)| to.clone())
}

/// `text` with its links rewritten, or `None` when nothing changed.
fn fix_text(text: &str, o: &Options) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut changed = false;
    loop {
        let lower = rest.to_ascii_lowercase();
        let Some(start) = [lower.find("http://"), lower.find("https://")]
            .into_iter()
            .flatten()
            .min()
        else {
            out.push_str(rest);
            return changed.then_some(out);
        };
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')'))
            .map_or(rest.len(), |n| start + n);
        let url = &rest[start..end];
        let host_start = url.find("://").map_or(0, |n| n + 3);
        let host_end = url[host_start..]
            .find(['/', '?', '#', ':'])
            .map_or(url.len(), |n| host_start + n);
        match rewrite_host(&url[host_start..host_end], o) {
            Some(new) if !new.eq_ignore_ascii_case(&url[host_start..host_end]) => {
                out.push_str(&url[..host_start]);
                out.push_str(&new);
                out.push_str(&url[host_end..]);
                changed = true;
            }
            _ => out.push_str(url),
        }
        rest = &rest[end..];
    }
}

/// `POST /channels/{id}/messages` (send) and `PATCH /channels/{id}/messages/{id}` (edit).
fn is_message_send(method: &str, route: &str) -> bool {
    let seg: Vec<&str> = route.trim_matches('/').split('/').collect();
    matches!(
        (method, seg.as_slice()),
        ("POST", ["channels", _, "messages"]) | ("PATCH", ["channels", _, "messages", _])
    )
}

pub struct FixEmbeds {
    manifest: Manifest,
}

impl FixEmbeds {
    pub fn new() -> FixEmbeds {
        FixEmbeds {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "FixEmbeds",
                    env!("CARGO_PKG_VERSION"),
                    "Rewrite X, Instagram and TikTok links you send for working embeds",
                );
                m.authors = vec!["Cheterin Group".into()];
                m
            },
        }
    }
}

impl Default for FixEmbeds {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for FixEmbeds {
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
        let Some(content) = body.str_at(&["content"]) else {
            return Verdict::Pass;
        };
        if !content.to_ascii_lowercase().contains("http") {
            return Verdict::Pass;
        }
        match fix_text(content, &Options::read(host)) {
            Some(fixed) => {
                body.set("content", Val::Str(fixed));
                Verdict::Changed
            }
            None => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Cfg, j};
    use phoecord_plugin_runtime::{Chain, Outcome};

    fn fix(h: &Cfg, text: &str) -> Option<String> {
        fix_text(text, &Options::read(h))
    }

    #[test]
    fn rewrites_the_three_sites_by_default() {
        let h = Cfg::default();
        assert_eq!(
            fix(
                &h,
                "look https://x.com/a/status/1?s=20 and http://www.twitter.com/b"
            )
            .as_deref(),
            Some("look https://fixupx.com/a/status/1?s=20 and http://fixupx.com/b")
        );
        assert_eq!(
            fix(&h, "<https://m.instagram.com/p/xyz/>").as_deref(),
            Some("<https://kkinstagram.com/p/xyz/>")
        );
        assert_eq!(
            fix(&h, "(https://vm.TikTok.com/ZM123/)").as_deref(),
            Some("(https://vm.tnktok.com/ZM123/)")
        );
        for same in [
            "https://notx.com/a",
            "https://x.com.evil.org/a",
            "x.com/a without scheme",
            "https://fixupx.com/a",
            "no links",
        ] {
            assert_eq!(fix(&h, same), None, "{same}");
        }
    }

    #[test]
    fn presets_custom_hosts_switches_and_rules() {
        let h = Cfg::default()
            .with("twitterDomain", Val::Str("vxtwitter.com".into()))
            .with("instagram", Val::Bool(false))
            .with("tiktokDomain", Val::Str("custom".into()))
            .with(
                "customTwitterDomain",
                Val::Str(" https://my.mirror/ignored ".into()),
            )
            .with(
                "customRules",
                Val::Str("reddit.com=rxddit.com, bad, =x, bsky.app = https://bskx.app/".into()),
            );
        assert_eq!(
            fix(
                &h,
                "https://x.com/a https://instagram.com/p https://tiktok.com/@u"
            )
            .as_deref(),
            Some("https://my.mirror/a https://instagram.com/p https://tnktok.com/@u")
        );
        assert_eq!(
            fix(
                &h,
                "https://old.reddit.com/r/x https://www.reddit.com/r/y https://bsky.app/p"
            )
            .as_deref(),
            Some("https://old.reddit.com/r/x https://rxddit.com/r/y https://bskx.app/p")
        );
        let h = Cfg::default().with("twitterDomain", Val::Str("vxtwitter.com".into()));
        assert_eq!(
            fix(&h, "https://x.com/a").as_deref(),
            Some("https://vxtwitter.com/a")
        );
        // An unknown preset falls back to the default.
        let h = Cfg::default().with("twitterDomain", Val::Str("evil.example".into()));
        assert_eq!(
            fix(&h, "https://x.com/a").as_deref(),
            Some("https://fixupx.com/a")
        );
    }

    #[test]
    fn chain_rewrites_sends_and_edits_only() {
        let chain = Chain::new(vec![Box::new(FixEmbeds::new())]);
        let mut h = Cfg::default();
        let mut body = j(r#"{"content":"https://x.com/a","nonce":"1"}"#);
        let out = chain.rest_request(&mut h, "POST", "/channels/9/messages", Some(&mut body));
        assert_eq!(out, Outcome::Changed);
        assert_eq!(body.str_at(&["content"]), Some("https://fixupx.com/a"));
        let mut body = j(r#"{"content":"https://x.com/a"}"#);
        let out = chain.rest_request(&mut h, "PATCH", "/channels/9/messages/5", Some(&mut body));
        assert_eq!(out, Outcome::Changed);
        let mut body = j(r#"{"content":"https://x.com/a"}"#);
        let out = chain.rest_request(&mut h, "POST", "/channels/9/typing", Some(&mut body));
        assert_eq!(out, Outcome::Untouched);
        let mut body = j(r#"{"content":"plain"}"#);
        let out = chain.rest_request(&mut h, "POST", "/channels/9/messages", Some(&mut body));
        assert_eq!(out, Outcome::Untouched);
    }
}
