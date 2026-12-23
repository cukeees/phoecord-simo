//! PermissionFreeWill: edit a channel's permissions without the client's own limits (Vencord:
//! PermissionFreeWill).
//!
//! Ported from Vencord `src/plugins/permissionFreeWill/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; author lewisakura). Vencord patches two checks out of
//! Discord's channel permission editor: the lockout prevention ("Pretty sure you don't want to do
//! this", when a deny would take a permission from yourself) and the onboarding requirements
//! ("Making this change will make your server incompatible [...]", when a default channel of the
//! server's onboarding would no longer be visible to everyone). Both are checks of the client
//! only: Discord's API takes the overwrite either way. Its settings `lockout` and `onboarding`
//! (both on by default) say which check is bypassed.
//!
//! **The window** (task P.66). Phoenix's permission editor is drawn by the client and its checks
//! are not located, so the editor is a window of the plugin's: "Edit Permissions" in a channel's
//! menu ([`MenuKind::Channel`]) reads the channel and its server and lists, on the left,
//! @everyone, the server's roles (highest first, a • after those with an overwrite) and the
//! members with an overwrite; on the right, every permission of the one picked, each a line that
//! a click turns from "inherit" (–) to "allow" (✓, green) to "deny" (✕, red) and back. "Save"
//! sends the overwrite (`PUT /channels/{id}/permissions/{overwrite}`), "Remove Overwrite" drops
//! it (`DELETE`), and a member without an overwrite is added by id. Nothing is checked before a
//! save when both settings are on (Vencord's default); with `lockout` off a save that would deny
//! you View Channel, Manage Channels or Manage Permissions (through @everyone, one of your roles
//! or yourself; not when you own the server or are an administrator) is held once with the
//! client's warning, and with `onboarding` off a save that would hide a default channel of the
//! server's onboarding from @everyone is held once with its warning; "Save" again sends it.
//!
//! Not ported: the bypass inside the client's own permission editor (not located; the window
//! stands in for it), and the editor's permission groups and descriptions (the window lists
//! them flat, in Discord's bit order).

use crate::permissions_viewer::{known_bits, permission_label};
use phoecord_core::{
    ButtonTone, CloseReason, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal,
    ModalButton, ModalItem, Plugin, UiEvent, Val, Verdict,
};
use std::sync::{Mutex, MutexGuard};

const PLUGIN_ID: &str = "permission_free_will";
/// The channel menu's entry, and the window it opens.
const MENU: &str = "permission_free_will";
const WINDOW: &str = "permission_free_will";
/// The window's field and buttons.
const FIELD_USER: &str = "user";
const SAVE: &str = "save";
const ADD: &str = "add";
const REMOVE: &str = "remove";
const CLOSE: &str = "close";
/// The actions of the window's lines: a holder on the left, a permission on the right.
const PICK: &str = "pick:";
const PERM: &str = "perm:";

/// Discord's permission bits the client's lockout check guards.
const ADMINISTRATOR: u64 = 1 << 3;
const MANAGE_CHANNELS: u64 = 1 << 4;
const VIEW_CHANNEL: u64 = 1 << 10;
const MANAGE_ROLES: u64 = 1 << 28;
const LOCKOUT_BITS: u64 = VIEW_CHANNEL | MANAGE_CHANNELS | MANAGE_ROLES;

/// The most members with an overwrite whose names are asked for when the window opens.
const NAMED_MEMBERS: usize = 25;

/// The dots of the permission lines.
const ALLOW_COLOR: u32 = 0x23A55A;
const DENY_COLOR: u32 = 0xF23F43;

/// Who an overwrite is for: a role (`0` on the API) or a member (`1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Role,
    Member,
}

impl Kind {
    fn api(self) -> i64 {
        match self {
            Kind::Role => 0,
            Kind::Member => 1,
        }
    }

    fn tag(self) -> &'static str {
        match self {
            Kind::Role => "role",
            Kind::Member => "member",
        }
    }

    fn from_tag(tag: &str) -> Option<Kind> {
        match tag {
            "role" => Some(Kind::Role),
            "member" => Some(Kind::Member),
            _ => None,
        }
    }
}

/// One permission overwrite of the channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overwrite {
    pub id: u64,
    pub kind: Kind,
    pub allow: u64,
    pub deny: u64,
}

/// A permission's state in an overwrite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Inherit,
    Allow,
    Deny,
}

/// The state of `bit` in `(allow, deny)`.
pub fn state_of(allow: u64, deny: u64, bit: u8) -> State {
    let m = 1u64 << bit;
    if allow & m != 0 {
        State::Allow
    } else if deny & m != 0 {
        State::Deny
    } else {
        State::Inherit
    }
}

/// `(allow, deny)` with `bit` moved on by one click: inherit → allow → deny → inherit.
pub fn cycle(allow: u64, deny: u64, bit: u8) -> (u64, u64) {
    let m = 1u64 << bit;
    match state_of(allow, deny, bit) {
        State::Inherit => (allow | m, deny & !m),
        State::Allow => (allow & !m, deny | m),
        State::Deny => (allow & !m, deny & !m),
    }
}

/// A permission set: a decimal string on the API.
fn mask(v: Option<&Val>) -> u64 {
    v.and_then(Val::snowflake).unwrap_or(0)
}

/// The overwrites of a channel object.
pub fn overwrites_of(channel: &Val) -> Vec<Overwrite> {
    channel
        .get("permission_overwrites")
        .map(Val::as_list)
        .unwrap_or_default()
        .iter()
        .filter_map(|o| {
            let id = o.id_at(&["id"])?;
            let kind = match o.get("type").and_then(Val::as_i64).or_else(|| {
                o.str_at(&["type"])
                    .map(|t| if t == "member" { 1 } else { 0 })
            })? {
                1 => Kind::Member,
                _ => Kind::Role,
            };
            Some(Overwrite {
                id,
                kind,
                allow: mask(o.get("allow")),
                deny: mask(o.get("deny")),
            })
        })
        .collect()
}

/// A role of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub id: u64,
    pub name: String,
    pub position: i64,
    pub color: Option<u32>,
    pub permissions: u64,
}

/// The roles of a guild object (`GET /guilds/{id}`), highest first, @everyone last.
pub fn roles_of(guild: &Val, guild_id: u64) -> Vec<Role> {
    let mut roles: Vec<Role> = guild
        .get("roles")
        .map(Val::as_list)
        .unwrap_or_default()
        .iter()
        .filter_map(|r| {
            let id = r.id_at(&["id"])?;
            let color = r
                .get("color")
                .and_then(Val::as_i64)
                .filter(|c| *c > 0)
                .map(|c| c as u32);
            Some(Role {
                id,
                name: r.str_at(&["name"]).unwrap_or_default().to_string(),
                position: r.get("position").and_then(Val::as_i64).unwrap_or(0),
                color,
                permissions: mask(r.get("permissions")),
            })
        })
        .collect();
    roles.sort_by(|a, b| {
        (a.id == guild_id)
            .cmp(&(b.id == guild_id))
            .then(b.position.cmp(&a.position))
            .then(a.id.cmp(&b.id))
    });
    roles
}

/// Who you are in the server, for the lockout check.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Me {
    pub id: u64,
    pub roles: Vec<u64>,
    /// The owner, or a role with Administrator: no overwrite locks them out.
    pub exempt: bool,
}

/// Whether saving `(allow, deny)` for `who` would newly deny you one of the permissions the
/// client's lockout check guards ([`LOCKOUT_BITS`]).
pub fn locks_out(me: &Me, guild: u64, who: (Kind, u64), before: (u64, u64), deny: u64) -> bool {
    if me.exempt {
        return false;
    }
    let applies = match who {
        (Kind::Role, id) => id == guild || me.roles.contains(&id),
        (Kind::Member, id) => id == me.id,
    };
    let newly = deny & !before.1 & LOCKOUT_BITS;
    applies && newly != 0
}

/// Whether saving `deny` for @everyone would hide `channel`, a default channel of the server's
/// onboarding (`GET /guilds/{id}/onboarding`), from everyone.
pub fn breaks_onboarding(onboarding: &Val, channel: u64, before_deny: u64, deny: u64) -> bool {
    if onboarding.get("enabled").and_then(Val::as_bool) != Some(true) {
        return false;
    }
    if deny & VIEW_CHANNEL == 0 || before_deny & VIEW_CHANNEL != 0 {
        return false;
    }
    let listed = |v: &Val| v.as_list().iter().any(|c| c.snowflake() == Some(channel));
    onboarding.get("default_channel_ids").is_some_and(listed)
}

/// What the window shows and edits.
struct Window {
    channel: u64,
    guild: u64,
    name: String,
    roles: Vec<Role>,
    /// The channel's overwrites as Discord has them.
    overwrites: Vec<Overwrite>,
    /// Members with an overwrite (or added by id), with their names.
    members: Vec<(u64, String)>,
    me: Me,
    picked: (Kind, u64),
    /// The picked holder's `(allow, deny)` as edited.
    draft: (u64, u64),
    /// The id typed in the field.
    typed: String,
    /// A save held once by a warning: the next "Save" sends it.
    warned: bool,
    /// A line under the title: what the last action came to.
    note: Option<(String, bool)>,
}

impl Window {
    fn saved(&self, who: (Kind, u64)) -> Option<Overwrite> {
        self.overwrites
            .iter()
            .copied()
            .find(|o| (o.kind, o.id) == who)
    }

    fn saved_pair(&self, who: (Kind, u64)) -> (u64, u64) {
        self.saved(who).map_or((0, 0), |o| (o.allow, o.deny))
    }

    fn pick(&mut self, who: (Kind, u64)) {
        self.picked = who;
        self.draft = self.saved_pair(who);
        self.warned = false;
    }
}

pub struct PermissionFreeWill {
    manifest: Manifest,
    window: Mutex<Option<Window>>,
}

impl PermissionFreeWill {
    pub fn new() -> PermissionFreeWill {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "PermissionFreeWill",
            env!("CARGO_PKG_VERSION"),
            "Disables the client-side restrictions for channel permission management.",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["lewisakura".into()];
        m.vencord = Some("PermissionFreeWill".into());
        m.menu = vec![
            MenuEntry::new(MENU, "pfw-menu")
                .with_icon("ShieldLock")
                .in_menu(MenuKind::Channel),
        ];
        PermissionFreeWill {
            manifest: m,
            window: Mutex::new(None),
        }
    }

    fn window(&self) -> MutexGuard<'_, Option<Window>> {
        self.window.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The channel menu's entry: read the channel and its server, then show the window.
    fn open(&self, host: &mut dyn Host, channel: u64, guild: Option<u64>) {
        let title = host.t("pfw-menu", &[]);
        match load(host, channel, guild) {
            Ok(w) => self.show(host, w),
            Err(key) => {
                let body = host.t(key, &[]);
                host.notify(&title, &body);
            }
        }
    }

    fn show(&self, host: &mut dyn Host, w: Window) {
        let modal = render(host, &w);
        match host.open_modal(modal) {
            Ok(()) => *self.window() = Some(w),
            Err(e) => {
                host.log(&format!("permission_free_will: no window ({e})"));
                let title = host.t("pfw-menu", &[]);
                let body = host.t("pfw-no-window", &[]);
                host.notify(&title, &body);
                *self.window() = None;
            }
        }
    }

    fn typed(&self, value: &str) {
        if let Some(w) = self.window().as_mut() {
            w.typed = value.trim().to_string();
        }
    }

    fn act(&self, host: &mut dyn Host, action: &str) {
        let Some(mut w) = self.window().take() else {
            return;
        };
        if action == CLOSE {
            host.close_modal(WINDOW);
            return;
        }
        if let Some(rest) = action.strip_prefix(PICK) {
            if let Some((tag, id)) = rest.split_once(':')
                && let (Some(kind), Ok(id)) = (Kind::from_tag(tag), id.parse())
            {
                w.pick((kind, id));
                w.note = None;
            }
        } else if let Some(bit) = action.strip_prefix(PERM) {
            if let Ok(bit) = bit.parse::<u8>()
                && bit < 64
            {
                w.draft = cycle(w.draft.0, w.draft.1, bit);
                w.warned = false;
                w.note = None;
            }
        } else if action == ADD {
            add_member(host, &mut w);
        } else if action == SAVE {
            save(host, &mut w);
        } else if action == REMOVE {
            remove(host, &mut w);
        }
        self.show(host, w);
    }
}

impl Default for PermissionFreeWill {
    fn default() -> Self {
        Self::new()
    }
}

/// A member's name in the server: nickname, display name, user name, else the id.
fn member_name(host: &mut dyn Host, guild: u64, user: u64) -> String {
    match host.rest("GET", &format!("/guilds/{guild}/members/{user}"), None) {
        Ok(r) if r.status == 200 => r
            .body
            .as_ref()
            .and_then(|m| {
                m.str_at(&["nick"])
                    .or_else(|| m.str_at(&["user", "global_name"]))
                    .or_else(|| m.str_at(&["user", "username"]))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| user.to_string()),
        _ => user.to_string(),
    }
}

/// The channel, its server's roles, the members with an overwrite and you; the error is the
/// key of the notification that says why the window does not open.
fn load(host: &mut dyn Host, channel: u64, guild: Option<u64>) -> Result<Window, &'static str> {
    let c = match host.rest("GET", &format!("/channels/{channel}"), None) {
        Ok(r) if r.status == 200 => r.body.unwrap_or_else(Val::map),
        Ok(r) if r.status == 403 => return Err("pfw-no-access"),
        Ok(_) | Err(_) => return Err("pfw-no-channel"),
    };
    let Some(guild) = c.id_at(&["guild_id"]).or(guild) else {
        return Err("pfw-not-a-server");
    };
    let g = match host.rest("GET", &format!("/guilds/{guild}"), None) {
        Ok(r) if r.status == 200 => r.body.unwrap_or_else(Val::map),
        _ => return Err("pfw-no-server"),
    };
    let roles = roles_of(&g, guild);
    let overwrites = overwrites_of(&c);
    let me_id = host.self_id().unwrap_or(0);
    let my_roles: Vec<u64> =
        match host.rest("GET", &format!("/guilds/{guild}/members/{me_id}"), None) {
            Ok(r) if r.status == 200 => r
                .body
                .as_ref()
                .and_then(|m| m.get("roles"))
                .map(|l| l.as_list().iter().filter_map(Val::snowflake).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
    let admin = roles
        .iter()
        .filter(|r| r.id == guild || my_roles.contains(&r.id))
        .any(|r| r.permissions & ADMINISTRATOR != 0);
    let me = Me {
        id: me_id,
        exempt: admin || g.id_at(&["owner_id"]).is_some_and(|o| o == me_id),
        roles: my_roles,
    };
    let members = overwrites
        .iter()
        .filter(|o| o.kind == Kind::Member)
        .take(NAMED_MEMBERS)
        .map(|o| o.id)
        .collect::<Vec<_>>()
        .into_iter()
        .map(|id| (id, member_name(host, guild, id)))
        .collect();
    let name = c.str_at(&["name"]).unwrap_or_default().to_string();
    let mut w = Window {
        channel,
        guild,
        name,
        roles,
        overwrites,
        members,
        me,
        picked: (Kind::Role, guild),
        draft: (0, 0),
        typed: String::new(),
        warned: false,
        note: None,
    };
    w.pick((Kind::Role, guild));
    Ok(w)
}

/// "Add Member": the id typed in the field becomes a holder to edit.
fn add_member(host: &mut dyn Host, w: &mut Window) {
    let Ok(id) = w.typed.parse::<u64>() else {
        w.note = Some((host.t("pfw-bad-id", &[]), true));
        return;
    };
    if !w.members.iter().any(|(m, _)| *m == id) {
        let name = member_name(host, w.guild, id);
        w.members.push((id, name));
    }
    w.pick((Kind::Member, id));
    w.note = None;
}

/// "Save": the checks the settings turn back on, then the overwrite.
fn save(host: &mut dyn Host, w: &mut Window) {
    let before = w.saved_pair(w.picked);
    let (allow, deny) = w.draft;
    if w.saved(w.picked).is_some() && before == w.draft {
        w.note = Some((host.t("pfw-unchanged", &[]), false));
        return;
    }
    let bypass = |key| host.setting(key).and_then(|v| v.as_bool()).unwrap_or(true);
    if !w.warned {
        if !bypass("lockout") && locks_out(&w.me, w.guild, w.picked, before, deny) {
            w.warned = true;
            w.note = Some((host.t("pfw-lockout-warning", &[]), true));
            return;
        }
        if !bypass("onboarding") && w.picked == (Kind::Role, w.guild) {
            let route = format!("/guilds/{}/onboarding", w.guild);
            let onboarding = match host.rest("GET", &route, None) {
                Ok(r) if r.status == 200 => r.body.unwrap_or_else(Val::map),
                _ => Val::map(),
            };
            if breaks_onboarding(&onboarding, w.channel, before.1, deny) {
                w.warned = true;
                w.note = Some((host.t("pfw-onboarding-warning", &[]), true));
                return;
            }
        }
    }
    let (kind, id) = w.picked;
    let mut body = Val::map();
    body.set("type", Val::Int(kind.api()));
    body.set("allow", Val::Str(allow.to_string()));
    body.set("deny", Val::Str(deny.to_string()));
    let route = format!("/channels/{}/permissions/{id}", w.channel);
    w.warned = false;
    match host.rest("PUT", &route, Some(&body)) {
        Ok(r) if (200..300).contains(&r.status) => {
            w.overwrites.retain(|o| (o.kind, o.id) != (kind, id));
            w.overwrites.push(Overwrite {
                id,
                kind,
                allow,
                deny,
            });
            w.note = Some((host.t("pfw-saved", &[]), false));
        }
        Ok(r) => w.note = Some((refused(host, r.status), true)),
        Err(e) => w.note = Some((host.t("pfw-failed", &[("error", &e)]), true)),
    }
}

/// "Remove Overwrite": the picked holder's overwrite is dropped.
fn remove(host: &mut dyn Host, w: &mut Window) {
    let (kind, id) = w.picked;
    if w.saved(w.picked).is_none() {
        w.draft = (0, 0);
        w.note = Some((host.t("pfw-no-overwrite", &[]), false));
        return;
    }
    let route = format!("/channels/{}/permissions/{id}", w.channel);
    match host.rest("DELETE", &route, None) {
        Ok(r) if (200..300).contains(&r.status) => {
            w.overwrites.retain(|o| (o.kind, o.id) != (kind, id));
            w.draft = (0, 0);
            w.warned = false;
            w.note = Some((host.t("pfw-removed", &[]), false));
        }
        Ok(r) => w.note = Some((refused(host, r.status), true)),
        Err(e) => w.note = Some((host.t("pfw-failed", &[("error", &e)]), true)),
    }
}

fn refused(host: &dyn Host, status: u16) -> String {
    if status == 403 {
        host.t("pfw-no-permission", &[])
    } else {
        host.t("pfw-refused", &[("status", &status.to_string())])
    }
}

/// The window for `w`.
fn render(host: &dyn Host, w: &Window) -> Modal {
    let channel = if w.name.is_empty() {
        w.channel.to_string()
    } else {
        format!("#{}", w.name)
    };
    let mut modal = Modal::new(WINDOW, host.t("pfw-title", &[("channel", &channel)]));
    for r in &w.roles {
        let has = w.saved((Kind::Role, r.id)).is_some();
        let name = if r.id == w.guild {
            "@everyone".to_string()
        } else {
            r.name.clone()
        };
        let label = if has { format!("{name} •") } else { name };
        modal = modal.with_side(ModalItem::Entry {
            action: format!("{PICK}{}:{}", Kind::Role.tag(), r.id),
            label,
            color: r.color,
            icon: None,
            selected: w.picked == (Kind::Role, r.id),
        });
    }
    for (id, name) in &w.members {
        let has = w.saved((Kind::Member, *id)).is_some();
        let label = if has {
            format!("@{name} •")
        } else {
            format!("@{name}")
        };
        modal = modal.with_side(ModalItem::Entry {
            action: format!("{PICK}{}:{id}", Kind::Member.tag()),
            label,
            color: None,
            icon: None,
            selected: w.picked == (Kind::Member, *id),
        });
    }
    let free = |key| host.setting(key).and_then(|v| v.as_bool()).unwrap_or(true);
    let explain = if free("lockout") && free("onboarding") {
        "pfw-explain"
    } else {
        "pfw-explain-checks"
    };
    modal = modal.with(ModalItem::Muted(host.t(explain, &[])));
    match &w.note {
        Some((text, true)) => modal = modal.with(ModalItem::Alert(text.clone())),
        Some((text, false)) => modal = modal.text(text.clone()),
        None => {}
    }
    modal = modal.field(FIELD_USER, host.t("pfw-field-user", &[]));
    for bit in known_bits() {
        let (mark, color) = match state_of(w.draft.0, w.draft.1, bit) {
            State::Allow => ("✓", Some(ALLOW_COLOR)),
            State::Deny => ("✕", Some(DENY_COLOR)),
            State::Inherit => ("–", None),
        };
        modal = modal.with(ModalItem::Entry {
            action: format!("{PERM}{bit}"),
            label: format!("{mark} {}", permission_label(host, bit)),
            color,
            icon: None,
            selected: false,
        });
    }
    let save = if w.warned {
        "pfw-save-anyway"
    } else {
        "pfw-save"
    };
    modal
        .button(
            ModalButton::new(SAVE, host.t(save, &[]))
                .tone(if w.warned {
                    ButtonTone::Danger
                } else {
                    ButtonTone::Primary
                })
                .keep_open(),
        )
        .button(ModalButton::new(ADD, host.t("pfw-add-member", &[])).keep_open())
        .button(
            ModalButton::new(REMOVE, host.t("pfw-remove", &[]))
                .tone(ButtonTone::Danger)
                .keep_open(),
        )
        .button(ModalButton::new(CLOSE, host.t("pfw-close", &[])).tone(ButtonTone::Corner))
}

impl Plugin for PermissionFreeWill {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(
            event,
            EventKind::Ui { name } if matches!(
                *name,
                "channel_menu_action" | "modal_field" | "modal_action" | "modal_closed"
            )
        )
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU,
                channel_id,
                guild_id,
            }) => self.open(host, channel_id, guild_id),
            Event::Ui(UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD_USER,
                value,
            }) => self.typed(value),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.act(host, action),
            // Every click draws the window again; the one it replaces is not the user closing it.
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
    use crate::testutil::Rec;

    const GUILD: u64 = 100;
    const CHANNEL: u64 = 200;
    const ME: u64 = 7;
    const MOD: u64 = 300;
    const OTHER: u64 = 301;

    fn host() -> Rec {
        let mut h = Rec::default()
            .answer(
                "GET",
                "/channels/200",
                200,
                r#"{"id":"200","guild_id":"100","name":"general","permission_overwrites":[
                    {"id":"100","type":0,"allow":"0","deny":"2048"},
                    {"id":"300","type":0,"allow":"8192","deny":"0"},
                    {"id":"55","type":1,"allow":"1024","deny":"0"}]}"#,
            )
            .answer(
                "GET",
                "/guilds/100",
                200,
                r#"{"id":"100","owner_id":"1","roles":[
                    {"id":"100","name":"@everyone","position":0,"color":0,"permissions":"1024"},
                    {"id":"301","name":"Helper","position":1,"color":3447003,"permissions":"0"},
                    {"id":"300","name":"Mod","position":2,"color":0,"permissions":"0"}]}"#,
            )
            .answer("GET", "/guilds/100/members/7", 200, r#"{"roles":["301"]}"#)
            .answer(
                "GET",
                "/guilds/100/members/55",
                200,
                r#"{"nick":"Kit","user":{"username":"kit"}}"#,
            );
        h.self_id = Some(ME);
        h.draws_modals = true;
        h
    }

    fn open(p: &PermissionFreeWill, h: &mut Rec) {
        p.on_event(
            h,
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU,
                channel_id: CHANNEL,
                guild_id: Some(GUILD),
            }),
        );
    }

    fn click(p: &PermissionFreeWill, h: &mut Rec, action: &str) {
        p.on_event(
            h,
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }),
        );
    }

    fn side(m: &Modal) -> Vec<(String, bool)> {
        m.side
            .iter()
            .filter_map(|i| match i {
                ModalItem::Entry {
                    label, selected, ..
                } => Some((label.clone(), *selected)),
                _ => None,
            })
            .collect()
    }

    fn line(m: &Modal, bit: u8) -> String {
        let action = format!("{PERM}{bit}");
        m.body
            .iter()
            .find_map(|i| match i {
                ModalItem::Entry {
                    action: a, label, ..
                } if *a == action => Some(label.clone()),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn a_click_cycles_inherit_allow_deny() {
        let (a, d) = cycle(0, 0, 3);
        assert_eq!((a, d), (8, 0));
        assert_eq!(state_of(a, d, 3), State::Allow);
        let (a, d) = cycle(a, d, 3);
        assert_eq!((a, d), (0, 8));
        let (a, d) = cycle(a, d, 3);
        assert_eq!((a, d), (0, 0));
        assert_eq!(state_of(1, 0, 3), State::Inherit);
    }

    #[test]
    fn the_window_lists_roles_highest_first_everyone_last_then_members() {
        let p = PermissionFreeWill::new();
        let mut h = host();
        open(&p, &mut h);
        let m = h.modals.last().unwrap();
        assert_eq!(m.title, "Permissions of #general");
        assert_eq!(
            side(m),
            vec![
                ("Mod •".to_string(), false),
                ("Helper".to_string(), false),
                ("@everyone •".to_string(), true),
                ("@Kit •".to_string(), false),
            ]
        );
        // @everyone denies Send Messages (bit 11) and leaves View Channel (bit 10) as it is.
        assert!(line(m, 11).starts_with("✕ "));
        assert!(line(m, 10).starts_with("– "));
    }

    #[test]
    fn save_puts_the_edited_overwrite_with_no_checks_by_default() {
        let p = PermissionFreeWill::new();
        let mut h = host().answer("PUT", "/channels/200/permissions/100", 204, "null");
        open(&p, &mut h);
        // Deny View Channel to @everyone: a lockout for you and nothing stops it.
        click(&p, &mut h, "perm:10");
        click(&p, &mut h, "perm:10");
        click(&p, &mut h, SAVE);
        let (call, body) = h.rest_calls.last().unwrap();
        assert_eq!(call, "PUT /channels/200/permissions/100");
        let body = body.as_ref().unwrap();
        assert_eq!(body.str_at(&["deny"]), Some("3072"));
        assert_eq!(body.str_at(&["allow"]), Some("0"));
        assert_eq!(body.get("type").and_then(Val::as_i64), Some(0));
        assert!(
            h.modals
                .last()
                .unwrap()
                .body
                .contains(&ModalItem::Text("Saved.".into()))
        );
    }

    #[test]
    fn with_lockout_off_a_save_that_locks_you_out_is_held_once() {
        let p = PermissionFreeWill::new();
        let mut h = host().with("lockout", Val::Bool(false)).answer(
            "PUT",
            "/channels/200/permissions/301",
            204,
            "null",
        );
        open(&p, &mut h);
        // Helper is one of your roles: denying it Manage Permissions (bit 28) locks you out.
        click(&p, &mut h, &format!("{PICK}role:{OTHER}"));
        click(&p, &mut h, "perm:28");
        click(&p, &mut h, "perm:28");
        click(&p, &mut h, SAVE);
        assert!(!h.rest_calls.iter().any(|(c, _)| c.starts_with("PUT")));
        let m = h.modals.last().unwrap();
        assert!(matches!(&m.body[1], ModalItem::Alert(t) if t.starts_with("Pretty sure")));
        assert_eq!(m.buttons[0].label, "Save Anyway");
        click(&p, &mut h, SAVE);
        assert!(
            h.rest_calls
                .iter()
                .any(|(c, _)| c == "PUT /channels/200/permissions/301")
        );
    }

    #[test]
    fn the_lockout_check_spares_other_roles_owners_and_administrators() {
        let me = Me {
            id: ME,
            roles: vec![OTHER],
            exempt: false,
        };
        let deny_view = VIEW_CHANNEL;
        assert!(locks_out(
            &me,
            GUILD,
            (Kind::Role, GUILD),
            (0, 0),
            deny_view
        ));
        assert!(locks_out(&me, GUILD, (Kind::Member, ME), (0, 0), deny_view));
        assert!(!locks_out(&me, GUILD, (Kind::Role, MOD), (0, 0), deny_view));
        // Already denied before: nothing new is taken.
        assert!(!locks_out(
            &me,
            GUILD,
            (Kind::Role, GUILD),
            (0, deny_view),
            deny_view
        ));
        // Send Messages is not guarded.
        assert!(!locks_out(&me, GUILD, (Kind::Role, GUILD), (0, 0), 1 << 11));
        let owner = Me { exempt: true, ..me };
        assert!(!locks_out(
            &owner,
            GUILD,
            (Kind::Role, GUILD),
            (0, 0),
            deny_view
        ));
    }

    #[test]
    fn with_onboarding_off_hiding_a_default_channel_is_held_once() {
        let p = PermissionFreeWill::new();
        let mut h = host()
            .with("onboarding", Val::Bool(false))
            .answer(
                "GET",
                "/guilds/100/onboarding",
                200,
                r#"{"enabled":true,"default_channel_ids":["200"]}"#,
            )
            .answer("PUT", "/channels/200/permissions/100", 204, "null");
        open(&p, &mut h);
        click(&p, &mut h, "perm:10");
        click(&p, &mut h, "perm:10");
        click(&p, &mut h, SAVE);
        let m = h.modals.last().unwrap();
        assert!(matches!(&m.body[1], ModalItem::Alert(t) if t.contains("onboarding")));
        assert!(!h.rest_calls.iter().any(|(c, _)| c.starts_with("PUT")));
        click(&p, &mut h, SAVE);
        assert!(h.rest_calls.iter().any(|(c, _)| c.starts_with("PUT")));
    }

    #[test]
    fn onboarding_only_matters_when_enabled_and_the_channel_is_a_default() {
        let on = crate::testutil::j(r#"{"enabled":true,"default_channel_ids":["200"]}"#);
        let off = crate::testutil::j(r#"{"enabled":false,"default_channel_ids":["200"]}"#);
        let other = crate::testutil::j(r#"{"enabled":true,"default_channel_ids":["9"]}"#);
        assert!(breaks_onboarding(&on, CHANNEL, 0, VIEW_CHANNEL));
        assert!(!breaks_onboarding(&off, CHANNEL, 0, VIEW_CHANNEL));
        assert!(!breaks_onboarding(&other, CHANNEL, 0, VIEW_CHANNEL));
        assert!(!breaks_onboarding(&on, CHANNEL, VIEW_CHANNEL, VIEW_CHANNEL));
        assert!(!breaks_onboarding(&on, CHANNEL, 0, 1 << 11));
    }

    #[test]
    fn a_member_is_added_by_id_and_an_overwrite_removed() {
        let p = PermissionFreeWill::new();
        let mut h = host()
            .answer(
                "GET",
                "/guilds/100/members/88",
                200,
                r#"{"user":{"username":"ann","global_name":"Ann"}}"#,
            )
            .answer("DELETE", "/channels/200/permissions/300", 204, "null");
        open(&p, &mut h);
        click(&p, &mut h, ADD);
        assert!(matches!(
            &h.modals.last().unwrap().body[1],
            ModalItem::Alert(_)
        ));
        p.on_event(
            &mut h,
            Event::Ui(UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD_USER,
                value: " 88 ",
            }),
        );
        click(&p, &mut h, ADD);
        let s = side(h.modals.last().unwrap());
        assert_eq!(s.last().unwrap(), &("@Ann".to_string(), true));
        click(&p, &mut h, &format!("{PICK}role:{MOD}"));
        click(&p, &mut h, REMOVE);
        assert!(
            h.rest_calls
                .iter()
                .any(|(c, _)| c == "DELETE /channels/200/permissions/300")
        );
        let m = h.modals.last().unwrap();
        assert_eq!(side(m)[0], ("Mod".to_string(), true));
        assert!(line(m, 13).starts_with("– "));
    }

    #[test]
    fn refusals_are_told_and_a_closed_window_ignores_late_clicks() {
        let p = PermissionFreeWill::new();
        let mut h = host().answer("PUT", "/channels/200/permissions/100", 403, "{}");
        open(&p, &mut h);
        click(&p, &mut h, "perm:6");
        click(&p, &mut h, SAVE);
        assert!(
            matches!(&h.modals.last().unwrap().body[1], ModalItem::Alert(t) if t.contains("403"))
        );
        p.on_event(
            &mut h,
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Escape,
            }),
        );
        let shown = h.modals.len();
        click(&p, &mut h, SAVE);
        assert_eq!(h.modals.len(), shown);
    }

    /// The host says the old window was replaced each time a click draws it again.
    #[test]
    fn the_window_goes_on_after_it_is_drawn_again() {
        let p = PermissionFreeWill::new();
        let mut h = host();
        open(&p, &mut h);
        for shown in 2..5 {
            click(&p, &mut h, "perm:13");
            assert_eq!(h.modals.len(), shown);
            p.on_event(
                &mut h,
                Event::Ui(UiEvent::ModalClosed {
                    modal: WINDOW,
                    reason: CloseReason::Replaced,
                }),
            );
        }
    }

    #[test]
    fn a_dm_or_an_unreadable_channel_is_a_notification() {
        let p = PermissionFreeWill::new();
        let mut h = Rec::default().answer("GET", "/channels/5", 200, r#"{"id":"5","type":1}"#);
        h.draws_modals = true;
        p.on_event(
            &mut h,
            Event::Ui(UiEvent::ChannelMenuAction {
                entry: MENU,
                channel_id: 5,
                guild_id: None,
            }),
        );
        assert!(h.modals.is_empty());
        assert_eq!(h.notes[0].1, "Only server channels have permissions.");
    }

    #[test]
    fn the_window_is_in_russian_with_the_permission_names() {
        let p = PermissionFreeWill::new();
        let mut h = host();
        h.lang = "ru";
        open(&p, &mut h);
        let m = h.modals.last().unwrap();
        assert_eq!(m.title, "Права #general");
        assert_eq!(line(m, 10), "– Просматривать канал");
    }
}
