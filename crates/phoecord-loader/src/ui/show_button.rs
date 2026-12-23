//! `[plugins.<id>] showButton = false`: a plugin's own button is left out (FakeDeafen's in the
//! chat bar, GameActivityToggle's in the account panel). Read when the buttons are set up and
//! again after each edit of the settings page, so its switch applies at once. A change written
//! into `config.toml` by hand applies at the next start.

use phoecord_transport::config::Config;
use std::collections::BTreeSet;
use std::sync::{PoisonError, RwLock};

/// The plugins whose settings have `showButton`.
pub const PLUGINS: &[&str] = &["fake_deafen", "game_activity_toggle"];

static OFF: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

/// Whether `config` switches the button of `plugin` off.
pub fn off_in(config: &Config, plugin: &str) -> bool {
    config
        .plugins
        .get(plugin)
        .and_then(|t| t.get("showButton"))
        .and_then(toml::Value::as_bool)
        == Some(false)
}

/// Takes the switches of `config`.
pub fn apply(config: &Config) {
    *OFF.write().unwrap_or_else(PoisonError::into_inner) = PLUGINS
        .iter()
        .filter(|id| off_in(config, id))
        .map(|id| id.to_string())
        .collect();
}

/// Whether the button of `plugin` is switched off now.
pub fn off(plugin: &str) -> bool {
    OFF.read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(plugin)
}

/// Held by the tests that change which buttons are off: they share it.
#[cfg(test)]
pub static TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn only_an_explicit_false_switches_a_button_off_and_each_apply_replaces_the_last() {
        let _alone = TEST.lock().unwrap_or_else(PoisonError::into_inner);
        for plugin in PLUGINS {
            assert!(!off_in(&Config::default(), plugin));
            let on = config(&format!("[plugins.{plugin}]\nshowButton = true"));
            assert!(!off_in(&on, plugin));
        }
        apply(&config("[plugins.fake_deafen]\nshowButton = false"));
        assert!(off("fake_deafen") && !off("game_activity_toggle"));
        apply(&config(
            "[plugins.game_activity_toggle]\nshowButton = false",
        ));
        assert!(!off("fake_deafen") && off("game_activity_toggle"));
        apply(&Config::default());
        assert!(!off("fake_deafen") && !off("game_activity_toggle"));
    }

    #[test]
    fn every_listed_plugin_has_the_switch_on_its_card_on_by_default() {
        for plugin in PLUGINS {
            let spec = phoecord_plugins::settings::specs(plugin)
                .into_iter()
                .find(|s| s.key == "showButton")
                .unwrap_or_else(|| panic!("{plugin}"));
            assert_eq!(spec.default, phoecord_core::Val::Bool(true), "{plugin}");
        }
    }
}
