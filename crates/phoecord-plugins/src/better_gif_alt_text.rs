//! BetterGifAltText: a GIF's alt text from its file name (Vencord: BetterGifAltText).
//!
//! Ported from Vencord `src/plugins/betterGifAltText/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; author Ven). Vencord changes the alt text the client gives a
//! GIF, by default just "GIF", to `GIF - <name>`: the last part of the GIF's link with the digits
//! and the `.gif` taken out, split on commas, dashes, underscores and spaces, at most 20 words
//! and 300 characters. A GIF with its own alt text, or a picture of another type, keeps it.
//!
//! Here (task P.47) the alt text is the attachment's `description`, the field Discord's own alt
//! text comes from: a GIF attachment (`image/gif`) without one gets `GIF - <name>` in every
//! message the client is sent (`MESSAGE_CREATE`, `MESSAGE_UPDATE`, the history pages of
//! `GET /channels/{id}/messages`, and the messages they forward). Unlike Vencord, the link's query
//! (`?ex=…`) is dropped first, so the name is the file's. Not ported: the alt text of the GIF
//! picker's and Tenor's GIFs (embeds), which have no alt text field.

use crate::state::{dispatch_data_mut, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "better_gif_alt_text";
/// The most words and characters of a name (Vencord's limits).
const WORDS: usize = 20;
const CHARS: usize = 300;

fn hex(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|d| d as u8)
}

/// `text` with its `%XX` escapes decoded, as `decodeURI` does; unchanged when they are not UTF-8.
fn decode(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        // Bytes, not `&text[..]`: a `%` before a multi-byte character must not split it.
        if b[i] == b'%'
            && let Some(&[hi, lo]) = b.get(i + 1..i + 3)
            && let (Some(hi), Some(lo)) = (hex(hi), hex(lo))
        {
            out.push(hi << 4 | lo);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// Vencord's `altify` for a GIF at `url`: `GIF - <name>`, or `GIF` when the link has no name.
pub fn alt_text(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or("");
    let file = decode(&path[path.rfind('/').map_or(0, |i| i + 1)..]);
    let stripped: String = file.chars().filter(|c| !c.is_ascii_digit()).collect();
    let stem = stripped.strip_suffix(".gif").unwrap_or(&stripped);
    let mut name = stem
        .split([',', '-', '_', ' '])
        .filter(|w| !w.is_empty())
        .take(WORDS)
        .collect::<Vec<_>>()
        .join(" ");
    if name.chars().count() > CHARS {
        name = name.chars().take(CHARS).collect::<String>() + "...";
    }
    if name.is_empty() {
        "GIF".into()
    } else {
        format!("GIF - {name}")
    }
}

fn is_gif(a: &Val) -> bool {
    a.str_at(&["content_type"]) == Some("image/gif")
}

fn has_description(a: &Val) -> bool {
    a.str_at(&["description"])
        .is_some_and(|d| !d.trim().is_empty() && d != "GIF")
}

fn altify(message: &mut Val) -> bool {
    let mut changed = false;
    if let Some(list) = message.get_mut("attachments").and_then(Val::as_list_mut) {
        for a in list {
            if !is_gif(a) || has_description(a) {
                continue;
            }
            let Some(url) = a
                .str_at(&["url"])
                .or_else(|| a.str_at(&["proxy_url"]))
                .map(str::to_string)
            else {
                continue;
            };
            a.set("description", Val::Str(alt_text(&url)));
            changed = true;
        }
    }
    changed
}

/// Gives the GIF attachments of `message`, and of the messages it forwards, their alt text.
pub fn apply(message: &mut Val) -> bool {
    let mut changed = altify(message);
    if let Some(snapshots) = message
        .get_mut("message_snapshots")
        .and_then(Val::as_list_mut)
    {
        for s in snapshots {
            if let Some(m) = s.get_mut("message") {
                changed |= altify(m);
            }
        }
    }
    changed
}

fn is_history(method: &str, route: &str) -> bool {
    method == "GET"
        && route.starts_with("/channels/")
        && route
            .split('?')
            .next()
            .is_some_and(|p| p.ends_with("/messages"))
}

pub struct BetterGifAltText {
    manifest: Manifest,
}

impl BetterGifAltText {
    pub fn new() -> BetterGifAltText {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterGifAltText",
            env!("CARGO_PKG_VERSION"),
            "Change GIF alt text from simply being 'GIF' to containing the gif tags / filename",
        );
        m.authors = vec!["Ven".into()];
        m.vencord = Some("BetterGifAltText".into());
        BetterGifAltText { manifest: m }
    }
}

impl Default for BetterGifAltText {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterGifAltText {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, &["MESSAGE_CREATE", "MESSAGE_UPDATE"]),
            EventKind::RestResponse { method, route } => is_history(method, route),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, _: &mut dyn Host, event: Event<'_>) -> Verdict {
        let changed = match event {
            Event::Dispatch { payload, .. } => apply(dispatch_data_mut(payload)),
            Event::RestResponse {
                status: 200..=299,
                body,
                ..
            } => body
                .as_list_mut()
                .map(|list| list.iter_mut().fold(false, |c, m| apply(m) | c))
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
    use crate::testutil::{Rec, j};

    #[test]
    fn the_name_is_made_as_vencord_makes_it() {
        assert_eq!(
            alt_text(
                "https://cdn.discordapp.com/attachments/1/2/happy_cat-dance2024.gif?ex=1&is=2"
            ),
            "GIF - happy cat dance"
        );
        assert_eq!(
            alt_text("https://media.discordapp.net/attachments/1/2/caf%C3%A9%20time.gif"),
            "GIF - café time"
        );
        assert_eq!(
            alt_text("https://cdn.discordapp.com/attachments/1/2/12345.gif"),
            "GIF"
        );
        let long = format!("https://x/{}.gif", "ab_".repeat(30));
        assert_eq!(alt_text(&long).split(' ').count(), 2 + WORDS);
        let wide = format!("https://x/{}.gif", "a".repeat(400));
        assert!(alt_text(&wide).ends_with("..."));
        assert_eq!(alt_text(&wide).chars().count(), "GIF - ".len() + CHARS + 3);
    }

    #[test]
    fn gif_attachments_without_alt_text_get_it_others_keep_theirs() {
        let p = BetterGifAltText::new();
        let mut host = Rec::default();
        let mut payload = j(
            r#"{"op":0,"t":"MESSAGE_CREATE","d":{"id":"1","attachments":[
            {"id":"2","content_type":"image/gif","url":"https://cdn.discordapp.com/attachments/1/2/party-parrot.gif"},
            {"id":"3","content_type":"image/gif","url":"https://cdn.discordapp.com/attachments/1/3/x.gif","description":"my own"},
            {"id":"4","content_type":"image/png","url":"https://cdn.discordapp.com/attachments/1/4/a.png"}],
            "message_snapshots":[{"message":{"attachments":[
            {"id":"5","content_type":"image/gif","url":"https://cdn.discordapp.com/attachments/1/5/fwd.gif","description":"GIF"}]}}]}}"#,
        );
        let mut extra = Vec::new();
        let v = p.on_event(
            &mut host,
            Event::Dispatch {
                name: "MESSAGE_CREATE",
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        assert_eq!(v, Verdict::Changed);
        let d = payload.get("d").unwrap();
        let alt = |m: &Val, i: usize| {
            m.get("attachments").unwrap().as_list()[i]
                .str_at(&["description"])
                .map(str::to_string)
        };
        assert_eq!(alt(d, 0).as_deref(), Some("GIF - party parrot"));
        assert_eq!(alt(d, 1).as_deref(), Some("my own"));
        assert_eq!(alt(d, 2), None);
        let fwd = d.at(&["message_snapshots"]).unwrap().as_list()[0]
            .get("message")
            .unwrap();
        assert_eq!(alt(fwd, 0).as_deref(), Some("GIF - fwd"));

        let mut page = j(r#"[{"id":"9","attachments":[{"content_type":"image/png"}]}]"#);
        let v = p.on_event(
            &mut host,
            Event::RestResponse {
                method: "GET",
                route: "/channels/1/messages",
                status: 200,
                body: &mut page,
            },
        );
        assert_eq!(v, Verdict::Pass);
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/channels/1/messages?before=5"
        }));
    }

    #[test]
    fn a_percent_before_a_multi_byte_character_or_at_the_end_is_safe() {
        assert_eq!(decode("%aé"), "%aé");
        assert_eq!(decode("a%20"), "a ");
        assert_eq!(decode("%"), "%");
        assert_eq!(decode("%+1"), "%+1");
    }
}
