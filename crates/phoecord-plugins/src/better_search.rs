//! BetterSearch: message search options the client does not offer (Vencord: BetterSearch).
//!
//! Ported from Vencord `src/plugins/betterSearch/index.ts` (GPL-3.0-or-later, Copyright (c) 2026
//! Vendicated and contributors; author theo). Vencord teaches the client's search box ten more
//! filters that Discord's search API takes but the client never sends: `includeNsfw:`,
//! `repliedToMessageId:`, `repliedToUserId:`, `mentionsRoleId:`, `mentionEveryone:`,
//! `embedType:`, `embedProvider:`, `commandId:`, `commandName:` and `slop:`; each becomes its
//! query parameter (`include_nsfw`, `replied_to_message_id`, …).
//!
//! Here (task P.75) Phoenix's search parser is not reachable, so the plugin works on the request:
//! a filter typed in the search box reaches the search call as text (`content=`); the plugin takes
//! the filters it knows out of that text (the key in any case, its value right after the colon or
//! after a space, checked as Vencord checks it), asks Discord with them as query parameters
//! instead, and gives the client Discord's answer. A value Vencord would not take stays text.
//!
//! The search box's menu lists the filters as Vencord's autocomplete does ([`keys`], and the
//! [`answers`] of those with known ones): `phoecord_loader::hooks::search_menu`, on Windows with
//! Discord 2.0.x. Elsewhere they can be typed.

use phoecord_core::plugin::HostResponse;
use phoecord_core::route::{query_pairs, split_query};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Verdict};

use crate::outside::encode_uri_component;

const PLUGIN_ID: &str = "better_search";

/// What a filter's value must look like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    /// `true` or `false` (any case); only `true` is true, as Vencord's `parseBoolean`.
    Bool,
    /// A snowflake: 17 to 20 digits.
    Id,
    /// Any word.
    Word,
    /// 0 to 100.
    Slop,
}

/// Vencord's `customFilters`: the key typed in the box and its value's shape.
const FILTERS: [(&str, Answer); 10] = [
    ("includeNsfw", Answer::Bool),
    ("repliedToMessageId", Answer::Id),
    ("repliedToUserId", Answer::Id),
    ("mentionsRoleId", Answer::Id),
    ("mentionEveryone", Answer::Bool),
    ("embedType", Answer::Word),
    ("embedProvider", Answer::Word),
    ("commandId", Answer::Id),
    ("commandName", Answer::Word),
    ("slop", Answer::Slop),
];

/// The filters as they are typed, `includeNsfw:` and so on, in Vencord's order.
pub fn keys() -> impl Iterator<Item = String> {
    FILTERS.iter().map(|(key, _)| format!("{key}:"))
}

/// The answers Vencord's autocomplete offers, each with its filter as typed.
pub fn answers() -> impl Iterator<Item = (String, &'static str)> {
    const EMBEDS: &[&str] = &["image", "video", "gif", "sound", "article"];
    FILTERS.iter().flat_map(|&(key, answer)| {
        let known = match answer {
            Answer::Bool => &["true", "false"],
            Answer::Word if key == "embedType" => EMBEDS,
            _ => &[][..],
        };
        known.iter().map(move |known| (format!("{key}:"), *known))
    })
}

/// Vencord's `queryKey`: `repliedToUserId` → `replied_to_user_id`.
pub fn query_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The value Vencord's filter would send for `raw`, or `None` when its regex does not match.
fn parse(answer: Answer, raw: &str) -> Option<String> {
    match answer {
        Answer::Bool => {
            let lower = raw.to_ascii_lowercase();
            (lower == "true" || lower == "false").then(|| (raw == "true").to_string())
        }
        Answer::Id => ((17..=20).contains(&raw.len()) && raw.bytes().all(|b| b.is_ascii_digit()))
            .then(|| raw.to_string()),
        Answer::Word => (!raw.is_empty()).then(|| raw.to_string()),
        Answer::Slop => raw
            .parse::<u8>()
            .ok()
            .filter(|n| *n <= 100 && (raw == "0" || !raw.starts_with('0')))
            .map(|n| n.to_string()),
    }
}

/// Takes the known filters out of the search text: what is left of the text, and the query
/// parameters they become, in the order typed.
pub fn extract(text: &str) -> (String, Vec<(String, String)>) {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut kept: Vec<&str> = Vec::new();
    let mut params = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let word = words[i];
        let found = FILTERS.iter().find_map(|(key, answer)| {
            let head = word.get(..key.len() + 1)?;
            head.eq_ignore_ascii_case(&format!("{key}:"))
                .then(|| (*key, *answer, &word[key.len() + 1..]))
        });
        if let Some((key, answer, rest)) = found {
            // The value is right after the colon, or (Vencord's `^\s*`) the next word.
            let (raw, used) = if rest.is_empty() {
                (words.get(i + 1).copied().unwrap_or(""), 2)
            } else {
                (rest, 1)
            };
            if let Some(value) = parse(answer, raw) {
                params.push((query_key(key), value));
                i += used;
                continue;
            }
        }
        kept.push(word);
        i += 1;
    }
    (kept.join(" "), params)
}

/// Whether `route` (no query) is a message search: `/guilds/{id}/messages/search` or
/// `/channels/{id}/messages/search`.
pub fn is_search(path: &str) -> bool {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    matches!(
        parts.as_slice(),
        ["guilds" | "channels", id, "messages", "search"] if id.bytes().all(|b| b.is_ascii_digit())
    )
}

/// The search `route` with its filters as query parameters, or `None` when it has none.
pub fn rewrite(route: &str) -> Option<String> {
    let (path, query) = split_query(route);
    if !is_search(path) {
        return None;
    }
    let query = query?;
    let content = query_pairs(query)
        .into_iter()
        .find(|(k, _)| k == "content")
        .map(|(_, v)| v)?;
    let (text, params) = extract(&content);
    if params.is_empty() {
        return None;
    }
    // The other parameters stay as the client wrote them (some repeat, e.g. `author_id`). A typed
    // filter replaces the client's own: Phoenix can send an `include_nsfw` itself, and Discord
    // would get two that disagree.
    let typed = |pair: &str| {
        let key = pair.split('=').next().unwrap_or(pair);
        params.iter().any(|(k, _)| k == key)
    };
    let mut pairs: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty() && !p.starts_with("content=") && !typed(p))
        .map(str::to_string)
        .collect();
    if !text.is_empty() {
        pairs.push(format!("content={}", encode_uri_component(&text)));
    }
    for (k, v) in params {
        pairs.push(format!("{k}={}", encode_uri_component(&v)));
    }
    Some(format!("{path}?{}", pairs.join("&")))
}

pub struct BetterSearch {
    manifest: Manifest,
}

impl BetterSearch {
    pub fn new() -> BetterSearch {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterSearch",
            env!("CARGO_PKG_VERSION"),
            "Allows you to use channel message search options that aren't normally available",
        );
        m.authors = vec!["theo".into()];
        m.vencord = Some("BetterSearch".into());
        BetterSearch { manifest: m }
    }
}

impl Default for BetterSearch {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterSearch {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestRequest { method, route }
            if *method == "GET" && is_search(split_query(route).0))
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let Event::RestRequest {
            method: "GET",
            route,
            ..
        } = event
        else {
            return Verdict::Pass;
        };
        // The route of an event comes without its query.
        let asked = match host.request_query() {
            Some(query) if !route.contains('?') => format!("{route}?{query}"),
            _ => route.to_string(),
        };
        let Some(better) = rewrite(&asked) else {
            return Verdict::Pass;
        };
        match host.rest("GET", &better, None) {
            Ok(HostResponse { status, body, .. }) => Verdict::Reply { status, body },
            Err(e) => {
                host.log(&format!("better_search: {e}; the search goes as typed"));
                Verdict::Pass
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rec;

    const USER: &str = "123456789012345678";

    #[test]
    fn query_keys_are_vencords() {
        assert_eq!(query_key("repliedToUserId"), "replied_to_user_id");
        assert_eq!(query_key("includeNsfw"), "include_nsfw");
        assert_eq!(query_key("slop"), "slop");
    }

    #[test]
    fn filters_leave_the_text_and_bad_values_stay_text() {
        let (text, params) = extract(&format!(
            "hello repliedToUserId:{USER} INCLUDENSFW: true embedType:gif slop:101 world"
        ));
        assert_eq!(text, "hello slop:101 world");
        assert_eq!(
            params,
            [
                ("replied_to_user_id".to_string(), USER.to_string()),
                ("include_nsfw".to_string(), "true".to_string()),
                ("embed_type".to_string(), "gif".to_string()),
            ]
        );
        assert_eq!(extract("mentionEveryone:TRUE").1[0].1, "false");
        assert_eq!(extract("commandId:12").1, []);
        assert_eq!(extract("slop:05").1, []);
        assert_eq!(extract("slop:0").1[0].1, "0");
        assert_eq!(extract("plain words").1, []);
    }

    #[test]
    fn the_route_gets_the_parameters_and_keeps_the_others() {
        let route = format!(
            "/guilds/1/messages/search?author_id=2&author_id=3&content=cats%20repliedToUserId%3A{USER}"
        );
        assert_eq!(
            rewrite(&route).as_deref(),
            Some(
                format!(
                    "/guilds/1/messages/search?author_id=2&author_id=3&content=cats&replied_to_user_id={USER}"
                )
                .as_str()
            )
        );
        assert_eq!(
            rewrite("/channels/5/messages/search?content=slop%3A3").as_deref(),
            Some("/channels/5/messages/search?slop=3")
        );
        assert_eq!(rewrite("/guilds/1/messages/search?content=cats"), None);
        assert_eq!(rewrite("/guilds/1/messages/search?author_id=2"), None);
        assert_eq!(rewrite("/channels/5/messages?content=slop%3A3"), None);
    }

    #[test]
    fn a_typed_filter_replaces_the_clients_own_parameter() {
        for (own, typed) in [("true", "false"), ("false", "true"), ("true", "true")] {
            assert_eq!(
                rewrite(&format!(
                    "/guilds/1/messages/search?include_nsfw={own}&offset=25&content=includeNsfw%3A%20{typed}"
                )),
                Some(format!(
                    "/guilds/1/messages/search?offset=25&include_nsfw={typed}"
                ))
            );
        }
        // Without the filter typed, the client's own stays.
        assert_eq!(
            rewrite("/guilds/1/messages/search?include_nsfw=true&content=slop%3A3").as_deref(),
            Some("/guilds/1/messages/search?include_nsfw=true&slop=3")
        );
    }

    #[test]
    fn the_client_gets_discords_answer_to_the_better_search() {
        let better = "/channels/5/messages/search?slop=3";
        let mut host = Rec::default().answer("GET", better, 200, r#"{"total_results":1}"#);
        let p = BetterSearch::new();
        // As the engine hands a request over: the query apart from the route.
        let route = "/channels/5/messages/search";
        host.query = Some("content=slop%3A3".into());
        assert!(p.wants(&EventKind::RestRequest {
            method: "GET",
            route
        }));
        let v = p.on_event(
            &mut host,
            Event::RestRequest {
                method: "GET",
                route,
                body: None,
            },
        );
        match v {
            Verdict::Reply {
                status: 200,
                body: Some(b),
            } => {
                assert_eq!(
                    b.get("total_results").and_then(phoecord_core::Val::as_i64),
                    Some(1)
                )
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(host.rest_calls[0].0, format!("GET {better}"));
        host.query = Some("content=cats".into());
        let plain = p.on_event(
            &mut host,
            Event::RestRequest {
                method: "GET",
                route,
                body: None,
            },
        );
        assert_eq!(plain, Verdict::Pass);
    }
}
