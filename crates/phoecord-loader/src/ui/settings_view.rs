//! What PhoeCord's native settings page draws (task 2.3.3): a [`Page`] flattened into the two
//! things the loader can make inside Phoenix, a line of text and a switch row
//! ([`crate::hooks::switch`]), and the words of the install dialog. Plain data in, plain data
//! out; [`children`] is the one step that calls the client, through the functions it is given.
//!
//! There is no layout, colour or size setter yet, so the page is a plain column: the title and
//! subtitle, the "install a package" switch, then each section with, for every plugin, its switch
//! (labelled with the name), description, version line, a crash note, what a package may do, and
//! its settings. A yes/no setting is a switch; any other kind is shown as "label: value" and
//! changed in `config.toml`. The last section is the themes picker (task 2.3.22): a switch per
//! theme, on for the active one, and under it the theme's colours as text (`#rrggbb`). This is the
//! plain fallback page: the Themes page of PhoeCord's settings section (2.3.24,
//! [`super::section::themes`]) draws the same colours as swatches.

use super::packages::Confirm;
use super::settings::{Control, Edit, Page, Row, Stored};
use super::themes;
use crate::hooks::element::{Child, intern};
use crate::hooks::switch::Switches;
use phoecord_core::{SettingKind, Val};
use std::collections::HashMap;

/// What a switch on the page does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// A plugin's own switch.
    Enable { plugin: String },
    /// A yes/no setting of a plugin.
    Flag { plugin: String, key: String },
    /// "Install a package…": not a setting; it turns itself back off.
    Install,
    /// The title bar's toolbox, opened or closed: not a setting.
    Toolbox,
    /// A theme of the picker (2.3.22): turning it on makes it the active one.
    Theme { id: String },
}

/// One thing on the page, in drawing order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Text(String),
    Switch {
        label: String,
        on: bool,
        action: Action,
    },
}

/// The edit a click on `action` that left the switch at `on` stands for; `None` for
/// [`Action::Install`] and [`Action::Toolbox`].
pub fn edit(action: &Action, on: bool) -> Option<Edit> {
    match action {
        Action::Enable { plugin } => Some(Edit::Enable {
            plugin: plugin.clone(),
            on,
        }),
        Action::Flag { plugin, key } => Some(Edit::Set {
            plugin: plugin.clone(),
            key: key.clone(),
            value: Val::Bool(on),
        }),
        Action::Install | Action::Toolbox | Action::Theme { .. } => None,
    }
}

/// `page` and the themes picker as items. `ui` gives the tab's own strings.
pub fn items(page: &Page, themes: &themes::Page, ui: &dyn Fn(&str) -> String) -> Vec<Item> {
    let mut out = vec![
        Item::Text(page.title.clone()),
        Item::Text(page.subtitle.clone()),
        Item::Switch {
            label: ui("phoenix-settings-install"),
            on: false,
            action: Action::Install,
        },
    ];
    for section in &page.sections {
        out.push(Item::Text(section.title.clone()));
        for row in &section.rows {
            plugin(&mut out, row, ui);
        }
    }
    out.extend(page.empty.clone().map(Item::Text));
    out.push(Item::Text(ui("phoenix-settings-themes")));
    if themes.entries.is_empty() {
        out.push(Item::Text(ui("phoenix-settings-themes-none")));
    }
    for entry in &themes.entries {
        out.push(Item::Switch {
            label: entry.name.clone(),
            on: entry.active,
            action: Action::Theme {
                id: entry.id.clone(),
            },
        });
        if !entry.preview.is_empty() {
            let colours: Vec<String> = entry
                .preview
                .iter()
                .map(|(name, c)| format!("{name} {}", hex(c.to_packed_rgba())))
                .collect();
            out.push(Item::Text(colours.join(", ")));
        }
    }
    out
}

/// `0xRRGGBBAA` as `#rrggbb` (`#rrggbbaa` when not opaque).
fn hex(packed: u32) -> String {
    if packed & 0xff == 0xff {
        format!("#{:06x}", packed >> 8)
    } else {
        format!("#{packed:08x}")
    }
}

fn plugin(out: &mut Vec<Item>, row: &Row, ui: &dyn Fn(&str) -> String) {
    out.push(Item::Switch {
        label: row.name.clone(),
        on: row.enabled,
        action: Action::Enable {
            plugin: row.id.clone(),
        },
    });
    out.push(Item::Text(row.description.clone()));
    out.push(Item::Text(row.byline.clone()));
    out.extend(row.crashed.clone().map(Item::Text));
    if !row.rights.is_empty() {
        out.push(Item::Text(format!(
            "{} {}",
            ui("phoenix-settings-rights"),
            row.rights.join("; ")
        )));
    }
    for c in &row.controls {
        control(out, row, c, ui);
    }
}

fn control(out: &mut Vec<Item>, row: &Row, c: &Control, ui: &dyn Fn(&str) -> String) {
    // The name goes first: the rows have no indentation yet.
    let label = format!("{}: {}", row.name, c.label);
    match (c.kind, &c.value) {
        (SettingKind::Bool, Val::Bool(on)) => out.push(Item::Switch {
            label,
            on: *on,
            action: Action::Flag {
                plugin: row.id.clone(),
                key: c.key.clone(),
            },
        }),
        _ => {
            let value = c
                .options
                .iter()
                .find(|(v, _)| *v == c.value)
                .map(|(_, shown)| shown.clone())
                .unwrap_or_else(|| c.text.replace('\n', ", "));
            out.push(Item::Text(format!("{label}: {value}")));
        }
    }
    if c.stored == Stored::Invalid {
        out.push(Item::Text(ui("phoenix-settings-invalid")));
    }
}

/// The body of the dialog asked before a package is installed (its title is [`Confirm::title`]):
/// everything the package says about itself and asks for. A strong right is marked.
pub fn dialog_body(c: &Confirm) -> String {
    let mut lines = vec![c.byline.clone()];
    if !c.description.is_empty() {
        lines.push(c.description.clone());
    }
    lines.extend(c.replaces.clone());
    let bullet = |l: &super::packages::Line| {
        let mark = if l.strong { "⚠" } else { "•" };
        format!("{mark} {}", l.text)
    };
    lines.push(String::new());
    lines.push(format!("{}:", c.sees_title));
    lines.extend(c.sees.iter().map(bullet));
    lines.push(String::new());
    lines.push(format!("{}:", c.can_title));
    lines.extend(c.can.iter().map(bullet));
    if !c.connects.is_empty() {
        lines.push(String::new());
        lines.push(format!("{}:", c.connects_title));
        lines.extend(c.connects.iter().map(|h| format!("• {h}")));
    }
    lines.push(String::new());
    lines.push(c.trust.clone());
    lines.join("\n")
}

/// The numbers the switches report their clicks with: one for each distinct [`Action`], kept for
/// the life of the process.
#[derive(Default)]
pub struct Actions {
    all: Vec<Action>,
    keys: HashMap<Action, usize>,
}

impl Actions {
    pub fn key(&mut self, action: &Action) -> usize {
        if let Some(key) = self.keys.get(action) {
            return *key;
        }
        let key = self.all.len();
        self.all.push(action.clone());
        self.keys.insert(action.clone(), key);
        key
    }

    pub fn get(&self, key: usize) -> Option<&Action> {
        self.all.get(key)
    }
}

/// The element id of a switch: unique for each action under one `prefix`.
fn element_id(prefix: &str, action: &Action) -> String {
    match action {
        Action::Enable { plugin } => format!("{prefix}-plugin-{plugin}"),
        Action::Flag { plugin, key } => format!("{prefix}-flag-{plugin}-{key}"),
        Action::Install => format!("{prefix}-install"),
        Action::Toolbox => format!("{prefix}-toolbox"),
        Action::Theme { id } => format!("{prefix}-theme-{id}"),
    }
}

/// [`children_with`] for the settings page.
///
/// # Safety
/// As [`children_with`].
pub unsafe fn children(items: &[Item], switches: &Switches, actions: &mut Actions) -> Vec<Child> {
    // SAFETY: forwarded from the caller's contract.
    unsafe { children_with(items, switches, actions, "phoecord") }
}

/// `items` as children of an element. An item whose strings cannot be kept ([`intern`] is full)
/// or whose switch cannot be made is left out. With no `switches` there are no switches, only
/// text.
///
/// # Safety
/// `switches` must be the client's own functions, and the call made on the client's UI thread
/// inside a draw; the result must be appended once, in that draw.
pub unsafe fn children_with(
    items: &[Item],
    switches: &Switches,
    actions: &mut Actions,
    prefix: &str,
) -> Vec<Child> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match item {
            // An empty line would still be a child; the client lays it out, so skip it.
            Item::Text(text) if text.is_empty() => {}
            Item::Text(text) => out.extend(intern(text).map(Child::Text)),
            Item::Switch { label, on, action } => {
                let id = intern(&element_id(prefix, action));
                let (Some(id), Some(label)) = (id, intern(label)) else {
                    continue;
                };
                let key = actions.key(action);
                // SAFETY: forwarded from the caller's contract.
                let element = unsafe { switches.element(id, label, *on, key) };
                out.extend(element.map(Child::Ready));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::switch::stand_in;
    use crate::ui::packages::Line;
    use crate::ui::settings::Section;

    fn ui(key: &str) -> String {
        key.to_string()
    }

    fn control(key: &str, kind: SettingKind, value: Val, stored: Stored) -> Control {
        Control {
            min: None,
            max: None,
            key: key.into(),
            label: key.to_uppercase(),
            kind,
            text: crate::ui::settings::input_text(&value),
            default: value.clone(),
            value,
            options: Vec::new(),
            stored,
        }
    }

    fn page() -> Page {
        let mut mode = control(
            "mode",
            SettingKind::Choice,
            Val::Str("a".into()),
            Stored::Set,
        );
        mode.options = vec![(Val::Str("a".into()), "Option A".into())];
        Page {
            title: "PhoeCord".into(),
            subtitle: "sub".into(),
            sections: vec![Section {
                title: "Built-in".into(),
                rows: vec![Row {
                    id: "clear_urls".into(),
                    name: "ClearURLs".into(),
                    description: "Strips trackers".into(),
                    byline: "1.0.0".into(),
                    enabled: true,
                    crashed: Some("crashed".into()),
                    rights: vec!["send".into(), "kv".into()],
                    authors: Vec::new(),
                    vencord: None,
                    layers: Vec::new(),
                    controls: vec![
                        control("all", SettingKind::Bool, Val::Bool(false), Stored::Invalid),
                        mode,
                        control(
                            "hosts",
                            SettingKind::List,
                            Val::List(vec![Val::Str("x".into()), Val::Str("y".into())]),
                            Stored::Default,
                        ),
                    ],
                }],
            }],
            empty: None,
        }
    }

    fn themes_page() -> themes::Page {
        let grey = |l| crate::theme::Hsla {
            h: 0.0,
            s: 0.0,
            l,
            a: 1.0,
        };
        themes::Page {
            entries: vec![
                themes::Entry {
                    id: "light".into(),
                    name: "Light".into(),
                    preview: vec![("background".into(), grey(1.0)), ("text".into(), grey(0.0))],
                    active: true,
                },
                themes::Entry {
                    id: "bare".into(),
                    name: "Bare".into(),
                    preview: Vec::new(),
                    active: false,
                },
            ],
        }
    }

    fn text(s: &str) -> Item {
        Item::Text(s.into())
    }

    fn switch(label: &str, on: bool, action: Action) -> Item {
        Item::Switch {
            label: label.into(),
            on,
            action,
        }
    }

    #[test]
    fn the_page_is_a_column_of_text_and_switches() {
        let enable = Action::Enable {
            plugin: "clear_urls".into(),
        };
        let flag = Action::Flag {
            plugin: "clear_urls".into(),
            key: "all".into(),
        };
        assert_eq!(
            items(&page(), &themes_page(), &ui),
            [
                text("PhoeCord"),
                text("sub"),
                switch("phoenix-settings-install", false, Action::Install),
                text("Built-in"),
                switch("ClearURLs", true, enable),
                text("Strips trackers"),
                text("1.0.0"),
                text("crashed"),
                text("phoenix-settings-rights send; kv"),
                switch("ClearURLs: ALL", false, flag),
                text("phoenix-settings-invalid"),
                text("ClearURLs: MODE: Option A"),
                text("ClearURLs: HOSTS: x, y"),
                text("phoenix-settings-themes"),
                switch("Light", true, Action::Theme { id: "light".into() }),
                text("background #ffffff, text #000000"),
                switch("Bare", false, Action::Theme { id: "bare".into() }),
            ]
        );
    }

    #[test]
    fn a_click_is_the_edit_with_the_new_state() {
        let plugin = || "p".to_string();
        assert_eq!(
            edit(&Action::Enable { plugin: plugin() }, false),
            Some(Edit::Enable {
                plugin: plugin(),
                on: false
            })
        );
        let key = || "k".to_string();
        assert_eq!(
            edit(
                &Action::Flag {
                    plugin: plugin(),
                    key: key()
                },
                true
            ),
            Some(Edit::Set {
                plugin: plugin(),
                key: key(),
                value: Val::Bool(true)
            })
        );
        assert_eq!(edit(&Action::Install, true), None);
        // A theme is not a config edit: the host selects the file.
        assert_eq!(edit(&Action::Theme { id: "t".into() }, true), None);
    }

    #[test]
    fn the_dialog_says_everything_asked_for_and_marks_strong_rights() {
        let line = |text: &str, strong| Line {
            text: text.into(),
            strong,
        };
        let confirm = Confirm {
            id: "p".into(),
            title: "Install P?".into(),
            description: "Does things".into(),
            byline: "1.0".into(),
            replaces: Some("Replaces 0.9".into()),
            sees_title: "Sees".into(),
            sees: vec![line("messages", false)],
            can_title: "Can".into(),
            can: vec![line("send as you", true), line("store", false)],
            connects_title: "Connects".into(),
            connects: vec!["api.example.com".into()],
            trust: "Trust".into(),
            yes: "Install".into(),
            no: "Cancel".into(),
        };
        assert_eq!(
            dialog_body(&confirm),
            "1.0\nDoes things\nReplaces 0.9\n\nSees:\n• messages\n\nCan:\n⚠ send as you\n• store\n\n\
             Connects:\n• api.example.com\n\nTrust"
        );
    }

    #[test]
    fn children_keep_the_order_and_each_switch_reports_its_own_action() {
        stand_in::take();
        let mut actions = Actions::default();
        let built = items(&page(), &themes_page(), &ui);
        // SAFETY: the switch functions are the stand-ins and nothing is drawn.
        let first = unsafe { children(&built, &stand_in::SWITCHES, &mut actions) };
        assert_eq!(first.len(), built.len());
        assert!(matches!(first[0], Child::Text("PhoeCord")));
        assert!(matches!(first[2], Child::Ready(_)));
        let rows = stand_in::take();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "phoecord-install",
                "phoecord-plugin-clear_urls",
                "phoecord-flag-clear_urls-all",
                "phoecord-theme-light",
                "phoecord-theme-bare"
            ]
        );
        assert_eq!((rows[1].label.as_str(), rows[1].on), ("ClearURLs", true));
        assert_eq!(actions.get(0), Some(&Action::Install));
        assert_eq!(
            actions.get(1),
            Some(&Action::Enable {
                plugin: "clear_urls".into()
            })
        );
        // The next draw gives the same actions the same keys.
        // SAFETY: as above.
        unsafe { children(&built, &stand_in::SWITCHES, &mut actions) };
        assert_eq!(stand_in::take()[1].on_change, rows[1].on_change);
        assert_eq!(actions.get(5), None);
    }

    #[test]
    fn the_new_strings_exist_in_both_languages() {
        for lang in ["en", "ru"] {
            let tr = phoecord_i18n::Localizer::new(lang);
            for key in [
                "phoenix-settings-install",
                "phoenix-settings-install-pick",
                "phoenix-settings-install-done",
                "phoenix-settings-install-failed",
                "phoenix-settings-save-failed",
                "phoenix-settings-themes",
                "phoenix-settings-themes-none",
                "phoenix-settings-theme-failed",
            ] {
                assert!(tr.try_t(key).is_some(), "{lang} lacks {key}");
            }
        }
    }
}
