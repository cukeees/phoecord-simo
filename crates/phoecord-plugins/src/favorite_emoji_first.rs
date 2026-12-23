//! FavoriteEmojiFirst: favourite emoji first in the emoji autocomplete (Vencord:
//! FavoriteEmojiFirst).
//!
//! Adapted from Vencord `src/plugins/favEmojiFirst/index.ts` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; authors Aria, Ven). Vencord sorts the results of the `:`
//! autocomplete in the client's code, the user's favourite emoji before the rest.
//!
//! Phoenix's autocomplete is native code with no hook, so the plugin works on the data it ranks
//! by instead (P.11). The emoji the user marked as favourite and how often each emoji is used
//! come from the account's frecency settings (`FrecencyUserSettings`, settings-proto type 2:
//! `favorite_emojis` field 5, `emoji_frecency` field 6, a map of `FrecencyItem`s with `frecency`
//! field 3 and `score` field 4; field numbers as published in dolfies/discord-protos, MIT). In
//! the settings the client is given ([`raise`]: the `/users/@me/settings-proto/2` answers and
//! `USER_SETTINGS_PROTO_UPDATE` of type 2), each favourite gets a `frecency` and `score` above
//! every other emoji's, the first favourite highest, so the client ranks them first. When the
//! client saves its frecency (`PATCH /users/@me/settings-proto/2`), each value the plugin set is
//! put back to what the account had ([`lower`]) and an entry the plugin added with no use of its
//! own is dropped, so the account, which other clients read, keeps its own scores; a use the
//! user made in between is kept.
//!
//! Unlike Vencord's, the order also shows in the emoji picker's "Frequently Used" row, which is
//! drawn from the same scores. Whether Phoenix ranks the autocomplete by these scores and
//! fetches type 2 from the API (rather than only from its own cache) is the live check of 2.5.1.
//! Settings that do not parse are left as they are. No settings, as Vencord's.

use crate::state::dispatch_data_mut;
use crate::volume_booster::{base64, proto};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

const PLUGIN_ID: &str = "favorite_emoji_first";
const ROUTE: &str = "/users/@me/settings-proto/2";
/// `FrecencyUserSettings.favorite_emojis`, `FavoriteEmojis.emojis`.
const FAVORITE_EMOJIS: u64 = 5;
const EMOJIS: u64 = 1;
/// `FrecencyUserSettings.emoji_frecency`, its map entries, an entry's key and value.
const EMOJI_FRECENCY: u64 = 6;
const ENTRY: u64 = 1;
const KEY: u64 = 1;
const VALUE: u64 = 2;
/// `FrecencyItem.frecency` and `.score`, the two values the plugin raises.
const RANKS: [u64; 2] = [3, 4];

/// What the plugin set for one favourite: what the account had (`frecency`, `score`; `None`
/// where the field was left out) and the value it put in both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Raised {
    pub key: String,
    pub was: [Option<i32>; 2],
    pub set: i32,
}

/// What the plugin last saw come in.
#[derive(Default)]
struct Seen {
    favorites: Vec<String>,
    /// The highest `frecency` or `score` of an emoji that is no favourite.
    top: i32,
    raised: Vec<Raised>,
}

/// The favourite emoji of `settings` (`FrecencyUserSettings`), in their order, without repeats;
/// `Some(None)` when it has no `favorite_emojis`, `None` if it does not parse.
pub fn favorites(settings: &[u8]) -> Option<Option<Vec<String>>> {
    let mut out: Option<Vec<String>> = None;
    for f in proto::fields(settings)? {
        if f.number != FAVORITE_EMOJIS || f.wire != proto::LEN {
            continue;
        }
        let list = out.get_or_insert_with(Vec::new);
        for e in proto::fields(f.data)? {
            if e.number == EMOJIS && e.wire == proto::LEN {
                let name = std::str::from_utf8(e.data).ok()?.to_string();
                if !list.contains(&name) {
                    list.push(name);
                }
            }
        }
    }
    Some(out)
}

/// An `int32` read from a varint field.
fn int32(data: &[u8]) -> Option<i32> {
    let mut at = 0;
    // Negative `int32`s are sign-extended to ten bytes; the low 32 bits are the value.
    Some(proto::varint(data, &mut at)? as i64 as i32)
}

/// A `FrecencyItem`'s `frecency` and `score`.
fn ranks(item: &[u8]) -> Option<[Option<i32>; 2]> {
    let mut out = [None, None];
    for f in proto::fields(item)? {
        if let Some(i) = RANKS.iter().position(|&n| n == f.number)
            && f.wire == proto::VARINT
        {
            out[i] = Some(int32(f.data)?);
        }
    }
    Some(out)
}

/// `item` with its `frecency` and `score` set to `values` (left out where `None`), after its
/// other fields.
fn with_ranks(item: &[u8], values: [Option<i32>; 2]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(item.len() + 12);
    for f in proto::fields(item)? {
        if !RANKS.contains(&f.number) {
            out.extend_from_slice(f.raw);
        }
    }
    for (number, value) in RANKS.iter().zip(values) {
        if let Some(v) = value {
            proto::put_varint(&mut out, number << 3);
            proto::put_varint(&mut out, i64::from(v) as u64);
        }
    }
    Some(out)
}

/// A map entry's key and value.
fn entry_parts(entry: &[u8]) -> Option<(String, Vec<u8>)> {
    let (mut key, mut value) = (None, Vec::new());
    for f in proto::fields(entry)? {
        match (f.number, f.wire) {
            (KEY, proto::LEN) => key = Some(std::str::from_utf8(f.data).ok()?.to_string()),
            (VALUE, proto::LEN) => value = f.data.to_vec(),
            _ => {}
        }
    }
    Some((key?, value))
}

fn entry(key: &str, value: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    proto::put_message(&mut out, KEY, key.as_bytes());
    proto::put_message(&mut out, VALUE, value);
    out
}

/// The highest `frecency` or `score` among the entries of `frecency` (`EmojiFrecency`) whose key
/// is not in `skip`; 0 when there is none.
fn top_of(frecency: &[u8], skip: &[String]) -> Option<i32> {
    let mut top = 0;
    for f in proto::fields(frecency)? {
        if f.number != ENTRY || f.wire != proto::LEN {
            continue;
        }
        let (key, value) = entry_parts(f.data)?;
        if !skip.contains(&key) {
            top = ranks(&value)?.into_iter().flatten().fold(top, i32::max);
        }
    }
    Some(top)
}

/// `EmojiFrecency` with each of `favorites` ranked at `top` plus its place from the end (the
/// first highest); a favourite with no entry gets one when `add` is true.
fn raise_map(
    frecency: &[u8],
    favorites: &[String],
    top: i32,
    add: bool,
    raised: &mut Vec<Raised>,
) -> Option<Vec<u8>> {
    let target = |i: usize| top.saturating_add((favorites.len() - i) as i32);
    let mut out = Vec::with_capacity(frecency.len() + favorites.len() * 16);
    let mut seen = vec![false; favorites.len()];
    for f in proto::fields(frecency)? {
        let parts = (f.number == ENTRY && f.wire == proto::LEN)
            .then(|| entry_parts(f.data))
            .flatten();
        let Some(i) = parts
            .as_ref()
            .and_then(|(key, _)| favorites.iter().position(|k| k == key))
        else {
            out.extend_from_slice(f.raw);
            continue;
        };
        let (key, value) = parts?;
        seen[i] = true;
        let set = target(i);
        raised.push(Raised {
            key: key.clone(),
            was: ranks(&value)?,
            set,
        });
        proto::put_message(
            &mut out,
            ENTRY,
            &entry(&key, &with_ranks(&value, [Some(set); 2])?),
        );
    }
    if add {
        for (i, key) in favorites.iter().enumerate().filter(|&(i, _)| !seen[i]) {
            let set = target(i);
            raised.push(Raised {
                key: key.clone(),
                was: [None, None],
                set,
            });
            proto::put_message(
                &mut out,
                ENTRY,
                &entry(key, &with_ranks(&[], [Some(set); 2])?),
            );
        }
    }
    Some(out)
}

/// `settings` (`FrecencyUserSettings`) with `favorites` ranked above every other emoji (`top` at
/// least as high as `floor`), and what was raised. A `partial` update (only the fields that
/// changed) gets no entry or `emoji_frecency` it did not have. `None` if it does not parse.
pub fn raise(
    settings: &[u8],
    favorites: &[String],
    floor: i32,
    partial: bool,
) -> Option<(Vec<u8>, i32, Vec<Raised>)> {
    let mut raised = Vec::new();
    if favorites.is_empty() {
        return Some((settings.to_vec(), floor, raised));
    }
    let parts = proto::fields(settings)?;
    let maps: Vec<&[u8]> = parts
        .iter()
        .filter(|f| f.number == EMOJI_FRECENCY && f.wire == proto::LEN)
        .map(|f| f.data)
        .collect();
    let mut top = floor;
    for m in &maps {
        top = top.max(top_of(m, favorites)?);
    }
    let mut out = if maps.is_empty() {
        settings.to_vec()
    } else {
        proto::map_messages(settings, |n| n == EMOJI_FRECENCY, &mut |_, m| {
            raise_map(m, favorites, top, !partial, &mut raised)
        })?
    };
    if maps.is_empty() && !partial {
        let map = raise_map(&[], favorites, top, true, &mut raised)?;
        proto::put_message(&mut out, EMOJI_FRECENCY, &map);
    }
    Some((out, top, raised))
}

/// `settings` with each value the plugin set ([`Raised::set`], still there) put back to what the
/// account had; an entry the plugin added that is left empty is dropped, and so is an
/// `emoji_frecency` left with no entry. `None` if it does not parse.
pub fn lower(settings: &[u8], raised: &[Raised]) -> Option<Vec<u8>> {
    let lower_map = |m: &[u8]| -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(m.len());
        for f in proto::fields(m)? {
            let parts = (f.number == ENTRY && f.wire == proto::LEN)
                .then(|| entry_parts(f.data))
                .flatten();
            let Some((key, value, r)) = parts.and_then(|(key, value)| {
                let r = raised.iter().find(|r| r.key == key)?;
                Some((key, value, r))
            }) else {
                out.extend_from_slice(f.raw);
                continue;
            };
            let mut values = ranks(&value)?;
            for (v, was) in values.iter_mut().zip(r.was) {
                if *v == Some(r.set) {
                    *v = was;
                }
            }
            let item = with_ranks(&value, values)?;
            if item.is_empty() && r.was == [None, None] {
                continue;
            }
            proto::put_message(&mut out, ENTRY, &entry(&key, &item));
        }
        Some(out)
    };
    let mut out = Vec::with_capacity(settings.len());
    for f in proto::fields(settings)? {
        if f.number == EMOJI_FRECENCY && f.wire == proto::LEN {
            let new = lower_map(f.data)?;
            if new == f.data {
                out.extend_from_slice(f.raw);
            } else if !new.is_empty() {
                proto::put_message(&mut out, EMOJI_FRECENCY, &new);
            }
        } else {
            out.extend_from_slice(f.raw);
        }
    }
    Some(out)
}

pub struct FavoriteEmojiFirst {
    manifest: Manifest,
    /// By account (0: not known): each saves its own frecency.
    seen: Mutex<HashMap<u64, Seen>>,
}

impl FavoriteEmojiFirst {
    pub fn new() -> FavoriteEmojiFirst {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "FavoriteEmojiFirst",
            env!("CARGO_PKG_VERSION"),
            "Favourite emoji first in the emoji autocomplete",
        );
        m.authors = vec!["Aria".into(), "Ven".into()];
        m.vencord = Some("FavoriteEmojiFirst".into());
        FavoriteEmojiFirst {
            manifest: m,
            seen: Mutex::default(),
        }
    }

    fn seen(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Seen>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The base64 settings in `value` given to the client: favourites raised. Whether it changed.
    fn coming_in(&self, host: &mut dyn Host, value: &mut Val, partial: bool) -> bool {
        let Some(settings) = value.as_str().and_then(base64::decode) else {
            return false;
        };
        let Some(listed) = favorites(&settings) else {
            return false;
        };
        let mut all = self.seen();
        let seen = all.entry(host.self_id().unwrap_or(0)).or_default();
        let favs = match listed {
            Some(f) => f,
            // A partial update without the favourites: the last ones still hold.
            None if partial => seen.favorites.clone(),
            None => Vec::new(),
        };
        let floor = if partial { seen.top } else { 0 };
        let Some((new, top, raised)) = raise(&settings, &favs, floor, partial) else {
            return false;
        };
        // Counts only: how a live run tells "no favourites" from "not applied".
        host.log(&format!(
            "favorite_emoji_first: {} favourite(s), {} raised above {top}{}",
            favs.len(),
            raised.len(),
            if partial { " (partial)" } else { "" }
        ));
        if partial {
            seen.raised
                .retain(|r| !raised.iter().any(|n| n.key == r.key));
            seen.raised.extend(raised);
        } else {
            seen.raised = raised;
        }
        seen.favorites = favs;
        seen.top = top;
        drop(all);
        if new == settings {
            return false;
        }
        *value = Val::Str(base64::encode(&new));
        true
    }

    /// The base64 settings in `value` the client sends: the account's own values put back.
    fn going_out(&self, host: &dyn Host, value: &mut Val) -> bool {
        let account = host.self_id().unwrap_or(0);
        let Some(raised) = self.seen().get(&account).map(|seen| seen.raised.clone()) else {
            return false;
        };
        if raised.is_empty() {
            return false;
        }
        let Some(settings) = value.as_str().and_then(base64::decode) else {
            return false;
        };
        let Some(new) = lower(&settings, &raised) else {
            return false;
        };
        if new == settings {
            return false;
        }
        *value = Val::Str(base64::encode(&new));
        true
    }
}

fn verdict(changed: bool) -> Verdict {
    if changed {
        Verdict::Changed
    } else {
        Verdict::Pass
    }
}

impl Default for FavoriteEmojiFirst {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for FavoriteEmojiFirst {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => *method == "PATCH" && *route == ROUTE,
            EventKind::RestResponse { method, route } => {
                matches!(*method, "GET" | "PATCH") && *route == ROUTE
            }
            EventKind::Dispatch { name } => *name == "USER_SETTINGS_PROTO_UPDATE",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest {
                method: "PATCH",
                route: ROUTE,
                body: Some(body),
            } => verdict(
                body.get_mut("settings")
                    .is_some_and(|s| self.going_out(&*host, s)),
            ),
            Event::RestResponse {
                method: "GET" | "PATCH",
                route: ROUTE,
                status: 200..=299,
                body,
            } => verdict(
                body.get_mut("settings")
                    .is_some_and(|s| self.coming_in(host, s, false)),
            ),
            Event::Dispatch {
                name: "USER_SETTINGS_PROTO_UPDATE",
                payload,
                ..
            } => {
                let data = dispatch_data_mut(payload);
                let partial = data.get("partial").and_then(Val::as_bool) == Some(true);
                // Type 2 is `FrecencyUserSettings`.
                let settings = data
                    .get_mut("settings")
                    .filter(|s| s.get("type").and_then(Val::as_i64) == Some(2))
                    .and_then(|s| s.get_mut("proto"));
                verdict(settings.is_some_and(|s| self.coming_in(host, s, partial)))
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `FrecencyItem`: `total_uses`, then `frecency` and `score` when given.
    fn item(uses: u8, ranks: [Option<i32>; 2]) -> Vec<u8> {
        let mut out = vec![0x08, uses];
        out = with_ranks(&out, ranks).unwrap();
        out
    }

    /// `FrecencyUserSettings`: versions, then the favourites (if any), then the emoji frecency
    /// (if any).
    fn settings(favs: Option<&[&str]>, map: Option<&[(&str, Vec<u8>)]>) -> Vec<u8> {
        let mut out = Vec::new();
        proto::put_message(&mut out, 1, &[0x08, 0x01]);
        if let Some(favs) = favs {
            let mut f = Vec::new();
            for e in favs {
                proto::put_message(&mut f, EMOJIS, e.as_bytes());
            }
            proto::put_message(&mut out, FAVORITE_EMOJIS, &f);
        }
        if let Some(map) = map {
            let mut m = Vec::new();
            for (k, v) in map {
                proto::put_message(&mut m, ENTRY, &entry(k, v));
            }
            proto::put_message(&mut out, EMOJI_FRECENCY, &m);
        }
        out
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn favourites_are_ranked_first_and_the_account_gets_its_scores_back() {
        let account = settings(
            Some(&["fire", "1234"]),
            Some(&[
                ("joy", item(9, [Some(40), Some(50)])),
                ("fire", item(3, [Some(10), Some(10)])),
                ("sob", item(2, [Some(-5), None])),
            ]),
        );
        let favs = favorites(&account).unwrap().unwrap();
        assert_eq!(favs, names(&["fire", "1234"]));
        let (shown, top, raised) = raise(&account, &favs, 0, false).unwrap();
        assert_eq!(top, 50);
        assert_eq!(
            shown,
            settings(
                Some(&["fire", "1234"]),
                Some(&[
                    ("joy", item(9, [Some(40), Some(50)])),
                    ("fire", item(3, [Some(52), Some(52)])),
                    ("sob", item(2, [Some(-5), None])),
                    ("1234", with_ranks(&[], [Some(51); 2]).unwrap()),
                ]),
            )
        );
        // Saved unchanged: the account's own settings, byte for byte.
        assert_eq!(lower(&shown, &raised).unwrap(), account);
        // The user used "1234" once in between: the use is kept, the plugin's ranks are not.
        let used = settings(
            Some(&["fire", "1234"]),
            Some(&[
                ("joy", item(9, [Some(40), Some(50)])),
                ("fire", item(3, [Some(52), Some(52)])),
                ("1234", item(1, [Some(30), Some(51)])),
            ]),
        );
        assert_eq!(
            lower(&used, &raised).unwrap(),
            settings(
                Some(&["fire", "1234"]),
                Some(&[
                    ("joy", item(9, [Some(40), Some(50)])),
                    ("fire", item(3, [Some(10), Some(10)])),
                    ("1234", item(1, [Some(30), None])),
                ]),
            )
        );
    }

    #[test]
    fn settings_without_a_frecency_map_get_one_unless_the_update_is_partial() {
        let account = settings(Some(&["fire"]), None);
        let favs = names(&["fire"]);
        let (shown, _, raised) = raise(&account, &favs, 0, false).unwrap();
        assert_eq!(
            shown,
            settings(
                Some(&["fire"]),
                Some(&[("fire", with_ranks(&[], [Some(1); 2]).unwrap())])
            )
        );
        assert_eq!(lower(&shown, &raised).unwrap(), account);
        // A partial update adds nothing it did not carry; the last top still holds.
        let (same, _, none) = raise(&account, &favs, 70, true).unwrap();
        assert_eq!((same, none), (account.clone(), vec![]));
        let part = settings(None, Some(&[("fire", item(4, [Some(1), Some(1)]))]));
        let (new, top, _) = raise(&part, &favs, 70, true).unwrap();
        assert_eq!(top, 70);
        assert_eq!(
            new,
            settings(None, Some(&[("fire", item(4, [Some(71), Some(71)]))]))
        );
        // No favourites, or settings that do not parse: left as they are.
        let plain = settings(None, Some(&[("joy", item(1, [Some(3), None]))]));
        assert_eq!(favorites(&plain), Some(None));
        assert_eq!(raise(&plain, &[], 0, false).unwrap().0, plain);
        assert_eq!(favorites(&[0xff]), None);
    }

    #[test]
    fn the_settings_answer_and_the_patch_are_rewritten() {
        let p = FavoriteEmojiFirst::new();
        let account = settings(
            Some(&["fire"]),
            Some(&[
                ("joy", item(9, [Some(40), Some(50)])),
                ("fire", item(3, [Some(10), Some(10)])),
            ]),
        );
        let mut h = crate::testutil::Rec::default();
        let patch = |p: &FavoriteEmojiFirst, h: &mut crate::testutil::Rec, body: &mut Val| {
            p.on_event(
                h,
                Event::RestRequest {
                    method: "PATCH",
                    route: ROUTE,
                    body: Some(body),
                },
            )
        };
        // Nothing seen yet: the client's PATCH is sent as it is.
        let mut body = Val::map();
        body.set("settings", Val::Str(base64::encode(&account)));
        assert!(p.wants(&EventKind::RestRequest {
            method: "PATCH",
            route: ROUTE
        }));
        assert_eq!(patch(&p, &mut h, &mut body), Verdict::Pass);
        // The GET answer: "fire" raised above "joy".
        let mut answer = Val::map();
        answer.set("settings", Val::Str(base64::encode(&account)));
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: ROUTE
        }));
        let v = p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: ROUTE,
                status: 200,
                body: &mut answer,
            },
        );
        assert_eq!(v, Verdict::Changed);
        let shown = settings(
            Some(&["fire"]),
            Some(&[
                ("joy", item(9, [Some(40), Some(50)])),
                ("fire", item(3, [Some(51), Some(51)])),
            ]),
        );
        assert_eq!(
            answer.str_at(&["settings"]),
            Some(base64::encode(&shown).as_str())
        );
        // The client saves what it was shown: the account's values go back.
        body.set("settings", Val::Str(base64::encode(&shown)));
        assert_eq!(patch(&p, &mut h, &mut body), Verdict::Changed);
        assert_eq!(
            body.str_at(&["settings"]),
            Some(base64::encode(&account).as_str())
        );
        // The other account's favourites do not touch what this one saves.
        h.self_id = Some(2);
        let other = settings(
            Some(&["fire"]),
            Some(&[
                ("joy", item(1, [Some(50), Some(50)])),
                ("fire", item(1, [Some(2), Some(2)])),
            ]),
        );
        answer.set("settings", Val::Str(base64::encode(&other)));
        p.on_event(
            &mut h,
            Event::RestResponse {
                method: "GET",
                route: ROUTE,
                status: 200,
                body: &mut answer,
            },
        );
        h.self_id = None;
        body.set("settings", Val::Str(base64::encode(&shown)));
        assert_eq!(patch(&p, &mut h, &mut body), Verdict::Changed);
        assert_eq!(
            body.str_at(&["settings"]),
            Some(base64::encode(&account).as_str())
        );
        // A type 1 update is another plugin's business, not this one's.
        let mut update = Val::map();
        let mut d = Val::map();
        let mut s = Val::map();
        s.set("type", Val::from_json(serde_json::json!(1)));
        s.set("proto", Val::Str(base64::encode(&account)));
        d.set("settings", s);
        update.set("d", d);
        let v = p.on_event(
            &mut h,
            Event::Dispatch {
                name: "USER_SETTINGS_PROTO_UPDATE",
                payload: &mut update,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(v, Verdict::Pass);
    }
}
