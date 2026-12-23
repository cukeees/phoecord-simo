//! ExpressionManager: clone, rename and delete custom emoji (Vencord: ExpressionManager).
//!
//! Ported from Vencord `src/plugins/expressionManager/` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors Ven, Nuckyz, scattagain, sadan). Vencord adds "Clone
//! Emoji" to the context menu of an emoji in a message and "Edit" / "Delete" to the expression
//! picker's, and opens Discord's own emoji studio to upload a clone.
//!
//! On Phoenix (task 2.3.15) the entry is "Emoji…" in the message menu. It opens a window with the
//! message's custom emoji (in its text and its reactions, at most [`MAX_EMOJI`]), a name field
//! and the buttons:
//!
//! - "Clone to <server>" for each server where you may manage expressions (owner, Administrator or
//!   Manage Expressions; at most [`MAX_TARGETS`], from `GET /users/@me/guilds`): every emoji of the
//!   window is fetched from Discord's CDN and uploaded there (`POST /guilds/{id}/emojis`, a data
//!   URL as Discord's own upload sends). The name field renames the clone when there is one
//!   emoji;
//! - with `editAndDelete` (default on, as Vencord) and one emoji that belongs to one of those
//!   servers: "Rename" (`PATCH`, to the name typed) and "Delete", which asks first (`DELETE`).
//!
//! The result of each call is a notification. Not ported: stickers (Discord takes a sticker as
//! form fields, which `Host::rest_files` does not send), "Remove from Frequently used" (the
//! client's frecency is in its own settings, not reachable yet) and the expression picker's
//! menu (no hook on it yet).

use crate::state::dispatch_data;
use phoecord_core::plugin::{HostResponse, TIMER_EVENT};
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuWhen, Modal, ModalButton, Plugin,
    UiEvent, Val, Verdict,
};
use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

const PLUGIN_ID: &str = "expression_manager";
/// The message menu entry.
pub const MENU: &str = "expressions";
const MODAL: &str = "expressions";
const CONFIRM: &str = "expressions-delete";
const FIELD_NAME: &str = "name";
const CDN: &str = "cdn.discordapp.com";
/// The timer that goes on cloning.
const TAG: &str = "clone";
/// Emoji shown in one window.
pub const MAX_EMOJI: usize = 8;
/// Servers offered as clone targets.
pub const MAX_TARGETS: usize = 8;
const ADMINISTRATOR: u64 = 1 << 3;
const MANAGE_GUILD_EXPRESSIONS: u64 = 1 << 30;

/// A custom emoji.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Emoji {
    pub id: u64,
    pub name: String,
    pub animated: bool,
}

impl Emoji {
    /// Its picture on Discord's CDN.
    pub fn url(&self, size: u32) -> String {
        let ext = if self.animated { "gif" } else { "png" };
        format!("https://{CDN}/emojis/{}.{ext}?size={size}", self.id)
    }
}

/// A server you may manage expressions in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub id: u64,
    pub name: String,
}

/// What the open window is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Open {
    emojis: Vec<Emoji>,
    targets: Vec<Target>,
    /// The one emoji's own server, when it is one of `targets`.
    home: Option<Target>,
    /// What was typed in the name field.
    name: Option<String>,
}

/// An emoji still to clone: the host lets a plugin make only so many calls in a row.
struct Job {
    emoji: Emoji,
    name: String,
    target: Target,
}

pub struct ExpressionManager {
    manifest: Manifest,
    open: Mutex<Option<Open>>,
    jobs: Mutex<VecDeque<Job>>,
}

impl ExpressionManager {
    pub fn new() -> ExpressionManager {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ExpressionManager",
            env!("CARGO_PKG_VERSION"),
            "Clone, rename and delete custom emoji",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.vencord = Some("ExpressionManager".into());
        m.fetch = vec![CDN.into()];
        m.menu = vec![
            MenuEntry::new(MENU, "em-menu")
                .with_icon("Reaction")
                .when(MenuWhen::HasCustomEmoji),
        ];
        ExpressionManager {
            manifest: m,
            open: Mutex::new(None),
            jobs: Mutex::default(),
        }
    }

    fn jobs(&self) -> MutexGuard<'_, VecDeque<Job>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Clones what is queued; told to wait, it goes on from a timer.
    fn work(&self, host: &mut dyn Host) {
        loop {
            let Some(job) = self.jobs().pop_front() else {
                return;
            };
            let r = clone(host, &job.emoji, &job.name, job.target.id);
            if let Some(ms) = r.as_ref().err().and_then(|e| wait_of(e))
                && host.schedule(ms, TAG).is_ok()
            {
                self.jobs().push_front(job);
                return;
            }
            self.report(host, &r, "em-cloned", &job.name, &job.target.name);
        }
    }

    fn open_now(&self) -> MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Default for ExpressionManager {
    fn default() -> Self {
        Self::new()
    }
}

/// The custom emoji of a message: `<:name:id>` / `<a:name:id>` in its text and in the text of the
/// messages it forwards, then its reactions'
/// custom emoji; each once, at most [`MAX_EMOJI`].
pub fn emojis_of(message: &Val) -> Vec<Emoji> {
    let mut out: Vec<Emoji> = Vec::new();
    let mut add = |e: Emoji| {
        if out.len() < MAX_EMOJI && !out.iter().any(|o| o.id == e.id) {
            out.push(e);
        }
    };
    let forwarded = message.get("message_snapshots").map(Val::as_list);
    let texts = std::iter::once(message.str_at(&["content"])).chain(
        forwarded
            .unwrap_or_default()
            .iter()
            .map(|s| s.str_at(&["message", "content"])),
    );
    for mut rest in texts.flatten() {
        while let Some(start) = rest.find('<') {
            rest = &rest[start + 1..];
            let Some(end) = rest.find('>') else { break };
            if let Some(e) = parse_tag(&rest[..end]) {
                add(e);
            }
        }
    }
    if let Some(Val::List(reactions)) = message.get("reactions") {
        for r in reactions {
            let Some(emoji) = r.get("emoji") else {
                continue;
            };
            let (Some(id), Some(name)) = (
                emoji.get("id").and_then(Val::snowflake),
                emoji.get("name").and_then(Val::as_str),
            ) else {
                continue;
            };
            let animated = emoji.get("animated").and_then(Val::as_bool) == Some(true);
            add(Emoji {
                id,
                name: name.to_string(),
                animated,
            });
        }
    }
    out
}

/// `:name:id` or `a:name:id` (the inside of `<…>`).
fn parse_tag(tag: &str) -> Option<Emoji> {
    let mut parts = tag.split(':');
    let animated = match parts.next()? {
        "" => false,
        "a" => true,
        _ => return None,
    };
    let name = parts.next()?;
    let id = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !valid_name(name) {
        return None;
    }
    Some(Emoji {
        id,
        name: name.to_string(),
        animated,
    })
}

/// Discord's rule for an emoji name: 2 to 32 letters, digits or `_`.
pub fn valid_name(name: &str) -> bool {
    (2..=32).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The servers of `GET /users/@me/guilds` you may manage expressions in, in its order, at most
/// [`MAX_TARGETS`].
pub fn targets_of(guilds: &Val) -> Vec<Target> {
    let Val::List(list) = guilds else {
        return Vec::new();
    };
    list.iter()
        .filter(|g| {
            let owner = g.get("owner").and_then(Val::as_bool) == Some(true);
            let perms = g
                .get("permissions")
                .and_then(|p| {
                    p.as_str()
                        .and_then(|s| s.parse().ok())
                        .or(p.as_i64().map(|n| n as u64))
                })
                .unwrap_or(0);
            owner || perms & (ADMINISTRATOR | MANAGE_GUILD_EXPRESSIONS) != 0
        })
        .filter_map(|g| {
            Some(Target {
                id: g.get("id").and_then(Val::snowflake)?,
                name: g.get("name").and_then(Val::as_str)?.to_string(),
            })
        })
        .take(MAX_TARGETS)
        .collect()
}

/// `data:<type>;base64,<bytes>`, as Discord's own emoji upload sends.
fn data_url(kind: &str, bytes: &[u8]) -> String {
    format!(
        "data:{kind};base64,{}",
        crate::voice_messages::base64(bytes)
    )
}

fn ok(r: &Result<HostResponse, String>) -> bool {
    matches!(r, Ok(r) if (200..300).contains(&r.status))
}

/// Why a call failed, for a notification: Discord's `message`, else the status or the error.
fn why(r: &Result<HostResponse, String>) -> String {
    match r {
        Ok(r) => r
            .body
            .as_ref()
            .and_then(|b| b.get("message"))
            .and_then(Val::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("HTTP {}", r.status)),
        Err(e) => e.clone(),
    }
}

impl ExpressionManager {
    /// The message menu click: read the message and the servers, open the window.
    fn start(&self, host: &mut dyn Host, channel: u64, message: u64) {
        let route = format!("/channels/{channel}/messages?limit=1&around={message}");
        let found = match host.rest("GET", &route, None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(Val::List(list)),
                ..
            }) => list
                .into_iter()
                .find(|m| m.get("id").and_then(Val::snowflake) == Some(message)),
            _ => None,
        };
        let emojis = found.as_ref().map(emojis_of).unwrap_or_default();
        let title = host.t("em-title", &[]);
        if emojis.is_empty() {
            let modal = Modal::new(MODAL, title).text(host.t("em-none", &[]));
            let _ = host.open_modal(modal);
            return;
        }
        let targets = match host.rest("GET", "/users/@me/guilds", None) {
            Ok(HostResponse {
                status: 200..=299,
                body: Some(guilds),
                ..
            }) => targets_of(&guilds),
            _ => Vec::new(),
        };
        let edit = host.setting("editAndDelete").and_then(|v| v.as_bool()) != Some(false);
        let home = match emojis.as_slice() {
            [one] if edit => targets
                .iter()
                .find(|t| host.guild_emojis(t.id).contains(&one.id))
                .cloned(),
            _ => None,
        };
        let open = Open {
            emojis,
            targets,
            home,
            name: None,
        };
        let modal = window(host, &open);
        *self.open_now() = Some(open);
        if let Err(e) = host.open_modal(modal) {
            host.log(&format!("expression_manager: no window ({e})"));
        }
    }

    fn action(&self, host: &mut dyn Host, modal: &str, action: &str) {
        let Some(open) = self.open_now().clone() else {
            return;
        };
        match (modal, action) {
            (MODAL, "delete") => {
                let Some(home) = &open.home else { return };
                let name = &open.emojis[0].name;
                let confirm = Modal::new(CONFIRM, host.t("em-delete-title", &[("name", name)]))
                    .with(phoecord_core::ModalItem::Alert(host.t(
                        "em-delete-sure",
                        &[("name", name), ("server", &home.name)],
                    )))
                    .button(
                        ModalButton::new("yes", host.t("em-delete", &[])).tone(ButtonTone::Danger),
                    )
                    .button(ModalButton::new("no", host.t("em-cancel", &[])));
                let _ = host.open_modal(confirm);
            }
            (CONFIRM, "yes") => {
                let Some(home) = &open.home else { return };
                let e = &open.emojis[0];
                let r = host.rest(
                    "DELETE",
                    &format!("/guilds/{}/emojis/{}", home.id, e.id),
                    None,
                );
                self.report(host, &r, "em-deleted", &e.name, &home.name);
                *self.open_now() = None;
            }
            (MODAL, "rename") => {
                let (Some(home), Some(name)) = (&open.home, &open.name) else {
                    return host.notify(&host.t("em-title", &[]), &host.t("em-bad-name", &[]));
                };
                if !valid_name(name) {
                    return host.notify(&host.t("em-title", &[]), &host.t("em-bad-name", &[]));
                }
                let e = &open.emojis[0];
                let body = Val::Map(vec![(Val::Str("name".into()), Val::Str(name.clone()))]);
                let r = host.rest(
                    "PATCH",
                    &format!("/guilds/{}/emojis/{}", home.id, e.id),
                    Some(&body),
                );
                self.report(host, &r, "em-renamed", name, &home.name);
            }
            (MODAL, a) => {
                let Some(target) = a
                    .strip_prefix("clone-")
                    .and_then(|id| id.parse::<u64>().ok())
                    .and_then(|id| open.targets.iter().find(|t| t.id == id))
                else {
                    return;
                };
                let rename = match (open.emojis.len(), &open.name) {
                    (1, Some(n)) if valid_name(n) => Some(n.clone()),
                    (1, Some(_)) => {
                        return host.notify(&host.t("em-title", &[]), &host.t("em-bad-name", &[]));
                    }
                    _ => None,
                };
                self.jobs().extend(open.emojis.iter().map(|e| Job {
                    name: rename.clone().unwrap_or_else(|| e.name.clone()),
                    emoji: e.clone(),
                    target: target.clone(),
                }));
                self.work(host);
            }
            _ => {}
        }
    }

    fn report(
        &self,
        host: &mut dyn Host,
        r: &Result<HostResponse, String>,
        done: &str,
        name: &str,
        server: &str,
    ) {
        let title = host.t("em-title", &[]);
        let body = if ok(r) {
            host.t(done, &[("name", name), ("server", server)])
        } else {
            host.t(
                "em-failed",
                &[("name", name), ("server", server), ("why", &why(r))],
            )
        };
        host.notify(&title, &body);
    }
}

/// How long, in milliseconds, a refused call is to wait (`rate limited: …, retry in 2.3s`);
/// `None` for any other error, and for a wait nobody would sit through.
fn wait_of(error: &str) -> Option<u64> {
    let secs: f64 = error
        .strip_prefix("rate limited")?
        .rsplit_once("retry in ")?
        .1
        .strip_suffix('s')?
        .parse()
        .ok()?;
    (0.0..=30.0)
        .contains(&secs)
        .then_some((secs * 1000.0) as u64 + 100)
}

/// Fetches `e`'s picture and uploads it to `guild` as `name`.
fn clone(host: &mut dyn Host, e: &Emoji, name: &str, guild: u64) -> Result<HostResponse, String> {
    let picture = host.fetch_with("GET", &e.url(128), &[], None)?;
    let Some(bytes) = picture
        .bytes
        .filter(|_| (200..300).contains(&picture.status))
    else {
        return Err(format!("the picture: HTTP {}", picture.status));
    };
    let kind = if e.animated { "image/gif" } else { "image/png" };
    let body = Val::Map(vec![
        (Val::Str("name".into()), Val::Str(name.to_string())),
        (Val::Str("image".into()), Val::Str(data_url(kind, &bytes))),
        (Val::Str("roles".into()), Val::List(Vec::new())),
    ]);
    host.rest("POST", &format!("/guilds/{guild}/emojis"), Some(&body))
}

/// The window for `open`.
fn window(host: &dyn Host, open: &Open) -> Modal {
    let mut m = Modal::new(MODAL, host.t("em-title", &[]));
    for e in &open.emojis {
        m = m.image(e.url(48), 48, 48).text(format!(":{}:", e.name));
    }
    if open.targets.is_empty() {
        m = m.with(phoecord_core::ModalItem::Muted(
            host.t("em-no-servers", &[]),
        ));
    }
    if open.emojis.len() == 1 && (!open.targets.is_empty() || open.home.is_some()) {
        m = m.field(FIELD_NAME, host.t("em-name", &[]));
    }
    for t in &open.targets {
        m = m.button(
            ModalButton::new(
                format!("clone-{}", t.id),
                host.t("em-clone-to", &[("server", &t.name)]),
            )
            .tone(ButtonTone::Primary),
        );
    }
    if open.home.is_some() {
        m = m
            .button(ModalButton::new("rename", host.t("em-rename", &[])))
            .button(ModalButton::new("delete", host.t("em-delete", &[])).tone(ButtonTone::Danger));
    }
    m
}

impl Plugin for ExpressionManager {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(
            event,
            EventKind::Ui {
                name: "menu_action" | "modal_field" | "modal_action" | "modal_closed"
            } | EventKind::Dispatch { name: TIMER_EVENT }
        )
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        let ui = match event {
            Event::Ui(ui) => ui,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload,
                ..
            } => {
                if dispatch_data(payload).str_at(&["tag"]) == Some(TAG) {
                    self.work(host);
                }
                return Verdict::Pass;
            }
            _ => return Verdict::Pass,
        };
        match ui {
            UiEvent::MenuAction {
                entry: MENU,
                channel_id,
                message_id,
            } => self.start(host, channel_id, message_id),
            UiEvent::ModalField {
                modal: MODAL,
                field: FIELD_NAME,
                value,
            } => {
                if let Some(open) = self.open_now().as_mut() {
                    open.name = Some(value.trim().to_string());
                }
            }
            UiEvent::ModalAction { modal, action } => {
                // A field left empty sends nothing: start each click with what it sent.
                self.action(host, modal, action);
                if modal == MODAL
                    && let Some(open) = self.open_now().as_mut()
                {
                    open.name = None;
                }
            }
            // A button closes the window after its action; "Delete" still needs it for the
            // question that follows.
            UiEvent::ModalClosed {
                modal: MODAL,
                reason,
            } if reason != phoecord_core::CloseReason::Button => *self.open_now() = None,
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::plugin::HostResponse;
    use phoecord_core::{CloseReason, ModalItem};

    const MESSAGE: &str = r#"[{"id":"20","content":"hi <:wave:111> <a:dance:222> <:wave:111> <:x:9> <b:no:5>",
        "reactions":[{"emoji":{"id":"333","name":"cat","animated":false}},{"emoji":{"id":null,"name":"👍"}}]}]"#;
    const GUILDS: &str = r#"[
        {"id":"1","name":"Mine","owner":true,"permissions":"0"},
        {"id":"2","name":"Admin","owner":false,"permissions":"8"},
        {"id":"3","name":"Expr","owner":false,"permissions":"1073741824"},
        {"id":"4","name":"Member","owner":false,"permissions":"1024"}]"#;

    fn host(message: &str) -> Rec {
        let mut h = Rec::default()
            .answer(
                "GET",
                "/channels/10/messages?limit=1&around=20",
                200,
                message,
            )
            .answer("GET", "/users/@me/guilds", 200, GUILDS);
        h.draws_modals = true;
        h
    }

    fn click(p: &ExpressionManager, h: &mut Rec) {
        p.on_event(
            h,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU,
                channel_id: 10,
                message_id: 20,
            }),
        );
    }

    fn act(p: &ExpressionManager, h: &mut Rec, modal: &str, action: &str) {
        p.on_event(h, Event::Ui(UiEvent::ModalAction { modal, action }));
    }

    fn typed(p: &ExpressionManager, h: &mut Rec, value: &str) {
        p.on_event(
            h,
            Event::Ui(UiEvent::ModalField {
                modal: MODAL,
                field: FIELD_NAME,
                value,
            }),
        );
    }

    fn picture(h: &mut Rec, url: &str) {
        let mut r = HostResponse::new(200);
        r.bytes = Some(b"PNG".to_vec());
        h.fetch_answers.insert(format!("GET {url}"), r);
    }

    #[test]
    fn the_message_text_and_reactions_give_each_emoji_once() {
        let m = j(MESSAGE);
        let Val::List(list) = m else { panic!() };
        let got = emojis_of(&list[0]);
        let ids: Vec<u64> = got.iter().map(|e| e.id).collect();
        assert_eq!(
            ids,
            [111, 222, 333],
            "`:x:` is too short a name, `b:` no prefix"
        );
        assert!(got[1].animated);
        assert_eq!(
            got[1].url(48),
            "https://cdn.discordapp.com/emojis/222.gif?size=48"
        );
        assert_eq!(
            got[0].url(128),
            "https://cdn.discordapp.com/emojis/111.png?size=128"
        );
        let many: String = (0..20).map(|i| format!("<:e{i}:{}>", 100 + i)).collect();
        let m = Val::Map(vec![(Val::Str("content".into()), Val::Str(many))]);
        assert_eq!(emojis_of(&m).len(), MAX_EMOJI);
    }

    #[test]
    fn only_servers_you_manage_expressions_in_are_targets() {
        let names: Vec<String> = targets_of(&j(GUILDS)).into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["Mine", "Admin", "Expr"]);
        assert!(valid_name("ok_1") && !valid_name("a") && !valid_name("no-dash"));
    }

    #[test]
    fn the_window_lists_the_emoji_and_a_clone_button_per_server() {
        let p = ExpressionManager::new();
        let mut h = host(MESSAGE);
        click(&p, &mut h);
        let m = &h.modals[0];
        assert_eq!(m.id, MODAL);
        let images = m
            .body
            .iter()
            .filter(|i| matches!(i, ModalItem::Image { .. }))
            .count();
        assert_eq!(images, 3);
        assert!(
            !m.body.iter().any(|i| matches!(i, ModalItem::Field { .. })),
            "no name for three"
        );
        let ids: Vec<&str> = m.buttons.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(
            ids,
            ["clone-1", "clone-2", "clone-3"],
            "no edit: not one emoji"
        );
        assert_eq!(m.buttons[0].label, "Clone to Mine");
    }

    #[test]
    fn a_forwarded_messages_emoji_are_found() {
        let message = j(
            r#"{"id":"20","content":"","message_snapshots":[{"message":{"content":"hi <:wave:111>"}}]}"#,
        );
        assert_eq!(emojis_of(&message)[0].id, 111);
    }

    #[test]
    fn a_message_without_custom_emoji_says_so() {
        let p = ExpressionManager::new();
        let mut h = host(r#"[{"id":"20","content":"plain 👍"}]"#);
        click(&p, &mut h);
        assert!(h.modals[0].buttons.is_empty());
        assert_eq!(
            h.rest_calls.len(),
            1,
            "the servers are not asked for when there is nothing to clone"
        );
    }

    #[test]
    fn clone_uploads_each_picture_as_a_data_url() {
        let p = ExpressionManager::new();
        let mut h = host(MESSAGE);
        picture(&mut h, "https://cdn.discordapp.com/emojis/111.png?size=128");
        picture(&mut h, "https://cdn.discordapp.com/emojis/222.gif?size=128");
        h = h.answer("POST", "/guilds/2/emojis", 201, r#"{"id":"999"}"#);
        click(&p, &mut h);
        act(&p, &mut h, MODAL, "clone-2");
        let posts: Vec<&Option<Val>> = h
            .rest_calls
            .iter()
            .filter(|(k, _)| k == "POST /guilds/2/emojis")
            .map(|(_, b)| b)
            .collect();
        assert_eq!(posts.len(), 2, "333's picture is missing: no upload for it");
        let first = posts[0].as_ref().unwrap();
        assert_eq!(first.get("name").and_then(Val::as_str), Some("wave"));
        assert_eq!(
            first.get("image").and_then(Val::as_str),
            Some("data:image/png;base64,UE5H")
        );
        let second = posts[1].as_ref().unwrap();
        assert!(
            second
                .get("image")
                .and_then(Val::as_str)
                .unwrap()
                .starts_with("data:image/gif")
        );
        // 333's picture was never answered: that one fails, the others are reported done.
        let done = h
            .notes
            .iter()
            .filter(|(_, b)| b.contains("Admin") && b.starts_with("Cloned"))
            .count();
        assert_eq!(done, 2);
        assert!(
            h.notes
                .iter()
                .any(|(_, b)| b.contains("cat") && b.contains("HTTP 404"))
        );
        // A server not in the window is refused.
        act(&p, &mut h, MODAL, "clone-4");
        assert!(!h.rest_calls.iter().any(|(k, _)| k.contains("/guilds/4/")));
    }

    #[test]
    fn a_refused_upload_goes_on_when_the_host_allows_it() {
        let p = ExpressionManager::new();
        let mut h = host(MESSAGE);
        for pic in ["111.png", "222.gif", "333.png", "333.gif"] {
            let url = format!("https://cdn.discordapp.com/emojis/{pic}?size=128");
            picture(&mut h, &url);
        }
        h = h.answer("POST", "/guilds/2/emojis", 201, r#"{"id":"999"}"#);
        click(&p, &mut h);
        h.rest_refused = Some("rate limited: at most 5 calls per 5 s, retry in 2.3s".into());
        act(&p, &mut h, MODAL, "clone-2");
        assert!(h.notes.is_empty(), "not failed, only later: {:?}", h.notes);
        assert_eq!(h.scheduled, vec![(2_400, TAG.to_string())]);
        h.rest_refused = None;
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut Rec::timer_frame(TAG),
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(h.notes.len(), 3);
        assert!(h.notes.iter().all(|(_, b)| b.starts_with("Cloned")));
        assert_eq!(wait_of("rate limited by Discord: retry in 3600.0s"), None);
        assert_eq!(wait_of("no network"), None);
    }

    fn one_emoji_host() -> Rec {
        let mut h = host(r#"[{"id":"20","content":"<:wave:111>"}]"#);
        h.emojis.insert(3, vec![111]);
        h
    }

    #[test]
    fn one_emoji_of_a_server_you_manage_can_be_renamed_and_deleted_after_asking() {
        let p = ExpressionManager::new();
        let mut h = one_emoji_host()
            .answer("PATCH", "/guilds/3/emojis/111", 200, "{}")
            .answer("DELETE", "/guilds/3/emojis/111", 204, "null");
        click(&p, &mut h);
        let ids: Vec<&str> = h.modals[0].buttons.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, ["clone-1", "clone-2", "clone-3", "rename", "delete"]);
        assert!(
            h.modals[0]
                .body
                .iter()
                .any(|i| matches!(i, ModalItem::Field { .. }))
        );

        typed(&p, &mut h, "no-good");
        act(&p, &mut h, MODAL, "rename");
        assert!(
            !h.rest_calls.iter().any(|(k, _)| k.starts_with("PATCH")),
            "a bad name"
        );
        typed(&p, &mut h, " hello ");
        act(&p, &mut h, MODAL, "rename");
        let patch = h
            .rest_calls
            .iter()
            .find(|(k, _)| k.starts_with("PATCH"))
            .unwrap();
        assert_eq!(
            patch.1.as_ref().unwrap().get("name").and_then(Val::as_str),
            Some("hello")
        );
        // Without typing again, the next click has no name.
        act(&p, &mut h, MODAL, "rename");
        assert_eq!(
            h.rest_calls
                .iter()
                .filter(|(k, _)| k.starts_with("PATCH"))
                .count(),
            1
        );

        act(&p, &mut h, MODAL, "delete");
        assert!(
            !h.rest_calls.iter().any(|(k, _)| k.starts_with("DELETE")),
            "it asks first"
        );
        assert_eq!(h.modals.last().unwrap().id, CONFIRM);
        act(&p, &mut h, CONFIRM, "no");
        assert!(!h.rest_calls.iter().any(|(k, _)| k.starts_with("DELETE")));
        act(&p, &mut h, CONFIRM, "yes");
        assert!(
            h.rest_calls
                .iter()
                .any(|(k, _)| k == "DELETE /guilds/3/emojis/111")
        );
        assert!(h.notes.iter().any(|(_, b)| b.starts_with("Deleted")));
    }

    #[test]
    fn edit_and_delete_can_be_switched_off_and_a_closed_window_forgets() {
        let p = ExpressionManager::new();
        let mut h = one_emoji_host().with("editAndDelete", Val::Bool(false));
        click(&p, &mut h);
        assert!(!h.modals[0].buttons.iter().any(|b| b.id == "delete"));
        act(&p, &mut h, MODAL, "delete");
        assert_eq!(h.modals.len(), 1);

        p.on_event(
            &mut h,
            Event::Ui(UiEvent::ModalClosed {
                modal: MODAL,
                reason: CloseReason::Escape,
            }),
        );
        act(&p, &mut h, MODAL, "clone-1");
        assert!(!h.rest_calls.iter().any(|(k, _)| k.starts_with("POST")));
    }

    #[test]
    fn a_name_typed_for_one_emoji_names_the_clone() {
        let p = ExpressionManager::new();
        let mut h = one_emoji_host().answer("POST", "/guilds/1/emojis", 201, "{}");
        picture(&mut h, "https://cdn.discordapp.com/emojis/111.png?size=128");
        click(&p, &mut h);
        typed(&p, &mut h, "hi_there");
        act(&p, &mut h, MODAL, "clone-1");
        let post = h
            .rest_calls
            .iter()
            .find(|(k, _)| k.starts_with("POST"))
            .unwrap();
        assert_eq!(
            post.1.as_ref().unwrap().get("name").and_then(Val::as_str),
            Some("hi_there")
        );
    }
}
