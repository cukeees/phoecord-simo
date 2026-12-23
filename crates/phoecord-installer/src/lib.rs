//! PhoeCord installer: everything that changes the user's machine, in one auditable place.
//!
//! Planned (docs/ROADMAP.md, milestones 1.4–1.5): find installed clients (Stable / PTB / Canary, later
//! Phoenix), create and trust the local CA, install or remove the loader DLL, import Vencord
//! settings, and undo all of it. A GUI front end sits on top of this library; the CLI calls the
//! same functions.

/// Discord release channels the installer knows how to find.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Stable,
    Ptb,
    Canary,
    /// The native Rust/GPUI client, `%LOCALAPPDATA%\DiscordPhoenix\app` on Windows (found by
    /// [`discover`]; Linux and macOS locations are not known yet).
    Phoenix,
}

impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Ptb => "ptb",
            Channel::Canary => "canary",
            Channel::Phoenix => "phoenix",
        }
    }
}

pub mod apply_lock;
pub mod autostart;
pub mod ca;
pub mod discord_autostart;
pub mod discord_build;
pub mod discover;
pub mod early_access;
pub mod flow;
#[cfg(test)]
#[path = "../../phoecord-flow/examples/test_sign.rs"]
#[allow(dead_code)]
mod flow_signer;
pub mod install;
pub mod launch;
pub mod loader;
pub mod log;
/// The re-signed copy of Phoenix that `launch` starts on macOS (P.89).
pub mod mac_copy;
pub mod pe_version;
pub mod phoenix;
pub mod phoenix_release;
pub mod plugin_list;
pub mod portable_ca;
pub mod portable_phoenix_dir;
pub mod redact;
pub mod report;
pub mod shortcut;
pub mod signatures;
pub mod system;
pub mod terms;
pub mod uninstall;
pub mod update;
pub mod update_splash;
pub mod vencord;
