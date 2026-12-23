//! PauseInvitesForever: pause invites to a server indefinitely.
//!
//! Ported from Vencord `src/plugins/pauseInvitesForever/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) 2023 Vendicated and contributors; authors Dolfies, amia). Vencord adds a "Pause
//! Indefinitely" link to the invites dialog. It reads the guild's `features`, adds
//! `INVITES_DISABLED`, and sends `PATCH /guilds/{id}` with the whole list.
//!
//! **The window** (task P.19). Phoenix's invites dialog is not located, so the link lives in a
//! window: "Pause Invites" in a server's menu ([`MenuKind::Server`]) reads the server and shows
//! whether its invites are open or paused, with "Pause Indefinitely" (or "Resume Invites", the
//! dialog's own switch back) and Close. The click makes the same two calls; the outcome is a
//! notification. Where no window can be drawn, the state comes as a notification.
//!
//! `/phoecord pauseinvites guild:<id or name> [action:pause|resume|status]`, the same from the
//! chat:
//! - `pause` (the default): `GET /guilds/{id}`, then `PATCH /guilds/{id}` with `INVITES_DISABLED`
//!   added to the features.
//! - `resume`: the same, with `INVITES_DISABLED` removed (Vencord only pauses; the Discord dialog
//!   has the switch for turning it back on, so the command gives the same choice).
//! - `status`: only reads.
//!
//! `guild` is a server id or a part of the server name (taken from the gateway). Nothing is sent
//! unless you run the command or press the window's button; Discord refuses with 403 when you
//! lack the Manage Server permission, and the answer says so. Only the plugin being on enables
//! the command and the menu entry.
//!
//! Not ported: the link in the client's own invites dialog (not located) and Vencord's
//! permission check before showing it (the window shows for every server; Discord decides).

use crate::commands::{FnCmd, Subcommand};
use crate::state::{Guilds, Shared, dispatch_data, is_one_of};
use phoecord_core::{
    ButtonTone, CloseReason, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal,
    ModalButton, ModalItem, Plugin, UiEvent, Val, Verdict,
};
use std::sync::Mutex;

const PLUGIN_ID: &str = "pause_invites_forever";
const FEATURE: &str = "INVITES_DISABLED";
/// The server menu's entry (task P.19), and the window it opens.
const MENU: &str = "pause_invites";
const WINDOW: &str = "pause_invites";
const PAUSE: &str = "pause";
const RESUME: &str = "resume";
const CLOSE: &str = "close";

pub struct PauseInvitesForever {
    manifest: Manifest,
    guilds: Shared<Guilds>,
    /// The server the open window is about.
    window: Mutex<Option<u64>>,
}

impl PauseInvitesForever {
    pub fn new() -> PauseInvitesForever {
        PauseInvitesForever {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "PauseInvitesForever",
                    env!("CARGO_PKG_VERSION"),
                    "Pause invites to a server indefinitely",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("PauseInvitesForever".into());
                m.menu = vec![
                    MenuEntry::new(MENU, "menu-pause-invites")
                        .with_icon("Pause")
                        .in_menu(MenuKind::Server),
                ];
                m
            },
            guilds: Shared::default(),
            window: Mutex::new(None),
        }
    }

    fn window(&self) -> std::sync::MutexGuard<'_, Option<u64>> {
        self.window.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The server menu's entry: the window with the invites' state and the one change that
    /// applies (Vencord's "Pause Indefinitely" link, or the dialog's switch to turn them back on).
    fn open(&self, host: &mut dyn Host, guild: u64) {
        let title = host.t("menu-pause-invites", &[]);
        let (name, paused) = match read(host, guild) {
            Ok(Read { name, paused, .. }) => (name, paused),
            Err(e) => {
                let body = ui_text(host, &e);
                return host.notify(&title, &body);
            }
        };
        let name = name.unwrap_or_else(|| guild.to_string());
        let (state, change) = if paused {
            (
                "pause_invites-state-paused",
                ModalButton::new(RESUME, host.t("pause_invites-resume", &[]))
                    .tone(ButtonTone::Primary),
            )
        } else {
            (
                "pause_invites-state-open",
                ModalButton::new(PAUSE, host.t("pause_invites-pause", &[]))
                    .tone(ButtonTone::Danger),
            )
        };
        let modal = Modal::new(WINDOW, name.clone())
            .text(host.t(state, &[]))
            .with(ModalItem::Muted(host.t("pause_invites-explain", &[])))
            .button(change)
            .button(ModalButton::new(CLOSE, host.t("pause_invites-close", &[])));
        match host.open_modal(modal) {
            Ok(()) => *self.window() = Some(guild),
            Err(e) => {
                host.log(&format!("pause_invites_forever: no window ({e})"));
                let body = host.t(state, &[]);
                host.notify(&name, &body);
            }
        }
    }

    /// A button of the window: the change, and its outcome as a notification.
    fn press(&self, host: &mut dyn Host, action: &str) {
        let Some(guild) = self.window().take() else {
            return;
        };
        let want = match action {
            PAUSE => true,
            RESUME => false,
            _ => return,
        };
        let outcome = change(host, guild, Some(want));
        let title = host.t("menu-pause-invites", &[]);
        let body = ui_text(host, &outcome);
        host.notify(&title, &body);
    }

    /// `/phoecord pauseinvites`. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let guilds = self.guilds.clone();
        FnCmd::new(
            PLUGIN_ID,
            "pauseinvites",
            "Pause, resume or check invites of a server",
            move |host, args| {
                let query = args.get("guild").unwrap_or("").trim().to_string();
                let action = args
                    .get("action")
                    .unwrap_or("pause")
                    .trim()
                    .to_ascii_lowercase();
                let id = match pick_guild(&guilds, &query) {
                    Ok(id) => id,
                    Err(e) => return e,
                };
                run(host, id, &action)
            },
        )
        .option("guild", "Server id or part of its name", true)
        .option("action", "pause (default), resume or status", false)
        .boxed()
    }
}

impl Default for PauseInvitesForever {
    fn default() -> Self {
        Self::new()
    }
}

/// A guild id from a number or a unique name part.
fn pick_guild(guilds: &Shared<Guilds>, query: &str) -> Result<u64, String> {
    if query.is_empty() {
        return Err(
            "Give a server id or part of its name: `/phoecord pauseinvites guild:<id>`.".into(),
        );
    }
    if let Ok(id) = query.parse::<u64>() {
        return Ok(id);
    }
    let q = query.to_lowercase();
    let g = guilds.lock();
    let hits: Vec<_> = g
        .guilds()
        .into_iter()
        .filter(|x| x.name.to_lowercase().contains(&q))
        .map(|x| (x.id, x.name.clone()))
        .collect();
    match hits.as_slice() {
        [] => Err(format!("No server matches `{query}`. Use the server id.")),
        [(id, _)] => Ok(*id),
        many => Err(format!(
            "Several servers match `{query}`: {}. Use the id.",
            many.iter()
                .take(5)
                .map(|(i, n)| format!("{n} ({i})"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn describe(status: u16) -> String {
    match status {
        403 => "Discord refused (403): you need the Manage Server permission.".into(),
        404 => "Discord does not know that server (404).".into(),
        s => format!("Discord answered {s}."),
    }
}

/// What a read or a change of the server's invites came to.
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    /// Only read (`status`).
    Status { name: Option<String>, paused: bool },
    /// Already as asked: nothing was sent.
    Already { name: Option<String>, paused: bool },
    /// Changed to `paused`.
    Changed { name: Option<String>, paused: bool },
    /// Discord answered this status.
    Refused(u16),
    /// The read failed before Discord answered.
    ReadFailed(String),
    /// The change failed before Discord answered.
    WriteFailed(String),
}

/// The server's name, features and whether its invites are paused.
struct Read {
    name: Option<String>,
    features: Vec<Val>,
    paused: bool,
}

fn read(host: &mut dyn Host, id: u64) -> Result<Read, Outcome> {
    let got = match host.rest("GET", &format!("/guilds/{id}"), None) {
        Ok(r) if r.status == 200 => r,
        Ok(r) => return Err(Outcome::Refused(r.status)),
        Err(e) => return Err(Outcome::ReadFailed(e)),
    };
    let features: Vec<Val> = got
        .body
        .as_ref()
        .and_then(|b| b.get("features"))
        .map(|f| f.as_list().to_vec())
        .unwrap_or_default();
    let paused = features.iter().any(|f| f.as_str() == Some(FEATURE));
    let name = got
        .body
        .as_ref()
        .and_then(|b| b.str_at(&["name"]))
        .map(str::to_string);
    Ok(Read {
        name,
        features,
        paused,
    })
}

/// Reads the server, then pauses (`Some(true)`) or resumes (`Some(false)`) its invites, or only
/// reads (`None`).
fn change(host: &mut dyn Host, id: u64, want: Option<bool>) -> Outcome {
    let Read {
        name,
        mut features,
        paused,
    } = match read(host, id) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let Some(want) = want else {
        return Outcome::Status { name, paused };
    };
    if want == paused {
        return Outcome::Already { name, paused };
    }
    if want {
        features.push(Val::Str(FEATURE.into()));
    } else {
        features.retain(|f| f.as_str() != Some(FEATURE));
    }
    let mut body = Val::map();
    body.set("features", Val::List(features));
    match host.rest("PATCH", &format!("/guilds/{id}"), Some(&body)) {
        Ok(r) if (200..300).contains(&r.status) => Outcome::Changed { name, paused: want },
        Ok(r) => Outcome::Refused(r.status),
        Err(e) => Outcome::WriteFailed(e),
    }
}

/// The command's answer (English, as the other plugins' `/phoecord` answers).
fn run(host: &mut dyn Host, id: u64, action: &str) -> String {
    let want = match action {
        "status" => None,
        "pause" => Some(true),
        "resume" => Some(false),
        _ => return format!("Unknown action `{action}`. Use `pause`, `resume` or `status`."),
    };
    let named = |n: &Option<String>| n.clone().unwrap_or_else(|| "the server".into());
    match change(host, id, want) {
        Outcome::Status { name, paused: true } => {
            format!("Invites to {} are paused.", named(&name))
        }
        Outcome::Status { name, .. } => format!("Invites to {} are open.", named(&name)),
        Outcome::Already { name, paused: true } => {
            format!("Invites to {} were already paused.", named(&name))
        }
        Outcome::Already { name, .. } => format!("Invites to {} were already open.", named(&name)),
        Outcome::Changed { name, paused: true } => {
            format!("Invites to {} are now paused indefinitely.", named(&name))
        }
        Outcome::Changed { name, .. } => format!("Invites to {} are open again.", named(&name)),
        Outcome::Refused(status) => describe(status),
        Outcome::ReadFailed(e) => format!("Could not read the server: {e}"),
        Outcome::WriteFailed(e) => format!("Could not change the server: {e}"),
    }
}

/// The window's notification for `outcome`, in the user's language.
fn ui_text(host: &dyn Host, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Changed { paused: true, .. } | Outcome::Already { paused: true, .. } => {
            host.t("pause_invites-paused", &[])
        }
        Outcome::Changed { .. } | Outcome::Already { .. } => host.t("pause_invites-resumed", &[]),
        Outcome::Status { paused: true, .. } => host.t("pause_invites-state-paused", &[]),
        Outcome::Status { .. } => host.t("pause_invites-state-open", &[]),
        Outcome::Refused(403) => host.t("pause_invites-no-permission", &[]),
        Outcome::Refused(status) => {
            host.t("pause_invites-refused", &[("status", &status.to_string())])
        }
        Outcome::ReadFailed(e) | Outcome::WriteFailed(e) => {
            host.t("pause_invites-failed", &[("error", e)])
        }
    }
}

impl Plugin for PauseInvitesForever {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, Guilds::EVENTS),
            EventKind::Ui { name } => matches!(
                *name,
                "server_menu_action" | "modal_action" | "modal_closed"
            ),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } => {
                self.guilds.lock().observe(name, dispatch_data(payload));
            }
            Event::Ui(UiEvent::ServerMenuAction {
                entry: MENU,
                guild_id,
            }) => self.open(host, guild_id),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.press(host, action),
            // Two clicks on the entry while Discord answers open it twice: the second replaces the
            // first, and stays open.
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason,
            }) if reason != CloseReason::Replaced => *self.window() = None,
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    fn args(guild: &str, action: Option<&str>) -> Args {
        let mut options = vec![("guild".to_string(), guild.to_string())];
        if let Some(a) = action {
            options.push(("action".into(), a.into()));
        }
        Args { options }
    }

    const OPEN: &str = r#"{"id":"7","name":"Club","features":["COMMUNITY","NEWS"]}"#;
    const PAUSED: &str = r#"{"id":"7","name":"Club","features":["COMMUNITY","INVITES_DISABLED"]}"#;

    #[test]
    fn pause_adds_the_feature_and_keeps_the_rest() {
        let p = PauseInvitesForever::new();
        let mut h = Rec::default().answer("GET", "/guilds/7", 200, OPEN).answer(
            "PATCH",
            "/guilds/7",
            200,
            "{}",
        );
        let out = p.command().run(&mut h, &args("7", None));
        assert!(out.contains("paused indefinitely"), "{out}");
        let body = h.rest_calls[1].1.clone().unwrap();
        let f: Vec<_> = body
            .get("features")
            .unwrap()
            .as_list()
            .iter()
            .filter_map(Val::as_str)
            .collect();
        assert_eq!(f, ["COMMUNITY", "NEWS", "INVITES_DISABLED"]);
    }

    #[test]
    fn resume_and_status_and_noops() {
        let p = PauseInvitesForever::new();
        let mut h = Rec::default()
            .answer("GET", "/guilds/7", 200, PAUSED)
            .answer("PATCH", "/guilds/7", 200, "{}");
        let out = p.command().run(&mut h, &args("7", Some("status")));
        assert!(out.contains("are paused"));
        assert_eq!(h.rest_calls.len(), 1, "status does not write");
        let out = p.command().run(&mut h, &args("7", Some("pause")));
        assert!(out.contains("already paused"));
        let out = p.command().run(&mut h, &args("7", Some("resume")));
        assert!(out.contains("open again"), "{out}");
        let body = h.rest_calls.last().unwrap().1.clone().unwrap();
        assert_eq!(body.get("features").unwrap().as_list().len(), 1);
    }

    #[test]
    fn names_ids_errors_and_bad_input() {
        let p = PauseInvitesForever::new();
        let mut h = Rec::default().answer("GET", "/guilds/7", 403, "{}");
        let mut g = j(r#"{"id":"7","name":"Club House","channels":[]}"#);
        let mut extra = Vec::new();
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "GUILD_CREATE",
                payload: &mut g,
                extra: &mut extra,
            },
        );
        let cmd = p.command();
        assert!(
            cmd.run(&mut h, &args("club", None))
                .contains("Manage Server")
        );
        assert!(
            cmd.run(&mut h, &args("nothing", None))
                .contains("No server")
        );
        assert!(cmd.run(&mut h, &args("", None)).contains("Give a server"));
        assert!(
            cmd.run(&mut h, &args("7", Some("zap")))
                .contains("Unknown action")
        );
        assert_eq!(h.rest_calls.len(), 1, "only the first GET went out");
    }

    #[test]
    fn guild_names_come_from_a_real_gateway_frame() {
        use phoecord_plugin_runtime::Chain;
        let p = PauseInvitesForever::new();
        let cmd = p.command();
        let chain = Chain::new(vec![Box::new(p)]);
        let mut h = Rec::default().answer("GET", "/guilds/7", 403, "{}");
        let mut frame = j(
            r#"{"op":0,"t":"GUILD_CREATE","s":1,"d":{"id":"7","name":"Club House","channels":[]}}"#,
        );
        chain.dispatch(&mut h, "GUILD_CREATE", &mut frame, &mut Vec::new());
        assert!(
            cmd.run(&mut h, &args("club", None))
                .contains("Manage Server")
        );
    }

    fn ui(p: &PauseInvitesForever, h: &mut Rec, event: UiEvent<'_>) {
        p.on_event(h, Event::Ui(event));
    }

    fn open(p: &PauseInvitesForever, h: &mut Rec) {
        ui(
            p,
            h,
            UiEvent::ServerMenuAction {
                entry: MENU,
                guild_id: 7,
            },
        );
    }

    fn press(p: &PauseInvitesForever, h: &mut Rec, action: &str) {
        ui(
            p,
            h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action,
            },
        );
    }

    fn drawing(paused: bool) -> Rec {
        let mut h = Rec::default()
            .answer("GET", "/guilds/7", 200, if paused { PAUSED } else { OPEN })
            .answer("PATCH", "/guilds/7", 200, "{}");
        h.draws_modals = true;
        h
    }

    #[test]
    fn the_entry_is_in_the_server_menu() {
        let p = PauseInvitesForever::new();
        let menu: Vec<(&str, MenuKind)> = p
            .manifest()
            .menu
            .iter()
            .map(|e| (e.id.as_str(), e.menu))
            .collect();
        assert_eq!(menu, [(MENU, MenuKind::Server)]);
        assert!(p.wants(&EventKind::Ui {
            name: "server_menu_action"
        }));
    }

    #[test]
    fn open_invites_offer_pause_indefinitely_and_the_click_pauses() {
        let p = PauseInvitesForever::new();
        let mut h = drawing(false);
        open(&p, &mut h);
        let m = &h.modals[0];
        assert_eq!(m.title, "Club");
        assert_eq!(
            m.body[0],
            ModalItem::Text("Invites to this server are open.".into())
        );
        let buttons: Vec<(&str, ButtonTone)> =
            m.buttons.iter().map(|b| (b.id.as_str(), b.tone)).collect();
        assert_eq!(
            buttons,
            [(PAUSE, ButtonTone::Danger), (CLOSE, ButtonTone::Plain)]
        );
        assert_eq!(h.rest_calls.len(), 1, "opening only reads");
        press(&p, &mut h, PAUSE);
        let (call, body) = h.rest_calls.last().unwrap();
        assert_eq!(call, "PATCH /guilds/7");
        let f: Vec<_> = body
            .as_ref()
            .unwrap()
            .get("features")
            .unwrap()
            .as_list()
            .iter()
            .filter_map(Val::as_str)
            .collect();
        assert_eq!(f, ["COMMUNITY", "NEWS", "INVITES_DISABLED"]);
        assert_eq!(
            h.notes,
            [(
                "Pause Invites".into(),
                "Invites are now paused indefinitely.".into()
            )]
        );
        // The window is used up: a second press sends nothing.
        let calls = h.rest_calls.len();
        press(&p, &mut h, PAUSE);
        assert_eq!(h.rest_calls.len(), calls);
    }

    #[test]
    fn paused_invites_offer_resume() {
        let p = PauseInvitesForever::new();
        let mut h = drawing(true);
        open(&p, &mut h);
        let m = &h.modals[0];
        assert_eq!(
            m.body[0],
            ModalItem::Text("Invites to this server are paused.".into())
        );
        assert_eq!(m.buttons[0].id, RESUME);
        press(&p, &mut h, RESUME);
        let body = h.rest_calls.last().unwrap().1.clone().unwrap();
        assert_eq!(body.get("features").unwrap().as_list().len(), 1);
        assert_eq!(h.notes[0].1, "Invites are open again.");
    }

    #[test]
    fn a_window_opened_twice_still_answers() {
        let p = PauseInvitesForever::new();
        let mut h = drawing(false);
        open(&p, &mut h);
        open(&p, &mut h);
        let replaced = UiEvent::ModalClosed {
            modal: WINDOW,
            reason: CloseReason::Replaced,
        };
        ui(&p, &mut h, replaced);
        press(&p, &mut h, PAUSE);
        assert_eq!(h.rest_calls.last().unwrap().0, "PATCH /guilds/7");
    }

    #[test]
    fn closing_the_window_sends_nothing() {
        let p = PauseInvitesForever::new();
        let mut h = drawing(false);
        open(&p, &mut h);
        ui(
            &p,
            &mut h,
            UiEvent::ModalClosed {
                modal: WINDOW,
                reason: phoecord_core::CloseReason::Escape,
            },
        );
        press(&p, &mut h, PAUSE);
        assert_eq!(h.rest_calls.len(), 1);
        assert!(h.notes.is_empty());
    }

    #[test]
    fn refusals_and_no_window_are_notifications() {
        let p = PauseInvitesForever::new();
        let mut h = Rec {
            draws_modals: true,
            ..Rec::default()
        }
        .answer("GET", "/guilds/7", 403, "{}");
        open(&p, &mut h);
        assert!(h.modals.is_empty());
        assert_eq!(
            h.notes[0].1,
            "Discord refused: you need the Manage Server permission."
        );
        // The PATCH refused.
        let mut h = drawing(false).answer("PATCH", "/guilds/7", 403, "{}");
        open(&p, &mut h);
        press(&p, &mut h, PAUSE);
        assert_eq!(
            h.notes[0].1,
            "Discord refused: you need the Manage Server permission."
        );
        // No window: the state instead.
        let mut h = drawing(true);
        h.draws_modals = false;
        open(&p, &mut h);
        assert_eq!(
            h.notes,
            [("Club".into(), "Invites to this server are paused.".into())]
        );
    }

    #[test]
    fn the_window_speaks_russian() {
        let p = PauseInvitesForever::new();
        let mut h = drawing(false);
        h.lang = "ru";
        open(&p, &mut h);
        assert_eq!(h.modals[0].buttons[0].label, "Приостановить бессрочно");
    }
}
