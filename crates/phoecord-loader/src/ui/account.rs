//! Plugin quick toggles on the account panel (task 2.3.17), as plain data: which plugins the user
//! put there and which of the settings page's switches stand for them. The hook that draws them is
//! [`crate::hooks::account`].
//!
//! ```toml
//! [plugins.quick_toggles]
//! enabled = true
//! plugins = ["silent_typing", "no_track"]
//! ```

use super::settings_view::{Action, Item};
use phoecord_transport::config::Config;

/// The table in `config.toml`.
pub const ID: &str = "quick_toggles";
/// The most switches the panel gets: it is small and has no scrolling of its own.
pub const MAX: usize = 8;

/// The plugin ids to put on the panel, in the config's order and each once; empty unless the table
/// is enabled.
pub fn wanted(config: &Config) -> Vec<String> {
    if !config.is_enabled(ID) {
        return Vec::new();
    }
    listed(config, ID)
}

/// The plugin ids in the `plugins` array of `table`, in order, each once, at most [`MAX`].
pub fn listed(config: &Config, table: &str) -> Vec<String> {
    let listed = config
        .plugins
        .get(table)
        .and_then(|table| table.get("plugins"))
        .and_then(|value| value.as_array());
    let mut ids: Vec<String> = Vec::new();
    for id in listed.into_iter().flatten().filter_map(|v| v.as_str()) {
        if ids.len() < MAX && !id.is_empty() && !ids.iter().any(|seen| seen == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

/// The on/off switches of the plugins `ids` names, taken from the settings page's `items`, in the
/// order of `ids`. A plugin the page does not list is left out.
pub fn toggles(items: &[Item], ids: &[String]) -> Vec<Item> {
    ids.iter()
        .filter_map(|id| {
            items.iter().find(|item| {
                matches!(item, Item::Switch { action: Action::Enable { plugin }, .. } if plugin == id)
            })
        })
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    fn switch(action: Action) -> Item {
        Item::Switch {
            label: "label".into(),
            on: true,
            action,
        }
    }

    fn enable(plugin: &str) -> Item {
        switch(Action::Enable {
            plugin: plugin.into(),
        })
    }

    #[test]
    fn nothing_is_wanted_until_the_table_is_enabled() {
        assert!(wanted(&Config::default()).is_empty());
        assert!(wanted(&config("[plugins.quick_toggles]\nplugins = [\"a\"]")).is_empty());
        assert!(wanted(&config("[plugins.quick_toggles]\nenabled = true")).is_empty());
        assert!(
            wanted(&config(
                "[plugins.quick_toggles]\nenabled = true\nplugins = \"a\""
            ))
            .is_empty()
        );
    }

    #[test]
    fn ids_keep_their_order_once_each_and_are_limited() {
        let text =
            "[plugins.quick_toggles]\nenabled = true\nplugins = [\"b\", \"a\", \"b\", 7, \"\"]";
        assert_eq!(wanted(&config(text)), ["b", "a"]);
        let many: Vec<String> = (0..MAX + 3).map(|n| format!("\"p{n}\"")).collect();
        let text = format!(
            "[plugins.quick_toggles]\nenabled = true\nplugins = [{}]",
            many.join(", ")
        );
        assert_eq!(wanted(&config(&text)).len(), MAX);
    }

    #[test]
    fn only_the_listed_plugins_switches_are_taken_in_the_configs_order() {
        let items = [
            Item::Text("title".into()),
            switch(Action::Install),
            enable("a"),
            switch(Action::Flag {
                plugin: "c".into(),
                key: "k".into(),
            }),
            enable("b"),
        ];
        let ids = ["b", "missing", "c", "a"].map(String::from);
        assert_eq!(toggles(&items, &ids), [enable("b"), enable("a")]);
        assert!(toggles(&items, &[]).is_empty());
    }
}
