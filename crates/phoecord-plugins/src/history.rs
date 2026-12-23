//! Filling a message-history page back up after a plugin took messages out of it.
//!
//! The client asks `GET /channels/{id}/messages?limit=N[&before=|&after=]` and takes an answer
//! shorter than `N` as "nothing further this way", so it stops loading. A plugin that removes
//! messages from such an answer (NoBlockedMessages' `filter_history`, BlockKeywords) calls
//! [`refill`], which asks Discord for the next pages in the same direction with `Host::rest`, runs
//! the same filter over them and tops the page up to its first length. At most [`PAGES`] more
//! pages are read; if that is not enough, the page goes back with what was found.

use phoecord_core::route::query_pairs;
use phoecord_core::{Host, HostResponse, Val};

/// The most pages one answer is topped up with.
pub const PAGES: usize = 3;
/// Messages per extra page (Discord's largest `limit`).
const PER_PAGE: usize = 100;
/// The client's `limit` when it sends none (Discord's default).
const DEFAULT_LIMIT: usize = 50;

fn param<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// Whether the plugin `id` runs, for a filter another plugin shares with it; on a host that cannot
/// tell, it counts as running.
pub(crate) fn runs(host: &dyn Host, id: &str) -> bool {
    host.plugin_enabled(id) != Some(false)
}

/// The messages to answer with: `kept` (what is left of the `raw` page of `route` after the
/// filter) topped up from the next pages, each message of which `hide` may refuse. `query` is the
/// client's own query string ([`Host::request_query`]). A page that was not full, or one asked
/// for `around` a message, is returned as it is.
pub fn refill(
    host: &mut dyn Host,
    route: &str,
    query: Option<&str>,
    raw: &[Val],
    mut kept: Vec<Val>,
    hide: &mut dyn FnMut(&Val) -> bool,
) -> Vec<Val> {
    let pairs = query.map(query_pairs).unwrap_or_default();
    let limit = param(&pairs, "limit")
        .and_then(|l| l.parse::<usize>().ok())
        .unwrap_or(DEFAULT_LIMIT);
    let page_len = raw.len();
    if kept.len() >= page_len || page_len < limit || param(&pairs, "around").is_some() {
        return kept;
    }
    // Discord answers newest first either way: older pages go on after the last message, newer
    // ones (`after`) in front of the first.
    let after = param(&pairs, "after").is_some();
    let edge = |list: &[Val]| {
        if after {
            list.first().and_then(|m| m.id_at(&["id"]))
        } else {
            list.last().and_then(|m| m.id_at(&["id"]))
        }
    };
    let mut anchor = edge(raw);
    let direction = if after { "after" } else { "before" };
    let path = route.split('?').next().unwrap_or(route);
    for _ in 0..PAGES {
        if kept.len() >= page_len {
            break;
        }
        let Some(at) = anchor else {
            break;
        };
        let url = format!("{path}?limit={PER_PAGE}&{direction}={at}");
        let more = match host.rest("GET", &url, None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(Val::List(list)),
                ..
            }) => list,
            _ => break,
        };
        anchor = edge(&more);
        let full = more.len() >= PER_PAGE;
        let visible: Vec<Val> = more.into_iter().filter(|m| !hide(m)).collect();
        if after {
            let mut next = visible;
            next.append(&mut kept);
            kept = next;
        } else {
            kept.extend(visible);
        }
        if !full {
            break;
        }
    }
    if after {
        let start = kept.len().saturating_sub(page_len);
        kept.drain(..start);
    } else {
        kept.truncate(page_len);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    fn page(ids: impl Iterator<Item = u64>) -> Vec<Val> {
        ids.map(|i| j(&format!(r#"{{"id":"{i}","bad":{}}}"#, i.is_multiple_of(2))))
            .collect()
    }

    fn list_json(ids: impl Iterator<Item = u64>) -> String {
        let items: Vec<String> = ids
            .map(|i| format!(r#"{{"id":"{i}","bad":{}}}"#, i.is_multiple_of(2)))
            .collect();
        format!("[{}]", items.join(","))
    }

    fn bad(m: &Val) -> bool {
        m.get("bad").and_then(Val::as_bool) == Some(true)
    }

    #[test]
    fn tops_an_older_page_up_to_its_length() {
        // Newest first: 200..=151 is the client's page of 50, half of it hidden.
        let raw = page((151..=200).rev());
        let kept: Vec<Val> = raw.iter().filter(|m| !bad(m)).cloned().collect();
        let mut h = Rec::default().answer(
            "GET",
            "/channels/9/messages?limit=100&before=151",
            200,
            &list_json((51..=150).rev()),
        );
        let out = refill(
            &mut h,
            "/channels/9/messages",
            Some("limit=50"),
            &raw,
            kept,
            &mut bad,
        );
        assert_eq!(out.len(), 50);
        assert!(out.iter().all(|m| !bad(m)));
        assert_eq!(out[0].id_at(&["id"]), Some(199));
        assert_eq!(out[49].id_at(&["id"]), Some(101));
        assert_eq!(h.rest_calls.len(), 1);
    }

    #[test]
    fn newer_pages_go_in_front_and_the_oldest_stay() {
        let raw = page((11..=60).rev());
        let kept: Vec<Val> = raw.iter().filter(|m| !bad(m)).cloned().collect();
        let mut h = Rec::default().answer(
            "GET",
            "/channels/9/messages?limit=100&after=60",
            200,
            &list_json((61..=90).rev()),
        );
        let out = refill(
            &mut h,
            "/channels/9/messages",
            Some("limit=50&after=10"),
            &raw,
            kept,
            &mut bad,
        );
        // 25 kept + 15 of the 30 newer ones; the newer page was not full, so it stops there.
        assert_eq!(out.len(), 40);
        assert_eq!(out[0].id_at(&["id"]), Some(89));
        assert_eq!(out[39].id_at(&["id"]), Some(11));
    }

    #[test]
    fn short_around_and_failed_pages_stay_as_they_are() {
        let raw = page((1..=20).rev());
        let kept: Vec<Val> = raw.iter().filter(|m| !bad(m)).cloned().collect();
        let mut h = Rec::default();
        let out = refill(
            &mut h,
            "/channels/9/messages",
            Some("limit=50"),
            &raw,
            kept.clone(),
            &mut bad,
        );
        assert_eq!(out, kept);
        let raw = page((1..=50).rev());
        let kept: Vec<Val> = raw.iter().filter(|m| !bad(m)).cloned().collect();
        let out = refill(
            &mut h,
            "/channels/9/messages",
            Some("limit=50&around=25"),
            &raw,
            kept.clone(),
            &mut bad,
        );
        assert_eq!(out, kept);
        assert!(h.rest_calls.is_empty());
        // Discord refuses the extra page: the filtered page goes back unchanged.
        let out = refill(
            &mut h,
            "/channels/9/messages",
            None,
            &raw,
            kept.clone(),
            &mut bad,
        );
        assert_eq!(out, kept);
        assert_eq!(h.rest_calls.len(), 1);
    }
}
