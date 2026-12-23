//! SortFriendRequests: friend requests newest first (Vencord: SortFriendRequests).
//!
//! Ported from Vencord `src/plugins/sortFriendRequests/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author Megu). Vencord sorts the pending rows of the Friends
//! page (incoming and outgoing requests) by the date each request was made, newest first, and with
//! `showDates` shows that date on each row.
//!
//! Here (task P.68) Phoenix's Friends page is not located, so the plugin does two things: the
//! relationships the client is sent (`READY` and `GET /users/@me/relationships`) come with the
//! pending requests moved to the end, newest first (a client that lists them in the order it got
//! them shows Vencord's order), and a "Friend Requests" button under Home opens a window with the
//! incoming and outgoing requests, newest first, each with its date when `showDates` is on. Not
//! ported: the date on the client's own rows, and the order there if Phoenix sorts the rows itself
//! (the live run tells).

use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton, ModalItem, Plugin,
    UiEvent, Val, Verdict,
};

use crate::state::{dispatch_data_mut, is_one_of};

const PLUGIN_ID: &str = "sort_friend_requests";
/// The button under Home.
const BUTTON: &str = "friend_requests";
/// The window.
const WINDOW: &str = "friend_requests";
/// Relationship types: an incoming and an outgoing friend request.
pub const INCOMING: i64 = 3;
pub const OUTGOING: i64 = 4;
/// The most requests a section of the window lists.
const MAX_ROWS: usize = 25;
const ROUTE: &str = "/users/@me/relationships";

fn kind(r: &Val) -> i64 {
    r.get("type").and_then(Val::as_i64).unwrap_or(0)
}

fn is_request(r: &Val) -> bool {
    matches!(kind(r), INCOMING | OUTGOING)
}

/// When the request was made, as Discord's ISO 8601 text (all in UTC, so they sort as text).
fn since(r: &Val) -> &str {
    r.str_at(&["since"]).unwrap_or("")
}

/// Vencord's `wrapSort`: the friend requests move after the other relationships, newest first;
/// the others keep their order. Whether anything moved.
pub fn sort(list: &mut Vec<Val>) -> bool {
    let before: Vec<Option<u64>> = list.iter().map(|r| r.id_at(&["id"])).collect();
    let (mut requests, others): (Vec<Val>, Vec<Val>) = list.drain(..).partition(is_request);
    requests.sort_by(|a, b| since(b).cmp(since(a)));
    list.extend(others);
    list.extend(requests);
    list.iter().map(|r| r.id_at(&["id"])).collect::<Vec<_>>() != before
}

/// A request's line in the window: the name, and the date with `dates`.
fn line(r: &Val, dates: bool) -> String {
    let name = r
        .str_at(&["user", "global_name"])
        .or_else(|| r.str_at(&["user", "username"]))
        .or_else(|| r.str_at(&["nickname"]))
        .map(str::to_string)
        .unwrap_or_else(|| r.id_at(&["id"]).map(|i| i.to_string()).unwrap_or_default());
    let user = r.str_at(&["user", "username"]).filter(|u| *u != name);
    let mut out = match user {
        Some(u) => format!("{name} (@{u})"),
        None => name,
    };
    let day = since(r).get(..10).unwrap_or("");
    if dates && !day.is_empty() {
        out = format!("{day}  {out}");
    }
    out
}

pub struct SortFriendRequests {
    manifest: Manifest,
}

impl SortFriendRequests {
    pub fn new() -> SortFriendRequests {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "SortFriendRequests",
            env!("CARGO_PKG_VERSION"),
            "Sorts friend requests by date of receipt",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Megu".into()];
        m.vencord = Some("SortFriendRequests".into());
        m.menu = vec![
            MenuEntry::new(BUTTON, "friend-requests")
                .with_icon("UserCircle")
                .in_menu(MenuKind::ServerList),
        ];
        SortFriendRequests { manifest: m }
    }

    fn show(&self, host: &mut dyn Host) {
        let title = host.t("friend-requests", &[]);
        let mut list = match host.rest("GET", ROUTE, None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(Val::List(list)),
                ..
            }) => list,
            _ => {
                let body = host.t("friend-requests-failed", &[]);
                host.notify(&title, &body);
                return;
            }
        };
        sort(&mut list);
        let dates = host
            .setting("showDates")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut window = Modal::new(WINDOW, title.clone());
        let mut plain = Vec::new();
        for (k, head) in [
            (INCOMING, "friend-requests-incoming"),
            (OUTGOING, "friend-requests-outgoing"),
        ] {
            let rows: Vec<&Val> = list.iter().filter(|r| kind(r) == k).collect();
            if rows.is_empty() {
                continue;
            }
            let n = rows.len().to_string();
            let heading = host.t(head, &[("count", &n)]);
            let mut text: Vec<String> =
                rows.iter().take(MAX_ROWS).map(|r| line(r, dates)).collect();
            if rows.len() > MAX_ROWS {
                let more = (rows.len() - MAX_ROWS).to_string();
                text.push(host.t("friend-requests-more", &[("count", &more)]));
            }
            plain.push(format!("{heading}\n{}", text.join("\n")));
            window = window
                .with(ModalItem::Muted(heading))
                .with(ModalItem::Text(text.join("\n")));
        }
        if plain.is_empty() {
            let body = host.t("friend-requests-none", &[]);
            host.notify(&title, &body);
            return;
        }
        let close = host.t("friend-requests-close", &[]);
        window = window.button(ModalButton::new("close", close));
        if host.open_modal(window).is_err() {
            host.notify(&title, &plain.join("\n\n"));
        }
    }
}

impl Default for SortFriendRequests {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SortFriendRequests {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, &["READY"]),
            EventKind::RestResponse { method, route } => {
                *method == "GET" && route.split('?').next() == Some(ROUTE)
            }
            EventKind::Ui { name } => *name == "server_list_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let changed = match event {
            Event::Ui(UiEvent::ServerListAction { entry: BUTTON }) => {
                self.show(host);
                false
            }
            Event::Dispatch { payload, .. } => dispatch_data_mut(payload)
                .get_mut("relationships")
                .and_then(Val::as_list_mut)
                .is_some_and(sort),
            Event::RestResponse {
                status: 200..=299,
                body,
                ..
            } => body.as_list_mut().is_some_and(sort),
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

    const LIST: &str = r#"[
        {"id":"1","type":1,"user":{"username":"friend"}},
        {"id":"2","type":3,"since":"2026-01-02T10:00:00.000000+00:00","user":{"username":"old","global_name":"Old One"}},
        {"id":"3","type":4,"since":"2026-03-01T10:00:00.000000+00:00","user":{"username":"sent"}},
        {"id":"4","type":3,"since":"2026-02-15T10:00:00.000000+00:00","user":{"username":"new"}},
        {"id":"5","type":2,"user":{"username":"blocked"}}]"#;

    fn ids(list: &[Val]) -> Vec<u64> {
        list.iter().filter_map(|r| r.id_at(&["id"])).collect()
    }

    #[test]
    fn requests_go_last_newest_first_and_the_rest_keep_their_order() {
        let mut list = j(LIST).as_list().to_vec();
        assert!(sort(&mut list));
        assert_eq!(ids(&list), [1, 5, 3, 4, 2]);
        assert!(!sort(&mut list));
    }

    #[test]
    fn ready_and_the_relationships_page_are_sorted() {
        let p = SortFriendRequests::new();
        let mut host = Rec::default();
        let mut payload = j(&format!(
            r#"{{"op":0,"t":"READY","d":{{"relationships":{LIST}}}}}"#
        ));
        let v = p.on_event(
            &mut host,
            Event::Dispatch {
                name: "READY",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(v, Verdict::Changed);
        assert_eq!(
            ids(payload.at(&["d", "relationships"]).unwrap().as_list()),
            [1, 5, 3, 4, 2]
        );
        let mut body = j(LIST);
        let v = p.on_event(
            &mut host,
            Event::RestResponse {
                method: "GET",
                route: ROUTE,
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(v, Verdict::Changed);
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: ROUTE
        }));
        assert!(!p.wants(&EventKind::RestResponse {
            method: "GET",
            route: "/users/@me"
        }));
    }

    fn press(host: &mut Rec) {
        SortFriendRequests::new()
            .on_event(host, Event::Ui(UiEvent::ServerListAction { entry: BUTTON }));
    }

    #[test]
    fn the_window_lists_incoming_then_outgoing_with_dates_when_asked() {
        let mut host = Rec {
            draws_modals: true,
            ..Rec::default()
        }
        .answer("GET", ROUTE, 200, LIST)
        .with("showDates", Val::Bool(true));
        press(&mut host);
        let body = &host.modals[0].body;
        assert_eq!(body[0], ModalItem::Muted("Incoming (2)".into()));
        assert_eq!(
            body[1],
            ModalItem::Text("2026-02-15  new\n2026-01-02  Old One (@old)".into())
        );
        assert_eq!(body[2], ModalItem::Muted("Outgoing (1)".into()));
        assert_eq!(body[3], ModalItem::Text("2026-03-01  sent".into()));

        let mut plain = Rec::default().answer("GET", ROUTE, 200, LIST);
        press(&mut plain);
        assert!(
            plain.notes[0]
                .1
                .starts_with("Incoming (2)\nnew\nOld One (@old)")
        );
    }

    #[test]
    fn no_requests_and_a_failed_load_are_said() {
        let mut none = Rec::default().answer("GET", ROUTE, 200, r#"[{"id":"1","type":1}]"#);
        press(&mut none);
        assert_eq!(none.notes[0].1, "You have no pending friend requests.");
        let mut failed = Rec::default().answer("GET", ROUTE, 500, "{}");
        press(&mut failed);
        assert_eq!(
            failed.notes[0].1,
            "Your friend requests could not be loaded."
        );
    }
}
