//! Experiment names and local variant overrides (the Experiments page, P.22).
//!
//! Vencord's page sets overrides in the client's `ExperimentStore`. Phoenix keeps its own under
//! `libdiscord.experiment_overrides` in the client's preferences, in a form that is not known (the
//! key is only written by the client's staff page), so the override is made where the client gets
//! its assignments instead: the assignment in `READY` (and `GET /experiments`) is rewritten to the
//! picked variant, which the client then treats as Discord's own.
//!
//! The shapes rewritten, from a recorded Phoenix `READY` (`tests/fixtures/phoenix/READY.json`):
//! - `experiments`: `[hash, revision, bucket, override, population, ...]`;
//! - `guild_experiments`: `[hash, hash_key, revision, populations, overrides, ...]`, where
//!   `overrides` is `[{"k": [guild ids], "b": bucket}]`;
//! - `apex_experiments.assignments`: `{"1" (user) | "2" (server): {unit id: {evaluation_id,
//!   assignments: [[hash, variant, ...]]}}}`.

use phoecord_core::Val;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

/// The bucket of "Not Eligible": no assignment.
pub const NOT_ELIGIBLE: i64 = -1;

/// `hash -> bucket` picked by the user.
pub type Overrides = BTreeMap<u32, i64>;

/// Discord names an experiment by `murmur3_32` of its name.
pub fn murmur3(data: &[u8]) -> u32 {
    let mix = |k: u32| {
        k.wrapping_mul(0xcc9e_2d51)
            .rotate_left(15)
            .wrapping_mul(0x1b87_3593)
    };
    let mut h = 0u32;
    let (words, tail) = data.as_chunks::<4>();
    for w in words {
        h ^= mix(u32::from_le_bytes(*w));
        h = h.rotate_left(13).wrapping_mul(5).wrapping_add(0xe654_6b64);
    }
    if !tail.is_empty() {
        let k = tail
            .iter()
            .rev()
            .fold(0u32, |k, b| (k << 8) | u32::from(*b));
        h ^= mix(k);
    }
    h ^= data.len() as u32;
    h ^= h >> 16;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^ (h >> 16)
}

/// The names this build knows (`scripts/gen_experiment_names.py`), by hash.
pub fn names() -> &'static HashMap<u32, &'static str> {
    static NAMES: OnceLock<HashMap<u32, &'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        include_str!("experiment_names.txt")
            .lines()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| (murmur3(n.as_bytes()), n))
            .collect()
    })
}

pub fn hash_of(v: &Val) -> Option<u32> {
    v.as_i64().and_then(|n| u32::try_from(n).ok())
}

/// What the client was told about an experiment before any override.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Seen {
    /// It is a server's experiment, not an account's.
    pub guild: bool,
    /// It came in the older `experiments` or `guild_experiments` list.
    pub legacy: bool,
    /// The variant assigned to the account; none for a server's, and for one not assigned.
    pub assigned: Option<i64>,
}

/// A map key of the apex kinds: `1` for the account, `2` for servers.
fn kind_of(key: &Val) -> Option<i64> {
    match key {
        Val::Str(s) | Val::Atom(s) => s.parse().ok(),
        Val::Bin(b) => std::str::from_utf8(b).ok()?.parse().ok(),
        other => other.as_i64(),
    }
}

/// The experiments of `d` (a `READY`'s data), as Discord sent them.
pub fn learn(d: &Val) -> HashMap<u32, Seen> {
    let mut seen: HashMap<u32, Seen> = HashMap::new();
    for entry in d.get("experiments").map(Val::as_list).unwrap_or(&[]) {
        let l = entry.as_list();
        if let Some(hash) = l.first().and_then(hash_of) {
            let bucket = l.get(2).and_then(Val::as_i64);
            let one = seen.entry(hash).or_default();
            one.legacy = true;
            one.assigned = bucket.filter(|b| *b >= 0);
        }
    }
    for entry in d.get("guild_experiments").map(Val::as_list).unwrap_or(&[]) {
        if let Some(hash) = entry.as_list().first().and_then(hash_of) {
            let one = seen.entry(hash).or_default();
            one.legacy = true;
            one.guild = true;
        }
    }
    let Some(Val::Map(kinds)) = d.at(&["apex_experiments", "assignments"]) else {
        return seen;
    };
    for (kind, units) in kinds {
        let guild = kind_of(kind) == Some(2);
        let Val::Map(units) = units else { continue };
        for (_, unit) in units {
            for a in unit.get("assignments").map(Val::as_list).unwrap_or(&[]) {
                let l = a.as_list();
                let Some(hash) = l.first().and_then(hash_of) else {
                    continue;
                };
                let one = seen.entry(hash).or_default();
                if guild {
                    one.guild = true;
                } else if let Some(v) = l.get(1).and_then(Val::as_i64) {
                    one.assigned = Some(v);
                }
            }
        }
    }
    seen
}

fn guild_ids(d: &Val) -> Vec<Val> {
    d.get("guilds")
        .map(Val::as_list)
        .unwrap_or(&[])
        .iter()
        .filter_map(|g| g.get("id").cloned())
        .collect()
}

/// An account's assignments (`experiments`, or `assignments` of `GET /experiments`). One not
/// assigned is added unless it is known as a server's.
fn user_list(list: &mut Vec<Val>, overrides: &Overrides, guild: &HashSet<u32>) -> bool {
    let mut changed = false;
    let mut found = HashSet::new();
    for entry in list.iter_mut() {
        let Val::List(l) = entry else { continue };
        let Some(hash) = l.first().and_then(hash_of) else {
            continue;
        };
        let Some(&bucket) = overrides.get(&hash) else {
            continue;
        };
        found.insert(hash);
        if l.len() < 4 {
            l.resize(4, Val::Int(NOT_ELIGIBLE));
        }
        l[2] = Val::Int(bucket);
        l[3] = Val::Int(bucket);
        changed = true;
    }
    for (&hash, &bucket) in overrides {
        if bucket == NOT_ELIGIBLE || found.contains(&hash) || guild.contains(&hash) {
            continue;
        }
        let mut l = vec![
            Val::Int(hash.into()),
            Val::Int(0),
            Val::Int(bucket),
            Val::Int(bucket),
            Val::Int(0),
            Val::Int(0),
            Val::Int(0),
            Val::Int(0),
        ];
        l.extend([Val::Null, Val::Null, Val::Null]);
        list.push(Val::List(l));
        changed = true;
    }
    changed
}

/// Server experiments: ours becomes the only override, for every server of the account.
fn guild_list(list: &mut [Val], overrides: &Overrides, guilds: &[Val]) -> bool {
    if guilds.is_empty() {
        return false;
    }
    let mut changed = false;
    for entry in list {
        let Val::List(l) = entry else { continue };
        let bucket = l.first().and_then(hash_of).and_then(|h| overrides.get(&h));
        let Some(&bucket) = bucket else { continue };
        if l.len() < 5 {
            l.resize(5, Val::List(Vec::new()));
        }
        l[4] = Val::List(vec![Val::Map(vec![
            (Val::Str("k".into()), Val::List(guilds.to_vec())),
            (Val::Str("b".into()), Val::Int(bucket)),
        ])]);
        changed = true;
    }
    changed
}

/// One apex unit's `assignments`: changed, removed (Not Eligible) or added.
fn unit(unit: &mut Val, wanted: &Overrides) -> bool {
    let Some(list) = unit.get_mut("assignments").and_then(Val::as_list_mut) else {
        return false;
    };
    let mut changed = false;
    let mut found = HashSet::new();
    list.retain_mut(|a| {
        let Val::List(l) = a else { return true };
        let Some(hash) = l.first().and_then(hash_of) else {
            return true;
        };
        let Some(&bucket) = wanted.get(&hash) else {
            return true;
        };
        found.insert(hash);
        changed = true;
        if bucket == NOT_ELIGIBLE || l.len() < 2 {
            return false;
        }
        l[1] = Val::Int(bucket);
        true
    });
    for (&hash, &bucket) in wanted {
        if bucket != NOT_ELIGIBLE && !found.contains(&hash) {
            list.push(Val::List(vec![
                Val::Int(hash.into()),
                Val::Int(bucket),
                Val::Int(0),
                Val::Int(0),
            ]));
            changed = true;
        }
    }
    changed
}

fn apex(d: &mut Val, overrides: &Overrides, seen: &HashMap<u32, Seen>, me: Option<u64>) -> bool {
    let guilds = guild_ids(d);
    let Some(Val::Map(kinds)) = d
        .get_mut("apex_experiments")
        .and_then(|a| a.get_mut("assignments"))
    else {
        return false;
    };
    let mut changed = false;
    for (kind, id) in [(1i64, "1"), (2, "2")] {
        let wanted: Overrides = overrides
            .iter()
            // The older lists' experiments are not apex ones.
            .filter(|(h, _)| !seen.get(h).is_some_and(|s| s.legacy))
            .filter(|(h, _)| seen.get(h).is_some_and(|s| s.guild) == (kind == 2))
            .map(|(&h, &b)| (h, b))
            .collect();
        if wanted.is_empty() {
            continue;
        }
        if !kinds.iter().any(|(k, _)| kind_of(k) == Some(kind)) {
            kinds.push((Val::Str(id.into()), Val::map()));
        }
        let Some((_, Val::Map(units))) = kinds.iter_mut().find(|(k, _)| kind_of(k) == Some(kind))
        else {
            continue;
        };
        // A unit that has none of these yet: the account's own, or each of its servers'.
        let missing: Vec<Val> = if kind == 1 {
            let mine = me.filter(|_| units.is_empty());
            mine.map(|m| Val::Str(m.to_string())).into_iter().collect()
        } else {
            guilds
                .iter()
                .filter(|g| !units.iter().any(|(k, _)| k.snowflake() == g.snowflake()))
                .filter_map(|g| g.snowflake())
                .map(|g| Val::Str(g.to_string()))
                .collect()
        };
        for key in missing {
            units.push((
                key,
                Val::Map(vec![
                    (Val::Str("evaluation_id".into()), Val::Null),
                    (Val::Str("assignments".into()), Val::List(Vec::new())),
                ]),
            ));
        }
        for (_, one) in units.iter_mut() {
            changed |= unit(one, &wanted);
        }
    }
    changed
}

fn guild_set(seen: &HashMap<u32, Seen>) -> HashSet<u32> {
    seen.iter()
        .filter(|(_, s)| s.guild)
        .map(|(&h, _)| h)
        .collect()
}

/// Rewrite `READY`'s data to the overrides; `seen` is [`learn`]'s of the same data.
pub fn apply_ready(
    d: &mut Val,
    overrides: &Overrides,
    seen: &HashMap<u32, Seen>,
    me: Option<u64>,
) -> bool {
    if overrides.is_empty() {
        return false;
    }
    let mut changed = false;
    if let Some(list) = d.get_mut("experiments").and_then(Val::as_list_mut) {
        changed |= user_list(list, overrides, &guild_set(seen));
    }
    let guilds = guild_ids(d);
    if let Some(list) = d.get_mut("guild_experiments").and_then(Val::as_list_mut) {
        changed |= guild_list(list, overrides, &guilds);
    }
    changed | apex(d, overrides, seen, me)
}

/// Rewrite the answer of `GET /experiments`; `guilds` are the account's server ids.
pub fn apply_rest(
    body: &mut Val,
    overrides: &Overrides,
    seen: &HashMap<u32, Seen>,
    guilds: &[Val],
) -> bool {
    if overrides.is_empty() {
        return false;
    }
    let mut changed = false;
    if let Some(list) = body.get_mut("assignments").and_then(Val::as_list_mut) {
        changed |= user_list(list, overrides, &guild_set(seen));
    }
    if let Some(list) = body.get_mut("guild_experiments").and_then(Val::as_list_mut) {
        changed |= guild_list(list, overrides, guilds);
    }
    changed
}

/// The server ids of a `READY`'s data, kept for [`apply_rest`].
pub fn guilds_of(d: &Val) -> Vec<Val> {
    guild_ids(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::j;

    const READY: &str = r#"{"user":{"id":"5"},"guilds":[{"id":"100"},{"id":"101"}],
        "experiments":[[10,3,1,-1,0,5,0,0,null,null,null]],
        "guild_experiments":[[20,null,1,[],[],[],null,null,0,0]],
        "apex_experiments":{"assignments":{
            "1":{"5":{"evaluation_id":"e","assignments":[[30,1,0,1]]}},
            "2":{"100":{"evaluation_id":null,"assignments":[[40,1,0,1]]}}}}}"#;

    fn overridden(o: &[(u32, i64)]) -> Val {
        let mut d = j(READY);
        let seen = learn(&d);
        apply_ready(&mut d, &o.iter().copied().collect(), &seen, Some(5));
        d
    }

    fn json(v: &str) -> Val {
        j(v)
    }

    #[test]
    fn hashes_match_discords() {
        // From the recorded READY: the hash of a name the client's binary holds.
        assert_eq!(murmur3(b""), 0);
        assert_eq!(murmur3(b"hello"), 0x248b_fa47);
        assert!(names().len() > 400);
        assert!(
            names()
                .values()
                .any(|n| *n == "2026-12-account-popout-cleanup")
        );
        for (h, n) in names() {
            assert_eq!(*h, murmur3(n.as_bytes()));
        }
    }

    #[test]
    fn learns_what_discord_assigned() {
        let seen = learn(&j(READY));
        assert_eq!(seen[&10].assigned, Some(1));
        assert!(seen[&20].guild && seen[&40].guild);
        assert_eq!(seen[&30].assigned, Some(1));
        assert!(!seen[&30].guild);
    }

    #[test]
    fn nothing_without_overrides() {
        assert_eq!(overridden(&[]), j(READY));
    }

    #[test]
    fn assigned_experiments_change_in_place() {
        let d = overridden(&[(10, 2), (20, 1), (30, 3), (40, 0)]);
        let first = &d.get("experiments").unwrap().as_list()[0].as_list()[..4];
        assert_eq!(first, json("[10,3,2,2]").as_list());
        let guild = &d.get("guild_experiments").unwrap().as_list()[0].as_list()[4];
        assert_eq!(*guild, json(r#"[{"k":["100","101"],"b":1}]"#));
        let apex = d.at(&["apex_experiments", "assignments"]).unwrap();
        assert_eq!(
            *apex.at(&["1", "5", "assignments"]).unwrap(),
            json("[[30,3,0,1]]")
        );
        assert_eq!(
            *apex.at(&["2", "100", "assignments"]).unwrap(),
            json("[[40,0,0,1]]")
        );
        // The other server gets a unit of its own.
        assert_eq!(
            *apex.at(&["2", "101", "assignments"]).unwrap(),
            json("[[40,0,0,0]]")
        );
    }

    #[test]
    fn unassigned_are_added_and_not_eligible_removed() {
        let d = overridden(&[(99, 1), (30, NOT_ELIGIBLE)]);
        let apex = d.at(&["apex_experiments", "assignments"]).unwrap();
        assert_eq!(
            *apex.at(&["1", "5", "assignments"]).unwrap(),
            json("[[99,1,0,0]]")
        );
        let user = d.get("experiments").unwrap().as_list();
        assert_eq!(user.len(), 2);
        assert_eq!(&user[1].as_list()[..4], json("[99,0,1,1]").as_list());
        // Not eligible and not assigned: nothing to add.
        let d = overridden(&[(98, NOT_ELIGIBLE)]);
        assert_eq!(d, j(READY));
    }

    #[test]
    fn rest_answer_is_rewritten() {
        let mut body =
            json(r#"{"assignments":[[10,3,1,-1]],"guild_experiments":[[20,null,1,[],[]]]}"#);
        let seen = learn(&j(READY));
        let o = Overrides::from([(10, 4), (20, 1)]);
        assert!(apply_rest(&mut body, &o, &seen, &[Val::Str("100".into())]));
        assert_eq!(*body.get("assignments").unwrap(), json("[[10,3,4,4]]"));
        assert_eq!(
            body.get("guild_experiments").unwrap().as_list()[0].as_list()[4],
            json(r#"[{"k":["100"],"b":1}]"#)
        );
    }

    #[test]
    fn odd_shapes_are_left_alone() {
        for text in [
            r#"{}"#,
            r#"{"experiments":"x","guild_experiments":[5,[]],"apex_experiments":[]}"#,
            r#"{"apex_experiments":{"assignments":{"1":5,"2":{"1":7}}}}"#,
        ] {
            let mut d = j(text);
            let seen = learn(&d);
            apply_ready(&mut d, &Overrides::from([(5, 1)]), &seen, None);
        }
    }
}
