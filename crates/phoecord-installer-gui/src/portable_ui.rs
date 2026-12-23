//! The window in portable mode (PhoeCord Portable M5): the same window on the same paths
//! (`Paths::resolve` and `Env::system` already follow `phoecord_core::portable`), minus every
//! action that would write to the PC. Decided in one place so the tabs only ask [`Actions`].

use phoecord_core::portable::Portable;
use std::path::PathBuf;

/// What the window offers. In portable mode the host-writing actions are hidden (or replaced by
/// a short note): the library underneath refuses them too (`Env::skip_host_write`, `host_write`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Actions {
    /// Install / add a Discord to PhoeCord (trusts the CA on the PC, Run key, shortcuts).
    pub install: bool,
    /// Repair (the same steps again).
    pub repair: bool,
    /// Uninstall (takes the CA, Run value and shortcuts off the PC).
    pub uninstall: bool,
    /// PhoeCord's own update switch and button (the launcher updates a portable copy).
    pub self_update: bool,
    /// "Open Discord with PhoeCord at sign-in" (the Run key).
    pub discord_autostart: bool,
    /// The Flow driver of the Bypass tab (a service in Program Files).
    pub flow_driver: bool,
}

impl Actions {
    pub fn new(portable: bool) -> Actions {
        let on = !portable;
        Actions {
            install: on,
            repair: on,
            uninstall: on,
            self_update: on && phoecord_installer::update::SELF_UPDATE,
            discord_autostart: on,
            flow_driver: on,
        }
    }
}

/// Where the window keeps its own state (size, motion and sound switches, themes project):
/// eframe's default is `%APPDATA%\dev.phoecord.installer`, so portable mode names a file in its
/// data folder instead. `None` keeps eframe's default.
pub fn storage_path(portable: Option<&Portable>) -> Option<PathBuf> {
    portable.map(|p| p.phoecord_data().join("window.ron"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_normal_window_offers_everything() {
        let a = Actions::new(false);
        assert!(a.install && a.repair && a.uninstall && a.discord_autostart);
        assert!(a.flow_driver);
    }

    #[test]
    fn a_portable_window_offers_no_host_write() {
        let a = Actions::new(true);
        assert!(!a.install && !a.repair && !a.uninstall && !a.self_update && !a.discord_autostart);
        assert!(!a.flow_driver);
    }

    #[test]
    fn the_window_state_goes_into_the_portable_data_folder() {
        assert_eq!(storage_path(None), None);
        let p = Portable::at("R");
        let path = storage_path(Some(&p)).unwrap();
        assert!(path.starts_with(p.phoecord_data()));
        assert_eq!(path, p.phoecord_data().join("window.ron"));
    }
}
