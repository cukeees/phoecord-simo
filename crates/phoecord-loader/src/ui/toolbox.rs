//! The PhoeCord toolbox in Phoenix's title bar (task 2.3.23; Vencord: VencordToolbox, which
//! Vendicated and contributors, GPL-3.0-or-later, draw as a button with a menu), as plain data.
//! The hook that draws it is [`crate::hooks::toolbox`].
//!
//! A switch named "PhoeCord"; while it is on, the switches of the listed plugins are beside it,
//! in one row (the title bar is one row high, and what is below it is cut off).
//!
//! ```toml
//! [plugins.toolbox]
//! enabled = true
//! plugins = ["silent_typing", "no_track"]
//! top = 4      # pixels from the window's top
//! left = 80    # pixels from its left edge, or
//! right = 220  # pixels from its right edge (wins over `left`)
//! ```
//!
//! The default place is the title bar's empty left part, after the back and forward arrows: it
//! does not move with the window's width, and the old default (160 from the right) covered the
//! client's Inbox button on 0.1.0.2208.

use super::account;
use super::settings_view::{Action, Item};
use phoecord_transport::config::Config;

/// The table in `config.toml`.
pub const ID: &str = "toolbox";
/// The name on the switch that opens the toolbox.
pub const TITLE: &str = "PhoeCord";
/// Where it sits without `top`, `left` and `right`: near the top, after the back and forward
/// arrows.
pub const TOP: f32 = 4.0;
pub const LEFT: f32 = 80.0;
/// The farthest from an edge the config can put it, in pixels.
const FARTHEST: f64 = 4000.0;

/// What the user asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Toolbox {
    pub plugins: Vec<String>,
    pub top: f32,
    pub side: Side,
}

/// The edge the toolbox's horizontal place counts from, and how many pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Left(f32),
    Right(f32),
}

/// The toolbox of `config`; `None` unless the table is enabled and lists a plugin.
pub fn wanted(config: &Config) -> Option<Toolbox> {
    if !config.is_enabled(ID) {
        return None;
    }
    let plugins = account::listed(config, ID);
    if plugins.is_empty() {
        return None;
    }
    let table = config.plugins.get(ID);
    let pixels = |key: &str| {
        table
            .and_then(|t| t.get(key))
            .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|n| n as f64)))
            .filter(|n| (0.0..=FARTHEST).contains(n))
            .map(|n| n as f32)
    };
    let side = match (pixels("right"), pixels("left")) {
        (Some(right), _) => Side::Right(right),
        (None, Some(left)) => Side::Left(left),
        (None, None) => Side::Left(LEFT),
    };
    Some(Toolbox {
        plugins,
        top: pixels("top").unwrap_or(TOP),
        side,
    })
}

/// What the toolbox's menu shows (2.3.23): the switches of `plugins`, taken from the settings
/// page's `page`, without the toolbox's own switch (the menu has a button instead).
pub fn menu(page: &[Item], plugins: &[String]) -> Vec<Item> {
    account::toggles(page, plugins)
}

/// What the toolbox shows without a button: its own switch and, while it is `open`, the switches of `plugins`
/// taken from the settings page's `page`.
pub fn items(page: &[Item], plugins: &[String], open: bool) -> Vec<Item> {
    let mut out = vec![Item::Switch {
        label: TITLE.into(),
        on: open,
        action: Action::Toolbox,
    }];
    if open {
        out.extend(account::toggles(page, plugins));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn it_is_wanted_only_when_enabled_with_a_plugin() {
        assert_eq!(wanted(&Config::default()), None);
        assert_eq!(
            wanted(&config("[plugins.toolbox]\nplugins = [\"a\"]")),
            None
        );
        assert_eq!(wanted(&config("[plugins.toolbox]\nenabled = true")), None);
        let got = wanted(&config(
            "[plugins.toolbox]\nenabled = true\nplugins = [\"a\", \"a\", \"b\"]",
        ))
        .unwrap();
        assert_eq!(got.plugins, ["a", "b"]);
        assert_eq!((got.top, got.side), (TOP, Side::Left(LEFT)));
    }

    #[test]
    fn the_place_is_the_configs_when_it_makes_sense() {
        let at = |extra: &str| {
            let text = format!("[plugins.toolbox]\nenabled = true\nplugins = [\"a\"]\n{extra}");
            let got = wanted(&config(&text)).unwrap();
            (got.top, got.side)
        };
        assert_eq!(at("top = 0\nright = 12.5"), (0.0, Side::Right(12.5)));
        assert_eq!(at("left = 30\nright = 12"), (TOP, Side::Right(12.0)));
        assert_eq!(at("left = 30"), (TOP, Side::Left(30.0)));
        assert_eq!(at("top = -1\nright = 100000"), (TOP, Side::Left(LEFT)));
        assert_eq!(
            at("top = \"1\"\nright = nan\nleft = -2"),
            (TOP, Side::Left(LEFT))
        );
    }

    #[test]
    fn the_menu_is_the_plugins_switches_without_the_toolbox_switch() {
        let enable = |plugin: &str| Item::Switch {
            label: plugin.into(),
            on: true,
            action: Action::Enable {
                plugin: plugin.into(),
            },
        };
        let page = [enable("a"), enable("b")];
        assert_eq!(menu(&page, &["b".to_string()]), [enable("b")]);
        assert!(menu(&page, &["zzz".to_string()]).is_empty());
    }

    #[test]
    fn the_plugins_show_only_while_open() {
        let enable = |plugin: &str| Item::Switch {
            label: plugin.into(),
            on: true,
            action: Action::Enable {
                plugin: plugin.into(),
            },
        };
        let page = [enable("a"), enable("b")];
        let ids = ["b".to_string()];
        let closed = items(&page, &ids, false);
        assert_eq!(closed.len(), 1);
        assert!(matches!(
            &closed[0],
            Item::Switch { on: false, action: Action::Toolbox, label } if label == TITLE
        ));
        assert_eq!(items(&page, &ids, true)[1..], [enable("b")]);
    }
}
