//! BetterSessions: exact timestamps and names for sessions, and new-session alerts (Vencord:
//! BetterSessions).
//!
//! Ported from Vencord `src/plugins/betterSessions/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author amia). Vencord reads `GET /auth/sessions`, remembers
//! the session ids it has seen and shows a notification for one it has not. This is the same data
//! part: the call goes through `Host::rest`, the known session ids live in the plugin's kv store
//! (`known_sessions.<account id>`: each account of the switcher has its own sessions), and an
//! unknown session raises `Host::notify`.
//!
//! Switching it on: `[plugins.better_sessions] enabled = true`, or
//! `/phoecord toggle better_sessions`.
//!
//! When it checks. The Plugin API has no timer, so there is no real background loop:
//! - on `READY` (Vencord also checks once when the plugin starts), always;
//! - on `/phoecord sessions`, which also lists every session with its exact last-used time and
//!   marks the ones not seen before with `NEW` (those are not notified again);
//! - when the Vencord settings `backgroundCheck = true` and `checkInterval` (minutes, default 20)
//!   are set: on the next `MESSAGE_CREATE` after the interval has passed. That is an approximation:
//!   a quiet account is checked later than the interval.
//!
//! The first check of an account only records the sessions, also after an update from a PhoeCord
//! that kept one list for all accounts (Vencord alerts about every
//! session then; a burst of alerts on first start is not useful here).
//!
//! The sessions window (P.23). The devices page of the client's settings is not located yet, so
//! the list Vencord draws there is a window of its own, opened by a "Sessions" page of PhoeCord's
//! settings section (`MenuKind::SettingsPage`, entry [`BUTTON`]). It lists every session with a
//! platform mark (a desktop, phone or browser glyph), the custom name or `os · platform`, the
//! location and the exact last-used time; a session first seen since the window was last closed
//! carries the `NEW` badge (Vencord clears its badge when the settings page closes, the same
//! here: the ids wait in the kv store under `unseen_sessions`). Previous and Next pick a session,
//! and Save name stores what the field holds as its name (`session_names` in the kv store; an
//! empty field removes the name). `/phoecord sessions` shows the names too.
//!
//! Left out: the badge, icons and rename button inside the client's own devices page (needs the
//! page's render located), and real platform icons (the window draws text, so a glyph stands in).

use crate::commands::{FnCmd, Subcommand};
use crate::late::SOON_MS;
use phoecord_core::plugin::TIMER_EVENT;
use phoecord_core::{
    ButtonTone, CloseReason, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal,
    ModalButton, ModalItem, Plugin, UiEvent, Val, Verdict,
};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const PLUGIN_ID: &str = "better_sessions";
const KV_KNOWN: &str = "known_sessions";
/// Ids first seen since the sessions window was last closed: they carry the `NEW` badge there.
const KV_UNSEEN: &str = "unseen_sessions";
/// Custom session names, `{id_hash: name}`.
const KV_NAMES: &str = "session_names";
/// The entry of the Sessions page in the settings sidebar.
const BUTTON: &str = "sessions";
/// The sessions window.
const WINDOW: &str = "sessions";
const FIELD_NAME: &str = "name";
const PREVIOUS: &str = "previous";
const NEXT: &str = "next";
const SAVE: &str = "save";
const CLOSE: &str = "close";
/// Sessions listed at once; the page follows the picked session.
const PAGE: usize = 10;
/// Vencord's default `checkInterval`, minutes.
const DEFAULT_INTERVAL_MIN: u64 = 20;
const CHECK_TAG: &str = "check";

pub struct BetterSessions {
    manifest: Manifest,
    /// Each account's last check, in Unix milliseconds.
    last_check: LastCheck,
    /// The sessions window while it is open.
    window: Mutex<Option<Window>>,
}

/// What the sessions window shows.
struct Window {
    sessions: Vec<Session>,
    /// The picked session, an index into `sessions`.
    at: usize,
    /// What the name field held at the last click (a field left empty sends nothing).
    typed: Option<String>,
}

impl BetterSessions {
    pub fn new() -> BetterSessions {
        BetterSessions {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "BetterSessions",
                    env!("CARGO_PKG_VERSION"),
                    "Exact timestamps for sessions and alerts about new ones",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("BetterSessions".into());
                m.menu = vec![
                    MenuEntry::new(BUTTON, "settings-page-sessions")
                        .in_menu(MenuKind::SettingsPage),
                ];
                m
            },
            last_check: LastCheck::default(),
            window: Mutex::new(None),
        }
    }

    /// The `/phoecord sessions` command. Register it with `Commands::with`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        let last = self.last_check.clone();
        FnCmd::new(
            PLUGIN_ID,
            "sessions",
            "List your logged-in sessions with exact times and flag new ones",
            move |host, _| {
                last.note(&*host);
                match check(host) {
                    Ok(report) => render(host, &report),
                    Err(e) => host.t("sessions-error", &[("error", &e)]),
                }
            },
        )
        .boxed()
    }
}

impl Default for BetterSessions {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Session {
    id: String,
    os: String,
    platform: String,
    location: String,
    /// `approx_last_used_time` as Discord sent it.
    last_used: String,
}

struct Report {
    sessions: Vec<Session>,
    /// Ids of the sessions not seen before. Empty on the very first check.
    new: HashSet<String>,
    first_run: bool,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// When each account (0: not known) was checked last.
#[derive(Clone, Default)]
struct LastCheck(Arc<Mutex<HashMap<u64, u64>>>);

impl LastCheck {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, u64>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn note(&self, host: &dyn Host) {
        self.lock().insert(host.self_id().unwrap_or(0), now_ms());
    }

    /// 0 for never.
    fn of(&self, host: &dyn Host) -> u64 {
        let account = host.self_id().unwrap_or(0);
        self.lock().get(&account).copied().unwrap_or(0)
    }
}

/// Is a background check due? `last` 0 means never checked.
fn due(last_ms: u64, now_ms: u64, interval_min: u64) -> bool {
    now_ms.saturating_sub(last_ms) >= interval_min.max(1) * 60_000
}

fn number(v: Option<Val>) -> Option<u64> {
    match v? {
        Val::Int(n) => u64::try_from(n).ok(),
        Val::Big(n) => u64::try_from(n).ok(),
        Val::Float(f) if f >= 0.0 => Some(f as u64),
        _ => None,
    }
}

fn parse_sessions(body: &Val) -> Vec<Session> {
    let text = |s: &Val, k: &str| {
        s.str_at(&["client_info", k])
            .unwrap_or("unknown")
            .to_string()
    };
    body.get("user_sessions")
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|s| {
            Some(Session {
                id: s.str_at(&["id_hash"])?.to_string(),
                os: text(s, "os"),
                platform: text(s, "platform"),
                location: text(s, "location"),
                last_used: s
                    .str_at(&["approx_last_used_time"])
                    .unwrap_or("")
                    .to_string(),
            })
        })
        .collect()
}

/// The store's key of `base` for the account signed in; `base` itself while none is known, which
/// is also where a PhoeCord before 1.4.4 kept every account's.
fn own_key(host: &dyn Host, base: &str) -> String {
    match host.self_id() {
        Some(account) => format!("{base}.{account}"),
        None => base.to_string(),
    }
}

fn load_set(host: &dyn Host, key: &str) -> Option<HashSet<String>> {
    match host.kv_get(key)? {
        Val::List(l) => Some(
            l.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
        ),
        _ => None,
    }
}

fn save_set(host: &mut dyn Host, key: &str, set: &HashSet<String>) {
    let mut ids: Vec<&String> = set.iter().collect();
    ids.sort();
    host.kv_set(
        key,
        Val::List(ids.into_iter().map(|s| Val::Str(s.clone())).collect()),
    );
}

fn load_names(host: &dyn Host) -> HashMap<String, String> {
    match host.kv_get(KV_NAMES) {
        Some(Val::Map(pairs)) => pairs
            .iter()
            .filter_map(|(k, v)| Some((k.as_str()?.to_string(), v.as_str()?.to_string())))
            .collect(),
        _ => HashMap::new(),
    }
}

fn save_names(host: &mut dyn Host, names: &HashMap<String, String>) {
    let mut pairs: Vec<(&String, &String)> = names.iter().collect();
    pairs.sort();
    host.kv_set(
        KV_NAMES,
        Val::Map(
            pairs
                .into_iter()
                .map(|(k, v)| (Val::Str(k.clone()), Val::Str(v.clone())))
                .collect(),
        ),
    );
}

/// Fetch the sessions, compare them with the remembered ones and remember the current set.
fn check(host: &mut dyn Host) -> Result<Report, String> {
    let r = host.rest("GET", "/auth/sessions", None)?;
    if r.status != 200 {
        return Err(format!("Discord answered {}", r.status));
    }
    let body = r.body.ok_or("empty answer")?;
    let sessions = parse_sessions(&body);
    let (known_key, unseen_key) = (own_key(host, KV_KNOWN), own_key(host, KV_UNSEEN));
    let known = load_set(host, &known_key);
    let first_run = known.is_none();
    let new = match &known {
        Some(k) => sessions
            .iter()
            .filter(|s| !k.contains(&s.id))
            .map(|s| s.id.clone())
            .collect(),
        None => HashSet::new(),
    };
    if first_run && load_set(host, &unseen_key).is_none() {
        // The badges of before that are this account's.
        let mut unseen = load_set(host, KV_UNSEEN).unwrap_or_default();
        unseen.retain(|id| sessions.iter().any(|s| s.id == *id));
        if !unseen.is_empty() {
            save_set(host, &unseen_key, &unseen);
        }
    }
    if !new.is_empty() {
        let mut unseen = load_set(host, &unseen_key).unwrap_or_default();
        unseen.extend(new.iter().cloned());
        save_set(host, &unseen_key, &unseen);
    }
    // Like Vencord: an empty list never wipes the memory.
    if !sessions.is_empty() {
        host.kv_set(
            &known_key,
            Val::List(sessions.iter().map(|s| Val::Str(s.id.clone())).collect()),
        );
    }
    Ok(Report {
        sessions,
        new,
        first_run,
    })
}

/// `2026-11-24T10:00:00.123456+00:00` -> `2026-11-24 10:00:00 UTC`; anything else is kept.
fn exact_time(raw: &str) -> String {
    let Some(head) = raw.get(..19).filter(|h| h.as_bytes()[10] == b'T') else {
        return if raw.is_empty() {
            "unknown".into()
        } else {
            raw.into()
        };
    };
    let mut tail = &raw[19..];
    if let Some(t) = tail.strip_prefix('.') {
        tail = t.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let zone = match tail {
        "" | "Z" | "+00:00" | "-00:00" => "UTC",
        z => z,
    };
    format!("{} {zone}", head.replace('T', " "))
}

fn describe(s: &Session) -> String {
    format!("{} \u{b7} {} \u{b7} {}", s.os, s.platform, s.location)
}

/// The session with its custom name in front, when it has one.
fn describe_named(s: &Session, names: &HashMap<String, String>) -> String {
    match names.get(&s.id) {
        Some(name) => format!("{name} ({})", describe(s)),
        None => describe(s),
    }
}

/// A glyph for the platform, standing in for Vencord's icons: phone, browser or desktop.
fn mark(s: &Session) -> &'static str {
    let os = s.os.to_ascii_lowercase();
    let platform = s.platform.to_ascii_lowercase();
    if ["android", "ios"].iter().any(|p| os.contains(p)) {
        "\u{1f4f1}"
    } else if [
        "chrome", "firefox", "safari", "edge", "opera", "brave", "web", "browser",
    ]
    .iter()
    .any(|p| platform.contains(p))
    {
        "\u{1f310}"
    } else if s.os == "unknown" && s.platform == "unknown" {
        "\u{2754}"
    } else {
        "\u{1f5a5}"
    }
}

/// The name the window shows: the custom one, or `os · platform`.
fn title_of(s: &Session, names: &HashMap<String, String>) -> String {
    names
        .get(&s.id)
        .cloned()
        .unwrap_or_else(|| format!("{} \u{b7} {}", s.os, s.platform))
}

fn draw(host: &dyn Host, w: &Window) -> Modal {
    let names = load_names(host);
    let unseen = load_set(host, &own_key(host, KV_UNSEEN)).unwrap_or_default();
    let count = w.sessions.len().to_string();
    let mut modal = Modal::new(
        WINDOW,
        host.t("sessions-window-title", &[("count", &count)]),
    );
    let start = w.at / PAGE * PAGE;
    let end = (start + PAGE).min(w.sessions.len());
    for (i, s) in w.sessions.iter().enumerate().take(end).skip(start) {
        let pick = if i == w.at { "\u{25b8} " } else { "" };
        let line = format!("{pick}{} {}", mark(s), title_of(s, &names));
        modal = modal.with(if unseen.contains(&s.id) {
            ModalItem::Alert(format!("{line}  {}", host.t("sessions-new-tag", &[])))
        } else {
            ModalItem::Text(line)
        });
        let detail = host.t(
            "sessions-window-detail",
            &[
                ("os", &s.os),
                ("platform", &s.platform),
                ("location", &s.location),
                ("time", &exact_time(&s.last_used)),
            ],
        );
        modal = modal.with(ModalItem::Muted(detail));
    }
    if w.sessions.len() > PAGE {
        let (from, to) = ((start + 1).to_string(), end.to_string());
        modal = modal.with(ModalItem::Muted(host.t(
            "sessions-window-page",
            &[("from", &from), ("to", &to), ("count", &count)],
        )));
    }
    let picked = &w.sessions[w.at];
    modal
        .with(ModalItem::Muted(host.t(
            "sessions-window-picked",
            &[("name", &title_of(picked, &names))],
        )))
        .field(FIELD_NAME, host.t("sessions-window-name-field", &[]))
        .button(ModalButton::new(PREVIOUS, host.t("sessions-window-previous", &[])).keep_open())
        .button(ModalButton::new(NEXT, host.t("sessions-window-next", &[])).keep_open())
        .button(
            ModalButton::new(SAVE, host.t("sessions-window-save", &[]))
                .tone(ButtonTone::Primary)
                .keep_open(),
        )
        .button(ModalButton::new(
            CLOSE,
            host.t("sessions-window-close", &[]),
        ))
}

fn render(host: &dyn Host, r: &Report) -> String {
    if r.sessions.is_empty() {
        return host.t("sessions-none", &[]);
    }
    let names = load_names(host);
    let count = r.sessions.len().to_string();
    let mut out = format!("**{}**", host.t("sessions-header", &[("count", &count)]));
    if r.first_run {
        out.push_str(&format!(" ({})", host.t("sessions-first-run", &[])));
    }
    for s in &r.sessions {
        let tag = if r.new.contains(&s.id) {
            format!(" **{}**", host.t("sessions-new-tag", &[]))
        } else {
            String::new()
        };
        let line = host.t(
            "sessions-line",
            &[
                ("session", &describe_named(s, &names)),
                ("time", &exact_time(&s.last_used)),
            ],
        );
        out.push_str(&format!("\n- {line}{tag}"));
    }
    out
}

fn notify_new(host: &mut dyn Host, r: &Report) {
    for s in r.sessions.iter().filter(|s| r.new.contains(&s.id)) {
        let body = format!("{}\n{}", host.t("new-session", &[]), describe(s));
        host.notify("BetterSessions", &body);
    }
}

impl BetterSessions {
    fn window(&self) -> std::sync::MutexGuard<'_, Option<Window>> {
        self.window.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The Sessions button: check now and open the window (the list as a notification where the
    /// host draws no windows).
    fn open(&self, host: &mut dyn Host) {
        self.last_check.note(&*host);
        let report = match check(host) {
            Ok(r) => r,
            Err(e) => {
                let body = host.t("sessions-error", &[("error", &e)]);
                self.say(host, body);
                return;
            }
        };
        if report.sessions.is_empty() {
            let body = host.t("sessions-none", &[]);
            self.say(host, body);
            return;
        }
        let w = Window {
            sessions: report.sessions.clone(),
            at: 0,
            typed: None,
        };
        if host.open_modal(draw(host, &w)).is_ok() {
            *self.window() = Some(w);
        } else {
            let body = render(host, &report);
            host.notify("BetterSessions", &body);
        }
    }

    /// Why there is no list: on the page itself, or as a notification where the host draws no
    /// windows.
    fn say(&self, host: &mut dyn Host, body: String) {
        *self.window() = None;
        let page = Modal::new(WINDOW, host.t("settings-page-sessions", &[]))
            .with(ModalItem::Alert(body.clone()));
        if host.open_modal(page).is_err() {
            host.notify("BetterSessions", &body);
        }
    }

    fn press(&self, host: &mut dyn Host, action: &str) {
        let mut guard = self.window();
        let Some(w) = guard.as_mut() else {
            return;
        };
        let typed = w.typed.take();
        let len = w.sessions.len();
        match action {
            PREVIOUS => w.at = (w.at + len - 1) % len,
            NEXT => w.at = (w.at + 1) % len,
            SAVE => {
                let mut names = load_names(host);
                let id = w.sessions[w.at].id.clone();
                match typed {
                    Some(name) => names.insert(id, name),
                    None => names.remove(&id),
                };
                save_names(host, &names);
            }
            _ => return,
        }
        let _ = host.open_modal(draw(host, w));
    }

    /// The window is gone: its sessions are seen, so their badges go.
    fn closed(&self, host: &mut dyn Host) {
        let Some(w) = self.window().take() else {
            return;
        };
        let key = own_key(host, KV_UNSEEN);
        if let Some(mut unseen) = load_set(host, &key) {
            let before = unseen.len();
            for s in &w.sessions {
                unseen.remove(&s.id);
            }
            if unseen.len() != before {
                save_set(host, &key, &unseen);
            }
        }
    }
}

impl Plugin for BetterSessions {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                matches!(*name, "READY" | "MESSAGE_CREATE" | TIMER_EVENT)
            }
            EventKind::Ui { name } => matches!(
                *name,
                "settings_page_action" | "modal_field" | "modal_action" | "modal_closed"
            ),
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(ui) = event {
            match ui {
                UiEvent::SettingsPageAction { entry: BUTTON } => self.open(host),
                UiEvent::ModalField {
                    modal: WINDOW,
                    field: FIELD_NAME,
                    value,
                } => {
                    if let Some(w) = self.window().as_mut() {
                        let v = value.trim();
                        w.typed = (!v.is_empty()).then(|| v.to_string());
                    }
                }
                UiEvent::ModalAction {
                    modal: WINDOW,
                    action,
                } => self.press(host, action),
                UiEvent::ModalClosed {
                    modal: WINDOW,
                    reason,
                } if reason != CloseReason::Replaced => self.closed(host),
                _ => {}
            }
            return Verdict::Pass;
        }
        let Event::Dispatch { name, payload, .. } = event else {
            return Verdict::Pass;
        };
        if name == TIMER_EVENT {
            let tag = payload
                .str_at(&["d", "tag"])
                .or_else(|| payload.str_at(&["tag"]));
            if tag == Some(CHECK_TAG) {
                watch(host);
            }
            return Verdict::Pass;
        }
        let run = match name {
            "READY" => true,
            "MESSAGE_CREATE" => {
                host.setting("backgroundCheck").and_then(|v| v.as_bool()) == Some(true)
                    && due(
                        self.last_check.of(&*host),
                        now_ms(),
                        number(host.setting("checkInterval")).unwrap_or(DEFAULT_INTERVAL_MIN),
                    )
            }
            _ => false,
        };
        if run {
            self.last_check.note(&*host);
            // On a timer: the messages behind this event do not wait for Discord's answer.
            if host.schedule_as_event(SOON_MS, CHECK_TAG).is_err() {
                watch(host);
            }
        }
        Verdict::Pass
    }
}

/// The check nobody asked for: tells of sessions that are new.
fn watch(host: &mut dyn Host) {
    match check(host) {
        Ok(report) => notify_new(host, &report),
        Err(e) => host.log(&format!("session check failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::{Rec, j};

    const TWO: &str = r#"{"user_sessions":[
        {"id_hash":"a","approx_last_used_time":"2026-11-24T10:00:00.123456+00:00",
         "client_info":{"os":"Windows","platform":"Discord Client","location":"Almaty, Kazakhstan"}},
        {"id_hash":"b","approx_last_used_time":"2026-11-20T08:30:00+00:00",
         "client_info":{"os":"Android","platform":"Discord Android","location":"Astana"}}]}"#;

    fn event(p: &BetterSessions, h: &mut Rec, name: &str) -> Verdict {
        let mut payload = j(r#"{"d":{"tag":"check"}}"#);
        let mut extra = Vec::new();
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut extra,
            },
        )
    }

    /// The event, then the timer it set.
    fn dispatch(p: &BetterSessions, h: &mut Rec, name: &str) -> Verdict {
        let verdict = event(p, h, name);
        if h.scheduled.pop().is_some() {
            event(p, h, TIMER_EVENT);
        }
        verdict
    }

    #[test]
    fn the_gateway_does_not_wait_for_the_check_and_each_account_has_its_own() {
        let p = BetterSessions::new();
        let mut h = Rec::default()
            .answer("GET", "/auth/sessions", 200, TWO)
            .with("backgroundCheck", Val::Bool(true));
        h.self_id = Some(1);
        event(&p, &mut h, "READY");
        assert!(h.rest_calls.is_empty());
        assert_eq!(h.scheduled, vec![(SOON_MS, CHECK_TAG.to_string())]);
        event(&p, &mut h, TIMER_EVENT);
        assert_eq!(h.rest_calls.len(), 1);
        // Account 1 was just checked, account 2 never.
        event(&p, &mut h, "MESSAGE_CREATE");
        assert_eq!(h.scheduled.len(), 1);
        h.self_id = Some(2);
        event(&p, &mut h, "MESSAGE_CREATE");
        assert_eq!(h.scheduled.len(), 2);
    }

    #[test]
    fn first_ready_records_then_new_session_notifies() {
        let p = BetterSessions::new();
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, TWO);
        assert_eq!(dispatch(&p, &mut h, "READY"), Verdict::Pass);
        assert!(h.notes.is_empty(), "first run only records");
        assert!(h.kv.contains_key(KV_KNOWN));

        h.rest_answers.clear();
        let three = TWO.replace(
            r#"{"id_hash":"b""#,
            r#"{"id_hash":"c","approx_last_used_time":"x","client_info":{"os":"Linux","platform":"Firefox","location":"Oral"}},{"id_hash":"b""#,
        );
        let mut h2 = Rec::default().answer("GET", "/auth/sessions", 200, &three);
        h2.kv = h.kv.clone();
        dispatch(&p, &mut h2, "READY");
        assert_eq!(h2.notes.len(), 1);
        assert!(h2.notes[0].1.contains("Linux \u{b7} Firefox \u{b7} Oral"));
        // Seen now: no second alert.
        let mut h3 = Rec::default().answer("GET", "/auth/sessions", 200, &three);
        h3.kv = h2.kv.clone();
        dispatch(&p, &mut h3, "READY");
        assert!(h3.notes.is_empty());
    }

    #[test]
    fn each_account_has_its_own_sessions_and_the_update_raises_no_alert() {
        let p = BetterSessions::new();
        let other = TWO.replace(r#""a""#, r#""x""#).replace(r#""b""#, r#""y""#);
        let ready = |kv: &HashMap<String, Val>, account: u64, body: &str| {
            let mut h = Rec::default().answer("GET", "/auth/sessions", 200, body);
            h.self_id = Some(account);
            h.kv = kv.clone();
            dispatch(&p, &mut h, "READY");
            h
        };
        // What the version before kept: the other account's sessions, "a" still with its badge.
        let set = |ids: &[&str]| Val::List(ids.iter().map(|s| Val::Str((*s).into())).collect());
        let mut kv = HashMap::new();
        kv.insert(KV_KNOWN.to_string(), set(&["x", "y"]));
        kv.insert(KV_UNSEEN.to_string(), set(&["a", "x"]));
        let h = ready(&kv, 1, TWO);
        assert!(h.notes.is_empty(), "the first check after the update");
        assert_eq!(h.kv["unseen_sessions.1"], set(&["a"]));
        // Back and forth: nothing is new to either.
        let h = ready(&h.kv, 2, &other);
        let h = ready(&h.kv, 1, TWO);
        let h = ready(&h.kv, 2, &other);
        assert!(h.notes.is_empty());
        // A session that is new is still told.
        let h = ready(&h.kv, 1, &TWO.replace(r#""b""#, r#""c""#));
        assert_eq!(h.notes.len(), 1);
    }

    #[test]
    fn command_lists_exact_times_and_marks_new() {
        let p = BetterSessions::new();
        let cmd = p.command();
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, TWO);
        h.kv.insert(KV_KNOWN.into(), Val::List(vec![Val::Str("b".into())]));
        let out = cmd.run(&mut h, &Args { options: vec![] });
        assert!(out.contains("Windows \u{b7} Discord Client \u{b7} Almaty, Kazakhstan, last used 2026-11-24 10:00:00 UTC **NEW**"), "{out}");
        assert!(out.contains("2026-11-20 08:30:00 UTC"));
        assert!(!out.contains("Astana, last used 2026-11-20 08:30:00 UTC **NEW**"));
    }

    #[test]
    fn disabled_plugin_command_says_off() {
        let p = BetterSessions::new();
        let cmd = p.command();
        let mut h = Rec::default();
        h.plugins.insert(PLUGIN_ID.into(), false);
        let out = cmd.run(&mut h, &Args { options: vec![] });
        assert!(out.contains("is off"));
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn bad_answers_do_not_panic() {
        let p = BetterSessions::new();
        for (status, body) in [
            (200, "{}"),
            (200, r#"{"user_sessions":[{"x":1},5,null]}"#),
            (500, "{}"),
        ] {
            let mut h = Rec::default().answer("GET", "/auth/sessions", status, body);
            assert_eq!(dispatch(&p, &mut h, "READY"), Verdict::Pass);
            assert!(h.notes.is_empty());
        }
        // No rest answer at all (404).
        let mut h = Rec::default();
        assert_eq!(dispatch(&p, &mut h, "READY"), Verdict::Pass);
        assert!(!h.logs.is_empty());
    }

    #[test]
    fn background_check_follows_settings_and_interval() {
        let p = BetterSessions::new();
        // Setting off: MESSAGE_CREATE never checks.
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, TWO);
        dispatch(&p, &mut h, "MESSAGE_CREATE");
        assert!(h.rest_calls.is_empty());
        // On and never checked: due.
        let mut h = Rec::default()
            .with("backgroundCheck", Val::Bool(true))
            .answer("GET", "/auth/sessions", 200, TWO);
        dispatch(&p, &mut h, "MESSAGE_CREATE");
        assert_eq!(h.rest_calls.len(), 1);
        // Just checked: not due again for 20 minutes.
        dispatch(&p, &mut h, "MESSAGE_CREATE");
        assert_eq!(h.rest_calls.len(), 1);
        assert!(due(0, 20 * 60_000, 20));
        assert!(!due(1, 20 * 60_000, 20));
        assert!(due(0, 60_000, 0), "interval has a floor of one minute");
    }

    #[test]
    fn exact_time_formats() {
        assert_eq!(
            exact_time("2026-11-24T10:00:00Z"),
            "2026-11-24 10:00:00 UTC"
        );
        assert_eq!(
            exact_time("2026-11-24T10:00:00.5+05:00"),
            "2026-11-24 10:00:00 +05:00"
        );
        assert_eq!(exact_time(""), "unknown");
        assert_eq!(exact_time("garbage"), "garbage");
    }

    fn ui(p: &BetterSessions, h: &mut Rec, event: UiEvent<'_>) {
        assert_eq!(p.on_event(h, Event::Ui(event)), Verdict::Pass);
    }

    fn texts(m: &phoecord_core::Modal) -> Vec<String> {
        m.body
            .iter()
            .filter_map(|i| match i {
                ModalItem::Text(t) | ModalItem::Muted(t) | ModalItem::Alert(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn opened(kv: Option<HashMap<String, Val>>) -> (BetterSessions, Rec) {
        let p = BetterSessions::new();
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, TWO);
        h.draws_modals = true;
        if let Some(kv) = kv {
            h.kv = kv;
        }
        ui(&p, &mut h, UiEvent::SettingsPageAction { entry: BUTTON });
        (p, h)
    }

    #[test]
    fn button_is_declared_under_home() {
        let p = BetterSessions::new();
        assert!(
            p.manifest()
                .menu
                .iter()
                .any(|e| e.id == BUTTON && e.menu == MenuKind::SettingsPage)
        );
        assert!(p.wants(&EventKind::Ui {
            name: "settings_page_action"
        }));
    }

    #[test]
    fn window_lists_sessions_with_marks_and_times() {
        let (_, h) = opened(None);
        assert_eq!(h.modals.len(), 1);
        let m = &h.modals[0];
        assert_eq!(m.title, "Your sessions (2)");
        let t = texts(m);
        assert_eq!(t[0], "\u{25b8} \u{1f5a5} Windows \u{b7} Discord Client");
        assert!(t[1].contains("Almaty, Kazakhstan \u{b7} last used 2026-11-24 10:00:00 UTC"));
        assert_eq!(t[2], "\u{1f4f1} Android \u{b7} Discord Android");
        assert!(
            m.body
                .iter()
                .any(|i| matches!(i, ModalItem::Field { id, .. } if id == FIELD_NAME))
        );
        assert_eq!(m.buttons.len(), 4);
        // First run: everything recorded as known, nothing new.
        assert!(!m.body.iter().any(|i| matches!(i, ModalItem::Alert(_))));
    }

    #[test]
    fn new_badge_stays_until_the_window_closes() {
        let mut kv = HashMap::new();
        kv.insert(KV_KNOWN.into(), Val::List(vec![Val::Str("b".into())]));
        // A background check sees "a" first: it is not new to the window's own check any more.
        let p = BetterSessions::new();
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, TWO);
        h.kv = kv;
        dispatch(&p, &mut h, "READY");
        assert_eq!(h.notes.len(), 1);
        let (p, mut h) = opened(Some(h.kv.clone()));
        let m = &h.modals[0];
        assert!(matches!(&m.body[0], ModalItem::Alert(t) if t.ends_with("NEW")));
        // Replaced (a redraw) keeps the badge; a real close clears it.
        ui(
            &p,
            &mut h,
            UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Replaced,
            },
        );
        assert!(load_set(&h, KV_UNSEEN).unwrap().contains("a"));
        ui(
            &p,
            &mut h,
            UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Escape,
            },
        );
        assert!(load_set(&h, KV_UNSEEN).unwrap().is_empty());
        h.modals.clear();
        ui(&p, &mut h, UiEvent::SettingsPageAction { entry: BUTTON });
        assert!(
            !h.modals[0]
                .body
                .iter()
                .any(|i| matches!(i, ModalItem::Alert(_)))
        );
    }

    #[test]
    fn rename_picks_saves_and_clears() {
        let (p, mut h) = opened(None);
        ui(
            &p,
            &mut h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: NEXT,
            },
        );
        assert!(texts(h.modals.last().unwrap())[2].starts_with("\u{25b8} "));
        ui(
            &p,
            &mut h,
            UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD_NAME,
                value: "  My phone ",
            },
        );
        ui(
            &p,
            &mut h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: SAVE,
            },
        );
        assert_eq!(
            load_names(&h).get("b").map(String::as_str),
            Some("My phone")
        );
        assert_eq!(
            texts(h.modals.last().unwrap())[2],
            "\u{25b8} \u{1f4f1} My phone"
        );
        // The command shows the name too.
        let out = p.command().run(&mut h, &Args { options: vec![] });
        assert!(
            out.contains("My phone (Android \u{b7} Discord Android \u{b7} Astana)"),
            "{out}"
        );
        // Save with the field empty removes it; a typed value is not kept for the next click.
        ui(
            &p,
            &mut h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: SAVE,
            },
        );
        assert!(load_names(&h).is_empty());
        // Previous wraps round.
        ui(
            &p,
            &mut h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: PREVIOUS,
            },
        );
        assert!(texts(h.modals.last().unwrap())[0].starts_with("\u{25b8} "));
    }

    #[test]
    fn no_window_host_and_failures_notify() {
        let p = BetterSessions::new();
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, TWO);
        ui(&p, &mut h, UiEvent::SettingsPageAction { entry: BUTTON });
        assert!(h.modals.is_empty());
        assert!(h.notes[0].1.contains("2 sessions"));
        let mut h = Rec::default().answer("GET", "/auth/sessions", 500, "{}");
        h.draws_modals = true;
        ui(&p, &mut h, UiEvent::SettingsPageAction { entry: BUTTON });
        assert!(h.notes.is_empty(), "the page says why");
        assert!(texts(&h.modals[0])[0].contains("500"));
        h.modals.clear();
        // Clicks with no window open do nothing.
        ui(
            &p,
            &mut h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: SAVE,
            },
        );
        assert!(h.modals.is_empty() && !h.kv.contains_key(KV_NAMES));
    }

    #[test]
    fn long_lists_page_with_the_pick() {
        let many: Vec<String> = (0..13)
            .map(|i| format!(r#"{{"id_hash":"s{i}","approx_last_used_time":"","client_info":{{"os":"Linux","platform":"Firefox","location":"x"}}}}"#))
            .collect();
        let body = format!(r#"{{"user_sessions":[{}]}}"#, many.join(","));
        let p = BetterSessions::new();
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, &body);
        h.draws_modals = true;
        ui(&p, &mut h, UiEvent::SettingsPageAction { entry: BUTTON });
        let t = texts(&h.modals[0]);
        assert!(t.contains(&"Showing 1–10 of 13".to_string()));
        assert!(t[0].contains("\u{1f310}"));
        ui(
            &p,
            &mut h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action: PREVIOUS,
            },
        );
        let m = h.modals.last().unwrap();
        assert!(m.check().is_ok());
        assert!(texts(m).contains(&"Showing 11–13 of 13".to_string()));
    }

    #[test]
    fn russian_window() {
        let p = BetterSessions::new();
        let mut h = Rec::default().answer("GET", "/auth/sessions", 200, TWO);
        h.draws_modals = true;
        h.lang = "ru";
        ui(&p, &mut h, UiEvent::SettingsPageAction { entry: BUTTON });
        assert_eq!(h.modals[0].title, "Ваши сеансы (2)");
    }
}
