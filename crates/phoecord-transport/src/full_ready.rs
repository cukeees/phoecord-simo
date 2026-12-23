//! A full `READY` for every client (owner's ruling, 2026-11-26).
//!
//! Desktop Phoenix keeps its own cache and tells the gateway in `IDENTIFY` which version of each
//! guild it already holds (`d.client_state.guild_versions`). The gateway then sends every such
//! guild in `READY` as `data_mode: "partial"`: no `channels`, `roles`, `emojis`, `stickers` or
//! `properties`, only changes against the cache (2.1.4). Plugins that build their picture from
//! `READY` see nothing there. With an empty `guild_versions` the gateway sends every guild in
//! full, as on a first sign-in, which the client handles as well: it only costs a bigger `READY`.

use phoecord_core::Val;

/// The ids of the servers `d.client_state.guild_versions` of an `IDENTIFY` (op 2) names: the
/// servers the client holds in its cache, so the ones `READY` is expected to carry.
pub fn cached_guilds(payload: &Val) -> Vec<u64> {
    if payload.get("op").and_then(Val::as_i64) != Some(2) {
        return Vec::new();
    }
    match payload.at(&["d", "client_state", "guild_versions"]) {
        Some(Val::Map(m)) => m
            .iter()
            .filter_map(|(k, _)| match k {
                Val::Str(s) | Val::Atom(s) => s.parse().ok(),
                other => other.snowflake(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The ids of the servers a `READY` payload's `d` carries (`guilds`), and of the ones it names
/// unavailable (`unavailable_guilds`).
pub fn ready_guilds(d: &Val) -> (Vec<u64>, Vec<u64>) {
    let ids = |key| -> Vec<u64> {
        d.get(key)
            .map(Val::as_list)
            .unwrap_or_default()
            .iter()
            .filter_map(|g| g.id_at(&["id"]).or_else(|| g.snowflake()))
            .collect()
    };
    (ids("guilds"), ids("unavailable_guilds"))
}

/// Empties `d.client_state.guild_versions` of an `IDENTIFY` (op 2) so the gateway answers with a
/// full `READY`. Returns how many cached guild versions were dropped, `None` when `payload` is not
/// an `IDENTIFY` or names none (nothing changed then).
pub fn ask_full_ready(payload: &mut Val) -> Option<usize> {
    if payload.get("op").and_then(Val::as_i64) != Some(2) {
        return None;
    }
    let versions = payload
        .get_mut("d")?
        .get_mut("client_state")?
        .get_mut("guild_versions")?;
    let n = match versions {
        Val::Map(m) if !m.is_empty() => m.len(),
        _ => return None,
    };
    *versions = Val::map();
    Some(n)
}

/// Sets `d.client_state.private_channels_version` of an `IDENTIFY` to "none cached" the same way,
/// so `READY` carries every DM channel: PinDMs finds a user's DM among them, since the user menu
/// of Phoenix 0.1.0.2498 gives no channel, and ReadAllNotificationsButton sees every DM's last
/// message. Whether it changed.
pub fn ask_private_channels(payload: &mut Val) -> bool {
    ask_none_cached(payload, "private_channels_version")
}

/// Sets `d.client_state.read_state_version` of an `IDENTIFY` to "none cached", so `READY` carries
/// every read state (`read_state.partial: false`) instead of only the ones changed since the
/// client's cache (#782: ReadAllNotificationsButton saw two or three read states of hundreds and
/// so found almost nothing unread). The client takes a full list as on a first sign-in. Whether
/// it changed.
pub fn ask_full_read_state(payload: &mut Val) -> bool {
    ask_none_cached(payload, "read_state_version")
}

/// Sets `d.client_state.<field>` of an `IDENTIFY` to `0`, keeping the type the client sent (a
/// string or a number). Whether it changed; an `IDENTIFY` without the field is left alone.
fn ask_none_cached(payload: &mut Val, field: &str) -> bool {
    if payload.get("op").and_then(Val::as_i64) != Some(2) {
        return false;
    }
    let Some(version) = payload
        .get_mut("d")
        .and_then(|d| d.get_mut("client_state"))
        .and_then(|s| s.get_mut(field))
    else {
        return false;
    };
    // The field keeps the type the client sent.
    let none = match version.as_str() {
        Some(_) => serde_json::json!("0"),
        None => serde_json::json!(0),
    };
    let none = Val::from_json(none);
    if *version == none {
        return false;
    }
    *version = none;
    true
}

/// For a `READY` payload's `d`: how many guilds arrived partial, out of how many.
pub fn partial_guilds(d: &Val) -> (usize, usize) {
    let Some(Val::List(guilds)) = d.get("guilds") else {
        return (0, 0);
    };
    let partial = guilds
        .iter()
        .filter(|g| g.str_at(&["data_mode"]) == Some("partial"))
        .count();
    (partial, guilds.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn j(s: &str) -> Val {
        Val::from_json(serde_json::from_str(s).unwrap())
    }

    #[test]
    fn an_identify_with_cached_dms_asks_for_them() {
        let mut p = j(r#"{"op":2,"d":{"client_state":{"private_channels_version":"12"}}}"#);
        assert!(ask_private_channels(&mut p));
        assert_eq!(
            p.str_at(&["d", "client_state", "private_channels_version"]),
            Some("0")
        );
        assert!(!ask_private_channels(&mut p), "already none");
        let mut n = j(r#"{"op":2,"d":{"client_state":{"private_channels_version":12}}}"#);
        assert!(ask_private_channels(&mut n));
    }

    #[test]
    fn an_identify_with_cached_read_states_asks_for_all_of_them() {
        let mut p =
            j(r#"{"op":2,"d":{"client_state":{"read_state_version":51362,"guild_versions":{}}}}"#);
        assert!(ask_full_read_state(&mut p));
        assert_eq!(
            p.at(&["d", "client_state", "read_state_version"])
                .and_then(Val::as_i64),
            Some(0)
        );
        assert!(!ask_full_read_state(&mut p), "already none");
        let mut s = j(r#"{"op":2,"d":{"client_state":{"read_state_version":"7"}}}"#);
        assert!(ask_full_read_state(&mut s));
        assert_eq!(
            s.str_at(&["d", "client_state", "read_state_version"]),
            Some("0")
        );
        for other in [
            r#"{"op":2,"d":{"client_state":{}}}"#,
            r#"{"op":3,"d":{"client_state":{"read_state_version":5}}}"#,
        ] {
            let mut o = j(other);
            let before = o.clone();
            assert!(!ask_full_read_state(&mut o), "{other}");
            assert_eq!(o, before);
        }
    }

    #[test]
    fn an_identify_with_cached_guilds_asks_for_everything() {
        let mut p = j(
            r#"{"op":2,"d":{"token":"t","client_state":{"guild_versions":{"1":5,"2":9},"highest_last_message_id":"0"}}}"#,
        );
        assert_eq!(ask_full_ready(&mut p), Some(2));
        assert_eq!(
            p.at(&["d", "client_state", "guild_versions"]),
            Some(&Val::map())
        );
        // Everything else is left as the client sent it.
        assert_eq!(p.str_at(&["d", "token"]), Some("t"));
        assert_eq!(
            p.str_at(&["d", "client_state", "highest_last_message_id"]),
            Some("0")
        );
        // A second pass has nothing left to drop.
        assert_eq!(ask_full_ready(&mut p), None);
    }

    #[test]
    fn other_frames_and_identifies_without_a_cache_are_untouched() {
        for s in [
            r#"{"op":1,"d":42}"#,
            r#"{"op":3,"d":{"status":"online"}}"#,
            r#"{"op":2,"d":{"token":"t"}}"#,
            r#"{"op":2,"d":{"client_state":{"guild_versions":{}}}}"#,
        ] {
            let mut p = j(s);
            let before = p.clone();
            assert_eq!(ask_full_ready(&mut p), None, "{s}");
            assert_eq!(p, before, "{s}");
        }
    }

    #[test]
    fn the_cached_and_the_delivered_servers_are_listed() {
        let p = j(r#"{"op":2,"d":{"client_state":{"guild_versions":{"1":5,"2":9}}}}"#);
        assert_eq!(cached_guilds(&p), vec![1, 2]);
        assert!(cached_guilds(&j(r#"{"op":1,"d":null}"#)).is_empty());
        let d = j(r#"{"guilds":[{"id":"1"},{"id":"3"}],"unavailable_guilds":["4"]}"#);
        assert_eq!(ready_guilds(&d), (vec![1, 3], vec![4]));
    }

    #[test]
    fn partial_guilds_are_counted_in_ready() {
        let d = j(
            r#"{"guilds":[{"id":"1","data_mode":"partial"},{"id":"2","data_mode":"full"},{"id":"3"}]}"#,
        );
        assert_eq!(partial_guilds(&d), (1, 3));
        assert_eq!(partial_guilds(&j(r#"{"user":{}}"#)), (0, 0));
    }

    #[test]
    fn the_phoenix_ready_fixture_is_partial() {
        // Recorded on Phoenix 0.1.0.2208 before this change (2.1.4): every guild partial.
        let text = include_str!("../../../tests/fixtures/phoenix/READY.json");
        let v = j(text);
        let d = v.get("d").unwrap_or(&v);
        let (partial, total) = partial_guilds(d);
        assert!(total > 0 && partial == total, "{partial} of {total}");
    }
}
