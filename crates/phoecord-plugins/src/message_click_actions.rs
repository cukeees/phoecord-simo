//! MessageClickActions: hold Backspace and click a message to delete it, double-click to edit
//! or reply (Vencord: MessageClickActions).
//!
//! Ported from Vencord `src/plugins/messageClickActions/index.ts` (GPL-3.0-or-later, Copyright
//! (c) 2023 Vendicated and contributors; author Ven). Vencord watches Backspace, and on a click
//! on a message:
//!
//! - with Backspace held (`enableDeleteOnClick`): deletes the message when it is yours, when you
//!   may manage messages in the channel, or when it is an interaction of an app you installed
//!   for yourself; a message MessageLogger kept after it was deleted is removed from the log
//!   instead;
//! - otherwise on a double click (`requireModifier` asks for Shift or Ctrl as well; nothing in a
//!   server channel you cannot send in, nor on a logged-deleted message): your own sent message
//!   opens for editing (`enableDoubleClickToEdit`), another's gets a pending reply
//!   (`enableDoubleClickToReply`; not for system messages or ephemeral ones), pinging its author
//!   unless Shift is held (inverted by `requireModifier`) or NoReplyMention says otherwise.
//!
//! This module is the rule: [`decide`] says what a click does, and [`delete_route`] and
//! [`delete_logged`] are what a delete does. Settings are read with [`Settings::read`].
//!
//! **Wiring (task 2.4.18).** The loader's hook on the message row reads the click from the
//! client's own event (the click count and Ctrl/Shift; Backspace is the keyboard's state when
//! the click lands) and sends the plugin a [`UiEvent::MessageClick`]. The plugin knows the
//! message from what it saw on the wire ([`MessageNotes`]: channel, author, type and flags of
//! messages created, edited or loaded), asks [`decide`], and carries out what it answers:
//! a delete through `host.rest`, a logged-deleted message's removal as a local `MESSAGE_DELETE`.
//! `Edit` and `Reply` are the client's own commands (`Host::message_command`): the ones its
//! message menu's "Edit Message" and "Reply" run, found structurally on both builds. The loader
//! queues the command and runs it in the click's own listener (see
//! `phoecord-loader::hooks::message_command`). On the proxy transport the plugin runs in the
//! proxy: the loader sends the click by pipe (`message.click`), and the commands the plugin asks
//! for go back in the answer, to be run in the same listener; whether the reply pings its author is the client's
//! default, Shift does not change it. A moderator's delete of someone else's message uses the
//! permission model of PermissionsViewer ([`shared_permissions`], which this plugin keeps itself
//! while PermissionsViewer is off): guild roles, the member's roles, the channel's overwrites and
//! the owner, as Discord computes them, so `manage_messages` is known once the gateway told the
//! plugin your roles in that server.

use crate::bounded::Bounded;
use crate::permissions_viewer::{MANAGE_MESSAGES, Permissions, SEND_MESSAGES, shared_permissions};
use phoecord_core::{
    Event, EventKind, Host, Manifest, MessageCommand, Plugin, UiEvent, Val, Verdict,
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

/// The most messages the plugin keeps notes of; the oldest go first.
const MAX_NOTES: usize = 20_000;

/// Vencord's `MessageTypeSets.REPLYABLE`: default (0), reply (19), chat input command (20),
/// context menu command (23) and the other types Discord lets you reply to.
const REPLYABLE: [i64; 4] = [0, 19, 20, 23];
/// Discord's message flag for a message only its recipient sees.
const EPHEMERAL: i64 = 1 << 6;

/// The plugin's four settings, named as Vencord's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    pub delete_on_click: bool,
    pub double_click_to_edit: bool,
    pub double_click_to_reply: bool,
    pub require_modifier: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            delete_on_click: true,
            double_click_to_edit: true,
            double_click_to_reply: true,
            require_modifier: false,
        }
    }
}

impl Settings {
    pub fn read(host: &dyn Host) -> Settings {
        let flag = |key: &str, default| {
            host.setting(key)
                .and_then(|v| v.as_bool())
                .unwrap_or(default)
        };
        let d = Settings::default();
        Settings {
            delete_on_click: flag("enableDeleteOnClick", d.delete_on_click),
            double_click_to_edit: flag("enableDoubleClickToEdit", d.double_click_to_edit),
            double_click_to_reply: flag("enableDoubleClickToReply", d.double_click_to_reply),
            require_modifier: flag("requireModifier", d.require_modifier),
        }
    }
}

/// One click on a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Click {
    /// The click count (`event.detail`): 2 is a double click.
    pub count: u32,
    pub ctrl: bool,
    pub shift: bool,
    /// Backspace is held.
    pub backspace: bool,
}

/// What is known of the clicked message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    /// You wrote it.
    pub mine: bool,
    /// MessageLogger kept it after it was deleted.
    pub logged_deleted: bool,
    /// It is a sent message, not one still sending or failed.
    pub sent: bool,
    /// You are already editing it.
    pub editing: bool,
    /// Its `type`.
    pub kind: i64,
    /// Its `flags`.
    pub flags: i64,
    /// It is an interaction of an app you installed for yourself.
    pub own_user_app: bool,
}

/// What the channel lets you do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rights {
    /// A server channel (a DM has no permissions).
    pub in_guild: bool,
    pub send_messages: bool,
    pub manage_messages: bool,
}

/// What a click does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Nothing: the click is the client's.
    Nothing,
    /// Open the message for editing; the click is consumed.
    Edit,
    /// A pending reply, pinging the author or not.
    Reply { mention: bool },
    /// Delete the message; the click is consumed.
    Delete,
    /// Remove a logged-deleted message from the log; the click is consumed.
    RemoveLogged,
}

/// Vencord's `onMessageClick`.
pub fn decide(s: &Settings, click: Click, target: Target, rights: Rights) -> Action {
    if !click.backspace {
        if click.count < 2 {
            return Action::Nothing;
        }
        if s.require_modifier && !click.ctrl && !click.shift {
            return Action::Nothing;
        }
        if rights.in_guild && !rights.send_messages {
            return Action::Nothing;
        }
        if target.logged_deleted {
            return Action::Nothing;
        }
        if target.mine {
            return if s.double_click_to_edit && !target.editing && target.sent {
                Action::Edit
            } else {
                Action::Nothing
            };
        }
        if !s.double_click_to_reply {
            return Action::Nothing;
        }
        if !REPLYABLE.contains(&target.kind) || target.flags & EPHEMERAL != 0 {
            return Action::Nothing;
        }
        let shift = click.shift && !s.require_modifier;
        return Action::Reply { mention: !shift };
    }
    if s.delete_on_click && (target.mine || rights.manage_messages || target.own_user_app) {
        return if target.logged_deleted {
            Action::RemoveLogged
        } else {
            Action::Delete
        };
    }
    Action::Nothing
}

/// The route that deletes a message (`MessageActions.deleteMessage`).
pub fn delete_route(channel: u64, message: u64) -> String {
    format!("/channels/{channel}/messages/{message}")
}

/// Deletes a message as the user, through the host's rate limiter. `Err` carries the host's or
/// Discord's refusal.
pub fn delete(host: &mut dyn Host, channel: u64, message: u64) -> Result<(), String> {
    let answer = host.rest("DELETE", &delete_route(channel, message), None)?;
    if (200..300).contains(&answer.status) {
        Ok(())
    } else {
        Err(format!("status {}", answer.status))
    }
}

/// Vencord's `FluxDispatcher.dispatch({ type: "MESSAGE_DELETE", mlDeleted: true })`: the local
/// event that drops a logged-deleted message from the screen and the log, as a gateway frame.
pub fn delete_logged(channel: u64, message: u64) -> phoecord_core::Val {
    phoecord_core::Val::from_json(serde_json::json!({
        "op": 0,
        "t": "MESSAGE_DELETE",
        "d": {
            "id": message.to_string(),
            "channel_id": channel.to_string(),
        },
    }))
}

/// What the plugin saw of a message on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub channel: u64,
    pub author: u64,
    pub kind: i64,
    pub flags: i64,
    /// The user an interaction's `interaction_metadata.authorizing_integration_owners` names, who
    /// installed the app for themself.
    pub app_owner: Option<u64>,
}

/// Notes of the messages seen, by message id.
pub struct MessageNotes {
    map: Mutex<Bounded<u64, Note>>,
}

impl Default for MessageNotes {
    fn default() -> Self {
        MessageNotes {
            map: Mutex::new(Bounded::new(MAX_NOTES)),
        }
    }
}

impl MessageNotes {
    fn lock(&self) -> MutexGuard<'_, Bounded<u64, Note>> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn get(&self, message: u64) -> Option<Note> {
        self.lock().get(&message).copied()
    }

    /// Notes what `message` says; an edit carries only some fields, which then update the note.
    fn see(&self, message: &Val) {
        let Some(id) = message.id_at(&["id"]) else {
            return;
        };
        let mut map = self.lock();
        let mut note = map.get(&id).copied().unwrap_or_default();
        if let Some(c) = message.id_at(&["channel_id"]) {
            note.channel = c;
        }
        if let Some(a) = message.id_at(&["author", "id"]) {
            note.author = a;
        }
        if let Some(t) = message.at(&["type"]).and_then(Val::as_i64) {
            note.kind = t;
        }
        if let Some(f) = message.at(&["flags"]).and_then(Val::as_i64) {
            note.flags = f;
        }
        if let Some(Val::Map(owners)) =
            message.at(&["interaction_metadata", "authorizing_integration_owners"])
        {
            note.app_owner = owners
                .iter()
                .find(|(k, _)| k.as_str() == Some("1"))
                .and_then(|(_, v)| v.snowflake());
        }
        if note.channel != 0 {
            map.insert(id, note);
        }
    }
}

/// What `me` may do in `channel`, from the permission model ([`shared_permissions`]), which this
/// plugin keeps up itself while PermissionsViewer is off. A DM has no permissions. What the model
/// does not know yet is allowed to send (the server refuses what the user may not do) and not
/// allowed to manage messages.
fn rights_in(model: &Permissions, host: &dyn Host, channel: u64, me: u64) -> Rights {
    let Some(guild) = host.channel_guild(channel) else {
        return Rights {
            in_guild: false,
            send_messages: true,
            manage_messages: false,
        };
    };
    Rights {
        in_guild: true,
        send_messages: model.can(guild, me, channel, SEND_MESSAGES).unwrap_or(true),
        manage_messages: model
            .can(guild, me, channel, MANAGE_MESSAGES)
            .unwrap_or(false),
    }
}

/// The notes of the built-in plugin.
pub fn shared_notes() -> Arc<MessageNotes> {
    static SHARED: OnceLock<Arc<MessageNotes>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// The channel of a message the built-in plugin (or MessageLogger) saw: a click names only the
/// message, and the transport tells by the channel which account clicked.
pub fn channel_of(message: u64) -> Option<u64> {
    let noted = shared_notes().get(message).map(|n| n.channel);
    noted
        .or_else(|| {
            let marks = crate::message_logger::shared_marks();
            marks.get(message).map(|m| m.channel_id)
        })
        .filter(|c| *c != 0)
}

/// `GET /channels/{id}/messages`: the history the client loads.
fn is_history(method: &str, route: &str) -> bool {
    let path = route.split('?').next().unwrap_or_default();
    let mut parts = path.trim_matches('/').split('/');
    method == "GET"
        && parts.next() == Some("channels")
        && parts.next().is_some()
        && parts.next() == Some("messages")
        && parts.next().is_none()
}

pub struct MessageClickActions {
    manifest: Manifest,
    notes: Arc<MessageNotes>,
    permissions: Arc<Permissions>,
    /// A click on a message the plugin knows nothing of was logged.
    unknown_said: std::sync::atomic::AtomicBool,
}

impl MessageClickActions {
    pub fn new() -> MessageClickActions {
        MessageClickActions::with_notes(shared_notes())
    }

    /// A plugin that keeps its notes in `notes`.
    pub fn with_notes(notes: Arc<MessageNotes>) -> MessageClickActions {
        MessageClickActions::with_parts(notes, shared_permissions())
    }

    /// A plugin that keeps its notes in `notes` and reads what you may do from `permissions`.
    pub fn with_parts(
        notes: Arc<MessageNotes>,
        permissions: Arc<Permissions>,
    ) -> MessageClickActions {
        let mut manifest = Manifest::new(
            "message_click_actions",
            "MessageClickActions",
            env!("CARGO_PKG_VERSION"),
            "Hold Backspace and click to delete, double click to edit/reply",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec!["Ven".into()];
        manifest.vencord = Some("MessageClickActions".into());
        MessageClickActions {
            manifest,
            notes,
            permissions,
            unknown_said: std::sync::atomic::AtomicBool::new(false),
        }
    }

    /// Hands a reply or edit to the client; a refusal (a build without the commands, no chat
    /// open yet) is logged.
    fn command(&self, host: &mut dyn Host, command: MessageCommand, message: u64) {
        if let Err(e) = host.message_command(command, message) {
            host.log(&format!("message {message}: {command:?} not run ({e})"));
        }
    }

    /// What a click on `message` does, and doing it.
    fn click(&self, host: &mut dyn Host, message: u64, click: Click) {
        let marks = crate::message_logger::shared_marks();
        let mark = marks.get(message);
        let note = self.notes.get(message);
        let channel = note
            .map(|n| n.channel)
            .or(mark.as_ref().map(|m| m.channel_id))
            .filter(|c| *c != 0);
        let (Some(channel), Some(me)) = (channel, host.self_id()) else {
            // Said once: a click that does nothing is otherwise not in the log at all.
            if !self
                .unknown_said
                .swap(true, std::sync::atomic::Ordering::Relaxed)
            {
                host.log(&format!(
                    "message {message}: click not acted on: {} (said once)",
                    if channel.is_none() {
                        "the message was not seen on the wire (shown from the client's own cache)"
                    } else {
                        "the account is not known yet"
                    }
                ));
            }
            return;
        };
        let note = note.unwrap_or_default();
        let target = Target {
            mine: note.author == me,
            logged_deleted: mark.is_some_and(|m| m.deleted),
            // A message the client still sends or failed to send has no id yet.
            sent: true,
            // The editor's state is the client's; a second double click re-opens it.
            editing: false,
            kind: note.kind,
            flags: note.flags,
            own_user_app: note.app_owner == Some(me),
        };
        let rights = rights_in(&self.permissions, host, channel, me);
        let action = decide(&Settings::read(host), click, target, rights);
        match action {
            Action::Delete => {
                if let Err(e) = delete(host, channel, message) {
                    host.log(&format!("message {message}: delete refused ({e})"));
                }
            }
            Action::RemoveLogged => {
                marks.take_off(message);
                host.emit_dispatch(delete_logged(channel, message));
            }
            // The client's own commands, as its message menu runs them. Whether the reply pings
            // is the client's own default: its pending reply has no setting to hand over.
            Action::Edit => self.command(host, MessageCommand::Edit, message),
            Action::Reply { .. } => self.command(host, MessageCommand::Reply, message),
            Action::Nothing => {}
        }
    }
}

impl Default for MessageClickActions {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for MessageClickActions {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => {
                matches!(*name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
                    || crate::permissions_viewer::Permissions::learns_from(name)
            }
            EventKind::RestResponse { method, route } => is_history(method, route),
            EventKind::Ui { name } => *name == "message_click",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::MessageClick {
                message_id,
                count,
                ctrl,
                shift,
                backspace,
            }) => self.click(
                host,
                message_id,
                Click {
                    count,
                    ctrl,
                    shift,
                    backspace,
                },
            ),
            Event::RestResponse {
                method,
                route,
                body,
                ..
            } if is_history(method, route) => {
                body.as_list().iter().for_each(|m| self.notes.see(m));
            }
            Event::Dispatch { name, payload, .. } => {
                // The permission model is PermissionsViewer's while it is on, and this plugin's
                // own feed otherwise.
                if host.plugin_enabled("permissions_viewer") != Some(true) {
                    self.permissions
                        .observe_dispatch(name, payload, host.self_id());
                }
                if matches!(name, "MESSAGE_CREATE" | "MESSAGE_UPDATE")
                    && let Some(d) = payload.get("d")
                {
                    self.notes.see(d);
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rec;
    use phoecord_core::Val;
    use phoecord_core::plugin::HostResponse;

    const OPEN: Rights = Rights {
        in_guild: true,
        send_messages: true,
        manage_messages: false,
    };
    const MINE: Target = Target {
        mine: true,
        sent: true,
        logged_deleted: false,
        editing: false,
        kind: 0,
        flags: 0,
        own_user_app: false,
    };
    const THEIRS: Target = Target {
        mine: false,
        sent: true,
        logged_deleted: false,
        editing: false,
        kind: 0,
        flags: 0,
        own_user_app: false,
    };
    const DOUBLE: Click = Click {
        count: 2,
        ctrl: false,
        shift: false,
        backspace: false,
    };

    #[test]
    fn a_double_click_edits_your_message_and_replies_to_others() {
        let s = Settings::default();
        assert_eq!(decide(&s, DOUBLE, MINE, OPEN), Action::Edit);
        assert_eq!(
            decide(&s, DOUBLE, THEIRS, OPEN),
            Action::Reply { mention: true }
        );
        let shift = Click {
            shift: true,
            ..DOUBLE
        };
        assert_eq!(
            decide(&s, shift, THEIRS, OPEN),
            Action::Reply { mention: false }
        );
        // One click is the client's.
        let single = Click { count: 1, ..DOUBLE };
        assert_eq!(decide(&s, single, MINE, OPEN), Action::Nothing);
    }

    #[test]
    fn the_double_click_rules_of_vencord_hold() {
        let s = Settings::default();
        let no_send = Rights {
            send_messages: false,
            ..OPEN
        };
        assert_eq!(decide(&s, DOUBLE, MINE, no_send), Action::Nothing);
        // A DM has no permissions to lack.
        let dm = Rights {
            in_guild: false,
            send_messages: false,
            manage_messages: false,
        };
        assert_eq!(decide(&s, DOUBLE, MINE, dm), Action::Edit);
        let editing = Target {
            editing: true,
            ..MINE
        };
        assert_eq!(decide(&s, DOUBLE, editing, OPEN), Action::Nothing);
        let sending = Target {
            sent: false,
            ..MINE
        };
        assert_eq!(decide(&s, DOUBLE, sending, OPEN), Action::Nothing);
        let gone = Target {
            logged_deleted: true,
            ..THEIRS
        };
        assert_eq!(decide(&s, DOUBLE, gone, OPEN), Action::Nothing);
        for (kind, flags) in [(7, 0), (0, EPHEMERAL)] {
            let target = Target {
                kind,
                flags,
                ..THEIRS
            };
            assert_eq!(decide(&s, DOUBLE, target, OPEN), Action::Nothing);
        }
        let reply = Target { kind: 19, ..THEIRS };
        assert!(matches!(
            decide(&s, DOUBLE, reply, OPEN),
            Action::Reply { .. }
        ));
    }

    #[test]
    fn the_settings_turn_each_action_off_and_a_modifier_can_be_required() {
        let off = |f: fn(&mut Settings)| {
            let mut s = Settings::default();
            f(&mut s);
            s
        };
        let s = off(|s| s.double_click_to_edit = false);
        assert_eq!(decide(&s, DOUBLE, MINE, OPEN), Action::Nothing);
        let s = off(|s| s.double_click_to_reply = false);
        assert_eq!(decide(&s, DOUBLE, THEIRS, OPEN), Action::Nothing);
        let s = off(|s| s.require_modifier = true);
        assert_eq!(decide(&s, DOUBLE, MINE, OPEN), Action::Nothing);
        let ctrl = Click {
            ctrl: true,
            ..DOUBLE
        };
        assert_eq!(decide(&s, ctrl, MINE, OPEN), Action::Edit);
        // With a modifier required, Shift no longer means "do not ping".
        let shift = Click {
            shift: true,
            ..DOUBLE
        };
        assert_eq!(
            decide(&s, shift, THEIRS, OPEN),
            Action::Reply { mention: true }
        );
    }

    #[test]
    fn backspace_and_a_click_deletes_what_you_may() {
        let s = Settings::default();
        let held = Click {
            count: 1,
            backspace: true,
            ..DOUBLE
        };
        assert_eq!(decide(&s, held, MINE, OPEN), Action::Delete);
        assert_eq!(decide(&s, held, THEIRS, OPEN), Action::Nothing);
        let moderator = Rights {
            manage_messages: true,
            ..OPEN
        };
        assert_eq!(decide(&s, held, THEIRS, moderator), Action::Delete);
        let app = Target {
            own_user_app: true,
            ..THEIRS
        };
        assert_eq!(decide(&s, held, app, OPEN), Action::Delete);
        let logged = Target {
            logged_deleted: true,
            ..MINE
        };
        assert_eq!(decide(&s, held, logged, OPEN), Action::RemoveLogged);
        let s = Settings {
            delete_on_click: false,
            ..s
        };
        assert_eq!(decide(&s, held, MINE, OPEN), Action::Nothing);
    }

    #[test]
    fn settings_default_to_vencords_and_are_read_by_name() {
        let h = Rec::default();
        assert_eq!(Settings::read(&h), Settings::default());
        let h = Rec::default()
            .with("enableDeleteOnClick", Val::Bool(false))
            .with("requireModifier", Val::Bool(true));
        let s = Settings::read(&h);
        assert!(!s.delete_on_click && s.require_modifier && s.double_click_to_edit);
    }

    #[test]
    fn a_delete_goes_to_the_messages_route_and_reports_a_refusal() {
        assert_eq!(delete_route(5, 9), "/channels/5/messages/9");
        let mut h = Rec::default();
        h.rest_answers.insert(
            "DELETE /channels/5/messages/9".into(),
            HostResponse::new(204),
        );
        assert_eq!(delete(&mut h, 5, 9), Ok(()));
        assert_eq!(h.rest_calls[0].0, "DELETE /channels/5/messages/9");
        assert!(delete(&mut h, 5, 10).is_err(), "unscripted answers are 404");
        let frame = delete_logged(5, 9);
        assert_eq!(frame.str_at(&["t"]), Some("MESSAGE_DELETE"));
        assert_eq!(frame.str_at(&["d", "id"]), Some("9"));
    }

    // The message of the clicks below, in channel 20 of guild 70, by user 1 (the user) or 2.
    const MSG: u64 = 900;

    fn plugin() -> (MessageClickActions, Arc<MessageNotes>) {
        let notes = Arc::new(MessageNotes::default());
        (MessageClickActions::with_notes(notes.clone()), notes)
    }

    fn see(p: &MessageClickActions, name: &str, d: &str) {
        let mut payload = crate::testutil::j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        assert!(p.wants(&EventKind::Dispatch { name }));
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        p.on_event(
            &mut h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn click(p: &MessageClickActions, h: &mut Rec, count: u32, backspace: bool) {
        assert!(p.wants(&EventKind::Ui {
            name: "message_click"
        }));
        p.on_event(
            h,
            Event::Ui(UiEvent::MessageClick {
                message_id: MSG,
                count,
                ctrl: false,
                shift: false,
                backspace,
            }),
        );
    }

    fn host() -> Rec {
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        h.rest_answers.insert(
            format!("DELETE /channels/20/messages/{MSG}"),
            HostResponse::new(204),
        );
        h
    }

    #[test]
    fn messages_are_noted_from_new_edited_and_loaded_ones() {
        let (p, notes) = plugin();
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"20","author":{"id":"2"},"type":19,"flags":64}"#,
        );
        let n = notes.get(MSG).unwrap();
        assert_eq!((n.channel, n.author, n.kind, n.flags), (20, 2, 19, 64));
        // An edit with only the text changes nothing it does not carry.
        see(&p, "MESSAGE_UPDATE", r#"{"id":"900","content":"x"}"#);
        assert_eq!(notes.get(MSG), Some(n));
        // A message without a channel is not kept (nothing to act on).
        see(&p, "MESSAGE_UPDATE", r#"{"id":"901","content":"x"}"#);
        assert_eq!(notes.get(901), None);
        let mut h = Rec::default();
        let mut body =
            crate::testutil::j(r#"[{"id":"902","channel_id":"21","author":{"id":"1"}}]"#);
        p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: "/channels/21/messages?limit=50",
                status: 200,
                body: &mut body,
            },
        );
        assert_eq!(notes.get(902).unwrap().author, 1);
    }

    #[test]
    fn backspace_and_a_click_deletes_your_message_through_the_host() {
        let (p, _) = plugin();
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"20","author":{"id":"1"}}"#,
        );
        let mut h = host();
        click(&p, &mut h, 1, true);
        assert_eq!(h.rest_calls.len(), 1);
        assert_eq!(
            h.rest_calls[0].0,
            format!("DELETE /channels/20/messages/{MSG}")
        );
        // Without Backspace a single click is the client's.
        let mut h = host();
        click(&p, &mut h, 1, false);
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn backspace_and_a_click_takes_a_logged_message_out_of_the_log_too() {
        // An id of its own: the marks are the process's.
        const GONE: u64 = 990_017;
        let (p, _) = plugin();
        let marks = crate::message_logger::shared_marks();
        let mut mark = crate::message_logger::Mark::default();
        (mark.channel_id, mark.deleted) = (20, true);
        marks.put(GONE, mark);
        let mut h = host();
        see(
            &p,
            "MESSAGE_CREATE",
            &format!(r#"{{"id":"{GONE}","channel_id":"20","author":{{"id":"1"}}}}"#),
        );
        p.on_event(
            &mut h,
            Event::Ui(UiEvent::MessageClick {
                message_id: GONE,
                count: 1,
                ctrl: false,
                shift: false,
                backspace: true,
            }),
        );
        assert!(h.rest_calls.is_empty(), "Discord deleted it already");
        assert_eq!(h.dispatched, [delete_logged(20, GONE)]);
        assert!(!marks.is_deleted(GONE));
    }

    #[test]
    fn another_users_message_is_not_deleted_and_an_unknown_one_is_left_alone() {
        let (p, _) = plugin();
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"20","author":{"id":"2"}}"#,
        );
        let mut h = host();
        click(&p, &mut h, 1, true);
        assert!(h.rest_calls.is_empty(), "no Manage Messages is assumed");
        let (p, _) = plugin();
        let mut h = host();
        click(&p, &mut h, 1, true);
        assert!(
            h.rest_calls.is_empty(),
            "a message never seen has no channel"
        );
    }

    #[test]
    fn a_double_click_asks_the_client_to_edit_your_message_or_reply_to_anothers() {
        let (p, _) = plugin();
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"20","author":{"id":"2"}}"#,
        );
        let mut h = host();
        click(&p, &mut h, 2, false);
        assert!(h.rest_calls.is_empty());
        assert_eq!(h.message_commands, [(MessageCommand::Reply, MSG)]);
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"901","channel_id":"20","author":{"id":"1"}}"#,
        );
        let mut h = host();
        p.on_event(
            &mut h,
            Event::Ui(UiEvent::MessageClick {
                message_id: 901,
                count: 2,
                ctrl: false,
                shift: false,
                backspace: false,
            }),
        );
        assert_eq!(h.message_commands, [(MessageCommand::Edit, 901)]);
        // A single click, or a double click with Backspace held, is no command.
        let mut h = host();
        click(&p, &mut h, 1, false);
        click(&p, &mut h, 2, true);
        assert!(h.message_commands.is_empty());
    }

    #[test]
    fn a_command_the_host_cannot_run_is_logged() {
        let (p, _) = plugin();
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"20","author":{"id":"2"}}"#,
        );
        let mut h = host();
        h.commands_refused = Some("no chat pane".into());
        click(&p, &mut h, 2, false);
        assert!(h.message_commands.is_empty());
        assert!(
            h.logs.iter().any(|l| l.contains("not run (no chat pane)")),
            "{:?}",
            h.logs
        );
    }

    /// Guild 70 of the clicks above: you (1) have the role 30, which may send but not manage;
    /// role 31, which may manage messages, is yours in the second server; a channel overwrite
    /// can take it away again.
    fn feed_server(p: &MessageClickActions, roles_of_me: &str, overwrite: &str) {
        let ready = format!(
            r#"{{"user":{{"id":"1"}},"guilds":[{{"id":"70","properties":{{"owner_id":"99"}},
            "roles":[
              {{"id":"70","name":"@everyone","position":0,"permissions":"{view_send}"}},
              {{"id":"31","name":"Mods","position":1,"permissions":"{manage}"}}],
            "channels":[{{"id":"20","type":0,"name":"general","permission_overwrites":[{overwrite}]}}]}}],
            "merged_members":[[{{"user_id":"1","roles":[{roles_of_me}]}}]]}}"#,
            view_send = (1u64 << 10) | (1 << SEND_MESSAGES),
            manage = 1u64 << MANAGE_MESSAGES,
        );
        let mut payload = crate::testutil::j(&format!(r#"{{"op":0,"t":"READY","d":{ready}}}"#));
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "READY",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn in_guild_70() -> Rec {
        let mut h = host();
        h.channel_guilds.insert(20, 70);
        h
    }

    #[test]
    fn a_moderator_deletes_other_peoples_messages_by_the_permission_model() {
        let notes = Arc::new(MessageNotes::default());
        let model = Arc::new(Permissions::default());
        let p = MessageClickActions::with_parts(notes, model);
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"20","author":{"id":"2"}}"#,
        );
        // The plugin keeps the model up itself: PermissionsViewer is not on.
        feed_server(&p, "", "");
        let mut h = in_guild_70();
        click(&p, &mut h, 1, true);
        assert!(
            h.rest_calls.is_empty(),
            "no Manage Messages: {:?}",
            h.rest_calls
        );
        feed_server(&p, r#""31""#, "");
        let mut h = in_guild_70();
        click(&p, &mut h, 1, true);
        assert_eq!(h.rest_calls.len(), 1, "the Mods role manages messages");
        // The channel takes it away again: an overwrite of that role.
        let deny = format!(
            r#"{{"id":"31","type":0,"allow":"0","deny":"{}"}}"#,
            1u64 << MANAGE_MESSAGES
        );
        feed_server(&p, r#""31""#, &deny);
        let mut h = in_guild_70();
        click(&p, &mut h, 1, true);
        assert!(h.rest_calls.is_empty());
        // A channel the model does not know allows nothing to manage.
        let mut h = host();
        h.channel_guilds.insert(20, 71);
        click(&p, &mut h, 1, true);
        assert!(h.rest_calls.is_empty());
    }

    #[test]
    fn the_owner_manages_messages_and_an_unknown_member_does_not() {
        let notes = Arc::new(MessageNotes::default());
        let model = Arc::new(Permissions::default());
        let p = MessageClickActions::with_parts(notes, model.clone());
        let mut h = host();
        h.channel_guilds.insert(20, 70);
        h.self_id = Some(99);
        feed_server(&p, "", "");
        // Whoever the server's owner is, here 99 is told by READY's `owner_id`.
        let mut ready = crate::testutil::j(
            r#"{"op":0,"t":"READY","d":{"user":{"id":"99"},"guilds":[{"id":"70","properties":{"owner_id":"99"},"roles":[{"id":"70","name":"@everyone","position":0,"permissions":"0"}],"channels":[{"id":"20","type":0}]}],"merged_members":[[{"user_id":"99","roles":[]}]]}}"#,
        );
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "READY",
                payload: &mut ready,
                extra: &mut Vec::new(),
            },
        );
        let rights = rights_in(&model, &h, 20, 99);
        assert!(rights.in_guild && rights.manage_messages && rights.send_messages);
        // A member who may not send in a channel gets no double click.
        let rights = rights_in(&model, &h, 20, 5);
        assert!(rights.in_guild && !rights.manage_messages, "unknown member");
    }

    #[test]
    fn the_permission_model_is_left_to_permissions_viewer_while_it_is_on() {
        let notes = Arc::new(MessageNotes::default());
        let model = Arc::new(Permissions::default());
        let p = MessageClickActions::with_parts(notes, model.clone());
        let mut payload = crate::testutil::j(
            r#"{"op":0,"t":"READY","d":{"user":{"id":"1"},"guilds":[{"id":"70","properties":{"owner_id":"1"},"roles":[],"channels":[]}],"merged_members":[]}}"#,
        );
        let mut h = Rec {
            self_id: Some(1),
            ..Rec::default()
        };
        h.plugins.insert("permissions_viewer".into(), true);
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: "READY",
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(model.effective(70, 1, None), None, "not fed twice");
    }

    #[test]
    fn a_user_app_interaction_is_noted_by_its_owner() {
        let (p, notes) = plugin();
        see(
            &p,
            "MESSAGE_CREATE",
            r#"{"id":"900","channel_id":"20","author":{"id":"5"},"type":20,"interaction_metadata":{"authorizing_integration_owners":{"1":"1"}}}"#,
        );
        assert_eq!(notes.get(MSG).unwrap().app_owner, Some(1));
        let mut h = host();
        click(&p, &mut h, 1, true);
        assert_eq!(h.rest_calls.len(), 1);
    }
}
