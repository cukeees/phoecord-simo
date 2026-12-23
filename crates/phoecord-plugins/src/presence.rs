//! Your own presence as the client sends it, for the plugins of stage 1.2.13.
//!
//! The client says who you are to others in two gateway frames: identify (`op 2`, the presence is
//! `d.presence`) and presence update (`op 3`, the presence is `d`). Both hold `status` (`online`,
//! `idle`, `dnd`, `invisible`), `since` (ms, when you went idle, else 0), `afk` and `activities`
//! (games, Spotify, Rich Presence, the custom status). A plugin rewrites them in place.
//!
//! Plugins that add an activity of their own (CustomRPC, MusicRichPresence) keep it in an
//! [`Owned`]: on every presence they remove the activity they added last time, remember the rest
//! as the client's presence and add their current one. To change it between client frames they
//! send that remembered presence again with `Host::emit_send`, which passes the plugin chain too,
//! so every plugin adds and filters as usual.

use phoecord_core::{Host, Val};
use std::collections::HashMap;

/// Gateway opcode of identify.
pub const IDENTIFY: i64 = 2;
/// Gateway opcode of a presence update.
pub const PRESENCE: i64 = 3;

/// Activity types.
pub const PLAYING: i64 = 0;
pub const STREAMING: i64 = 1;
pub const LISTENING: i64 = 2;
pub const WATCHING: i64 = 3;
pub const CUSTOM_STATUS: i64 = 4;
pub const COMPETING: i64 = 5;

/// Whether a send opcode carries a presence.
pub fn carries_presence(op: i64) -> bool {
    op == IDENTIFY || op == PRESENCE
}

/// The presence inside a whole send frame (`d.presence` for identify, `d` for a presence update).
pub fn presence_mut(frame: &mut Val) -> Option<&mut Val> {
    let op = frame.get("op").and_then(Val::as_i64)?;
    let d = frame.get_mut("d")?;
    match op {
        IDENTIFY => d.get_mut("presence"),
        PRESENCE => Some(d),
        _ => None,
    }
}

pub fn presence(frame: &Val) -> Option<&Val> {
    let op = frame.get("op").and_then(Val::as_i64)?;
    let d = frame.get("d")?;
    match op {
        IDENTIFY => d.get("presence"),
        PRESENCE => Some(d),
        _ => None,
    }
}

/// The activities of a presence, created empty when missing.
pub fn activities_mut(presence: &mut Val) -> Option<&mut Vec<Val>> {
    if !matches!(presence.get("activities"), Some(Val::List(_))) {
        presence.set("activities", Val::List(Vec::new()));
    }
    presence.get_mut("activities").and_then(Val::as_list_mut)
}

pub fn activity_type(a: &Val) -> Option<i64> {
    a.get("type").and_then(Val::as_i64)
}

/// A string field of an activity; snowflakes may come as numbers in ETF.
pub fn text(a: &Val, key: &str) -> Option<String> {
    match a.get(key)? {
        Val::Int(n) => Some(n.to_string()),
        Val::Big(n) => Some(n.to_string()),
        Val::Bin(b) | Val::Charlist(b) => Some(String::from_utf8_lossy(b).into_owned()),
        v => v.as_str().map(str::to_string),
    }
}

/// The presence update frame (`op 3`) for a presence.
pub fn update_frame(presence: Val) -> Val {
    let mut frame = Val::map();
    frame.set("op", Val::Int(PRESENCE));
    frame.set("d", presence);
    frame
}

/// An activity a plugin adds to every presence, and the client's presence without it.
#[derive(Default)]
pub struct Owned {
    /// What the plugin added last time (removed from the next presence before adding again).
    pub added: Option<Val>,
    /// The activity to add from now on.
    pub current: Option<Val>,
    /// The last presence of each account that passed, without this plugin's activity: what to
    /// send again. An identify does not say whose it is yet: `None`.
    bases: HashMap<Option<u64>, Val>,
}

impl Owned {
    /// Rewrite one presence, sent by `host`'s account as `op`: drop the old activity, remember
    /// the rest, add the current one. Whether the presence changed.
    pub fn apply(&mut self, host: &dyn Host, op: i64, presence: &mut Val) -> bool {
        let Some(list) = activities_mut(presence) else {
            return false;
        };
        let before = list.len();
        if let Some(old) = &self.added {
            list.retain(|a| a != old);
        }
        let removed = list.len() != before;
        let account = host.self_id().filter(|_| op != IDENTIFY);
        self.bases.insert(account, presence.clone());
        let list = activities_mut(presence).expect("created above");
        match &self.current {
            Some(a) => {
                list.push(a.clone());
                self.added = Some(a.clone());
                true
            }
            None => {
                self.added = None;
                removed
            }
        }
    }

    /// The last presence of `host`'s account, without this plugin's activity.
    pub fn base(&self, host: &dyn Host) -> Option<&Val> {
        self.bases
            .get(&host.self_id())
            .or_else(|| self.bases.get(&None))
    }

    /// The presence to send again as `host`'s account now that `current` changed (the update's
    /// `d`: `emit_send` frames it as op 3 itself), or `None` before the client has sent one.
    pub fn resend(&self, host: &dyn Host) -> Option<Val> {
        self.base(host).cloned()
    }
}

/// The asset id Rich Presence wants for an image `key` of application `app` (the client's
/// `ApplicationAssetUtils.fetchAssetIds`): a link becomes `mp:<path>` through
/// `POST /applications/{app}/external-assets`, a name is looked up in
/// `GET /oauth2/applications/{app}/assets`. Answers are kept in `cache`; `None` when Discord has
/// no such asset or refused.
///
/// Unverified against a live client: both routes are the ones Rich Presence tools use.
pub fn asset_id(
    host: &mut dyn phoecord_core::Host,
    cache: &mut std::collections::HashMap<String, String>,
    app: &str,
    key: &str,
) -> Option<String> {
    let cache_key = format!("{app}\u{0}{key}");
    // A refusal is kept too (as ""), so a missing asset is not asked for on every presence.
    if let Some(id) = cache.get(&cache_key) {
        return (!id.is_empty()).then(|| id.clone());
    }
    // Not asked at all, or told to wait: no answer about the asset, the next presence asks again.
    let mut unasked = false;
    let ok = |r: Result<phoecord_core::plugin::HostResponse, String>| match r {
        Ok(r) if (200..300).contains(&r.status) => r.body,
        Ok(r) => {
            unasked = r.status == 429;
            None
        }
        Err(e) => {
            unasked = e.starts_with("rate limited") || e.starts_with("client not signed in");
            None
        }
    };
    let id = lookup(host, app, key, ok).unwrap_or_default();
    if !unasked {
        cache.insert(cache_key, id.clone());
    }
    (!id.is_empty()).then_some(id)
}

fn lookup(
    host: &mut dyn phoecord_core::Host,
    app: &str,
    key: &str,
    ok: impl FnOnce(Result<phoecord_core::plugin::HostResponse, String>) -> Option<Val>,
) -> Option<String> {
    let id = if key.starts_with("https://") || key.starts_with("http://") {
        let mut body = Val::map();
        body.set("urls", Val::List(vec![Val::Str(key.to_string())]));
        let answer = ok(host.rest(
            "POST",
            &format!("/applications/{app}/external-assets"),
            Some(&body),
        ))?;
        let path = answer.as_list().first()?.str_at(&["external_asset_path"])?;
        format!("mp:{path}")
    } else {
        let answer = ok(host.rest("GET", &format!("/oauth2/applications/{app}/assets"), None))?;
        let asset = answer
            .as_list()
            .iter()
            .find(|a| a.str_at(&["name"]) == Some(key))?;
        text(asset, "id")?
    };
    Some(id)
}

/// Drop the empty fields of an activity (`null`, `""`, `[]`, `{}`), except `type` (Vencord does
/// this before sending one).
pub fn drop_empty(activity: &mut Val) {
    if let Val::Map(fields) = activity {
        fields.retain(|(k, v)| {
            k.as_str() == Some("type")
                || !matches!(v, Val::Null)
                    && !matches!(v, Val::Str(s) if s.is_empty())
                    && !matches!(v, Val::List(l) if l.is_empty())
                    && !matches!(v, Val::Map(m) if m.is_empty())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    #[test]
    fn assets_from_links_and_names_are_cached() {
        let mut h = crate::testutil::Rec::default()
            .answer(
                "POST",
                "/applications/5/external-assets",
                200,
                r#"[{"url":"https://x/a.png","external_asset_path":"external/abc"}]"#,
            )
            .answer(
                "GET",
                "/oauth2/applications/5/assets",
                200,
                r#"[{"id":"77","name":"logo","type":1}]"#,
            );
        let mut cache = std::collections::HashMap::new();
        assert_eq!(
            asset_id(&mut h, &mut cache, "5", "https://x/a.png").as_deref(),
            Some("mp:external/abc")
        );
        assert_eq!(
            asset_id(&mut h, &mut cache, "5", "logo").as_deref(),
            Some("77")
        );
        assert_eq!(
            asset_id(&mut h, &mut cache, "5", "logo").as_deref(),
            Some("77")
        );
        assert_eq!(asset_id(&mut h, &mut cache, "5", "missing"), None);
        assert_eq!(asset_id(&mut h, &mut cache, "5", "missing"), None);
        assert_eq!(h.rest_calls.len(), 3, "answers and refusals are cached");
        // At the identify nobody is signed in yet: that says nothing about the asset.
        let mut fresh = std::collections::HashMap::new();
        h.rest_refused = Some("client not signed in yet".into());
        assert_eq!(asset_id(&mut h, &mut fresh, "5", "logo"), None);
        h.rest_refused = None;
        assert_eq!(
            asset_id(&mut h, &mut fresh, "5", "logo").as_deref(),
            Some("77")
        );
        let mut a = j(r#"{"type":0,"name":"x","state":"","buttons":[],"assets":{},"party":null}"#);
        drop_empty(&mut a);
        assert_eq!(a, j(r#"{"type":0,"name":"x"}"#));
    }

    #[test]
    fn finds_the_presence_in_identify_and_updates() {
        let mut id = j(r#"{"op":2,"d":{"token":"x","presence":{"status":"dnd","activities":[]}}}"#);
        assert_eq!(
            presence_mut(&mut id).unwrap().str_at(&["status"]),
            Some("dnd")
        );
        let up = j(r#"{"op":3,"d":{"status":"idle"}}"#);
        assert_eq!(presence(&up).unwrap().str_at(&["status"]), Some("idle"));
        assert!(presence(&j(r#"{"op":1,"d":5}"#)).is_none());
        assert!(carries_presence(2) && carries_presence(3) && !carries_presence(4));
    }

    #[test]
    fn each_account_gets_its_own_presence_again() {
        let mut own = Owned::default();
        let mut h = crate::testutil::Rec {
            self_id: Some(1),
            ..Default::default()
        };
        own.apply(&h, PRESENCE, &mut j(r#"{"status":"dnd","activities":[]}"#));
        // The second account signs in while events still speak for the first.
        own.apply(
            &h,
            IDENTIFY,
            &mut j(r#"{"status":"unknown","activities":[]}"#),
        );
        h.self_id = Some(2);
        assert_eq!(
            own.resend(&h).unwrap().str_at(&["status"]),
            Some("unknown"),
            "all that is known of it"
        );
        own.apply(&h, PRESENCE, &mut j(r#"{"status":"idle","activities":[]}"#));
        assert_eq!(own.resend(&h).unwrap().str_at(&["status"]), Some("idle"));
        h.self_id = Some(1);
        assert_eq!(own.resend(&h).unwrap().str_at(&["status"]), Some("dnd"));
    }

    #[test]
    fn owned_activity_is_replaced_not_stacked() {
        let h = crate::testutil::Rec::default();
        let mut own = Owned {
            current: Some(j(r#"{"type":0,"name":"Mine"}"#)),
            ..Owned::default()
        };
        let mut p = j(r#"{"status":"online","activities":[{"type":4,"name":"Custom Status"}]}"#);
        assert!(own.apply(&h, PRESENCE, &mut p));
        assert_eq!(p.at(&["activities"]).unwrap().as_list().len(), 2);
        // The resent presence passes again: still one copy, base without it.
        // `emit_send` frames the payload itself: a frame here would go out as `d` of another.
        let resent = own.resend(&h).unwrap();
        assert!(resent.at(&["op"]).is_none());
        let mut again = update_frame(resent);
        assert!(own.apply(&h, PRESENCE, presence_mut(&mut again).unwrap()));
        assert_eq!(again.at(&["d", "activities"]).unwrap().as_list().len(), 2);
        assert_eq!(
            own.base(&h)
                .unwrap()
                .at(&["activities"])
                .unwrap()
                .as_list()
                .len(),
            1
        );
        // Switched off: the old copy is removed once, then nothing changes.
        own.current = None;
        let mut with_old = again.get("d").unwrap().clone();
        assert!(own.apply(&h, PRESENCE, &mut with_old));
        assert_eq!(with_old.at(&["activities"]).unwrap().as_list().len(), 1);
        let mut clean = with_old.clone();
        assert!(!own.apply(&h, PRESENCE, &mut clean));
        let mut none = j(r#"{"status":"online"}"#);
        assert!(!own.apply(&h, PRESENCE, &mut none));
        assert_eq!(none.at(&["activities"]).unwrap().as_list().len(), 0);
    }
}
