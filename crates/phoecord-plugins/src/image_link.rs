//! ImageLink: never hide a link to a picture, even when it is all the message says (Vencord:
//! ImageLink).
//!
//! Ported from Vencord `src/plugins/imageLink/index.ts` (GPL-3.0-or-later, Copyright (c) 2024
//! Vendicated and contributors; authors Kyuuhachi, Sqaaakoi). Discord hides a link in the text
//! when the message has an embed of a simple type (`image` or `gifv`) whose `url` is that link
//! (`SimpleEmbedTypes.has(embed.type) && isEmbedInline(embed)`); Vencord makes that test false.
//!
//! Phoenix decides in native code, with nothing to patch from here. So the embed is made not to
//! match: in new and edited messages, forwarded ones (`message_snapshots`) and loaded history,
//! the `url` of each `image` or `gifv` embed whose link is in the text gets an empty fragment
//! (`#`), which opens the same page. The text itself is untouched, so editing your own message
//! is not affected. A link that already has a fragment is left. No settings.

use crate::state::dispatch_data_mut;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

pub const PLUGIN_ID: &str = "image_link";

const EVENTS: &[&str] = &["MESSAGE_CREATE", "MESSAGE_UPDATE"];
/// Discord's `SimpleEmbedTypes`.
const SIMPLE: &[&str] = &["image", "gifv"];

pub struct ImageLink {
    manifest: Manifest,
}

impl ImageLink {
    pub fn new() -> ImageLink {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ImageLink",
            env!("CARGO_PKG_VERSION"),
            "Never hide image links in messages, even if it's the only content",
        );
        m.authors = vec!["Kyuuhachi".into(), "Sqaaakoi".into()];
        m.vencord = Some("ImageLink".into());
        ImageLink { manifest: m }
    }
}

impl Default for ImageLink {
    fn default() -> Self {
        Self::new()
    }
}

/// Makes `message`'s simple embeds stop matching the links in its text; whether any changed.
pub fn keep_links(message: &mut Val) -> bool {
    let mut changed = false;
    if let Some(list) = message
        .get_mut("message_snapshots")
        .and_then(Val::as_list_mut)
    {
        for s in list.iter_mut() {
            if let Some(m) = s.get_mut("message") {
                changed |= keep_links(m);
            }
        }
    }
    let Some(content) = message.str_at(&["content"]).map(str::to_string) else {
        return changed;
    };
    let Some(embeds) = message.get_mut("embeds").and_then(Val::as_list_mut) else {
        return changed;
    };
    for e in embeds.iter_mut() {
        let simple = e.str_at(&["type"]).is_some_and(|t| SIMPLE.contains(&t));
        let Some(url) = e.str_at(&["url"]).filter(|_| simple).map(str::to_string) else {
            continue;
        };
        if url.is_empty() || url.contains('#') || !content.contains(&url) {
            continue;
        }
        e.set("url", Val::Str(format!("{url}#")));
        changed = true;
    }
    changed
}

fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or_default();
    let mut parts = path.trim_matches('/').split('/');
    method == "GET"
        && parts.next() == Some("channels")
        && parts.next().is_some()
        && parts.next() == Some("messages")
        && parts.next().is_none()
}

impl Plugin for ImageLink {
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
                keep_links(dispatch_data_mut(payload))
            }
            Event::RestResponse {
                method,
                route,
                status: 200..=299,
                body,
            } if is_history(method, route) => body
                .as_list_mut()
                .map(|list| list.iter_mut().fold(false, |c, m| keep_links(m) | c))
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
    use crate::testutil::j;

    const PNG: &str = "https://example.com/a.png";

    fn msg(content: &str, kind: &str, url: &str) -> Val {
        j(&format!(
            r#"{{"content":"{content}","embeds":[{{"type":"{kind}","url":"{url}","thumbnail":{{"url":"{url}"}}}}]}}"#
        ))
    }

    fn url_of(m: &Val) -> String {
        m.at(&["embeds"]).unwrap().as_list()[0]
            .str_at(&["url"])
            .unwrap()
            .to_string()
    }

    #[test]
    fn a_picture_link_in_the_text_stops_matching_its_embed() {
        for kind in ["image", "gifv"] {
            let mut m = msg(PNG, kind, PNG);
            assert!(keep_links(&mut m), "{kind}");
            assert_eq!(url_of(&m), format!("{PNG}#"));
            assert_eq!(m.str_at(&["content"]), Some(PNG));
            let thumb = m.at(&["embeds"]).unwrap().as_list()[0]
                .str_at(&["thumbnail", "url"])
                .map(str::to_string);
            assert_eq!(thumb.as_deref(), Some(PNG));
            assert!(!keep_links(&mut m), "a second pass changes nothing");
        }
    }

    #[test]
    fn other_embeds_links_elsewhere_and_fragments_are_left() {
        let mut rich = msg(PNG, "rich", PNG);
        assert!(!keep_links(&mut rich));
        let mut elsewhere = msg("hello", "image", PNG);
        assert!(!keep_links(&mut elsewhere));
        let frag = "https://example.com/a.png#x";
        let mut fragment = msg(frag, "image", frag);
        assert!(!keep_links(&mut fragment));
        let mut no_text = j(r#"{"embeds":[{"type":"image","url":"https://e.com/a.png"}]}"#);
        assert!(!keep_links(&mut no_text));
    }

    #[test]
    fn forwards_and_history_are_covered() {
        let p = ImageLink::new();
        let mut h = crate::testutil::Rec::default();
        let mut payload = j(&format!(
            r#"{{"t":"MESSAGE_CREATE","d":{{"content":"","message_snapshots":[{{"message":{}}}]}}}}"#,
            msg(PNG, "image", PNG).to_json()
        ));
        let mut extra = Vec::new();
        let v = p.on_event(
            &mut h,
            Event::Dispatch {
                name: "MESSAGE_CREATE",
                payload: &mut payload,
                extra: &mut extra,
            },
        );
        assert!(matches!(v, Verdict::Changed));
        let route = "/channels/2/messages?limit=50";
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route
        }));
        let mut body = j(&format!("[{}]", msg(PNG, "gifv", PNG).to_json()));
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route,
                status: 200,
                body: &mut body,
            },
        );
        assert!(matches!(v, Verdict::Changed));
        assert_eq!(url_of(&body.as_list()[0]), format!("{PNG}#"));
    }
}
