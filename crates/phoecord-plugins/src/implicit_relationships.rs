//! ImplicitRelationships: people you talk to a lot but are not friends with (Vencord:
//! ImplicitRelationships).
//!
//! Ported from Vencord `src/plugins/implicitRelationships/index.ts` (GPL-3.0-or-later, Copyright
//! (c) 2023 Vendicated and contributors; author Dolfies). Vencord reads the user's affinities
//! (`GET /users/@me/affinities/users`), keeps those the user has no relationship with, and shows
//! them in a new "Implicit" section of the Friends tab, sorted by communication rank. This is the
//! data part: `/phoecord implicit` does the same call through `Host::rest` and lists the result.
//!
//! "No relationship" is decided from what the gateway showed: the plugin remembers the user ids
//! of `READY.relationships` and follows `RELATIONSHIP_ADD` / `RELATIONSHIP_REMOVE` (friends,
//! pending requests and blocked users all count as a relationship). Names come from the shared
//! `state::Users` cache; people it has not seen show as `<@id>`. Vencord looks the missing ones
//! up with gateway op 8; there is no such call in the Plugin API.
//!
//! Switching it on: `[plugins.implicit_relationships] enabled = true`, or
//! `/phoecord toggle implicit_relationships`. Setting `sortByAffinity` (default `true`, as
//! Vencord) lists the strongest affinity first.
//!
//! On screen (P.4): the Friends page has no hook on Phoenix 0.1.0.2498 (not located), so the
//! list is an "Implicit Friends" page of PhoeCord's settings section (`MenuKind::SettingsPage`,
//! entry `implicit`), listed only while the plugin is on, as Experiments and Sessions are. It
//! carries Vencord's tab name and count ("Implicit — N"): each person's name and affinity,
//! strongest first with `sortByAffinity`. Where no windows are drawn, the list comes as a
//! notification.
//!
//! Not ported: the "Implicit" tab inside the Friends page, its counter and the Friends empty
//! state (the Friends page is not located; to find in RE: the Friends page's tab bar and list
//! render), the avatars (no pictures in the loader's UI on 0.1.0.2498, #438).

use crate::commands::{FnCmd, Subcommand};
use crate::state::{Shared, Users, is_one_of};
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalItem, Plugin, UiEvent, Val,
    Verdict,
};
use std::collections::{BTreeSet, HashMap};

const PLUGIN_ID: &str = "implicit_relationships";
/// The page's entry in the settings sidebar.
const BUTTON: &str = "implicit";
/// The id of the window laid out as the page.
const WINDOW: &str = "implicit_relationships";
/// People shown by one command.
const SHOW: usize = 40;
/// Bound on the remembered relationship ids (Discord caps friends at a few thousand).
const MAX_RELATIONSHIPS: usize = 20_000;

#[derive(Default)]
struct State {
    users: Users,
    /// User ids with any relationship to each account. None for an account whose `READY` was
    /// not seen.
    related: HashMap<Option<u64>, BTreeSet<u64>>,
}

const OWN_EVENTS: &[&str] = &["READY", "RELATIONSHIP_ADD", "RELATIONSHIP_REMOVE"];

fn interesting(name: &str) -> bool {
    is_one_of(name, OWN_EVENTS) || is_one_of(name, Users::EVENTS)
}

pub struct ImplicitRelationships {
    manifest: Manifest,
    state: Shared<State>,
}

impl ImplicitRelationships {
    pub fn new() -> ImplicitRelationships {
        ImplicitRelationships {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "ImplicitRelationships",
                    env!("CARGO_PKG_VERSION"),
                    "Lists people you talk to a lot but are not friends with",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("ImplicitRelationships".into());
                m.menu = vec![
                    MenuEntry::new(BUTTON, "implicit-friends").in_menu(MenuKind::SettingsPage),
                ];
                m
            },
            state: Shared::new(State::default()),
        }
    }

    /// The `/phoecord implicit` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let state = self.state.clone();
        FnCmd::new(
            PLUGIN_ID,
            "implicit",
            "List people you talk to a lot but are not friends with",
            move |host, _| run(host, &state),
        )
        .boxed()
    }
}

impl Default for ImplicitRelationships {
    fn default() -> Self {
        Self::new()
    }
}

/// The user an affinity row is about, and how strong it is. Discord's field names differ between
/// the REST answer (`user_id`) and the client's store (`otherUserId`); both are accepted.
fn affinity_of(row: &Val) -> Option<(u64, f64)> {
    let id = ["user_id", "other_user_id", "otherUserId"]
        .iter()
        .find_map(|k| row.id_at(&[k]))?;
    let score = ["affinity", "communication_rank", "communicationRank"]
        .iter()
        .find_map(|k| match row.get(k)? {
            Val::Int(n) => Some(*n as f64),
            Val::Float(f) => Some(*f),
            _ => None,
        })
        .unwrap_or(0.0);
    Some((id, score))
}

fn relationship_id(r: &Val) -> Option<u64> {
    r.id_at(&["user_id"])
        .or_else(|| r.id_at(&["id"]))
        .or_else(|| r.id_at(&["user", "id"]))
}

impl State {
    fn observe(&mut self, name: &str, d: &Val, me: Option<u64>) {
        self.users.observe(name, d);
        if name == "READY" {
            self.related.insert(me, BTreeSet::new());
        }
        let Some(related) = self.related.get_mut(&me) else {
            return;
        };
        match name {
            "READY" => {
                for r in d.get("relationships").map(Val::as_list).unwrap_or(&[]) {
                    if related.len() < MAX_RELATIONSHIPS
                        && let Some(id) = relationship_id(r)
                    {
                        related.insert(id);
                    }
                }
            }
            "RELATIONSHIP_ADD" => {
                if related.len() < MAX_RELATIONSHIPS
                    && let Some(id) = relationship_id(d)
                {
                    related.insert(id);
                }
            }
            "RELATIONSHIP_REMOVE" => {
                if let Some(id) = relationship_id(d) {
                    related.remove(&id);
                }
            }
            _ => {}
        }
    }
}

/// The people you talk to a lot but have no relationship with: `(user, affinity)`, strongest
/// first with `sortByAffinity`, else in Discord's order. `Err` says why they could not be read.
fn implicit(host: &mut dyn Host, state: &Shared<State>) -> Result<Vec<(u64, f64)>, String> {
    let r = host
        .rest("GET", "/users/@me/affinities/users", None)
        .map_err(|e| format!("Could not read your affinities: {e}"))?;
    if r.status != 200 {
        return Err(format!(
            "Could not read your affinities: Discord answered {}.",
            r.status
        ));
    }
    let body = r
        .body
        .ok_or_else(|| "Could not read your affinities: empty answer.".to_string())?;
    let sort = host.setting("sortByAffinity").and_then(|v| v.as_bool()) != Some(false);
    let me = host.self_id();
    let st = state.lock();
    let related = st.related.get(&me);
    let is_related = |id: &u64| related.is_some_and(|r| r.contains(id));
    let mut rows: Vec<(u64, f64)> = body
        .get("user_affinities")
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(affinity_of)
        .filter(|(id, _)| Some(*id) != me && !is_related(id))
        .collect();
    if sort {
        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    Ok(rows)
}

/// The settings page: Vencord's "Implicit" tab as a list. Why there is none goes on the page.
fn show(host: &mut dyn Host, state: &Shared<State>) {
    let title = host.t("implicit-friends", &[]);
    let rows = match implicit(host, state) {
        Ok(rows) => rows,
        Err(_) => {
            let body = host.t("implicit-failed", &[]);
            let page = Modal::new(WINDOW, title.clone()).with(ModalItem::Alert(body.clone()));
            if host.open_modal(page).is_err() {
                host.notify(&title, &body);
            }
            return;
        }
    };
    let (lines, ready) = {
        let st = state.lock();
        let lines: Vec<String> = rows
            .iter()
            .take(SHOW)
            .map(|(id, score)| {
                let score = format!("{score:.2}");
                let name = st.users.display(*id);
                format!(
                    "{name} · {}",
                    host.t("implicit-affinity", &[("score", &score)])
                )
            })
            .collect();
        (lines, st.related.contains_key(&host.self_id()))
    };
    let mut text = if rows.is_empty() {
        host.t("implicit-none", &[])
    } else {
        let mut text = lines.join("\n");
        if rows.len() > SHOW {
            let more = (rows.len() - SHOW).to_string();
            text.push('\n');
            text.push_str(&host.t("implicit-more", &[("count", &more)]));
        }
        text
    };
    let count = rows.len().to_string();
    let heading = host.t("implicit-heading", &[("count", &count)]);
    let mut window = Modal::new(WINDOW, title.clone())
        .with(ModalItem::Muted(heading.clone()))
        .with(ModalItem::Text(text.clone()));
    if !ready {
        let note = host.t("implicit-unready", &[]);
        window = window.with(ModalItem::Alert(note.clone()));
        text = format!("{text}\n{note}");
    }
    if host.open_modal(window).is_err() {
        host.notify(&title, &format!("{heading}\n{text}"));
    }
}

fn run(host: &mut dyn Host, state: &Shared<State>) -> String {
    let rows = match implicit(host, state) {
        Ok(rows) => rows,
        Err(e) => return e,
    };
    let st = state.lock();
    let mut out = if rows.is_empty() {
        "No implicit relationships: everyone you talk to a lot is already on your list.".to_string()
    } else {
        format!("**{} implicit relationships**", rows.len())
    };
    for (id, score) in rows.iter().take(SHOW) {
        out.push_str(&format!(
            "\n- {} (affinity {score:.2})",
            st.users.display(*id)
        ));
    }
    if rows.len() > SHOW {
        out.push_str(&format!("\n...and {} more", rows.len() - SHOW));
    }
    if !st.related.contains_key(&host.self_id()) {
        out.push_str(
            "\nNote: your friends list has not been seen yet (reload the client so READY passes \
             through PhoeCord), so friends may be listed here too.",
        );
    }
    out
}

impl Plugin for ImplicitRelationships {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => interesting(name),
            EventKind::Ui { name } => *name == "settings_page_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::SettingsPageAction { entry: BUTTON }) = event {
            show(host, &self.state);
            return Verdict::Pass;
        }
        if let Event::Dispatch { name, payload, .. } = event
            && interesting(name)
            && let Some(d) = payload.get("d")
        {
            self.state.lock().observe(name, d, host.self_id());
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    fn feed(p: &ImplicitRelationships, name: &str, json: &str) -> Verdict {
        let mut payload = j(json);
        let mut extra = Vec::new();
        p.on_event(
            &mut Rec::default(),
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut extra,
            },
        )
    }

    const AFF: &str = r#"{"user_affinities":[
        {"user_id":"10","affinity":0.2},{"user_id":"20","affinity":0.9},{"user_id":"30","affinity":0.5}],
        "inverse_user_affinities":[]}"#;

    fn run_cmd(p: &ImplicitRelationships, h: &mut Rec) -> String {
        p.command().run(h, &Args { options: vec![] })
    }

    #[test]
    fn lists_non_friends_sorted_with_names() {
        let p = ImplicitRelationships::new();
        // 10 is a friend, 20 and 30 are strangers; 20's name is known from a message.
        feed(
            &p,
            "READY",
            r#"{"d":{"user":{"id":"1","username":"me"},"relationships":[{"id":"10","type":1,"user":{"id":"10","username":"pal"}}]}}"#,
        );
        feed(
            &p,
            "MESSAGE_CREATE",
            r#"{"d":{"author":{"id":"20","username":"zed","global_name":"Zed"}}}"#,
        );
        let mut h = Rec::default().answer("GET", "/users/@me/affinities/users", 200, AFF);
        let out = run_cmd(&p, &mut h);
        assert!(out.contains("2 implicit relationships"), "{out}");
        let (zed, other) = (out.find("Zed").unwrap(), out.find("<@30>").unwrap());
        assert!(zed < other, "strongest first: {out}");
        assert!(!out.contains("<@10>") && !out.contains("pal"));
        assert!(!out.contains("has not been seen"));
    }

    #[test]
    fn relationship_events_update_the_set_and_sort_can_be_off() {
        let p = ImplicitRelationships::new();
        feed(&p, "READY", r#"{"d":{"relationships":[]}}"#);
        feed(&p, "RELATIONSHIP_ADD", r#"{"d":{"id":"20","type":1}}"#);
        feed(&p, "RELATIONSHIP_ADD", r#"{"d":{"id":"30","type":3}}"#);
        feed(&p, "RELATIONSHIP_REMOVE", r#"{"d":{"id":"30","type":3}}"#);
        let mut h = Rec::default()
            .with("sortByAffinity", Val::Bool(false))
            .answer("GET", "/users/@me/affinities/users", 200, AFF);
        let out = run_cmd(&p, &mut h);
        assert!(out.contains("2 implicit"), "{out}");
        let (a, b) = (out.find("<@10>").unwrap(), out.find("<@30>").unwrap());
        assert!(a < b, "API order kept: {out}");
        assert!(!out.contains("<@20>"));
    }

    #[test]
    fn warns_before_ready_and_survives_bad_answers() {
        let p = ImplicitRelationships::new();
        let mut h = Rec::default().answer("GET", "/users/@me/affinities/users", 200, AFF);
        assert!(run_cmd(&p, &mut h).contains("has not been seen"));
        for (status, body) in [
            (200, "{}"),
            (200, r#"{"user_affinities":[1,{"x":2},null]}"#),
            (403, "{}"),
        ] {
            let mut h = Rec::default().answer("GET", "/users/@me/affinities/users", status, body);
            let _ = run_cmd(&p, &mut h);
        }
        // Malformed gateway payloads are ignored.
        assert_eq!(
            feed(&p, "READY", r#"{"d":{"relationships":"no"}}"#),
            Verdict::Pass
        );
        assert_eq!(feed(&p, "RELATIONSHIP_ADD", r#"{"x":1}"#), Verdict::Pass);
    }

    fn press(p: &ImplicitRelationships, h: &mut Rec) {
        p.on_event(h, Event::Ui(UiEvent::SettingsPageAction { entry: BUTTON }));
    }

    #[test]
    fn the_settings_page_shows_the_implicit_list() {
        let p = ImplicitRelationships::new();
        assert!(p.wants(&EventKind::Ui {
            name: "settings_page_action"
        }));
        assert!(!p.wants(&EventKind::Ui {
            name: "server_list_action"
        }));
        assert_eq!(p.manifest().menu.len(), 1);
        assert_eq!(p.manifest().menu[0].id, BUTTON);
        assert_eq!(p.manifest().menu[0].menu, MenuKind::SettingsPage);
        feed(
            &p,
            "READY",
            r#"{"d":{"user":{"id":"1","username":"me"},"relationships":[{"id":"10","type":1}]}}"#,
        );
        feed(
            &p,
            "MESSAGE_CREATE",
            r#"{"d":{"author":{"id":"20","username":"zed","global_name":"Zed"}}}"#,
        );
        let mut h = Rec {
            draws_modals: true,
            ..Rec::default()
        }
        .answer("GET", "/users/@me/affinities/users", 200, AFF);
        press(&p, &mut h);
        let window = &h.modals[0];
        assert_eq!(window.title, "Implicit Friends");
        assert_eq!(window.body[0], ModalItem::Muted("Implicit — 2".into()));
        assert_eq!(
            window.body[1],
            ModalItem::Text("Zed · affinity 0.90\n<@30> · affinity 0.50".into())
        );
        assert_eq!(window.body.len(), 2, "READY seen: no warning");
        assert!(window.buttons.is_empty(), "a page has no Close button");
        assert!(h.notes.is_empty());
    }

    #[test]
    fn without_windows_or_an_answer_the_page_says_why() {
        let p = ImplicitRelationships::new();
        // No windows drawn: the list as a notification, with the warning before READY.
        let mut h = Rec::default().answer("GET", "/users/@me/affinities/users", 200, AFF);
        press(&p, &mut h);
        let (title, body) = &h.notes[0];
        assert_eq!(title, "Implicit Friends");
        assert!(body.starts_with("Implicit — 3\n"), "{body}");
        assert!(body.contains("friends list has not been seen"), "{body}");
        // Discord refuses: the page says so.
        let mut h = Rec {
            draws_modals: true,
            ..Rec::default()
        }
        .answer("GET", "/users/@me/affinities/users", 403, "{}");
        press(&p, &mut h);
        assert_eq!(
            h.modals[0].body,
            [ModalItem::Alert(
                "Your affinities could not be loaded.".into()
            )]
        );
        assert!(h.notes.is_empty());
        // Refused where no windows are drawn: a notification.
        let mut h = Rec::default().answer("GET", "/users/@me/affinities/users", 403, "{}");
        press(&p, &mut h);
        assert_eq!(h.notes[0].1, "Your affinities could not be loaded.");
    }

    #[test]
    fn disabled_plugin_does_not_call_rest() {
        let p = ImplicitRelationships::new();
        let mut h = Rec::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        assert!(run_cmd(&p, &mut h).contains("is off"));
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn each_account_has_its_own_relationships() {
        let mut st = State::default();
        let ready = |id: u64| {
            j(&format!(
                r#"{{"relationships":[{{"id":"{id}","type":1}}]}}"#
            ))
        };
        st.observe("READY", &ready(10), Some(1));
        st.observe("READY", &ready(20), Some(2));
        assert_eq!(st.related[&Some(1)], BTreeSet::from([10]));
        assert_eq!(st.related[&Some(2)], BTreeSet::from([20]));
    }
}
