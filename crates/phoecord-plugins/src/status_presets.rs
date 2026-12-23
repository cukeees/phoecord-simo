//! StatusPresets: keep custom statuses and set one again later (Equicord: StatusPresets).
//!
//! After Equicord `src/equicordplugins/statusPresets/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2022 Vendicated and contributors; author iamme): a "Keep" button in the custom status dialog
//! remembers its text, emoji and "Clear after", and a submenu sets or deletes one. Here:
//!
//! - your own right-click menu has "Status presets…": a window with the presets (a click sets
//!   one), "Keep my current status", which keeps what Discord's own dialog set last, and a mode
//!   that deletes what is clicked;
//! - `/phoecord status action:list | set | save | delete`; `save` with only a name keeps the
//!   current status, with `text`, `emoji`, `clear` or `state` it makes one from those.
//!
//! The client itself keeps no old statuses (2.0.101989, 2.0.102113): its settings hold one
//! `CustomStatus` (`text`, `emoji_id`, `emoji_name`, `expires_at_ms`, `created_at_ms`, `label`).
//!
//! **What is written.** The status is `PreloadedUserSettings.status` (field 11) of
//! `/users/@me/settings-proto/1`, which the client itself writes. Discord replaces whole top-level
//! fields, so an upload could undo a change made meanwhile. Hence: the settings are read first, only
//! field 11 is sent back, with everything of it this plugin does not set copied byte for byte
//! (`show_current_game`, fields of later versions), and with `required_data_version` set to the
//! version just read: when anything was saved in between, Discord discards the upload
//! (`out_of_date`) and the plugin starts over from the new settings. Settings that do not parse
//! or tell no version are not written at all. Field numbers as published in
//! dolfies/discord-protos (MIT).
//!
//! The presets are this computer's (both accounts see them), at most [`MAX_PRESETS`]; a preset is
//! set on, and kept from, the account whose menu or chat it was asked in. Setting
//! (`[plugins.status_presets]`): `keepState` (`true`), whether "Keep my current status" keeps
//! online, idle, do not disturb or invisible too.

use crate::commands::{Invocation, Kept, Subcommand, invocation, is_interaction, kept_answer};
use crate::state::Shared;
use crate::volume_booster::{base64, proto};
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Modal, ModalButton,
    ModalItem, Plugin, UiEvent, Val, Verdict,
};

const PLUGIN_ID: &str = "status_presets";
pub const ID: &str = PLUGIN_ID;
/// The entry of your own user menu; [`crate::menu_gate`] leaves it out of other people's.
pub const MENU: &str = "status_presets";
const WINDOW: &str = "status_presets";
const FIELD_NAME: &str = "name";
const KEEP: &str = "keep";
const DELETE_MODE: &str = "delete_mode";
const LIST_MODE: &str = "list_mode";
const CLOSE: &str = "close";

const ROUTE: &str = "/users/@me/settings-proto/1";
const KV_PRESETS: &str = "presets";
pub const MAX_PRESETS: usize = 50;
const MAX_NAME: usize = 64;
/// Discord's own limit of a custom status.
const MAX_TEXT: usize = 128;
/// 30 days, in minutes.
const MAX_CLEAR: i64 = 30 * 24 * 60;
/// How often a write is started over because the settings changed meanwhile.
const TRIES: usize = 3;

/// `PreloadedUserSettings.versions` and its `data_version`.
const VERSIONS: u64 = 1;
const DATA_VERSION: u64 = 3;
/// `PreloadedUserSettings.status`.
const STATUS: u64 = 11;
const FIXED64: u64 = 1;

/// The online states Discord's settings hold.
const STATES: [&str; 4] = ["online", "idle", "dnd", "invisible"];

/// When a status goes away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Clear {
    #[default]
    Never,
    /// At the next local midnight, Discord's "Today".
    Today,
    Minutes(i64),
}

impl Clear {
    fn to_int(self) -> i64 {
        match self {
            Clear::Never => 0,
            Clear::Today => -1,
            Clear::Minutes(n) => n,
        }
    }

    fn from_int(n: i64) -> Clear {
        match n {
            -1 => Clear::Today,
            n if n > 0 => Clear::Minutes(n.min(MAX_CLEAR)),
            _ => Clear::Never,
        }
    }

    /// `30m`, `4h`, `2d`, `today`, `never`.
    fn parse(s: &str) -> Option<Clear> {
        let s = s.trim().to_lowercase();
        match s.as_str() {
            "never" | "no" => return Some(Clear::Never),
            "today" => return Some(Clear::Today),
            _ => {}
        }
        let unit = match s.chars().last()? {
            'm' => 1,
            'h' => 60,
            'd' => 24 * 60,
            _ => return None,
        };
        let n: i64 = s[..s.len() - 1].trim().parse().ok()?;
        let minutes = n.checked_mul(unit)?;
        (1..=MAX_CLEAR)
            .contains(&minutes)
            .then_some(Clear::Minutes(minutes))
    }

    /// `expires_at_ms` for a status set at `now` (ms); 0 is never.
    fn expires(self, now: i64, offset: &dyn Fn(i64) -> i64) -> i64 {
        match self {
            Clear::Never => 0,
            Clear::Today => midnight_after(now / 1000, offset) * 1000,
            Clear::Minutes(n) => now + n * 60_000,
        }
    }

    /// What was picked for a status made at `created` that goes at `expires` (ms).
    fn of(created: i64, expires: i64, offset: &dyn Fn(i64) -> i64) -> Clear {
        if expires <= 0 || created <= 0 || expires <= created {
            return Clear::Never;
        }
        let midnight = midnight_after(created / 1000, offset) * 1000;
        if (expires - midnight).abs() < 60_000 {
            return Clear::Today;
        }
        Clear::from_int(((expires - created + 30_000) / 60_000).max(1))
    }

    fn label(self, host: &dyn Host) -> Option<String> {
        let (key, n) = match self {
            Clear::Never => return None,
            Clear::Today => return Some(host.t("status_presets-today", &[])),
            Clear::Minutes(n) if n % (24 * 60) == 0 => ("status_presets-days", n / (24 * 60)),
            Clear::Minutes(n) if n % 60 == 0 => ("status_presets-hours", n / 60),
            Clear::Minutes(n) => ("status_presets-minutes", n),
        };
        Some(host.t(key, &[("n", &n.to_string())]))
    }
}

/// The first local midnight after `now` (seconds), with the offset that holds then.
fn midnight_after(now: i64, offset: &dyn Fn(i64) -> i64) -> i64 {
    let here = offset(now);
    let next = ((now + here).div_euclid(86_400) + 1) * 86_400;
    next - offset(next - here)
}

fn local_offset(secs: i64) -> i64 {
    time::OffsetDateTime::from_unix_timestamp(secs)
        .ok()
        .and_then(|t| time::UtcOffset::local_offset_at(t).ok())
        .map_or(0, |o| i64::from(o.whole_seconds()))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Preset {
    name: String,
    text: String,
    /// The emoji itself, or a custom emoji's name.
    emoji: String,
    /// A custom emoji's id, else 0.
    emoji_id: u64,
    clear: Clear,
    /// One of [`STATES`]; `None` leaves the online state as it is.
    state: Option<String>,
}

impl Preset {
    fn has_status(&self) -> bool {
        !self.text.is_empty() || !self.emoji.is_empty() || self.emoji_id != 0
    }

    fn to_val(&self) -> Val {
        let mut v = Val::map();
        v.set("name", Val::Str(self.name.clone()));
        v.set("text", Val::Str(self.text.clone()));
        v.set("emoji", Val::Str(self.emoji.clone()));
        v.set("emoji_id", Val::Str(self.emoji_id.to_string()));
        v.set("clear", Val::Int(self.clear.to_int()));
        if let Some(state) = &self.state {
            v.set("state", Val::Str(state.clone()));
        }
        v
    }

    fn from_val(v: &Val) -> Option<Preset> {
        let s = |k: &str| v.str_at(&[k]).unwrap_or_default().to_string();
        Some(Preset {
            name: v.str_at(&["name"])?.to_string(),
            text: s("text"),
            emoji: s("emoji"),
            emoji_id: v.id_at(&["emoji_id"]).unwrap_or(0),
            clear: Clear::from_int(v.get("clear").and_then(Val::as_i64).unwrap_or(0)),
            state: v
                .str_at(&["state"])
                .filter(|s| STATES.contains(s))
                .map(str::to_string),
        })
    }

    /// One line: the name, then what it sets.
    fn line(&self, host: &dyn Host) -> String {
        let emoji = if self.emoji_id != 0 {
            format!(":{}:", self.emoji)
        } else {
            self.emoji.clone()
        };
        let status = format!("{emoji} {}", self.text).trim().to_string();
        let mut parts = vec![self.name.clone()];
        if !status.is_empty() && status != self.name {
            parts.push(status);
        }
        if let Some(state) = &self.state {
            parts.push(host.t(&format!("status_presets-state-{state}"), &[]));
        }
        parts.extend(self.clear.label(host));
        parts.join(" · ")
    }
}

fn load(host: &dyn Host) -> Vec<Preset> {
    match host.kv_get(KV_PRESETS) {
        Some(Val::List(items)) => items.iter().filter_map(Preset::from_val).collect(),
        _ => Vec::new(),
    }
}

fn store(host: &mut dyn Host, presets: &[Preset]) {
    let list = presets.iter().map(Preset::to_val).collect();
    host.kv_set(KV_PRESETS, Val::List(list));
}

fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Keeps `preset`, in place of one with its name.
fn keep(host: &mut dyn Host, preset: Preset) -> Result<String, String> {
    let mut all = load(host);
    let name = preset.name.clone();
    match all.iter().position(|p| same_name(&p.name, &name)) {
        Some(at) => all[at] = preset,
        None if all.len() >= MAX_PRESETS => {
            return Err(host.t("status_presets-full", &[("max", &MAX_PRESETS.to_string())]));
        }
        None => all.push(preset),
    }
    store(host, &all);
    Ok(host.t("status_presets-kept", &[("name", &name)]))
}

/// Whether there was one of that name.
fn delete(host: &mut dyn Host, name: &str) -> bool {
    let mut all = load(host);
    let before = all.len();
    all.retain(|p| !same_name(&p.name, name));
    let gone = all.len() != before;
    if gone {
        store(host, &all);
    }
    gone
}

/// The message `number` of `buf`, repeats joined as protobuf merges them (empty when left out).
/// `None` if `buf` does not parse.
fn message(buf: &[u8], number: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for f in proto::fields(buf)? {
        if f.number == number && f.wire == proto::LEN {
            out.extend_from_slice(f.data);
        }
    }
    Some(out)
}

fn string(buf: &[u8], number: u64) -> Option<String> {
    let fields = proto::fields(buf)?;
    let last = fields
        .iter()
        .rfind(|f| f.number == number && f.wire == proto::LEN);
    match last {
        Some(f) => String::from_utf8(f.data.to_vec()).ok(),
        None => Some(String::new()),
    }
}

fn fixed64(buf: &[u8], number: u64) -> Option<u64> {
    let fields = proto::fields(buf)?;
    let last = fields
        .iter()
        .rfind(|f| f.number == number && f.wire == FIXED64);
    last.map_or(Some(0), |f| f.data.try_into().ok().map(u64::from_le_bytes))
}

fn put_fixed64(out: &mut Vec<u8>, number: u64, value: u64) {
    if value != 0 {
        proto::put_varint(out, (number << 3) | FIXED64);
        out.extend_from_slice(&value.to_le_bytes());
    }
}

fn put_string(out: &mut Vec<u8>, number: u64, value: &str) {
    if !value.is_empty() {
        proto::put_message(out, number, value.as_bytes());
    }
}

/// The settings' version; `None` when they do not parse or tell none.
fn data_version(settings: &[u8]) -> Option<u64> {
    let versions = message(settings, VERSIONS)?;
    let fields = proto::fields(&versions)?;
    let field = fields
        .iter()
        .rfind(|f| f.number == DATA_VERSION && f.wire == proto::VARINT)?;
    proto::varint(field.data, &mut 0).filter(|v| *v > 0 && i64::try_from(*v).is_ok())
}

/// `status` (a `StatusSettings`) with `preset` in it. What the preset does not set stays byte for
/// byte. `None` if it does not parse.
fn with_preset(
    status: &[u8],
    preset: &Preset,
    now: i64,
    offset: &dyn Fn(i64) -> i64,
) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(status.len() + 64);
    for f in proto::fields(status)? {
        let ours = match f.number {
            // `status`, `status_expires_at_ms`, `status_created_at_ms`: a timed online state ends
            // with a new one.
            1 | 4 | 5 => preset.state.is_some(),
            // `custom_status`
            2 => preset.has_status(),
            _ => false,
        };
        if !ours {
            out.extend_from_slice(f.raw);
        }
    }
    let now_u = u64::try_from(now).unwrap_or(0);
    if let Some(state) = &preset.state {
        let mut value = Vec::new();
        put_string(&mut value, 1, state);
        proto::put_message(&mut out, 1, &value);
        let mut created = Vec::new();
        proto::put_varint(&mut created, 1 << 3);
        proto::put_varint(&mut created, now_u);
        proto::put_message(&mut out, 5, &created);
    }
    if preset.has_status() {
        let mut custom = Vec::new();
        put_string(&mut custom, 1, &preset.text);
        put_fixed64(&mut custom, 2, preset.emoji_id);
        put_string(&mut custom, 3, &preset.emoji);
        let expires = preset.clear.expires(now, offset);
        put_fixed64(&mut custom, 4, u64::try_from(expires).unwrap_or(0));
        put_fixed64(&mut custom, 5, now_u);
        proto::put_message(&mut out, 2, &custom);
    }
    Some(out)
}

/// The status in `settings` as a preset called `name` (or after its text); `None` if they do not
/// parse.
fn current(
    settings: &[u8],
    name: &str,
    state: bool,
    offset: &dyn Fn(i64) -> i64,
) -> Option<Preset> {
    let status = message(settings, STATUS)?;
    let custom = message(&status, 2)?;
    let online = string(&message(&status, 1)?, 1)?;
    let ms = |n| fixed64(&custom, n).map(|v| i64::try_from(v).unwrap_or(0));
    let text = string(&custom, 1)?;
    let emoji = string(&custom, 3)?;
    let name = [name, &text, &emoji]
        .into_iter()
        .map(str::trim)
        .find(|n| !n.is_empty())
        .unwrap_or_default();
    Some(Preset {
        name: name.chars().take(MAX_NAME).collect(),
        emoji_id: fixed64(&custom, 2)?,
        clear: Clear::of(ms(5)?, ms(4)?, offset),
        state: STATES
            .contains(&online.as_str())
            .then_some(online)
            .filter(|_| state),
        text,
        emoji,
    })
}

/// The base64 settings of an answer.
fn settings_of(body: Option<&Val>) -> Option<Vec<u8>> {
    base64::decode(body?.str_at(&["settings"])?)
}

fn read_settings(host: &mut dyn Host) -> Result<Vec<u8>, String> {
    let answer = host.rest("GET", ROUTE, None);
    let why = match answer {
        Ok(r) if (200..300).contains(&r.status) => match settings_of(r.body.as_ref()) {
            Some(settings) => return Ok(settings),
            None => return Err(host.t("status_presets-unreadable", &[])),
        },
        Ok(r) => format!("HTTP {}", r.status),
        Err(e) => e,
    };
    Err(host.t("status_presets-failed", &[("error", &why)]))
}

/// Sets `preset` on the event's account; what to tell the user, `Err` when it was not set.
fn apply(host: &mut dyn Host, preset: &Preset) -> Result<String, String> {
    for _ in 0..TRIES {
        let settings = read_settings(host)?;
        let status = data_version(&settings).and_then(|version| {
            let status = message(&settings, STATUS)?;
            let new = with_preset(&status, preset, now_ms(), &local_offset)?;
            Some((version, new))
        });
        let Some((version, status)) = status else {
            host.log("not set: the settings do not read or tell no version");
            return Err(host.t("status_presets-unreadable", &[]));
        };
        // Only the status: Discord keeps every top-level field an upload leaves out.
        let mut upload = Vec::new();
        proto::put_message(&mut upload, STATUS, &status);
        let mut body = Val::map();
        body.set("settings", Val::Str(base64::encode(&upload)));
        body.set("required_data_version", Val::Int(version as i64));
        let why = match host.rest("PATCH", ROUTE, Some(&body)) {
            Ok(r) if (200..300).contains(&r.status) => {
                let answer = r.body.as_ref();
                if answer
                    .and_then(|b| b.get("out_of_date"))
                    .and_then(Val::as_bool)
                    == Some(true)
                {
                    host.log("the settings changed meanwhile: reading them again");
                    continue;
                }
                host.log("status set");
                let kept = settings_of(answer)
                    .and_then(|s| current(&s, "", false, &local_offset))
                    .is_none_or(|now| now.emoji_id == preset.emoji_id || !preset.has_status());
                let key = if kept {
                    "status_presets-set"
                } else {
                    "status_presets-set-no-emoji"
                };
                return Ok(host.t(key, &[("name", &preset.name)]));
            }
            Ok(r) => format!("HTTP {}", r.status),
            Err(e) => e,
        };
        return Err(host.t("status_presets-failed", &[("error", &why)]));
    }
    Err(host.t("status_presets-busy", &[]))
}

/// Keeps the account's status as it is now under `name`.
fn keep_current(host: &mut dyn Host, name: &str) -> Result<String, String> {
    let settings = read_settings(host)?;
    let state = host.setting("keepState").and_then(|v| v.as_bool()) != Some(false);
    let Some(preset) = current(&settings, name, state, &local_offset) else {
        return Err(host.t("status_presets-unreadable", &[]));
    };
    if !preset.has_status() {
        return Err(host.t("status_presets-no-status", &[]));
    }
    keep(host, preset)
}

/// `<:name:id>`, `<a:name:id>` or an emoji character, as `(name, id)`.
fn parse_emoji(s: &str) -> Option<(String, u64)> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        let mut parts = inner.split(':');
        let (kind, name, id) = (parts.next()?, parts.next()?, parts.next()?);
        let id: u64 = id.parse().ok()?;
        let good = matches!(kind, "" | "a") && !name.is_empty() && id != 0;
        return (good && parts.next().is_none()).then(|| (name.to_string(), id));
    }
    // `:smile:` or a word is not an emoji to Discord. Some emoji are letters to Unicode (ℹ, Ⓜ), and
    // keycaps start with a digit.
    let good = !s.is_empty()
        && s.chars().count() <= 16
        && !s.is_ascii()
        && !s
            .chars()
            .any(|c| c.is_alphabetic() && u32::from(c) < 0x2000)
        && !s.chars().any(char::is_whitespace);
    good.then(|| (s.to_string(), 0))
}

fn save(host: &mut dyn Host, inv: &Invocation) -> Result<String, String> {
    let name = inv.get("name").unwrap_or("");
    if name.chars().count() > MAX_NAME {
        let max = MAX_NAME.to_string();
        return Err(host.t("status_presets-name-long", &[("max", &max)]));
    }
    let parts = ["text", "emoji", "clear", "state"];
    if parts.iter().all(|k| inv.get(k).is_none()) {
        return keep_current(host, name);
    }
    if name.is_empty() {
        return Err(host.t("status_presets-need-name", &[]));
    }
    let mut preset = Preset {
        name: name.to_string(),
        text: inv.get("text").unwrap_or("").to_string(),
        ..Preset::default()
    };
    if preset.text.chars().count() > MAX_TEXT {
        let max = MAX_TEXT.to_string();
        return Err(host.t("status_presets-text-long", &[("max", &max)]));
    }
    if let Some(emoji) = inv.get("emoji") {
        let Some((name, id)) = parse_emoji(emoji) else {
            return Err(host.t("status_presets-bad-emoji", &[]));
        };
        (preset.emoji, preset.emoji_id) = (name, id);
    }
    if let Some(clear) = inv.get("clear") {
        let Some(clear) = Clear::parse(clear) else {
            return Err(host.t("status_presets-bad-clear", &[]));
        };
        preset.clear = clear;
    }
    if let Some(state) = inv.get("state") {
        let state = state.to_lowercase();
        if !STATES.contains(&state.as_str()) {
            return Err(host.t("status_presets-bad-state", &[]));
        }
        preset.state = Some(state);
    }
    if !preset.has_status() && preset.state.is_none() {
        return Err(host.t("status_presets-empty", &[]));
    }
    keep(host, preset)
}

fn command(host: &mut dyn Host, inv: &Invocation) -> String {
    let name = inv.get("name").unwrap_or("");
    let missing = |host: &dyn Host| host.t("status_presets-missing", &[("name", name)]);
    let action = inv.get("action").unwrap_or("list").to_lowercase();
    match action.as_str() {
        "list" => {
            let mut out = String::new();
            let lines = load(host);
            if lines.is_empty() {
                return host.t("status_presets-none", &[]);
            }
            for preset in lines {
                let line = preset.line(host);
                if out.chars().count() + line.chars().count() + 1 > 2000 {
                    break;
                }
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&line);
            }
            out
        }
        "set" => match load(host).into_iter().find(|p| same_name(&p.name, name)) {
            Some(preset) => apply(host, &preset).unwrap_or_else(|e| e),
            None => missing(host),
        },
        "save" => save(host, inv).unwrap_or_else(|e| e),
        "delete" => {
            if delete(host, name) {
                host.t("status_presets-deleted", &[("name", name)])
            } else {
                missing(host)
            }
        }
        _ => host.t("status_presets-bad-action", &[]),
    }
}

/// The window as it is now: what it says at the top, and whether a click deletes.
fn window(host: &dyn Host, deleting: bool, notice: Option<Result<String, String>>) -> Modal {
    let mut m = Modal::new(WINDOW, host.t("status_presets-title", &[]));
    match notice {
        Some(Ok(text)) => m = m.text(text),
        Some(Err(text)) => m = m.with(ModalItem::Alert(text)),
        None => {}
    }
    let presets = load(host);
    let hint = match (presets.is_empty(), deleting) {
        (true, _) => "status_presets-window-none",
        (_, true) => "status_presets-window-delete",
        (_, false) => "status_presets-window-hint",
    };
    m = m.with(ModalItem::Muted(host.t(hint, &[])));
    for preset in &presets {
        let verb = if deleting { "delete" } else { "set" };
        m = m.with(ModalItem::Entry {
            action: format!("{verb}:{}", preset.name),
            label: preset.line(host),
            color: None,
            icon: None,
            selected: false,
        });
    }
    if deleting && !presets.is_empty() {
        m = m.button(ModalButton::new(LIST_MODE, host.t("status_presets-back", &[])).keep_open());
    } else {
        m = m
            .field(FIELD_NAME, host.t("status_presets-name", &[]))
            .button(
                ModalButton::new(KEEP, host.t("status_presets-keep", &[]))
                    .tone(ButtonTone::Primary)
                    .keep_open(),
            );
        if !presets.is_empty() {
            m = m.button(
                ModalButton::new(DELETE_MODE, host.t("status_presets-delete", &[])).keep_open(),
            );
        }
    }
    m.button(ModalButton::new(CLOSE, host.t("status_presets-close", &[])))
}

pub struct StatusPresets {
    manifest: Manifest,
    kept: Kept,
    /// What is typed in the window's name field, sent just before a button's click.
    typed: Shared<String>,
}

impl StatusPresets {
    pub fn new() -> StatusPresets {
        let mut manifest = Manifest::new(
            PLUGIN_ID,
            "StatusPresets",
            env!("CARGO_PKG_VERSION"),
            "Keep your custom statuses and set one again with a click",
        );
        manifest.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        manifest.authors = vec!["iamme".into()];
        manifest.menu = vec![
            MenuEntry::new(MENU, "status_presets-menu")
                .in_menu(MenuKind::User)
                .with_icon("ChatSmile"),
        ];
        StatusPresets {
            manifest,
            kept: Kept::default(),
            typed: Shared::default(),
        }
    }

    /// `/phoecord status`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        kept_answer(
            PLUGIN_ID,
            "status",
            "Your custom status presets",
            &self.kept,
        )
        .option("action", "list, set, save or delete", true)
        .option("name", "The preset's name", false)
        .option(
            "text",
            "save: the status text; with nothing but a name your current status is kept",
            false,
        )
        .option("emoji", "save: an emoji", false)
        .option(
            "clear",
            "save: clear after 30m, 4h, 1d, today or never",
            false,
        )
        .option("state", "save: online, idle, dnd or invisible", false)
        .boxed()
    }

    fn show(&self, host: &mut dyn Host, deleting: bool, notice: Option<Result<String, String>>) {
        let said = notice.clone();
        let modal = window(host, deleting, notice);
        if host.open_modal(modal).is_err() {
            let title = host.t("status_presets-title", &[]);
            let body = match said {
                Some(Ok(text) | Err(text)) => text,
                None => host.t("status_presets-no-window", &[]),
            };
            host.notify(&title, &body);
        }
    }

    fn on_ui(&self, host: &mut dyn Host, event: UiEvent<'_>) {
        match event {
            UiEvent::UserMenuAction {
                entry: MENU,
                user_id,
                ..
            } => {
                // The menu may be of the account that is not the one shown: its status is not
                // this host's to change.
                if host.self_id() == Some(user_id) {
                    self.typed.lock().clear();
                    self.show(host, false, None);
                } else if host.self_ids().contains(&user_id) {
                    let title = host.t("status_presets-title", &[]);
                    let body = host.t("status_presets-other-account", &[]);
                    host.notify(&title, &body);
                }
            }
            UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD_NAME,
                value,
            } => *self.typed.lock() = value.chars().take(MAX_NAME).collect(),
            UiEvent::ModalAction {
                modal: WINDOW,
                action,
            } => {
                // A field left empty is not sent: the last text goes with this click.
                let typed = std::mem::take(&mut *self.typed.lock());
                match action.split_once(':') {
                    Some(("set", name)) => {
                        let preset = load(host).into_iter().find(|p| p.name == name);
                        if let Some(preset) = preset {
                            let said = apply(host, &preset);
                            self.show(host, false, Some(said));
                        }
                    }
                    Some(("delete", name)) => {
                        let gone = delete(host, name);
                        let said =
                            gone.then(|| Ok(host.t("status_presets-deleted", &[("name", name)])));
                        self.show(host, true, said);
                    }
                    _ => match action {
                        KEEP => {
                            let said = keep_current(host, &typed);
                            self.show(host, false, Some(said));
                        }
                        DELETE_MODE => self.show(host, true, None),
                        LIST_MODE => self.show(host, false, None),
                        _ => {}
                    },
                }
            }
            UiEvent::ModalClosed { modal: WINDOW, .. } => self.typed.lock().clear(),
            _ => {}
        }
    }
}

impl Default for StatusPresets {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for StatusPresets {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => is_interaction(method, route),
            EventKind::Ui { name } => matches!(
                *name,
                "user_menu_action" | "modal_field" | "modal_action" | "modal_closed"
            ),
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } if is_interaction(method, route) => {
                if let Some(inv) = invocation(body)
                    && inv.sub == "status"
                {
                    let answer = command(host, &inv);
                    *self.kept.lock() = Some(answer);
                }
            }
            Event::Ui(event) => self.on_ui(host, event),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests;
