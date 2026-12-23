//! IgnoreCalls: incoming calls from chosen people, DMs or everyone do not ring (the reference mod:
//! ignore-calls, itself after Equicord's IgnoreCalls).
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//! A ring is the call's `ringing` list: Discord rings and opens its incoming-call screen when
//! your id is in the `ringing` of a `CALL_CREATE` (a new call) or `CALL_UPDATE` (a ring sent again
//! into a call already going). This plugin takes your id out of that list when the call comes
//! from someone you ignore, so the call still exists and can be joined from its DM, it only does
//! not ring. That is a gateway rewrite, so it works the same on every OS and client.
//!
//! Who is "from": the DM's channel id (a group DM is ignored by its id), or anyone already in the
//! call's voice states (kept from `CALL_CREATE` and `VOICE_STATE_UPDATE`, so a ring resent after
//! the caller joined still matches).
//!
//! Settings (`[plugins.ignore_calls]`, off by default):
//! - `all` (`false`): never ring for any incoming call.
//! - `ids` (list): user or DM channel ids to ignore; mentions (`<@id>`) and commas are accepted.
//! - `notify` (`true`): a notification when a call is silenced, so it is not missed entirely.
//!
//! The user menu's "Ignore / Stop ignoring calls" entry adds or removes that user in a second
//! list kept by the plugin (`kv`), so it does not touch the `ids` setting; both lists apply.
//!
//! Notes: no `/ignorecalls` command (a DM's id goes in `ids`), and one menu entry
//! that toggles instead of two that show by state (a menu entry's label is fixed); a toast is a
//! desktop notification.

use crate::state::{Shared, VoiceStates, dispatch_data_mut, is_one_of};
use phoecord_core::{
    Event, EventKind, Host, Manifest, MenuEntry, MenuKind, Plugin, UiEvent, Val, Verdict,
};
use std::collections::HashSet;

const PLUGIN_ID: &str = "ignore_calls";
const MENU_IGNORE: &str = "ignore_calls";
const KV_IGNORED: &str = "ignored";
/// The dispatches that carry `ringing`.
const RING_EVENTS: &[&str] = &["CALL_CREATE", "CALL_UPDATE"];

#[derive(Default)]
struct State {
    voice: VoiceStates,
    /// Calls already announced, so a ring sent again does not notify again.
    noticed: HashSet<u64>,
}

/// The ids in `text`: separated by commas or spaces, mentions allowed, anything else skipped.
fn typed_ids(text: &str) -> Vec<u64> {
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|word| {
            let id = word
                .strip_prefix("<@!")
                .or_else(|| word.strip_prefix("<@"))
                .or_else(|| word.strip_prefix("<#"))
                .and_then(|m| m.strip_suffix('>'))
                .unwrap_or(word);
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            id.parse().ok()
        })
        .collect()
}

fn flag(host: &dyn Host, key: &str, default: bool) -> bool {
    host.setting(key)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

/// The `ids` setting.
fn setting_ids(host: &dyn Host) -> Vec<u64> {
    match host.setting("ids") {
        Some(Val::Str(s)) => typed_ids(&s),
        Some(Val::List(items)) => items
            .iter()
            .filter_map(Val::as_str)
            .flat_map(typed_ids)
            .collect(),
        _ => Vec::new(),
    }
}

/// The users the menu added.
fn menu_ids(host: &dyn Host) -> Vec<u64> {
    match host.kv_get(KV_IGNORED) {
        Some(Val::List(items)) => items.iter().filter_map(Val::snowflake).collect(),
        _ => Vec::new(),
    }
}

fn toggle(host: &mut dyn Host, user: u64) {
    let mut ids = menu_ids(&*host);
    let key = if let Some(at) = ids.iter().position(|&i| i == user) {
        ids.remove(at);
        "ignore_calls-menu-removed"
    } else {
        ids.push(user);
        "ignore_calls-menu-added"
    };
    host.kv_set(
        KV_IGNORED,
        Val::List(ids.iter().map(|i| Val::Str(i.to_string())).collect()),
    );
    let body = host.t(key, &[]);
    host.notify("IgnoreCalls", &body);
}

pub struct IgnoreCalls {
    manifest: Manifest,
    state: Shared<State>,
}

impl IgnoreCalls {
    pub fn new() -> IgnoreCalls {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "IgnoreCalls",
            env!("CARGO_PKG_VERSION"),
            "Silences incoming calls from people or DMs you pick, or every call",
        );
        m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.menu = vec![
            MenuEntry::new(MENU_IGNORE, "menu-ignore-calls")
                .with_icon("UserCircle")
                .in_menu(MenuKind::User),
        ];
        IgnoreCalls {
            manifest: m,
            state: Shared::default(),
        }
    }
}

impl Default for IgnoreCalls {
    fn default() -> Self {
        Self::new()
    }
}

fn wanted(name: &str) -> bool {
    is_one_of(name, VoiceStates::EVENTS) || is_one_of(name, RING_EVENTS)
}

impl Plugin for IgnoreCalls {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => wanted(name),
            EventKind::Ui { name } => *name == "user_menu_action",
            _ => false,
        }
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } if wanted(name) => {
                let d = dispatch_data_mut(payload);
                let mut st = self.state.lock();
                st.voice.observe(name, d);
                if name == "CALL_DELETE"
                    && let Some(channel) = d.id_at(&["channel_id"])
                {
                    st.noticed.remove(&channel);
                }
                if !is_one_of(name, RING_EVENTS) {
                    return Verdict::Pass;
                }
                let Some(channel) = d.id_at(&["channel_id"]) else {
                    return Verdict::Pass;
                };
                let mut mine = host.self_ids();
                if mine.is_empty() {
                    return Verdict::Pass;
                }
                let rings_me = d
                    .get("ringing")
                    .map(Val::as_list)
                    .unwrap_or(&[])
                    .iter()
                    .any(|v| v.snowflake().is_some_and(|id| mine.contains(&id)));
                if !rings_me {
                    return Verdict::Pass;
                }
                let silence = flag(&*host, "all", false) || {
                    let mut listed = setting_ids(&*host);
                    listed.extend(menu_ids(&*host));
                    listed.contains(&channel)
                        || st
                            .voice
                            .in_channel(channel)
                            .iter()
                            .any(|u| !mine.contains(u) && listed.contains(u))
                };
                if !silence {
                    return Verdict::Pass;
                }
                if let Some(list) = d.get_mut("ringing").and_then(Val::as_list_mut) {
                    mine.sort_unstable();
                    list.retain(|v| {
                        v.snowflake()
                            .is_none_or(|id| mine.binary_search(&id).is_err())
                    });
                }
                if flag(&*host, "notify", true) && st.noticed.insert(channel) {
                    let body = host.t("ignore_calls-silenced", &[]);
                    host.notify("IgnoreCalls", &body);
                }
                Verdict::Changed
            }
            Event::Ui(UiEvent::UserMenuAction {
                entry: MENU_IGNORE,
                user_id,
                ..
            }) => {
                toggle(host, user_id);
                Verdict::Pass
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_plugin_runtime::Chain;

    const ME: u64 = 1;

    fn host() -> Rec {
        Rec {
            self_id: Some(ME),
            ..Rec::default()
        }
    }

    fn ring(h: &mut Rec, name: &str, d: &str) -> Val {
        let chain = Chain::new(vec![Box::new(IgnoreCalls::new())]);
        ring_on(&chain, h, name, d)
    }

    /// One dispatch through `chain`, so the plugin keeps what earlier dispatches taught it.
    fn ring_on(chain: &Chain, h: &mut Rec, name: &str, d: &str) -> Val {
        let mut f = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        chain.dispatch(h, name, &mut f, &mut Vec::new());
        f
    }

    const CALL: &str = r#"{"channel_id":"50","ringing":["1"],
        "voice_states":[{"user_id":"7","channel_id":"50"}]}"#;

    fn ringing(f: &Val) -> usize {
        f.at(&["d", "ringing"]).map_or(0, |r| r.as_list().len())
    }

    #[test]
    fn rings_stay_when_nothing_is_ignored() {
        let mut h = host();
        assert_eq!(ringing(&ring(&mut h, "CALL_CREATE", CALL)), 1);
    }

    #[test]
    fn an_ignored_caller_is_taken_out_of_ringing() {
        let mut h = host().with("ids", Val::List(vec![Val::Str("7".into())]));
        let chain = Chain::new(vec![Box::new(IgnoreCalls::new())]);
        let f = ring_on(&chain, &mut h, "CALL_CREATE", CALL);
        assert_eq!(ringing(&f), 0);
        assert_eq!(h.notes.len(), 1);
        // A ring sent again into the same call matches by the tracked voice states, no 2nd note.
        let f = ring_on(
            &chain,
            &mut h,
            "CALL_UPDATE",
            r#"{"channel_id":"50","ringing":["1"]}"#,
        );
        assert_eq!(ringing(&f), 0);
        assert_eq!(h.notes.len(), 1);
    }

    #[test]
    fn everyone_and_dm_ids_and_other_ringers() {
        let mut h = host().with("all", Val::Bool(true));
        assert_eq!(ringing(&ring(&mut h, "CALL_CREATE", CALL)), 0);
        let mut h = host().with("ids", Val::Str("<#50>".into()));
        assert_eq!(ringing(&ring(&mut h, "CALL_CREATE", CALL)), 0);
        // Someone else's id in `ringing` stays.
        let mut h = host().with("all", Val::Bool(true));
        let f = ring(
            &mut h,
            "CALL_CREATE",
            r#"{"channel_id":"50","ringing":["1","9"]}"#,
        );
        assert_eq!(ringing(&f), 1);
    }

    #[test]
    fn the_menu_toggles_a_user() {
        let mut h = host();
        toggle(&mut h, 7);
        assert_eq!(menu_ids(&h), vec![7]);
        assert_eq!(ringing(&ring(&mut h, "CALL_CREATE", CALL)), 0);
        toggle(&mut h, 7);
        assert!(menu_ids(&h).is_empty());
    }
}
