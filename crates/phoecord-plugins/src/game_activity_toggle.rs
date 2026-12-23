//! GameActivityToggle: while on, your status does not show the game you are playing
//! (Vencord: GameActivityToggle). Other activities (Spotify, the custom status, Rich Presence of
//! type Listening, Watching, Streaming, Competing) stay.
//!
//! The client says who you are in two gateway frames, identify (`op 2`, `d.presence`) and
//! presence update (`op 3`, `d`), see [`crate::presence`]. Both lose their `type 0` ("Playing")
//! activities here. The proxy keeps the newest presence the client sent, as the client made it,
//! and sends it again through the chain whenever the set of enabled plugins changes, so
//! `phoecord toggle game_activity_toggle`, the settings page's switch, the controller button left
//! of the account panel's mute button (the loader's `hooks::panel_buttons`, #1159; hidden by
//! `showButton = false`) and the account panel's quick toggle (`[plugins.quick_toggles]`, task
//! 2.3.17) hide the game, and show it again, at once.

use crate::presence::{self, PLAYING, carries_presence};
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};

pub struct GameActivityToggle {
    manifest: Manifest,
}

impl GameActivityToggle {
    pub fn new() -> GameActivityToggle {
        GameActivityToggle {
            manifest: {
                let mut m = Manifest::new(
                    "game_activity_toggle",
                    "GameActivityToggle",
                    env!("CARGO_PKG_VERSION"),
                    "While on, your status doesn't show the game you're playing",
                );
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("GameActivityToggle".into());
                m
            },
        }
    }
}

impl Default for GameActivityToggle {
    fn default() -> Self {
        Self::new()
    }
}

/// Remove "Playing" activities from a send frame (identify or presence update). Returns whether
/// anything was removed. A frame without activities, or any other opcode, is left alone.
fn strip_games(frame: &mut Val) -> bool {
    let Some(list) = presence::presence_mut(frame)
        .and_then(|p| p.get_mut("activities"))
        .and_then(Val::as_list_mut)
    else {
        return false;
    };
    let before = list.len();
    list.retain(|a| presence::activity_type(a) != Some(PLAYING));
    list.len() != before
}

impl Plugin for GameActivityToggle {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::Send { op } if carries_presence(*op))
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, _host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Send { op, payload } if carries_presence(op) => {
                if strip_games(payload) {
                    Verdict::Changed
                } else {
                    Verdict::Pass
                }
            }
            _ => Verdict::Pass,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugin_runtime::{Chain, NullHost, Outcome};

    fn json(s: &str) -> Val {
        Val::from_json(serde_json::from_str(s).unwrap())
    }

    /// A presence update as the client sends it while a game runs (Discord's gateway shape).
    const UPDATE: &str = r#"{"op":3,"d":{"since":0,"status":"online","afk":false,"activities":[
        {"type":0,"name":"CS2","application_id":"730","timestamps":{"start":1}},
        {"type":2,"name":"Spotify","id":"spotify:1"},
        {"type":4,"name":"Custom Status","state":"hi","id":"custom"}]}}"#;

    /// Identify with the same presence in `d.presence`.
    const IDENTIFY: &str = r#"{"op":2,"d":{"token":"t","properties":{"os":"Windows"},"compress":false,"presence":{"since":0,"status":"online","afk":false,"activities":[
        {"type":0,"name":"CS2","application_id":"730"},
        {"type":4,"name":"Custom Status","state":"hi","id":"custom"}]}}}"#;

    fn names(frame: &Val, at: &[&str]) -> Vec<String> {
        frame
            .at(at)
            .unwrap()
            .as_list()
            .iter()
            .map(|a| a.str_at(&["name"]).unwrap().to_string())
            .collect()
    }

    #[test]
    fn presence_update_loses_only_the_game() {
        let mut p = json(UPDATE);
        assert!(strip_games(&mut p));
        assert_eq!(
            names(&p, &["d", "activities"]),
            ["Spotify", "Custom Status"]
        );
        assert_eq!(p.str_at(&["d", "status"]), Some("online"));
        assert!(!strip_games(&mut p), "nothing left to strip");
    }

    #[test]
    fn identify_loses_the_game_in_its_presence() {
        let mut p = json(IDENTIFY);
        assert!(strip_games(&mut p));
        assert_eq!(
            names(&p, &["d", "presence", "activities"]),
            ["Custom Status"]
        );
        assert_eq!(p.str_at(&["d", "token"]), Some("t"));
    }

    #[test]
    fn other_frames_and_presences_without_a_game_are_left_alone() {
        let mut hb = json(r#"{"op":1,"d":5}"#);
        assert!(!strip_games(&mut hb));
        let mut voice = json(r#"{"op":4,"d":{"activities":[{"type":0,"name":"x"}]}}"#);
        assert!(!strip_games(&mut voice));
        let mut bare = json(r#"{"op":2,"d":{"token":"t"}}"#);
        assert!(!strip_games(&mut bare), "identify without a presence");
        let mut idle = json(r#"{"op":3,"d":{"status":"idle","activities":[]}}"#);
        assert!(!strip_games(&mut idle));
    }

    #[test]
    fn chain_removes_the_game_from_both_frames() {
        let chain = Chain::new(vec![Box::new(GameActivityToggle::new())]);
        let mut host = NullHost::default();
        let mut p = json(UPDATE);
        assert_eq!(chain.send(&mut host, 3, &mut p), Outcome::Changed);
        assert_eq!(p.at(&["d", "activities"]).unwrap().as_list().len(), 2);
        let mut id = json(IDENTIFY);
        assert_eq!(chain.send(&mut host, 2, &mut id), Outcome::Changed);
        assert_eq!(
            id.at(&["d", "presence", "activities"])
                .unwrap()
                .as_list()
                .len(),
            1
        );
        let mut hb = json(r#"{"op":1,"d":5}"#);
        assert_eq!(chain.send(&mut host, 1, &mut hb), Outcome::Untouched);
        let mut clean = json(r#"{"op":3,"d":{"status":"idle","activities":[]}}"#);
        assert_eq!(chain.send(&mut host, 3, &mut clean), Outcome::Untouched);
    }

    #[test]
    fn a_replay_of_the_clients_own_presence_shows_the_game_again_once_off() {
        // The proxy keeps the client's presence as sent and replays it through the chain: with
        // the plugin in the chain the game is gone, with an empty chain it is back.
        let original = json(UPDATE);
        let mut host = NullHost::default();
        let on = Chain::new(vec![Box::new(GameActivityToggle::new())]);
        let mut hidden = original.clone();
        on.send(&mut host, 3, &mut hidden);
        assert_eq!(hidden.at(&["d", "activities"]).unwrap().as_list().len(), 2);
        let off = Chain::new(vec![]);
        let mut shown = original.clone();
        assert_eq!(off.send(&mut host, 3, &mut shown), Outcome::Untouched);
        assert_eq!(shown, original);
    }
}
