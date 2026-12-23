//! What the four pages of PhoeCord's settings section show, and what a click on them does (task
//! 2.3.24), as plain data. The models are [`super::phoecord_page`], [`super::plugins_page`],
//! [`super::themes_page`] and [`super::backup`]; this module lays each out as a tree of [`Node`]s
//! after Vencord's pages, which `hooks::section_draw` turns into the client's elements, and keeps
//! what a page remembers between draws ([`State`]). A click is a [`Press`]; [`State::press`]
//! either changes the state or gives the [`Effect`] the host runs.
//!
//! **The look (0.9.3, the tester's screenshots against Vencord's):** the Plugins page is
//! Vencord's: a header card (what the cog and the info icon do, the package install), the
//! filters, then every plugin in one list of equal cards two to a row ([`Node::Plugin`]: name and
//! switch, the cog or the info icon, the description cut to two lines), with no pages: the
//! settings pane scrolls. A card's icon opens the plugin in a modal ([`Node::Modal`]: its
//! description, author, settings), as do the confirm steps (restart, remove, restore); the
//! modal is the last node of a page and is drawn over it, closed by its X, a click outside or
//! Escape ([`State::escape`]). A plugin the loader reads only at start
//! ([`super::restart::needs_restart`]) asks to restart Discord when switched, as Vencord does.
//! Layouts adapted from Vencord's `src/components/settings/tabs/plugins` and `PluginModal`
//! (GPL-3.0-or-later, <https://github.com/Vendicated/Vencord>); only the arrangement is taken.
//!
//! **Text fields:** where the client's text input is located a [`Node::Field`] is one; elsewhere
//! it is drawn as its value, and the search not at all. What is typed goes to [`State::typed`].

mod languages;

use super::backup::{self, Plan};
use super::chat_buttons::ChatButton;
use super::packages::Ui;
use super::phoecord_page::{self, QuickAction};
use super::plugins_page::{self, Card, Dialog, Filter};
use super::restart;
use super::settings::{self, Control, Source, Stored};
use super::theme_schedule::{self, Mode, Slot};
use super::themes_page;
use crate::theme::Hsla;
use phoecord_core::Layer;
use phoecord_core::{Modal as Modal_, ModalItem, SettingKind, Val};
use phoecord_transport::config::Config;

/// The most characters of a description a plugin card shows: about two lines at the card's
/// width, as Vencord's cards clamp it. The modal shows all of it.
pub const CARD_DESCRIPTION: usize = 96;
/// The most lines of changes, or of skipped things, a restore's report writes.
const REPORT_LINES: usize = 30;
/// What a stored key or token is shown as.
const MASK: &str = "••••••";

/// The keys of the strings only the drawing uses, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-section-ok",
    "phoenix-section-read-only",
    "phoenix-section-empty",
    "phoenix-section-loading",
    "phoenix-section-loading-page",
    "phoenix-section-no-answer",
    "phoenix-section-more",
    "phoenix-section-restart-title",
    "phoenix-section-restart-body",
    "phoenix-section-restart-required",
    "phoenix-section-restart-apply",
    "phoenix-section-restart-note",
    "phoenix-sound-choose",
    "phoenix-sound-play",
    "phoenix-sound-own",
    "phoenix-sound-pick",
    "phoenix-sound-bad",
    "phoenix-sound-windows-only",
    "phoenix-accounts-none",
    "phoenix-section-removed",
    "phoenix-section-theme-imported",
    "phoenix-section-theme-skipped",
    "phoenix-section-themes-added",
    "phoenix-section-themes-complete",
    "phoenix-section-warning",
    "phoenix-section-local-themes",
    "phoenix-plugins-manage",
    "phoenix-plugins-manage-icons",
    "phoenix-plugins-manage-cog",
    "phoenix-plugins-filters",
    "phoenix-plugins-all-off",
    "phoenix-plugins-all-off-title",
    "phoenix-plugins-all-off-body",
    "phoenix-plugins-all-off-restart",
    "phoenix-plugins-all-off-yes",
    "phoenix-plugins-back-on",
    "phoenix-plugins-back-on-about",
    "phoenix-plugins-ui-elements",
    "phoenix-plugins-ui-elements-about",
    "phoenix-plugins-ui-elements-none",
    "phoenix-plugins-settings-none",
    "phoenix-plugins-authors",
    "phoenix-plugins-tag-network",
    "phoenix-plugins-tag-ui",
    "phoenix-plugins-tag-theme",
    "phoenix-plugins-link-page",
    "phoenix-site-base",
    "phoenix-plugins-link-source",
    "phoenix-backup-contents",
    "phoenix-backup-contents-plugins",
    "phoenix-backup-contents-theme",
    "phoenix-backup-contents-own",
    "phoenix-backup-contents-never",
];

/// One of the section's pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionPage {
    PhoeCord,
    Plugins,
    Themes,
    Backup,
    /// The Experiments plugin's window as a page.
    Experiments,
    /// BetterSessions' window as a page.
    Sessions,
    /// ImplicitRelationships' window as a page.
    Implicit,
    /// QuestMaster's window as a page.
    Quests,
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonTone {
    Primary,
    Plain,
    Danger,
    /// The picked one of a group (a filter, a choice).
    Selected,
}

/// How a card looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardTone {
    Plain,
    Warning,
    /// The theme in use.
    Active,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    pub tone: ButtonTone,
    pub press: Press,
}

/// Which text a [`Node::Field`] holds.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FieldId {
    LanguageSearch(String),
    Search,
    Upstream,
    /// A text, number or list setting; a list is one item per line.
    Setting {
        plugin: String,
        key: String,
    },
    /// A field of a plugin's window shown as a page.
    Window {
        plugin: String,
        field: String,
    },
}

/// The icon beside a plugin card's switch: both open the plugin's modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CardIcon {
    /// The plugin has settings (Vencord's cog).
    Settings,
    /// It has none: the modal tells about it (Vencord's info icon).
    Info,
}

impl CardIcon {
    pub fn glyph(self) -> &'static str {
        match self {
            CardIcon::Settings => "⚙",
            CardIcon::Info => "ⓘ",
        }
    }
}

/// One plugin's card in the list: all of them have the same size.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginTile {
    pub name: String,
    pub on: bool,
    /// The switch.
    pub enable: Press,
    pub favorite: bool,
    /// The star beside the name.
    pub star: Press,
    pub icon: CardIcon,
    /// The icon: opens the modal.
    pub open: Press,
    /// At most [`CARD_DESCRIPTION`] characters.
    pub description: String,
    /// The plugin stopped after an error.
    pub alert: Option<String>,
}

/// A modal over the page: a title with an X ([`Modal::close`], also a click outside and Escape),
/// then its nodes.
#[derive(Clone, Debug, PartialEq)]
pub struct Modal {
    pub title: String,
    pub close: Press,
    /// Small buttons beside the title, before the X (Vencord's website and source icons).
    pub links: Vec<Button>,
    pub children: Vec<Node>,
}

/// One thing on a page, in drawing order.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// The page's title.
    Title(String),
    /// The title of a part of the page.
    Heading(String),
    Text(String),
    /// Secondary text.
    Muted(String),
    /// Text that warns.
    Alert(String),
    /// A theme's colours, as squares.
    Swatches(Vec<Hsla>),
    /// The client's own switch row.
    Switch {
        label: String,
        on: bool,
        press: Press,
    },
    /// A setting's label, and right after its text a compact "↺" that puts the setting back to its
    /// default. `reset` is `Some` only while the value differs from the default.
    Label {
        text: String,
        reset: Option<Press>,
    },
    /// A flag setting that is off its default: the label with the "↺" right after the text, and
    /// the client's switch, drawn without a label of its own, at the far end of the row.
    ResetSwitch {
        label: String,
        on: bool,
        press: Press,
        reset: Press,
    },
    /// Buttons side by side, wrapping.
    Buttons(Vec<Button>),
    /// Vencord's quick action tiles: buttons of one width, wrapping.
    Tiles(Vec<Button>),
    /// A note for a page whose text fields cannot be typed in (the client's field was not
    /// located): drawn as muted text then, and not at all beside a field.
    NoInput(String),
    /// Where a text field goes; `shown` is what it holds now, which a new field does not show.
    Field {
        id: FieldId,
        /// What the field would hold.
        value: String,
        /// The value as text for now; empty draws nothing.
        shown: String,
    },
    Card {
        tone: CardTone,
        /// A click anywhere on the card.
        press: Option<Press>,
        children: Vec<Node>,
    },
    /// Up to two cards side by side; one alone takes half the width.
    Columns(Vec<Node>),
    /// A plugin's card of the list.
    Plugin(PluginTile),
    /// Vencord's "Restart required!" card: drawn over the top of the page, so that it comes and
    /// goes without moving what the user is looking at.
    Restart {
        title: String,
        body: String,
        button: Button,
    },
    /// Drawn over the page; only as a page's last node.
    Modal(Modal),
    /// Vencord's "Support the Project" card: a coloured banner with its mascot.
    Banner {
        title: String,
        body: String,
        buttons: Vec<Button>,
    },
    /// Small labels side by side (a plugin's kinds, as Vencord's tags).
    Chips(Vec<String>),
    /// Vencord's filter dropdown: the picked option on a bar that opens the list under it.
    Dropdown {
        label: String,
        open: bool,
        toggle: Press,
        /// The options; the picked one is [`ButtonTone::Selected`].
        options: Vec<Button>,
    },
    /// People, each with a round badge of their initial (a plugin's authors).
    People(Vec<String>),
}

/// What the user clicked. A switch also says the state it now shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Press {
    LanguageMenu(String),
    LanguagePage(String, usize),
    LanguagePick(String, String),
    Quick(QuickAction),
    AskRestart,
    /// The restart card's button: restarts at once, as Vencord's does.
    RestartNow,
    /// The tags filter's bar: opens or closes its list.
    TagMenu,
    /// A tag of that list: picks it or puts it back.
    Tag(Layer),
    Language(Option<String>),
    FullReady,
    NoExpiry,
    Filter(Filter),
    /// The filter's bar: opens or closes its list.
    FilterMenu,
    /// A plugin card's star.
    Favorite(String),
    /// "Manage plugin UI elements": opens its modal.
    ManageButtons,
    /// A switch of that modal: shows or hides the chat bar button of this id.
    ShowButton(String),
    /// A plugin card's cog or info icon: opens the plugin's modal.
    Cog(String),
    /// The modal's X, a click outside it.
    Close,
    Enable(String),
    /// "Turn all plugins off": asks first.
    AskAllOff,
    /// "Turn them back on".
    BackOn,
    Flag {
        plugin: String,
        key: String,
    },
    Choose {
        plugin: String,
        key: String,
        index: usize,
    },
    Reset {
        plugin: String,
        key: String,
    },
    Install,
    AskRemove {
        id: String,
        name: String,
    },
    Theme(String),
    ThemeAction(themes_page::Action),
    /// The theme by the time of day: a mode, a half's theme, or its start moved.
    Schedule(theme_schedule::Edit),
    /// The list of themes for a half: opens or closes it.
    ScheduleMenu(Slot),
    Export,
    Import,
    /// Of a confirm step.
    Yes,
    No,
    /// Closes the notice.
    Dismiss,
    /// NoTrack on or off, from PhoeCord's page.
    Analytics,
    /// Automatic updates on or off.
    AutoUpdate,
    /// `[phoenix] transport`, by its name.
    Transport(String),
    /// Opens a link in the browser.
    Link(String),
    /// A button of a plugin's window shown as a page.
    Window {
        plugin: String,
        action: String,
    },
    /// CustomSounds: pick the file of the sound with this setting.
    SoundPick(String),
    /// CustomSounds: hear the file at this path as the sound with this setting.
    SoundPlay {
        key: String,
        path: String,
    },
    /// Writes `text` into a setting, as if it was typed.
    Put {
        plugin: String,
        key: String,
        text: String,
    },
}

/// What the host has to do for a click.
#[derive(Clone, Debug)]
pub enum Effect {
    Quick(QuickAction),
    /// Open this `https://` link.
    Link(String),
    Own(phoecord_page::Edit),
    Plugin(settings::Edit),
    /// An option picked: the host knows the options ([`choose`]).
    Choose {
        plugin: String,
        key: String,
        index: usize,
    },
    /// Text typed into a setting: the host knows its kind ([`typed_setting`]).
    Typed {
        plugin: String,
        key: String,
        text: String,
    },
    /// [`Press::SoundPick`].
    SoundPick(String),
    /// [`Press::SoundPlay`].
    SoundPlay {
        key: String,
        path: String,
    },
    Install,
    /// A favourite added or taken away: the host keeps them.
    Favorite(String),
    /// A chat bar button switched on or off: the host keeps which are off.
    ShowButton {
        id: String,
        shown: bool,
    },
    Remove {
        id: String,
        name: String,
    },
    SelectTheme(String),
    ThemeAction(themes_page::Action),
    Export,
    PickBackup,
    Restore(Box<Plan>),
    /// A button of a plugin's window: tell the plugin what its fields hold and the button.
    Window {
        plugin: String,
        action: String,
        fields: Vec<(String, String)>,
    },
}

/// A confirm step waiting for the user.
#[derive(Clone, Debug)]
pub enum Pending {
    /// Restart Discord; `plugin` is the id of the plugin whose switch asks for it.
    Restart,
    /// Turn all plugins off.
    AllOff,
    Remove {
        id: String,
        name: String,
    },
    Restore(Box<Plan>),
}

/// How something went, shown at the top of the page until closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub failed: bool,
    pub lines: Vec<String>,
}

/// What the pages remember between draws.
#[derive(Default)]
pub struct State {
    languages: languages::Picker,
    page: Option<SectionPage>,
    pub view: plugins_page::View,
    /// The filter's list is open.
    pub filter_open: bool,
    /// The tags filter's list is open.
    pub tags_open: bool,
    /// The half of the theme schedule whose list of themes is open.
    schedule_menu: Option<Slot>,
    /// The plugins switched since Discord started whose switch takes effect at the next start.
    pub restart: std::collections::BTreeSet<String>,
    /// The plugin whose modal is open.
    pub open: Option<String>,
    /// The "Manage plugin UI elements" modal is open.
    pub buttons_open: bool,
    /// The chat bar buttons that modal lists, each with whether it is shown.
    pub buttons: Vec<(ChatButton, bool)>,
    pub pending: Option<Pending>,
    pub notice: Option<Notice>,
    /// What is typed in the fields of plugins' windows, by plugin and field.
    window_typed: std::collections::BTreeMap<(String, String), String>,
    /// Counts the plugin modals opened and the settings reset: a hidden field drawn for an
    /// earlier count starts empty ([`State::opening`]).
    opening: u64,
}

impl State {
    /// Called by each draw: another page than the last drops what was waiting on the other.
    pub fn enter(&mut self, page: SectionPage) {
        if self.page.replace(page).is_some_and(|last| last != page) {
            self.pending = None;
            self.notice = None;
            self.languages = Default::default();
            self.open = None;
            self.buttons_open = false;
            self.filter_open = false;
            self.tags_open = false;
            self.schedule_menu = None;
        }
    }

    /// The opening the settings' fields are drawn for now
    /// ([`crate::hooks::input::Fields::opened`]).
    pub fn opening(&self) -> u64 {
        self.opening
    }

    /// The page last drawn.
    pub fn page(&self) -> Option<SectionPage> {
        self.page
    }

    /// Whether a modal is open: a plugin's, or a confirm step.
    pub fn modal_open(&self) -> bool {
        self.open.is_some() || self.buttons_open || self.pending.is_some()
    }

    /// Escape, or the page left while a modal was open: closes it. Whether one was.
    pub fn escape(&mut self) -> bool {
        let was = self.modal_open();
        self.languages = Default::default();
        self.open = None;
        self.buttons_open = false;
        self.pending = None;
        was
    }

    /// `plugin` was switched on or off: one read only at start asks for a restart, and no more
    /// when it is back to what Discord started with.
    pub fn switched(&mut self, plugin: &str) {
        if restart::needs_restart(plugin) && !self.restart.remove(plugin) {
            self.restart.insert(plugin.to_string());
        }
    }

    /// A setting of `plugin`, which is on, was changed: one read only at start asks for a restart.
    pub fn set(&mut self, plugin: &str) {
        if restart::SETTINGS_AT_START.contains(&plugin) {
            // Beside the switch's own entry, which goes when the plugin is switched back.
            self.restart.insert(format!("{plugin}/settings"));
        }
    }

    pub fn tell(&mut self, failed: bool, lines: Vec<String>) {
        self.notice = Some(Notice { failed, lines });
    }

    /// A click on `press`; `on` is what a switch shows after it.
    pub fn press(&mut self, press: &Press, on: bool) -> Option<Effect> {
        let setting = |plugin: &String, key: &String, value| {
            Effect::Plugin(settings::Edit::Set {
                plugin: plugin.clone(),
                key: key.clone(),
                value,
            })
        };
        // A click on anything else leaves the confirm step and the last notice behind.
        if !matches!(press, Press::Yes) {
            self.pending = None;
        }
        self.notice = None;
        if !matches!(press, Press::FilterMenu) {
            self.filter_open = false;
        }
        // The tags list stays open while tags are picked in it.
        if !matches!(press, Press::TagMenu | Press::Tag(_)) {
            self.tags_open = false;
        }
        let menu = self.schedule_menu.take();
        if !matches!(
            press,
            Press::LanguageMenu(_) | Press::LanguagePage(..) | Press::LanguagePick(..)
        ) {
            self.languages = Default::default();
        }
        Some(match press {
            Press::LanguageMenu(_) | Press::LanguagePage(..) | Press::LanguagePick(..) => {
                if self.open.as_deref() != Some("translate") {
                    return None;
                }
                return self.languages.press(press);
            }
            Press::FilterMenu => {
                self.filter_open = !self.filter_open;
                return None;
            }
            Press::TagMenu => {
                self.tags_open = !self.tags_open;
                return None;
            }
            Press::Tag(tag) => {
                match self.view.tags.iter().position(|t| t == tag) {
                    Some(at) => {
                        self.view.tags.remove(at);
                    }
                    None => self.view.tags.push(*tag),
                }
                return None;
            }
            Press::Favorite(id) => Effect::Favorite(id.clone()),
            Press::ManageButtons => {
                self.open = None;
                self.buttons_open = true;
                return None;
            }
            Press::ShowButton(id) => Effect::ShowButton {
                id: id.clone(),
                shown: on,
            },
            Press::RestartNow => Effect::Quick(QuickAction::RestartDiscord),
            Press::Quick(action) => Effect::Quick(*action),
            Press::AskRestart => {
                self.pending = Some(Pending::Restart);
                return None;
            }
            Press::Language(language) => {
                Effect::Own(phoecord_page::Edit::Language(language.clone()))
            }
            Press::FullReady => Effect::Own(phoecord_page::Edit::FullReady(on)),
            Press::NoExpiry => Effect::Own(phoecord_page::Edit::NoExpiry(on)),
            Press::Analytics => Effect::Own(phoecord_page::Edit::Analytics(on)),
            Press::AutoUpdate => Effect::Own(phoecord_page::Edit::AutoUpdate(on)),
            Press::Transport(name) => Effect::Own(phoecord_page::Edit::Transport(
                phoecord_page::TRANSPORTS
                    .iter()
                    .map(|(t, _)| *t)
                    .find(|t| t.name() == name)?,
            )),
            Press::Link(url) => Effect::Link(url.clone()),
            Press::Filter(filter) => {
                self.view.filter = *filter;
                self.open = None;
                return None;
            }
            // Always opens: a second click on the same icon must not close what the first
            // opened (0.9.2 opened only every other click).
            Press::Cog(id) => {
                if self.open.as_ref() != Some(id) {
                    self.opening += 1;
                }
                self.open = Some(id.clone());
                return None;
            }
            Press::Close => {
                self.open = None;
                self.buttons_open = false;
                return None;
            }
            Press::Enable(plugin) => {
                self.switched(plugin);
                Effect::Plugin(settings::Edit::Enable {
                    plugin: plugin.clone(),
                    on,
                })
            }
            Press::AskAllOff => {
                self.pending = Some(Pending::AllOff);
                return None;
            }
            Press::BackOn => Effect::Plugin(settings::Edit::BackOn),
            Press::Flag { plugin, key } => setting(plugin, key, Val::Bool(on)),
            Press::Choose { plugin, key, index } => Effect::Choose {
                plugin: plugin.clone(),
                key: key.clone(),
                index: *index,
            },
            Press::Reset { plugin, key } => {
                self.opening += 1;
                Effect::Plugin(settings::Edit::Reset {
                    plugin: plugin.clone(),
                    key: key.clone(),
                })
            }
            Press::SoundPick(key) => Effect::SoundPick(key.clone()),
            Press::SoundPlay { key, path } => Effect::SoundPlay {
                key: key.clone(),
                path: path.clone(),
            },
            Press::Put { plugin, key, text } => Effect::Typed {
                plugin: plugin.clone(),
                key: key.clone(),
                text: text.clone(),
            },
            Press::Install => Effect::Install,
            Press::AskRemove { id, name } => {
                self.pending = Some(Pending::Remove {
                    id: id.clone(),
                    name: name.clone(),
                });
                return None;
            }
            Press::Theme(id) => Effect::SelectTheme(id.clone()),
            Press::ThemeAction(action) => Effect::ThemeAction(*action),
            Press::Schedule(edit) => Effect::Own(phoecord_page::Edit::ThemeSchedule(edit.clone())),
            Press::ScheduleMenu(slot) => {
                self.schedule_menu = (menu != Some(*slot)).then_some(*slot);
                return None;
            }
            Press::Export => Effect::Export,
            Press::Import => Effect::PickBackup,
            Press::Yes => match self.pending.take()? {
                Pending::Restart => Effect::Quick(QuickAction::RestartDiscord),
                Pending::AllOff => Effect::Plugin(settings::Edit::AllOff),
                Pending::Remove { id, name } => {
                    self.open = None;
                    Effect::Remove { id, name }
                }
                Pending::Restore(plan) => Effect::Restore(plan),
            },
            Press::No | Press::Dismiss => return None,
            Press::Window { plugin, action } => {
                // Taken: the press hands them over, and the window shown next starts empty.
                let (own, others) = std::mem::take(&mut self.window_typed)
                    .into_iter()
                    .partition(|((p, _), _)| p == plugin);
                self.window_typed = others;
                let own: std::collections::BTreeMap<(String, String), String> = own;
                Effect::Window {
                    plugin: plugin.clone(),
                    action: action.clone(),
                    fields: own
                        .into_iter()
                        .filter(|(_, v)| !v.is_empty())
                        .map(|((_, f), v)| (f, v))
                        .collect(),
                }
            }
        })
    }

    /// Text typed into the field `id`: where a text input, once there is one, reports.
    pub fn typed(&mut self, id: &FieldId, text: &str) -> Option<Effect> {
        Some(match id {
            FieldId::LanguageSearch(key) => {
                self.languages.search(key, text);
                return None;
            }
            FieldId::Search => {
                self.view.query = text.to_string();
                self.open = None;
                return None;
            }
            FieldId::Window { plugin, field } => {
                self.window_typed
                    .insert((plugin.clone(), field.clone()), text.to_string());
                return None;
            }
            FieldId::Upstream => Effect::Own(phoecord_page::Edit::Upstream(text.to_string())),
            FieldId::Setting { plugin, key } => Effect::Typed {
                plugin: plugin.clone(),
                key: key.clone(),
                text: text.to_string(),
            },
        })
    }
}

/// `plugin`'s window as a page: its title, texts, fields and buttons. A window's Close button
/// has no place on a page. Without a window yet, that it is loading, or after `gave_up` that no
/// answer came.
pub fn plugin_window(
    state: &State,
    plugin: &str,
    name: &str,
    window: Option<&Modal_>,
    gave_up: bool,
    ui: Ui<'_>,
) -> Vec<Node> {
    let Some(window) = window else {
        let said = if gave_up {
            Node::Alert(ui("phoenix-section-no-answer", &[]))
        } else {
            Node::Muted(ui("phoenix-section-loading-page", &[]))
        };
        return vec![Node::Title(ui(name, &[])), said];
    };
    let mut out = vec![Node::Title(window.title.clone())];
    for item in &window.body {
        window_item(state, plugin, item, &mut out);
    }
    let buttons: Vec<Button> = window
        .buttons
        .iter()
        .filter(|b| b.id != "close")
        .map(|b| Button {
            label: b.label.clone(),
            tone: match b.tone {
                phoecord_core::ButtonTone::Primary => ButtonTone::Primary,
                phoecord_core::ButtonTone::Danger => ButtonTone::Danger,
                _ => ButtonTone::Plain,
            },
            press: Press::Window {
                plugin: plugin.to_string(),
                action: b.id.clone(),
            },
        })
        .collect();
    if !buttons.is_empty() {
        out.push(Node::Buttons(buttons));
    }
    // The side pane under the buttons: QuestMaster's filter, options and log.
    for item in &window.side {
        window_item(state, plugin, item, &mut out);
    }
    out
}

/// One item of a plugin's window as page nodes, into `out`.
fn window_item(state: &State, plugin: &str, item: &ModalItem, out: &mut Vec<Node>) {
    match item {
        ModalItem::Text(text) => out.push(Node::Text(text.clone())),
        ModalItem::Muted(text) => out.push(Node::Muted(text.clone())),
        ModalItem::Alert(text) => out.push(Node::Alert(text.clone())),
        ModalItem::Field { id, label } => {
            let value = state
                .window_typed
                .get(&(plugin.to_string(), id.clone()))
                .cloned()
                .unwrap_or_default();
            out.push(Node::Heading(label.clone()));
            out.push(Node::Field {
                id: FieldId::Window {
                    plugin: plugin.to_string(),
                    field: id.clone(),
                },
                shown: value.clone(),
                value,
            });
        }
        ModalItem::Row {
            action,
            title,
            detail,
            tag,
        } => {
            let mut children = vec![Node::Text(if tag.is_empty() {
                title.clone()
            } else {
                format!("{title}  \u{b7}  {tag}")
            })];
            if !detail.is_empty() {
                children.push(Node::Muted(detail.clone()));
            }
            out.push(Node::Card {
                tone: CardTone::Plain,
                press: Some(Press::Window {
                    plugin: plugin.to_string(),
                    action: action.clone(),
                }),
                children,
            });
        }
        ModalItem::Choice {
            action,
            label,
            open,
            options,
            picked,
        } => out.push(Node::Dropdown {
            label: label.clone(),
            open: *open,
            toggle: Press::Window {
                plugin: plugin.to_string(),
                action: action.clone(),
            },
            options: options
                .iter()
                .enumerate()
                .map(|(i, option)| Button {
                    label: option.clone(),
                    tone: if *picked == Some(i) {
                        ButtonTone::Selected
                    } else {
                        ButtonTone::Plain
                    },
                    press: Press::Window {
                        plugin: plugin.to_string(),
                        action: format!("{action}:{i}"),
                    },
                })
                .collect(),
        }),
        // A line of a list (QuestMaster's quests, its filter and options): a card that presses
        // its action, marked while selected.
        ModalItem::Entry {
            action,
            label,
            selected,
            ..
        } => out.push(Node::Card {
            tone: if *selected {
                CardTone::Active
            } else {
                CardTone::Plain
            },
            press: Some(Press::Window {
                plugin: plugin.to_string(),
                action: action.clone(),
            }),
            children: vec![Node::Text(label.clone())],
        }),
        ModalItem::Flag {
            label, state, note, ..
        } => {
            let mark = match state {
                Some(true) => "\u{2713} ",
                Some(false) => "\u{2715} ",
                None => "",
            };
            out.push(Node::Text(format!("{mark}{label}")));
            if let Some(note) = note {
                out.push(Node::Muted(note.clone()));
            }
        }
        // No page's window has pictures.
        _ => {}
    }
}

fn draft(src: &Source<'_>, plugin: &str, key: &str) -> Option<plugins_page::Draft> {
    plugins_page::dialog(src, plugin)?
        .fields
        .into_iter()
        .find(|f| f.control.key == key)
        .map(|f| f.draft)
}

/// The edit that picking option `index` stands for; `None` when nothing changes or the setting
/// is gone.
pub fn choose(
    src: &Source<'_>,
    plugin: &str,
    key: &str,
    index: usize,
) -> Result<Option<settings::Edit>, settings::EditError> {
    let mut draft = draft(src, plugin, key).ok_or(settings::EditError::Unknown)?;
    let plugins_page::Input::Choice { selected, .. } = &mut draft.input else {
        return Err(settings::EditError::WrongKind);
    };
    *selected = Some(index);
    draft.edit()
}

/// The edit that `text` typed into a text, number or list setting stands for.
pub fn typed_setting(
    src: &Source<'_>,
    plugin: &str,
    key: &str,
    text: &str,
) -> Result<Option<settings::Edit>, settings::EditError> {
    use plugins_page::Input;
    let mut draft = draft(src, plugin, key).ok_or(settings::EditError::Unknown)?;
    match &mut draft.input {
        Input::Text(s) | Input::Number(s) => *s = text.to_string(),
        Input::List(items) => *items = text.lines().map(str::to_string).collect(),
        Input::Switch(_) | Input::Choice { .. } => return Err(settings::EditError::WrongKind),
    }
    draft.edit()
}

/// `text` cut to at most `max` characters, at a space when there is one near the end, with an
/// ellipsis when anything was cut.
pub fn clamp(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    let cut = match cut.rfind(' ') {
        Some(at) if at * 4 >= cut.len() * 3 => &cut[..at],
        _ => cut.as_str(),
    };
    format!("{}…", cut.trim_end_matches([' ', ',', '.', ';', ':']))
}

fn button(label: String, tone: ButtonTone, press: Press) -> Button {
    Button { label, tone, press }
}

fn card(children: Vec<Node>) -> Node {
    toned(CardTone::Plain, children)
}

fn toned(tone: CardTone, children: Vec<Node>) -> Node {
    Node::Card {
        tone,
        press: None,
        children,
    }
}

/// `nodes` two to a row, as [`Node::Columns`].
fn pairs(nodes: Vec<Node>) -> Vec<Node> {
    let mut out = Vec::new();
    let mut pair = Vec::with_capacity(2);
    for node in nodes {
        pair.push(node);
        if pair.len() == 2 {
            out.push(Node::Columns(std::mem::take(&mut pair)));
        }
    }
    if !pair.is_empty() {
        out.push(Node::Columns(pair));
    }
    out
}

/// A confirm step as a modal: what is asked, then yes and no.
fn confirm_modal(
    title: String,
    lines: Vec<String>,
    yes: String,
    no: String,
    tone: ButtonTone,
) -> Node {
    let mut children: Vec<Node> = lines.into_iter().map(Node::Text).collect();
    children.push(Node::Buttons(vec![
        button(yes, tone, Press::Yes),
        button(no, ButtonTone::Plain, Press::No),
    ]));
    Node::Modal(Modal {
        title,
        close: Press::Close,
        links: Vec::new(),
        children,
    })
}

/// Vencord's "Manage plugin UI elements": a switch for each chat bar button.
fn buttons_modal(buttons: &[(ChatButton, bool)], ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(key, &[]);
    let mut children = vec![Node::Muted(plain("phoenix-plugins-ui-elements-about"))];
    if buttons.is_empty() {
        children.push(Node::Text(plain("phoenix-plugins-ui-elements-none")));
    }
    children.extend(buttons.iter().map(|(b, shown)| Node::Switch {
        label: b.label.clone(),
        on: *shown,
        press: Press::ShowButton(b.id.clone()),
    }));
    Node::Modal(Modal {
        title: plain("phoenix-plugins-ui-elements"),
        close: Press::Close,
        links: Vec::new(),
        children,
    })
}

/// The restart step of the restart action.
fn restart_modal(ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(key, &[]);
    confirm_modal(
        plain("phoenix-section-restart-title"),
        vec![plain("phoenix-section-restart-body")],
        plain("phoenix-pc-restart"),
        plain("gui-cancel"),
        ButtonTone::Danger,
    )
}

/// Title, subtitle and the notice, which every page starts with.
fn top(state: &State, title: String, subtitle: String, ui: Ui<'_>) -> Vec<Node> {
    let mut out = vec![Node::Title(title), Node::Muted(subtitle)];
    if let Some(notice) = &state.notice {
        let (tone, line): (_, fn(String) -> Node) = if notice.failed {
            (CardTone::Warning, Node::Alert)
        } else {
            (CardTone::Plain, Node::Text)
        };
        let mut children: Vec<Node> = notice.lines.iter().cloned().map(line).collect();
        children.push(Node::Buttons(vec![button(
            ui("phoenix-section-ok", &[]),
            ButtonTone::Plain,
            Press::Dismiss,
        )]));
        out.push(toned(tone, children));
    }
    out
}

/// The PhoeCord page, after Vencord's: the support banner, the quick actions as tiles in a card,
/// then the settings as plain rows (a switch, or a label and its choices), each with its note under it.
pub fn phoecord(state: &State, config: &Config, ui: Ui<'_>) -> Vec<Node> {
    let plain = |key: &str| ui(key, &[]);
    let page = phoecord_page::page(config, &plain);
    let mut out = top(state, page.title, page.subtitle, ui);

    // Vencord's "Support the Project" card: what PhoeCord is and where to help.
    out.push(Node::Banner {
        title: plain("phoenix-pc-banner-title"),
        body: plain("phoenix-pc-banner-body"),
        buttons: vec![
            button(
                plain("phoenix-pc-star"),
                ButtonTone::Primary,
                Press::Quick(QuickAction::Star),
            ),
            button(
                plain("phoenix-pc-community"),
                ButtonTone::Plain,
                Press::Quick(QuickAction::Community),
            ),
        ],
    });

    let actions = page
        .actions
        .into_iter()
        .map(|(action, label)| match action {
            // Restarting ends the client at once, so it asks first.
            QuickAction::RestartDiscord => button(label, ButtonTone::Plain, Press::AskRestart),
            other => button(label, ButtonTone::Plain, Press::Quick(other)),
        })
        .collect();
    out.push(Node::Heading(page.actions_title));
    out.push(card(vec![Node::Tiles(actions)]));

    out.push(Node::Heading(page.settings_title));
    for field in page.fields {
        match field.input {
            phoecord_page::Input::Switch { on } => out.push(Node::Switch {
                label: field.label,
                on,
                press: match field.setting {
                    phoecord_page::Setting::NoExpiry => Press::NoExpiry,
                    phoecord_page::Setting::Analytics => Press::Analytics,
                    phoecord_page::Setting::AutoUpdate => Press::AutoUpdate,
                    _ => Press::FullReady,
                },
            }),
            phoecord_page::Input::Choice { options, selected } => {
                out.push(Node::Text(field.label));
                let buttons = options.into_iter().enumerate().map(|(i, (value, label))| {
                    let tone = if i == selected {
                        ButtonTone::Selected
                    } else {
                        ButtonTone::Plain
                    };
                    let press = match field.setting {
                        phoecord_page::Setting::Transport => Press::Transport(value),
                        _ => Press::Language((!value.is_empty()).then_some(value)),
                    };
                    button(label, tone, press)
                });
                out.push(Node::Buttons(buttons.collect()));
            }
            phoecord_page::Input::Text { value } => {
                out.push(Node::Text(field.label));
                let shown = if value.is_empty() {
                    plain("phoenix-section-empty")
                } else {
                    value.clone()
                };
                // The one text setting of the page.
                out.push(Node::Field {
                    id: FieldId::Upstream,
                    value,
                    shown,
                });
                out.push(Node::NoInput(plain("phoenix-section-read-only")));
            }
        }
        out.extend(field.hint.map(Node::Muted));
        out.extend(field.restart_note.map(Node::Muted));
        out.extend(field.warning.map(Node::Alert));
    }
    if let Some(Pending::Restart) = state.pending {
        out.push(restart_modal(ui));
    }
    out
}

/// The Plugins page. `loaded` is false while the proxy has not said which plugins there are.
pub fn plugins(state: &State, src: &Source<'_>, loaded: bool, ui: Ui<'_>) -> Vec<Node> {
    let plain = |key: &str| ui(key, &[]);
    let page = plugins_page::page(src, &state.view);
    let mut out = top(state, page.title, page.subtitle, ui);
    if !state.restart.is_empty() {
        out.push(Node::Restart {
            title: plain("phoenix-section-restart-required"),
            body: plain("phoenix-section-restart-apply"),
            button: Button {
                label: plain("phoenix-pc-restart"),
                tone: ButtonTone::Primary,
                press: Press::RestartNow,
            },
        });
    }
    let mut manage = vec![
        Node::Heading(plain("phoenix-plugins-manage")),
        Node::Muted(plain("phoenix-plugins-manage-icons")),
        Node::Muted(plain("phoenix-plugins-manage-cog")),
    ];
    let mut buttons = vec![
        button(page.install_label, ButtonTone::Primary, Press::Install),
        button(
            plain("phoenix-plugins-ui-elements"),
            ButtonTone::Plain,
            Press::ManageButtons,
        ),
    ];
    if loaded {
        // Both only when some were turned on by hand after all went off.
        if on(src).next().is_some() {
            buttons.push(button(
                plain("phoenix-plugins-all-off"),
                ButtonTone::Plain,
                Press::AskAllOff,
            ));
        }
        let off = src.config.turned_off().count();
        if off > 0 {
            manage.push(Node::Text(ui(
                "phoenix-plugins-back-on-about",
                &[("count", &off.to_string())],
            )));
            buttons.push(button(
                plain("phoenix-plugins-back-on"),
                ButtonTone::Primary,
                Press::BackOn,
            ));
        }
    }
    manage.push(Node::Buttons(buttons));
    out.push(card(manage));
    out.push(Node::Heading(plain("phoenix-plugins-filters")));
    // The search goes here, above the filter.
    out.push(Node::Field {
        id: FieldId::Search,
        value: state.view.query.clone(),
        shown: String::new(),
    });
    let mut picked = String::new();
    let options = page
        .filters
        .into_iter()
        .map(|(filter, label)| {
            let tone = if filter == state.view.filter {
                picked.clone_from(&label);
                ButtonTone::Selected
            } else {
                ButtonTone::Plain
            };
            button(label, tone, Press::Filter(filter))
        })
        .collect();
    let mut tags = Vec::new();
    let tag_options = plugins_page::TAGS
        .iter()
        .map(|(tag, key)| {
            let label = plain(key);
            let tone = if state.view.tags.contains(tag) {
                tags.push(label.clone());
                ButtonTone::Selected
            } else {
                ButtonTone::Plain
            };
            button(label, tone, Press::Tag(*tag))
        })
        .collect();
    out.push(Node::Columns(vec![
        Node::Dropdown {
            label: picked,
            open: state.filter_open,
            toggle: Press::FilterMenu,
            options,
        },
        Node::Dropdown {
            label: if tags.is_empty() {
                plain("phoenix-plugins-filter-tags")
            } else {
                tags.join(", ")
            },
            open: state.tags_open,
            toggle: Press::TagMenu,
            options: tag_options,
        },
    ]));
    out.push(Node::Heading(plain("phoenix-plugins-title")));
    if !loaded {
        out.push(Node::Muted(plain("phoenix-section-loading")));
        return out;
    }
    if let Some(empty) = page.empty {
        out.push(Node::Muted(empty));
    } else {
        out.extend(pairs(page.cards.iter().map(plugin_tile).collect()));
    }
    out.extend(plugin_modal(state, src, &page.remove_label, ui));
    if state.buttons_open {
        out.push(buttons_modal(&state.buttons, ui));
    }
    out
}

/// The ids of the plugins that are on, whatever the search and the filter show.
fn on<'a>(src: &'a Source<'_>) -> impl Iterator<Item = &'a str> {
    let ids = src.manifests.iter().map(|m| m.id.as_str());
    ids.filter(|id| src.config.is_enabled(id))
}

/// The confirm step of "Turn all plugins off": how many go, that they can come back, and how many
/// of them stop only after a restart.
fn all_off_modal(src: &Source<'_>, ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(key, &[]);
    let count = on(src).count().to_string();
    let mut lines = vec![ui("phoenix-plugins-all-off-body", &[("count", &count)])];
    let late = on(src).filter(|id| restart::needs_restart(id)).count();
    if late > 0 {
        lines.push(ui(
            "phoenix-plugins-all-off-restart",
            &[("count", &late.to_string())],
        ));
    }
    confirm_modal(
        plain("phoenix-plugins-all-off-title"),
        lines,
        plain("phoenix-plugins-all-off-yes"),
        plain("gui-cancel"),
        ButtonTone::Danger,
    )
}

fn plugin_tile(c: &Card) -> Node {
    Node::Plugin(PluginTile {
        name: c.name.clone(),
        on: c.enabled,
        enable: Press::Enable(c.id.clone()),
        favorite: c.favorite,
        star: Press::Favorite(c.id.clone()),
        icon: if c.has_settings {
            CardIcon::Settings
        } else {
            CardIcon::Info
        },
        open: Press::Cog(c.id.clone()),
        description: clamp(&c.description, CARD_DESCRIPTION),
        alert: c.crashed.clone(),
    })
}

/// The modal of the Plugins page, if one is open: a confirm step first, else the open plugin's.
/// A plugin left out by the search or the filter keeps its modal.
fn plugin_modal(state: &State, src: &Source<'_>, remove_label: &str, ui: Ui<'_>) -> Option<Node> {
    match &state.pending {
        Some(Pending::Restart) => return Some(restart_modal(ui)),
        Some(Pending::AllOff) => return Some(all_off_modal(src, ui)),
        Some(Pending::Remove { id, name }) => {
            let confirm = super::packages::remove_confirm(id, name, ui);
            return Some(confirm_modal(
                confirm.title,
                vec![confirm.body],
                confirm.yes,
                confirm.no,
                ButtonTone::Danger,
            ));
        }
        _ => {}
    }
    let id = state.open.as_deref()?;
    let dialog = plugins_page::dialog(src, id)?;
    Some(settings_modal(dialog, remove_label, ui, &state.languages))
}

/// A plugin's name as the site's URL segment, as the site's `slugOf`: runs of anything but ASCII
/// letters and digits become one `-`, none at the ends (`WebRichPresence (arRPC)` →
/// `WebRichPresence-arRPC`).
pub fn site_slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// The file of a built-in plugin in `crates/phoecord-plugins/src`: named by its id but for these.
fn source_file(id: &str) -> String {
    match id {
        "quest_master" => "quest_master/mod.rs".into(),
        "read_all_notifications_button" => "read_all_notifications.rs".into(),
        id => format!("{id}.rs"),
    }
}

/// A plugin's modal, after Vencord's `PluginModal`: what it does and who made it, then its
/// settings, then removing a package.
fn settings_modal(
    dialog: Dialog,
    remove_label: &str,
    ui: Ui<'_>,
    languages: &languages::Picker,
) -> Node {
    let plain = |key: &str| ui(key, &[]);
    let mut children = vec![Node::Text(dialog.description.clone())];
    // Vencord's tags: what the plugin touches.
    let tags: Vec<String> = dialog
        .layers
        .iter()
        .filter_map(|l| {
            Some(plain(match l {
                phoecord_core::Layer::Network => "phoenix-plugins-tag-network",
                phoecord_core::Layer::Ui => "phoenix-plugins-tag-ui",
                phoecord_core::Layer::Theme => "phoenix-plugins-tag-theme",
                _ => return None,
            }))
        })
        .collect();
    if !tags.is_empty() {
        children.push(Node::Chips(tags));
    }
    children.push(Node::Muted(dialog.byline.clone()));
    if !dialog.authors.is_empty() {
        children.push(Node::Heading(plain("phoenix-plugins-authors")));
        children.push(Node::People(dialog.authors.clone()));
    }
    children.extend(dialog.crashed.clone().map(Node::Alert));
    if !dialog.rights.is_empty() {
        children.push(Node::Muted(format!(
            "{} {}",
            plain("phoenix-settings-rights"),
            dialog.rights.join("; ")
        )));
    }
    if restart::needs_restart(&dialog.id) {
        children.push(Node::Muted(plain("phoenix-section-restart-note")));
    }
    children.push(Node::Heading(plain("phoenix-plugins-settings")));
    if dialog.fields.is_empty() {
        children.push(Node::Muted(plain("phoenix-plugins-settings-none")));
    }
    let mut read_only = false;
    for field in dialog.fields {
        let control = field.control;
        let plugin = dialog.id.clone();
        let key = control.key.clone();
        // The compact reset: only where the value is not the default (or the file holds a bad one).
        let reset = (control.stored == Stored::Invalid
            || (control.stored != Stored::Default && control.value != control.default))
            .then(|| Press::Reset {
                plugin: plugin.clone(),
                key: key.clone(),
            });
        if plugin == "translate" && control.kind == SettingKind::Text && languages::supported(&key)
        {
            children.push(Node::Label {
                text: control.label,
                reset,
            });
            languages.draw(&mut children, &key, &control.text, ui);
            continue;
        }
        if plugin == phoecord_plugins::custom_sounds::PLUGIN_ID {
            sound_row(&mut children, control, reset, ui);
            continue;
        }
        if plugin == phoecord_plugins::active_account_notifications::PLUGIN_ID
            && key == phoecord_plugins::active_account_notifications::ALWAYS
        {
            children.push(Node::Label {
                text: control.label,
                reset,
            });
            account_switches(
                &mut children,
                (&plugin, &key),
                &control.text,
                &super::accounts::named(),
                ui,
            );
            continue;
        }
        match control.kind {
            SettingKind::Bool => {
                let press = Press::Flag {
                    plugin: plugin.clone(),
                    key: key.clone(),
                };
                let on = control.value == Val::Bool(true);
                // The client's switch has its own label, so with a reset the label and the arrow
                // are drawn here, together, and the switch without one.
                children.push(match reset {
                    Some(reset) => Node::ResetSwitch {
                        label: control.label,
                        on,
                        press,
                        reset,
                    },
                    None => Node::Switch {
                        label: control.label,
                        on,
                        press,
                    },
                });
            }
            SettingKind::Choice => {
                children.push(Node::Label {
                    text: control.label,
                    reset,
                });
                let buttons = control.options.iter().enumerate().map(|(index, option)| {
                    let tone = if option.0 == control.value {
                        ButtonTone::Selected
                    } else {
                        ButtonTone::Plain
                    };
                    let press = Press::Choose {
                        plugin: plugin.clone(),
                        key: key.clone(),
                        index,
                    };
                    button(option.1.clone(), tone, press)
                });
                children.push(Node::Buttons(buttons.collect()));
            }
            _ => {
                read_only = true;
                children.push(Node::Label {
                    text: control.label,
                    reset,
                });
                let shown = if control.text.is_empty() {
                    plain("phoenix-section-empty")
                } else if field.secret {
                    MASK.to_string()
                } else {
                    control.text.replace('\n', ", ")
                };
                // A key or token is not even handed to the drawing.
                let value = if field.secret {
                    String::new()
                } else {
                    control.text
                };
                children.push(Node::Field {
                    id: FieldId::Setting {
                        plugin: plugin.clone(),
                        key: key.clone(),
                    },
                    value,
                    shown,
                });
            }
        }
        children.extend(field.warning.map(Node::Alert));
    }
    if read_only {
        children.push(Node::NoInput(plain("phoenix-section-read-only")));
    }
    if dialog.package {
        children.push(Node::Buttons(vec![button(
            remove_label.to_string(),
            ButtonTone::Danger,
            Press::AskRemove {
                id: dialog.id.clone(),
                name: dialog.name.clone(),
            },
        )]));
    }
    // Vencord's website and source icons, as labelled buttons: the plugin's page on PhoeCord's
    // own site (named as in `docs/PLUGINS.md`: Vencord's name for a port, else its own), and the
    // source of a built-in one in PhoeCord's repository.
    let mut links = Vec::new();
    if !dialog.package {
        // PhoeCord's own commands have no page there.
        if dialog.id != "commands" {
            let name = dialog.vencord.as_deref().unwrap_or(&dialog.name);
            links.push(button(
                plain("phoenix-plugins-link-page"),
                ButtonTone::Plain,
                Press::Link(format!(
                    "{}/plugins/{}/",
                    plain("phoenix-site-base"),
                    site_slug(name)
                )),
            ));
        }
        links.push(button(
            plain("phoenix-plugins-link-source"),
            ButtonTone::Plain,
            Press::Link(format!(
                "{}/blob/main/crates/phoecord-plugins/src/{}",
                phoecord_page::SOURCE_URL.trim_end_matches('/'),
                source_file(&dialog.id)
            )),
        ));
    }
    Node::Modal(Modal {
        title: dialog.name,
        close: Press::Close,
        links,
        children,
    })
}

/// A sound of CustomSounds: its file's name (Discord's own sound without one), why the file cannot
/// be used, and the buttons to pick one and to hear it.
fn sound_row(children: &mut Vec<Node>, control: Control, reset: Option<Press>, ui: Ui<'_>) {
    let plain = |key: &str| ui(key, &[]);
    let path = control.text.trim().trim_matches('"').to_owned();
    let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let shown = if file.is_empty() {
        plain("phoenix-sound-own")
    } else {
        file.to_owned()
    };
    children.push(Node::Label {
        text: format!("{}: {shown}", control.label),
        reset,
    });
    if !crate::hooks::sounds::PLAYS_FILES {
        children.push(Node::Muted(plain("phoenix-sound-windows-only")));
        return;
    }
    let why = phoecord_plugins::custom_sounds::index_of(&control.key)
        .filter(|_| !path.is_empty())
        .and_then(crate::hooks::sounds::file_problem);
    children.extend(why.map(|why| Node::Alert(ui("phoenix-sound-bad", &[("why", &why)]))));
    let mut buttons = vec![button(
        plain("phoenix-sound-choose"),
        ButtonTone::Plain,
        Press::SoundPick(control.key.clone()),
    )];
    if !path.is_empty() {
        let key = control.key;
        buttons.push(button(
            plain("phoenix-sound-play"),
            ButtonTone::Plain,
            Press::SoundPlay { key, path },
        ));
    }
    children.push(Node::Buttons(buttons));
}

/// A switch for each of `accounts` in a list setting of account ids, one id per line in `text`.
/// Ids of accounts not signed in now stay in the list.
fn account_switches(
    children: &mut Vec<Node>,
    (plugin, key): (&str, &str),
    text: &str,
    accounts: &[(u64, String)],
    ui: Ui<'_>,
) {
    if accounts.is_empty() {
        children.push(Node::Muted(ui("phoenix-accounts-none", &[])));
    }
    let listed: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    for (id, name) in accounts {
        let id = id.to_string();
        let on = listed.contains(&id.as_str());
        let mut after: Vec<&str> = listed.iter().copied().filter(|l| *l != id).collect();
        if !on {
            after.push(&id);
        }
        children.push(Node::Switch {
            label: name.clone(),
            on,
            press: Press::Put {
                plugin: plugin.to_owned(),
                key: key.to_owned(),
                text: after.join("\n"),
            },
        });
    }
}

/// The theme by the time of day: its mode, and while it is on each half's theme and start.
fn schedule_card(state: &State, page: &themes_page::Page, ui: Ui<'_>) -> Node {
    let plain = |key: &str| ui(&format!("phoenix-themes-schedule-{key}"), &[]);
    let schedule = &page.schedule.schedule;
    let tone = |picked: bool| match picked {
        true => ButtonTone::Selected,
        false => ButtonTone::Plain,
    };
    let press = Press::Schedule;
    let modes = Mode::offered().iter().map(|mode| {
        let key = mode.name();
        let edit = theme_schedule::Edit::Mode(*mode);
        button(plain(key), tone(*mode == schedule.mode), press(edit))
    });
    let mut out = vec![
        Node::Heading(plain("title")),
        Node::Muted(plain("hint")),
        Node::Buttons(modes.collect()),
    ];
    if schedule.mode == Mode::Off {
        return card(out);
    }
    for (slot, key, from) in [
        (Slot::Day, "day", schedule.day_from),
        (Slot::Night, "night", schedule.night_from),
    ] {
        let id = schedule.theme(slot);
        let name = page.entries.iter().find(|e| e.id == id);
        let mut label = plain(key);
        if page.schedule.now == Some(slot) {
            label = format!("{label} · {}", plain("now"));
        }
        out.push(Node::Label {
            text: label,
            reset: None,
        });
        out.push(Node::Dropdown {
            label: name.map_or_else(|| id.to_string(), |e| e.name.clone()),
            open: state.schedule_menu == Some(slot),
            toggle: Press::ScheduleMenu(slot),
            options: page
                .entries
                .iter()
                .map(|e| {
                    let edit = theme_schedule::Edit::Theme(slot, e.id.clone());
                    button(e.name.clone(), tone(e.id == id), press(edit))
                })
                .collect(),
        });
        if schedule.mode == Mode::Time {
            let step = |label: &str, by| {
                let edit = theme_schedule::Edit::Move(slot, by);
                button(label.to_string(), ButtonTone::Plain, press(edit))
            };
            let from = theme_schedule::time_text(from);
            let text = ui(
                &format!("phoenix-themes-schedule-{key}-from"),
                &[("time", &from)],
            );
            out.push(Node::Text(text));
            out.push(Node::Buttons(vec![
                step("−", -theme_schedule::STEP),
                step("+", theme_schedule::STEP),
            ]));
        }
    }
    card(out)
}

/// The Themes page, from its model, after Vencord's: the actions as tiles, then the themes as
/// cards two to a row; a click on one applies it.
pub fn themes(state: &State, page: themes_page::Page, ui: Ui<'_>) -> Vec<Node> {
    let schedule = schedule_card(state, &page, ui);
    let mut out = top(state, page.title, page.subtitle, ui);
    out.push(Node::Heading(ui("phoenix-section-local-themes", &[])));
    let actions = page
        .actions
        .into_iter()
        .map(|(action, label)| button(label, ButtonTone::Plain, Press::ThemeAction(action)));
    out.push(card(vec![Node::Tiles(actions.collect())]));
    out.push(schedule);
    out.extend(page.empty.map(Node::Muted));
    out.extend(page.conflict.map(Node::Alert));
    let cards = page.entries.into_iter().map(|entry| {
        let mut children = vec![Node::Heading(entry.name)];
        if entry.active {
            children.push(Node::Text(page.active_label.clone()));
        }
        if !entry.preview.is_empty() {
            children.push(Node::Swatches(
                entry.preview.into_iter().map(|(_, c)| c).collect(),
            ));
        }
        Node::Card {
            tone: if entry.active {
                CardTone::Active
            } else {
                CardTone::Plain
            },
            press: (!entry.active).then_some(Press::Theme(entry.id)),
            children,
        }
    });
    out.extend(pairs(cards.collect()));
    out.push(Node::Muted(page.note));
    out
}

/// `lines`, at most [`REPORT_LINES`] of them.
fn report(lines: Vec<String>, ui: Ui<'_>) -> Vec<String> {
    let more = lines.len().saturating_sub(REPORT_LINES);
    let mut out: Vec<String> = lines.into_iter().take(REPORT_LINES).collect();
    if more > 0 {
        out.push(ui("phoenix-section-more", &[("count", &more.to_string())]));
    }
    out
}

/// The Backup & Restore page, after Vencord's: the warning card, what a backup holds, then
/// import and export.
pub fn backup(state: &State, ui: Ui<'_>) -> Vec<Node> {
    let plain = |key: &str| ui(key, &[]);
    let page = backup::page(&plain);
    let mut out = top(state, page.title, page.subtitle, ui);
    out.push(toned(
        CardTone::Warning,
        vec![
            Node::Heading(plain("phoenix-section-warning")),
            Node::Text(page.warning),
        ],
    ));
    out.push(Node::Heading(plain("phoenix-backup-contents")));
    for key in [
        "phoenix-backup-contents-plugins",
        "phoenix-backup-contents-theme",
        "phoenix-backup-contents-own",
    ] {
        out.push(Node::Text(format!("— {}", plain(key))));
    }
    out.push(Node::Muted(plain("phoenix-backup-contents-never")));
    out.push(Node::Buttons(vec![
        button(page.import_label, ButtonTone::Primary, Press::Import),
        button(page.export_label, ButtonTone::Primary, Press::Export),
    ]));
    if let Some(Pending::Restore(plan)) = &state.pending {
        let confirm = plan.confirm(ui);
        let mut lines = report(confirm.changes, ui);
        lines.extend(report(confirm.skipped, ui));
        lines.extend(confirm.restart_note);
        lines.push(confirm.warning);
        out.push(confirm_modal(
            confirm.title,
            lines,
            confirm.yes,
            confirm.no,
            ButtonTone::Danger,
        ));
    }
    out
}

/// Every [`Press`] of `nodes`, in drawing order; a modal's close comes before its children.
pub fn presses(nodes: &[Node]) -> Vec<&Press> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Switch { press, .. } => out.push(press),
            Node::ResetSwitch { press, reset, .. } => out.extend([reset, press]),
            Node::Label { reset, .. } => out.extend(reset.as_ref()),
            Node::Buttons(buttons) | Node::Tiles(buttons) => {
                out.extend(buttons.iter().map(|b| &b.press))
            }
            Node::Card {
                press, children, ..
            } => {
                out.extend(press);
                out.extend(presses(children));
            }
            Node::Columns(children) => out.extend(presses(children)),
            Node::Plugin(tile) => out.extend([&tile.enable, &tile.star, &tile.open]),
            Node::Dropdown {
                toggle,
                options,
                open,
                ..
            } => {
                out.push(toggle);
                if *open {
                    out.extend(options.iter().map(|b| &b.press));
                }
            }
            Node::Modal(modal) => {
                out.push(&modal.close);
                out.extend(modal.links.iter().map(|b| &b.press));
                out.extend(presses(&modal.children));
            }
            Node::Banner { buttons, .. } => out.extend(buttons.iter().map(|b| &b.press)),
            Node::Restart { button, .. } => out.push(&button.press),
            _ => {}
        }
    }
    out
}

/// Whether `node` is, or holds, a dropdown; with `open`, one whose list is open.
pub fn has_dropdown(node: &Node, open: bool) -> bool {
    match node {
        Node::Dropdown { open: is, .. } => *is || !open,
        Node::Columns(children) | Node::Card { children, .. } => {
            children.iter().any(|n| has_dropdown(n, open))
        }
        _ => false,
    }
}

/// The page's modal, if its last node is one, and the nodes under it.
pub fn split_modal(nodes: &[Node]) -> (&[Node], Option<&Modal>) {
    match nodes.split_last() {
        Some((Node::Modal(modal), rest)) => (rest, Some(modal)),
        _ => (nodes, None),
    }
}

#[cfg(test)]
mod tests;
