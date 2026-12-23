//! Reaching Discord on networks that block it (experimental, off by default). The design is in
//! `docs/BYPASS.md`. This crate holds what the proxy, the loader, the flow service and the setup
//! window share: the `[bypass]` settings, the steps of the ladder and the status they show.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The status the proxy writes and the setup window reads, in PhoeCord's data folder.
pub const STATUS_FILE: &str = "bypass-status.json";
/// A status older than this reads as "not running": the proxy writes it again, with a new
/// [`Status::at`], well within this time even when nothing changed.
pub const STATUS_STALE_SECS: u64 = 120;
/// The step that worked, per network, in PhoeCord's data folder.
pub const MEMORY_FILE: &str = "bypass-networks.json";
/// The light step's voice recipes, in the order to try them: the names `Status::voice_step` may
/// hold in `Step::Light`. What each sends is in the loader's `voice_flow`.
pub const VOICE_RECIPES: [&str; 4] = ["steam", "steam-google", "google", "stun-steam"];
/// The light step that only resolves Discord's names over DNS-over-HTTPS. In front of a recipe
/// (`dns+record`) it means both.
pub const DNS_STEP: &str = "dns";
/// The Windows service that runs Flowseal's `winws2.exe`.
pub const SERVICE: &str = "PhoeCordFlow";
/// The service's pipe: one JSON [`FlowRequest`] a line, one [`FlowReply`] a line back.
pub const PIPE: &str = r"\\.\pipe\PhoeCordFlow";
/// How [`FlowReply::error`] starts when somebody else's zapret, GoodbyeDPI or WinDivert program runs
/// ([`Phase::OtherTool`]). Every other error means that this start failed.
pub const FLOW_OTHER_TOOL: &str = "other-tool";

/// How far PhoeCord may go by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Nothing runs and nothing is checked.
    #[default]
    Off,
    /// Direct, then the light steps: no driver, no administrator.
    Light,
    /// Direct, the light steps, then Flow when [`Settings::driver`] allows it.
    Auto,
}

/// `[bypass]` of `config.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub mode: Mode,
    /// The user allowed Flow and its driver (asked for administrator once, when switched on).
    pub driver: bool,
    /// Stop Flow while a game whose anti-cheat may refuse the driver runs.
    pub pause_for_games: bool,
    /// Raised by "Pick again": a new number makes the proxy forget this network's step.
    pub pick: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Off,
            driver: false,
            pause_for_games: false,
            pick: 0,
        }
    }
}

impl Settings {
    pub fn may_go_light(&self) -> bool {
        self.mode != Mode::Off
    }

    pub fn may_use_flow(&self) -> bool {
        self.mode == Mode::Auto && self.driver
    }
}

/// What is checked, each on its own: chat may work where voice does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// `discord.com`: signing in and the REST API.
    Login,
    /// The gateway.
    Chat,
    /// The CDN: pictures and files.
    Media,
    /// A voice server's UDP. Known only once the user is in a call.
    Voice,
}

/// One rung of the ladder. The names are stable: they are stored per network.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "step", content = "name", rename_all = "lowercase")]
pub enum Step {
    Direct,
    /// One of the light step's recipes, by name.
    Light(String),
    /// One of Flowseal's strategies, by name (`ALT4`).
    Flow(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Health {
    Unknown,
    Works,
    Blocked,
}

/// What the bypass is doing, for the setup window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    #[default]
    Off,
    Checking,
    Working,
    /// Every allowed step failed.
    Failed,
    /// No internet at all, or Discord itself is down: the ladder waits.
    Offline,
    /// The user's own zapret, GoodbyeDPI or the like runs: PhoeCord keeps out of its way.
    OtherTool,
    /// Flow is stopped while a game runs.
    PausedForGame,
}

/// [`STATUS_FILE`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub phase: Phase,
    /// The step in use for the proxy's traffic (sign-in, chat, media).
    pub step: Option<Step>,
    /// The step in use for voice.
    pub voice_step: Option<Step>,
    pub health: BTreeMap<Part, Health>,
    /// The step being tried and how many there are, while checking.
    pub tried: u32,
    pub of: u32,
    /// This network's DNS lies about Discord: its names are resolved over DNS-over-HTTPS, only
    /// inside PhoeCord, whatever the step is.
    pub doh: bool,
    /// Seconds since the epoch; an old status with no proxy running means "off".
    pub at: u64,
    /// What was tried and how it ended, oldest first, for a person to send in. It outlives a
    /// restart and the mode "off". No addresses and no network names.
    pub report: Vec<String>,
}

/// A request to the flow service. It takes a strategy's NAME only: paths and arguments from a user
/// process would let anyone run code as SYSTEM.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum FlowRequest {
    /// Runs until `Stop`, or until this connection closes.
    Start {
        strategy: String,
    },
    Stop,
    Status,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlowReply {
    pub ok: bool,
    pub running: Option<String>,
    /// The strategies installed, in the order to try them.
    pub strategies: Vec<String>,
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_unless_asked_for() {
        let s: Settings = toml::from_str("").unwrap();
        assert_eq!(s, Settings::default());
        assert!(!s.may_go_light() && !s.may_use_flow() && !s.pause_for_games);
    }

    #[test]
    fn flow_needs_auto_and_the_users_leave() {
        let with = |mode, driver| Settings {
            mode,
            driver,
            ..Settings::default()
        };
        assert!(with(Mode::Auto, true).may_use_flow());
        assert!(!with(Mode::Auto, false).may_use_flow());
        assert!(!with(Mode::Light, true).may_use_flow());
        assert!(!with(Mode::Off, true).may_use_flow());
    }

    #[test]
    fn the_stored_forms_stay() {
        let step = Step::Flow("ALT4".into());
        let json = serde_json::to_string(&step).unwrap();
        assert_eq!(json, r#"{"step":"flow","name":"ALT4"}"#);
        assert_eq!(serde_json::from_str::<Step>(&json).unwrap(), step);
        assert_eq!(
            serde_json::to_string(&Step::Direct).unwrap(),
            r#"{"step":"direct"}"#
        );
        assert_eq!(
            serde_json::from_str::<FlowRequest>(r#"{"do":"start","strategy":"ALT"}"#).unwrap(),
            FlowRequest::Start {
                strategy: "ALT".into()
            }
        );
        // A status of a newer or older version still reads.
        let s: Status = serde_json::from_str(r#"{"phase":"other-tool","new":1}"#).unwrap();
        assert_eq!(s.phase, Phase::OtherTool);
    }
}
