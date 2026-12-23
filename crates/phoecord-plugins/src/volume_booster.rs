//! VolumeBooster, the account side (Vencord: VolumeBooster).
//!
//! Ported from Vencord `src/plugins/volumeBooster/index.ts` (GPL-3.0-or-later, Copyright (c) 2022
//! Vendicated and contributors; authors Nuckyz, sadan). The volume above 200 % itself is the
//! loader's part on Phoenix (task 2.3.16, same `[plugins.volume_booster]` section). This is the
//! rest of what Vencord does, ruled "as Vencord does" by the owner (2026-11-29):
//!
//! - what is synced to the account never says more than 200 %: the client's settings upload is
//!   capped on its way out;
//! - what comes back from the account does not undo a higher volume set here: for a user or a
//!   stream this plugin capped, the remembered value is put back into the settings the client
//!   reads (the REST answers, `READY` and `USER_SETTINGS_PROTO_UPDATE`). As in Vencord, it stays
//!   until the volume is set to 200 % or less on this computer.
//!
//! The settings are Discord's `PreloadedUserSettings` protobuf (`/users/@me/settings-proto/1`,
//! base64). Only `audio_context_settings` (field 16) is read: the `user` (1) and `stream` (2)
//! maps from an id to `AudioContextSetting`, whose `volume` (2) is an `f32` in percent. Field
//! numbers as published in dolfies/discord-protos (MIT). Everything else is copied byte for byte,
//! and settings that do not parse are left as they are.
//!
//! Nothing here talks to Discord by itself.

use crate::state::{dispatch_data_mut, is_one_of};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

const PLUGIN_ID: &str = "volume_booster";
const ROUTE: &str = "/users/@me/settings-proto/1";
const EVENTS: &[&str] = &["READY", "USER_SETTINGS_PROTO_UPDATE"];
/// The highest volume the account is told, in percent.
const SYNCED_MAX: f32 = 200.0;
const KV_BOOSTED: &str = "boosted";
/// How many boosted volumes are remembered; the oldest goes first.
const KV_CAP: usize = 1000;

pub struct VolumeBooster {
    manifest: Manifest,
}

impl VolumeBooster {
    pub fn new() -> VolumeBooster {
        let mut manifest = Manifest::new(
            PLUGIN_ID,
            "VolumeBooster",
            env!("CARGO_PKG_VERSION"),
            "Set user and stream volume above 200% (Phoenix); the account is never sent more than 200%",
        );
        manifest.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        manifest.authors = vec!["Nuckyz".into(), "sadan".into()];
        manifest.vencord = Some("VolumeBooster".into());
        VolumeBooster { manifest }
    }
}

impl Default for VolumeBooster {
    fn default() -> Self {
        Self::new()
    }
}

/// The volumes above [`SYNCED_MAX`] set on this computer, oldest first: `("user:<id>", percent)`.
#[derive(Clone, Default, PartialEq)]
struct Boosted(Vec<(String, f32)>);

impl Boosted {
    fn load(host: &dyn Host) -> Boosted {
        let Some(Val::Map(entries)) = host.kv_get(KV_BOOSTED) else {
            return Boosted::default();
        };
        Boosted(
            entries
                .iter()
                .filter_map(|(k, v)| {
                    let percent = match v {
                        Val::Float(f) => *f as f32,
                        other => other.as_i64()? as f32,
                    };
                    (percent > SYNCED_MAX).then_some((k.as_str()?.to_string(), percent))
                })
                .collect(),
        )
    }

    fn save(&self, host: &mut dyn Host) {
        let mut map = Val::map();
        for (key, percent) in &self.0 {
            map.set(key, Val::Float(f64::from(*percent)));
        }
        host.kv_set(KV_BOOSTED, map);
    }

    fn get(&self, key: &str) -> Option<f32> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| *v)
    }

    /// Remember `percent` for `key`, or forget `key` when it is not above the maximum.
    fn note(&mut self, key: String, percent: f32) {
        let at = self.0.iter().position(|(k, _)| *k == key);
        if percent > SYNCED_MAX && percent.is_finite() {
            if at.is_some_and(|i| self.0[i].1 == percent) {
                return;
            }
            if let Some(i) = at {
                self.0.remove(i);
            }
            self.0.push((key, percent));
            if self.0.len() > KV_CAP {
                self.0.remove(0);
            }
        } else if let Some(i) = at {
            self.0.remove(i);
        }
    }
}

/// Which way the settings travel.
#[derive(Clone, Copy)]
enum Direction {
    /// To the account: remember and cap.
    Out,
    /// From the account: put the remembered values back.
    In,
}

/// Rewrites the base64 settings in `value`. Returns whether it changed.
fn rewrite_setting(host: &mut dyn Host, value: &mut Val, direction: Direction) -> bool {
    let Some(settings) = value.as_str().and_then(base64::decode) else {
        return false;
    };
    let mut boosted = Boosted::load(host);
    let mut seen = Vec::new();
    let rewritten = proto::rewrite_volumes(&settings, &mut |kind, id, volume| {
        let key = format!("{kind}:{id}");
        match direction {
            Direction::Out => {
                seen.push((key, volume));
                (volume > SYNCED_MAX).then_some(SYNCED_MAX)
            }
            Direction::In => boosted.get(&key),
        }
    });
    // Settings that do not parse are left alone and teach nothing.
    let Some(rewritten) = rewritten else {
        return false;
    };
    if !seen.is_empty() {
        let before = boosted.clone();
        for (key, volume) in seen {
            boosted.note(key, volume);
        }
        if boosted != before {
            boosted.save(host);
        }
    }
    if rewritten == settings {
        return false;
    }
    *value = Val::Str(base64::encode(&rewritten));
    true
}

fn verdict(changed: bool) -> Verdict {
    if changed {
        Verdict::Changed
    } else {
        Verdict::Pass
    }
}

impl Plugin for VolumeBooster {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => *method == "PATCH" && *route == ROUTE,
            EventKind::RestResponse { method, route } => {
                matches!(*method, "GET" | "PATCH") && *route == ROUTE
            }
            EventKind::Dispatch { name } => is_one_of(name, EVENTS),
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest {
                method: "PATCH",
                route: ROUTE,
                body: Some(body),
            } => verdict(
                body.get_mut("settings")
                    .is_some_and(|s| rewrite_setting(host, s, Direction::Out)),
            ),
            Event::RestResponse {
                method: "GET" | "PATCH",
                route: ROUTE,
                status: 200..=299,
                body,
            } => verdict(
                body.get_mut("settings")
                    .is_some_and(|s| rewrite_setting(host, s, Direction::In)),
            ),
            Event::Dispatch { name, payload, .. } => {
                let data = dispatch_data_mut(payload);
                let settings = match name {
                    "READY" => data.get_mut("user_settings_proto"),
                    // Type 1 is the settings above; the others carry no volumes.
                    "USER_SETTINGS_PROTO_UPDATE" => data
                        .get_mut("settings")
                        .filter(|s| s.get("type").and_then(Val::as_i64) == Some(1))
                        .and_then(|s| s.get_mut("proto")),
                    _ => None,
                };
                verdict(settings.is_some_and(|s| rewrite_setting(host, s, Direction::In)))
            }
            _ => Verdict::Pass,
        }
    }
}

/// Standard base64 with padding (also BetterFolders').
pub(crate) mod base64 {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

    pub fn encode(data: &[u8]) -> String {
        let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
        for chunk in data.chunks(3) {
            let mut n = 0u32;
            for i in 0..3 {
                n = (n << 8) | u32::from(chunk.get(i).copied().unwrap_or(0));
            }
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }

    /// `None` for anything that is not base64 (padding may be missing).
    pub fn decode(text: &str) -> Option<Vec<u8>> {
        let text = text.trim_end_matches('=');
        if text.len() % 4 == 1 {
            return None;
        }
        let mut out = Vec::with_capacity(text.len() / 4 * 3 + 2);
        let (mut n, mut bits) = (0u32, 0u32);
        for c in text.bytes() {
            let value = ABC.iter().position(|&a| a == c)? as u32;
            n = ((n << 6) | value) & 0xFF_FFFF;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((n >> bits) as u8);
            }
        }
        Some(out)
    }
}

/// As much of the protobuf wire format as the volumes (and BetterFolders' folders) need.
pub(crate) mod proto {
    pub(crate) const VARINT: u64 = 0;
    const FIXED64: u64 = 1;
    pub(crate) const LEN: u64 = 2;
    const FIXED32: u64 = 5;

    pub(crate) struct Field<'a> {
        pub(crate) number: u64,
        pub(crate) wire: u64,
        /// Tag and value, as they were.
        pub(crate) raw: &'a [u8],
        /// The value (for a length-delimited field, without its length).
        pub(crate) data: &'a [u8],
    }

    pub(crate) fn varint(buf: &[u8], at: &mut usize) -> Option<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let byte = *buf.get(*at)?;
            *at += 1;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// The fields of a message; `None` if it is cut short or uses groups.
    pub(crate) fn fields(buf: &[u8]) -> Option<Vec<Field<'_>>> {
        let mut at = 0;
        let mut out = Vec::new();
        while at < buf.len() {
            let start = at;
            let tag = varint(buf, &mut at)?;
            let (number, wire) = (tag >> 3, tag & 7);
            let from = at;
            let (data_from, end) = match wire {
                VARINT => {
                    varint(buf, &mut at)?;
                    (from, at)
                }
                FIXED64 => (from, from.checked_add(8)?),
                FIXED32 => (from, from.checked_add(4)?),
                LEN => {
                    let len = usize::try_from(varint(buf, &mut at)?).ok()?;
                    (at, at.checked_add(len)?)
                }
                _ => return None,
            };
            out.push(Field {
                number,
                wire,
                raw: buf.get(start..end)?,
                data: buf.get(data_from..end)?,
            });
            at = end;
        }
        Some(out)
    }

    pub(crate) fn put_varint(out: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    pub(crate) fn put_message(out: &mut Vec<u8>, number: u64, data: &[u8]) {
        put_varint(out, (number << 3) | LEN);
        put_varint(out, data.len() as u64);
        out.extend_from_slice(data);
    }

    /// What a sub-message becomes, given its field number; `None` if it does not parse.
    pub(crate) type Replace<'a> = dyn FnMut(u64, &[u8]) -> Option<Vec<u8>> + 'a;

    /// Rebuilds a message, replacing each sub-message `number` accepts with what it returns.
    pub(crate) fn map_messages(
        buf: &[u8],
        number: impl Fn(u64) -> bool,
        replace: &mut Replace<'_>,
    ) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(buf.len());
        for field in fields(buf)? {
            if field.wire == LEN && number(field.number) {
                let new = replace(field.number, field.data)?;
                if new == field.data {
                    out.extend_from_slice(field.raw);
                } else {
                    put_message(&mut out, field.number, &new);
                }
            } else {
                out.extend_from_slice(field.raw);
            }
        }
        Some(out)
    }

    /// An `AudioContextSetting` with its volume set to `volume`, where it was (or at the end if
    /// it was left out).
    fn with_volume(setting: &[u8], volume: f32) -> Option<Vec<u8>> {
        let mut value = vec![((2 << 3) | FIXED32) as u8];
        value.extend_from_slice(&volume.to_le_bytes());
        let mut out = Vec::with_capacity(setting.len() + value.len());
        let mut written = false;
        for field in fields(setting)? {
            if field.number != 2 {
                out.extend_from_slice(field.raw);
            } else if !written {
                out.extend_from_slice(&value);
                written = true;
            }
        }
        if !written {
            out.extend(value);
        }
        Some(out)
    }

    /// One map entry (`1`: id, `2`: setting).
    fn entry(
        buf: &[u8],
        kind: &str,
        volume_for: &mut dyn FnMut(&str, u64, f32) -> Option<f32>,
    ) -> Option<Vec<u8>> {
        let parts = fields(buf)?;
        let id = parts
            .iter()
            .rfind(|f| f.number == 1 && f.wire == FIXED64)
            .map_or(Some(0), |f| f.data.try_into().ok().map(u64::from_le_bytes))?;
        map_messages(buf, |n| n == 2, &mut |_, setting| {
            // proto3 leaves a zero volume out.
            let volume = fields(setting)?
                .iter()
                .rfind(|f| f.number == 2 && f.wire == FIXED32)
                .map_or(Some(0.0), |f| {
                    f.data.try_into().ok().map(f32::from_le_bytes)
                })?;
            match volume_for(kind, id, volume) {
                Some(new) if new.to_bits() != volume.to_bits() => with_volume(setting, new),
                _ => Some(setting.to_vec()),
            }
        })
    }

    /// `PreloadedUserSettings` with every user and stream volume passed through `volume_for`
    /// (`kind` is `user` or `stream`; `None` keeps the volume). `None` if it does not parse.
    pub fn rewrite_volumes(
        settings: &[u8],
        volume_for: &mut dyn FnMut(&str, u64, f32) -> Option<f32>,
    ) -> Option<Vec<u8>> {
        map_messages(settings, |n| n == 16, &mut |_, audio| {
            map_messages(audio, |n| n == 1 || n == 2, &mut |map, buf| {
                let kind = if map == 1 { "user" } else { "stream" };
                entry(buf, kind, volume_for)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    /// `AudioContextSetting { muted: true, volume, modified_at: 7 }`; no volume field for `None`.
    fn setting(volume: Option<f32>) -> Vec<u8> {
        let mut s = vec![0x08, 0x01];
        if let Some(v) = volume {
            s.push(0x15);
            s.extend_from_slice(&v.to_le_bytes());
        }
        s.push(0x19);
        s.extend_from_slice(&7u64.to_le_bytes());
        s
    }

    fn message(number: u8, data: &[u8]) -> Vec<u8> {
        assert!(number < 16 && data.len() < 128);
        let mut out = vec![(number << 3) | 2, data.len() as u8];
        out.extend_from_slice(data);
        out
    }

    /// Settings with an unrelated field before and after `audio_context_settings`, one user
    /// (id 11) and one stream (id 22).
    fn settings(user: Option<f32>, stream: Option<f32>) -> Vec<u8> {
        let entry = |id: u64, volume| {
            let mut e = vec![0x09];
            e.extend_from_slice(&id.to_le_bytes());
            e.extend(message(2, &setting(volume)));
            e
        };
        let mut audio = message(1, &entry(11, user));
        audio.extend(message(2, &entry(22, stream)));
        let mut out = vec![0x0A, 0x02, 0x08, 0x05]; // versions { client_version: 5 }
        out.extend_from_slice(&[0x82, 0x01, audio.len() as u8]); // field 16
        out.extend(audio);
        out.extend_from_slice(&[0xB8, 0x3E, 0x01]); // an unknown field, 999
        out
    }

    /// The volumes in base64 settings, as `(kind, id, percent)`.
    fn volumes(value: &Val) -> Vec<(String, u64, f32)> {
        let bytes = base64::decode(value.as_str().unwrap()).unwrap();
        let mut out = Vec::new();
        proto::rewrite_volumes(&bytes, &mut |kind, id, volume| {
            out.push((kind.to_string(), id, volume));
            None
        })
        .unwrap();
        out
    }

    fn body(user: Option<f32>, stream: Option<f32>) -> Val {
        let mut b = Val::map();
        b.set(
            "settings",
            Val::Str(base64::encode(&settings(user, stream))),
        );
        b
    }

    fn upload(host: &mut Rec, body: &mut Val) -> Verdict {
        VolumeBooster::new().on_event(
            host,
            Event::RestRequest {
                method: "PATCH",
                route: ROUTE,
                body: Some(body),
            },
        )
    }

    fn answer(host: &mut Rec, status: u16, body: &mut Val) -> Verdict {
        VolumeBooster::new().on_event(
            host,
            Event::RestResponse {
                method: "GET",
                route: ROUTE,
                status,
                body,
            },
        )
    }

    fn both(user: f32, stream: f32) -> Vec<(String, u64, f32)> {
        vec![("user".into(), 11, user), ("stream".into(), 22, stream)]
    }

    #[test]
    fn the_upload_is_capped_and_nothing_else_changes() {
        let mut host = Rec::default();
        let mut b = body(Some(450.0), Some(150.0));
        assert_eq!(upload(&mut host, &mut b), Verdict::Changed);
        let sent = base64::decode(b.str_at(&["settings"]).unwrap()).unwrap();
        // Byte for byte the same settings with 200 in place of 450.
        assert_eq!(sent, settings(Some(200.0), Some(150.0)));
        assert_eq!(volumes(b.get("settings").unwrap()), both(200.0, 150.0));
    }

    #[test]
    fn ordinary_volumes_pass_untouched() {
        let mut host = Rec::default();
        let mut b = body(Some(200.0), None);
        let before = b.clone();
        assert_eq!(upload(&mut host, &mut b), Verdict::Pass);
        assert_eq!(answer(&mut host, 200, &mut b), Verdict::Pass);
        assert_eq!(b, before);
        assert!(host.kv.is_empty());
    }

    #[test]
    fn the_account_does_not_undo_a_boost() {
        let mut host = Rec::default();
        upload(&mut host, &mut body(Some(450.0), Some(300.0)));
        // The answer says 200; the client reads the boosted values.
        let mut b = body(Some(200.0), Some(200.0));
        assert_eq!(answer(&mut host, 200, &mut b), Verdict::Changed);
        assert_eq!(volumes(b.get("settings").unwrap()), both(450.0, 300.0));
        // Also when another device set something else (as Vencord does), even zero, which
        // protobuf leaves out.
        let mut b = body(Some(50.0), None);
        answer(&mut host, 200, &mut b);
        assert_eq!(volumes(b.get("settings").unwrap()), both(450.0, 300.0));
        // A failed answer is not touched.
        let mut b = body(Some(200.0), Some(200.0));
        assert_eq!(answer(&mut host, 429, &mut b), Verdict::Pass);
    }

    #[test]
    fn lowering_it_here_forgets_the_boost() {
        let mut host = Rec::default();
        upload(&mut host, &mut body(Some(450.0), Some(300.0)));
        upload(&mut host, &mut body(Some(80.0), Some(300.0)));
        let mut b = body(Some(80.0), Some(200.0));
        answer(&mut host, 200, &mut b);
        assert_eq!(volumes(b.get("settings").unwrap()), both(80.0, 300.0));
    }

    #[test]
    fn ready_and_updates_from_the_gateway_are_rewritten() {
        let mut host = Rec::default();
        upload(&mut host, &mut body(Some(450.0), None));
        let proto = base64::encode(&settings(Some(200.0), Some(100.0)));
        let plugin = VolumeBooster::new();
        let mut dispatch = |name: &str, mut payload: Val| {
            let mut extra = Vec::new();
            let verdict = plugin.on_event(
                &mut host,
                Event::Dispatch {
                    name,
                    payload: &mut payload,
                    extra: &mut extra,
                },
            );
            (verdict, payload)
        };
        let (v, p) = dispatch(
            "READY",
            j(&format!(r#"{{"d":{{"user_settings_proto":"{proto}"}}}}"#)),
        );
        assert_eq!(v, Verdict::Changed);
        let read = p.at(&["d", "user_settings_proto"]).unwrap();
        assert_eq!(volumes(read), both(450.0, 100.0));
        let update = |kind: u8| {
            j(&format!(
                r#"{{"d":{{"settings":{{"type":{kind},"proto":"{proto}"}},"partial":true}}}}"#
            ))
        };
        let (v, p) = dispatch("USER_SETTINGS_PROTO_UPDATE", update(1));
        assert_eq!(v, Verdict::Changed);
        let read = p.at(&["d", "settings", "proto"]).unwrap();
        assert_eq!(volumes(read), both(450.0, 100.0));
        // Another settings type, and a READY without settings (Phoenix's partial one).
        assert_eq!(
            dispatch("USER_SETTINGS_PROTO_UPDATE", update(2)).0,
            Verdict::Pass
        );
        assert_eq!(dispatch("READY", j(r#"{"d":{}}"#)).0, Verdict::Pass);
    }

    #[test]
    fn what_does_not_parse_is_left_alone() {
        let mut host = Rec::default();
        let mut cut = settings(Some(450.0), None);
        cut.truncate(cut.len() - 6);
        for text in [
            base64::encode(&cut),
            "not base64!".into(),
            "A".into(),
            base64::encode(&[0x0B, 0x00]),
        ] {
            let mut b = Val::map();
            b.set("settings", Val::Str(text.clone()));
            assert_eq!(upload(&mut host, &mut b), Verdict::Pass, "{text}");
            assert_eq!(b.str_at(&["settings"]), Some(text.as_str()));
        }
        assert!(host.kv.is_empty());
    }

    #[test]
    fn base64_round_trips() {
        for len in 0..10u8 {
            let data: Vec<u8> = (0..len)
                .map(|i| i.wrapping_mul(97).wrapping_add(200))
                .collect();
            assert_eq!(base64::decode(&base64::encode(&data)), Some(data));
        }
        assert_eq!(base64::encode(b"ab"), "YWI=");
        assert_eq!(base64::decode("YWI"), Some(b"ab".to_vec()));
    }

    #[test]
    fn only_the_settings_route_and_dispatches_are_asked_for() {
        let p = VolumeBooster::new();
        let request = |method, route| p.wants(&EventKind::RestRequest { method, route });
        assert!(request("PATCH", ROUTE));
        assert!(!request("GET", ROUTE));
        assert!(!request("PATCH", "/users/@me/settings-proto/2"));
        assert!(p.wants(&EventKind::Dispatch { name: "READY" }));
        assert!(!p.wants(&EventKind::Dispatch {
            name: "MESSAGE_CREATE"
        }));
    }
}
