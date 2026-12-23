//! The **Plugins** page of PhoeCord's settings section (task 2.3.24) as plain data: search and a
//! filter over the plugin cards, the modal a card's cog or info icon opens (the plugin, and an
//! editor for each setting), and removing a package behind a confirm step.
//!
//! The rows, controls and the edits written to `config.toml` are 2.3.3's ([`super::settings`]):
//! this module arranges them as the new page and adds what the user types before it is an edit
//! ([`Draft`]). The page and the dialog are built from a [`settings::Source`], so they come the
//! same from the running engine ([`settings::with_engine_source`]) and from the proxy's list
//! ([`settings::with_ipc_source`]); a [`Draft`]'s edit goes to [`settings::engine_commit`] or
//! [`settings::file_commit`], as does a card's switch ([`settings::Edit::Enable`]).
//! Installing a package is unchanged ([`super::packages`]).

use super::packages::{self, RemoveConfirm};
use super::settings::{self, Control, Edit, EditError, Row, Source, Stored};
use phoecord_catalog::store::{Error, Store};
use phoecord_core::{Layer, SettingKind, SettingSpec, Val};
use std::collections::BTreeSet;

/// The keys of the page's own strings, so a test can check both languages have them. The cards
/// and the dialog also use [`settings::KEYS`].
pub const KEYS: &[&str] = &[
    "phoenix-plugins-title",
    "phoenix-plugins-sub",
    "phoenix-plugins-search",
    "phoenix-plugins-filter-all",
    "phoenix-plugins-filter-on",
    "phoenix-plugins-filter-off",
    "phoenix-plugins-filter-favorites",
    "phoenix-plugins-filter-new",
    "phoenix-plugins-filter-user",
    "phoenix-plugins-filter-api",
    "phoenix-plugins-filter-tags",
    "phoenix-plugins-settings",
    "phoenix-plugins-remove",
    "phoenix-plugins-add-item",
    "phoenix-plugins-remove-item",
    "phoenix-settings-install",
];

/// Vencord's filter of the plugin list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Filter {
    #[default]
    All,
    Favorites,
    On,
    Off,
    /// Added since the page was last visited ([`super::plugin_marks`]).
    New,
    /// Installed packages.
    User,
    /// Plugins other plugins build on, which Vencord names `…API`.
    Api,
}

impl Filter {
    pub const ALL: [Filter; 7] = [
        Filter::All,
        Filter::Favorites,
        Filter::On,
        Filter::Off,
        Filter::New,
        Filter::User,
        Filter::Api,
    ];

    fn key(self) -> &'static str {
        match self {
            Filter::All => "phoenix-plugins-filter-all",
            Filter::Favorites => "phoenix-plugins-filter-favorites",
            Filter::On => "phoenix-plugins-filter-on",
            Filter::Off => "phoenix-plugins-filter-off",
            Filter::New => "phoenix-plugins-filter-new",
            Filter::User => "phoenix-plugins-filter-user",
            Filter::Api => "phoenix-plugins-filter-api",
        }
    }

    /// Whether the list shows the plugin of `row`, a `package` or built in.
    fn keeps(self, row: &Row, package: bool, view: &View) -> bool {
        match self {
            Filter::All => true,
            Filter::Favorites => view.favorites.contains(&row.id),
            Filter::On => row.enabled,
            Filter::Off => !row.enabled,
            Filter::New => view.new.contains(&row.id),
            Filter::User => package,
            Filter::Api => row.name.ends_with("API"),
        }
    }
}

/// What the user has typed and picked at the top of the page, and what the page knows of the
/// plugins from [`super::plugin_marks`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    pub query: String,
    pub filter: Filter,
    pub favorites: BTreeSet<String>,
    pub new: BTreeSet<String>,
    /// The picked tags: a plugin is shown when it has every one of them.
    pub tags: Vec<Layer>,
}

/// The tags a plugin can be filtered by, with their names.
pub const TAGS: [(Layer, &str); 3] = [
    (Layer::Network, "phoenix-plugins-tag-network"),
    (Layer::Ui, "phoenix-plugins-tag-ui"),
    (Layer::Theme, "phoenix-plugins-tag-theme"),
];

/// One plugin's card.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: String,
    pub name: String,
    pub description: String,
    pub byline: String,
    pub enabled: bool,
    pub crashed: Option<String>,
    /// An installed WASM package: it can be removed.
    pub package: bool,
    /// What a package may do, in words; empty for a built-in plugin.
    pub rights: Vec<String>,
    /// Whether the card has a cog.
    pub has_settings: bool,
    pub favorite: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Page {
    pub title: String,
    pub subtitle: String,
    pub search_hint: String,
    pub filters: Vec<(Filter, String)>,
    pub view: View,
    pub install_label: String,
    pub settings_label: String,
    pub remove_label: String,
    /// Installed packages first, then the built-in plugins, each by name.
    pub cards: Vec<Card>,
    /// Shown instead of the cards when search and filter leave none.
    pub empty: Option<String>,
}

/// Whether `name` or `description` contains `query`, ignoring case; a blank query matches all.
fn matches(row: &Row, query: &str) -> bool {
    let q = phoecord_i18n::fold(query.trim());
    q.is_empty()
        || [&row.name, &row.description]
            .iter()
            .any(|s| phoecord_i18n::fold(s).contains(&q))
}

/// Every row of `src`, packages first, with whether it is a package.
fn rows(src: &Source<'_>) -> impl Iterator<Item = (Row, bool)> {
    let packages = src.packages;
    settings::page(src, "")
        .sections
        .into_iter()
        .flat_map(|s| s.rows)
        .map(move |r| {
            let package = packages.contains(&r.id);
            (r, package)
        })
}

/// The page for `src` as `view` filters it.
pub fn page(src: &Source<'_>, view: &View) -> Page {
    let ui = src.ui;
    let cards: Vec<Card> = rows(src)
        .filter(|(r, package)| {
            matches(r, &view.query)
                && view.filter.keeps(r, *package, view)
                && view.tags.iter().all(|t| r.layers.contains(t))
        })
        .map(|(r, package)| Card {
            favorite: view.favorites.contains(&r.id),
            has_settings: !r.controls.is_empty(),
            package,
            id: r.id,
            name: r.name,
            description: r.description,
            byline: r.byline,
            enabled: r.enabled,
            crashed: r.crashed,
            rights: r.rights,
        })
        .collect();
    Page {
        title: ui("phoenix-plugins-title"),
        subtitle: ui("phoenix-plugins-sub"),
        search_hint: ui("phoenix-plugins-search"),
        filters: Filter::ALL.map(|f| (f, ui(f.key()))).to_vec(),
        view: view.clone(),
        install_label: ui("phoenix-settings-install"),
        settings_label: ui("phoenix-plugins-settings"),
        remove_label: ui("phoenix-plugins-remove"),
        empty: cards.is_empty().then(|| ui("phoenix-settings-no-match")),
        cards,
    }
}

/// What a card's cog or info icon opens (a modal since 0.9.3, as Vencord's `PluginModal`): the
/// plugin as its card has it, and every setting of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Dialog {
    pub id: String,
    pub name: String,
    /// All of it: the card cuts it.
    pub description: String,
    pub byline: String,
    pub crashed: Option<String>,
    /// An installed WASM package: the modal can remove it.
    pub package: bool,
    pub rights: Vec<String>,
    /// Empty for a plugin with no settings.
    pub fields: Vec<Field>,
    pub authors: Vec<String>,
    pub vencord: Option<String>,
    pub layers: Vec<phoecord_core::Layer>,
}

/// One setting of the dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub control: Control,
    /// A key or token: draw the text masked. Never part of a backup.
    pub secret: bool,
    /// "The saved value is not valid…", for a broken value in the file.
    pub warning: Option<String>,
    pub draft: Draft,
}

/// The modal of plugin `id`; `None` for an unknown plugin. One with no settings has one too, as
/// Vencord's info icon opens.
pub fn dialog(src: &Source<'_>, id: &str) -> Option<Dialog> {
    let (row, package) = rows(src).find(|(r, _)| r.id == id)?;
    Some(Dialog {
        authors: row.authors,
        vencord: row.vencord,
        layers: row.layers,
        description: row.description,
        byline: row.byline,
        crashed: row.crashed,
        package,
        rights: row.rights,
        fields: row
            .controls
            .into_iter()
            .map(|control| Field {
                secret: is_secret(&control.key),
                warning: (control.stored == Stored::Invalid)
                    .then(|| (src.ui)("phoenix-settings-invalid")),
                draft: Draft::new(&row.id, &control),
                control,
            })
            .collect(),
        id: row.id,
        name: row.name,
    })
}

/// Whether the setting `key` holds a credential: it is drawn masked and is left out of backups
/// ([`super::backup`]). By name, so it also covers the settings of packages.
pub fn is_secret(key: &str) -> bool {
    let k: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    [
        "apikey",
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "webhook",
        "cookie",
        "authorization",
        "privatekey",
        "sessionid",
    ]
    .iter()
    .any(|s| k.contains(s))
}

/// What the editor of one setting holds, which may not be a valid value yet.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Switch(bool),
    Text(String),
    Number(String),
    /// The picked option; `None` while nothing fits.
    Choice {
        options: Vec<(Val, String)>,
        selected: Option<usize>,
    },
    /// One text per item.
    List(Vec<String>),
}

/// The editor of one setting: what was saved, and what the user has made of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub plugin: String,
    pub key: String,
    pub input: Input,
    /// The value the plugin uses now.
    saved: Val,
    /// For a number: the limits its value is brought into.
    limits: (Option<f64>, Option<f64>),
    /// The file holds a broken value: saving even the shown one repairs it.
    broken: bool,
}

impl Draft {
    pub fn new(plugin: &str, control: &Control) -> Draft {
        let input = match control.kind {
            SettingKind::Bool => Input::Switch(control.value == Val::Bool(true)),
            SettingKind::List => Input::List(match &control.value {
                Val::List(items) => items.iter().map(settings::input_text).collect(),
                _ => Vec::new(),
            }),
            SettingKind::Number => Input::Number(control.text.clone()),
            SettingKind::Choice => Input::Choice {
                selected: control
                    .options
                    .iter()
                    .position(|(v, _)| *v == control.value),
                options: control.options.clone(),
            },
            // `Text`; a kind added later is edited as text and checked on save.
            _ => Input::Text(control.text.clone()),
        };
        Draft {
            plugin: plugin.to_string(),
            key: control.key.clone(),
            input,
            saved: control.value.clone(),
            limits: (control.min, control.max),
            broken: control.stored == Stored::Invalid,
        }
    }

    /// The value the editor stands for. A number is an integer when it reads as one, else a
    /// finite decimal; a list's items are trimmed and the empty ones dropped.
    pub fn value(&self) -> Result<Val, EditError> {
        match &self.input {
            Input::Switch(on) => Ok(Val::Bool(*on)),
            Input::Text(s) => settings::parse_input(SettingKind::Text, s),
            Input::Number(s) => {
                let v = settings::parse_input(SettingKind::Number, s)?;
                let spec = SettingSpec::new("x", SettingKind::Number, v.clone(), "x")
                    .limits(self.limits.0, self.limits.1);
                Ok(spec.clamped(&v))
            }
            Input::Choice { options, selected } => selected
                .and_then(|i| options.get(i))
                .map(|(v, _)| v.clone())
                .ok_or(EditError::NotAnOption),
            Input::List(items) => {
                // One item is one entry: a pasted line break would split it on the next read.
                if items.iter().any(|i| i.trim().contains(['\n', '\r'])) {
                    return Err(EditError::WrongKind);
                }
                settings::parse_input(SettingKind::List, &items.join("\n"))
            }
        }
    }

    /// The edit that saves the editor: `None` when nothing changed.
    pub fn edit(&self) -> Result<Option<Edit>, EditError> {
        let value = self.value()?;
        Ok((self.broken || value != self.saved).then(|| Edit::Set {
            plugin: self.plugin.clone(),
            key: self.key.clone(),
            value,
        }))
    }

    /// Back to the default.
    pub fn reset(&self) -> Edit {
        Edit::Reset {
            plugin: self.plugin.clone(),
            key: self.key.clone(),
        }
    }
}

/// The confirm step before `card`'s package is removed; `None` for a built-in plugin, which
/// cannot be.
pub fn ask_remove(card: &Card, ui: packages::Ui<'_>) -> Option<RemoveConfirm> {
    card.package
        .then(|| packages::remove_confirm(&card.id, &card.name, ui))
}

/// Removes the package the user said yes to: its files, the data it kept and its `config.toml`
/// entry. With `engine` (an in-process launch) it is unloaded first; without it the proxy sees
/// the folder go. Refused for an id that is not an installed package.
pub fn remove(
    engine: Option<&phoecord_transport::Engine>,
    store: &Store,
    confirmed: RemoveConfirm,
) -> Result<String, Error> {
    if !store.list().iter().any(|p| p.id == confirmed.id) {
        return Err(Error::NotAPackage);
    }
    match engine {
        Some(engine) => packages::engine_remove(engine, store, &confirmed.id),
        None => store.remove(&confirmed.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::{Manifest, SettingSpec};
    use phoecord_transport::config::Config;

    fn manifests() -> Vec<Manifest> {
        let text = |s: &str| Val::Str(s.into());
        let mut every = Manifest::new("every_kind", "Every", "1.0.0", "Has every control");
        every.settings = vec![
            SettingSpec::new("flag", SettingKind::Bool, Val::Bool(false), "s-flag"),
            SettingSpec::new("name", SettingKind::Text, text("a"), "s-name"),
            SettingSpec::new("count", SettingKind::Number, Val::Int(3), "s-count"),
            SettingSpec::choice("mode", vec![text("x"), text("y")], text("x"), "s-mode"),
            SettingSpec::new("items", SettingKind::List, Val::List(vec![]), "s-items"),
            SettingSpec::new("apiKey", SettingKind::Text, text(""), "s-key"),
        ];
        vec![
            every,
            Manifest::new("quiet", "Quiet", "1.0.0", "Says nothing"),
            Manifest::new("hello_wasm", "Zed", "1.0.0", "A package"),
        ]
    }

    fn ui(key: &str) -> String {
        format!("<{key}>")
    }

    fn with_source<R>(config: &Config, f: impl FnOnce(&Source<'_>) -> R) -> R {
        let manifests = manifests();
        f(&Source {
            manifests: &manifests,
            packages: &["hello_wasm".to_string()],
            crashed: &Default::default(),
            config,
            rights: &|_| vec![],
            ui: &ui,
            plugin_t: &|_, key| key.to_string(),
        })
    }

    fn ids(config: &Config, query: &str, filter: Filter) -> Vec<String> {
        let view = View {
            query: query.into(),
            filter,
            ..View::default()
        };
        with_source(config, |s| page(s, &view))
            .cards
            .into_iter()
            .map(|c| c.id)
            .collect()
    }

    #[test]
    fn search_looks_at_name_and_description_ignoring_case() {
        let c = Config::default();
        assert_eq!(
            ids(&c, "", Filter::All),
            ["hello_wasm", "every_kind", "quiet"]
        );
        assert_eq!(ids(&c, " EVERY control ", Filter::All), ["every_kind"]);
        assert_eq!(ids(&c, "zed", Filter::All), ["hello_wasm"]);
        assert!(ids(&c, "hello_wasm", Filter::All).is_empty(), "not the id");
        let none = with_source(&c, |s| {
            page(
                s,
                &View {
                    query: "zzz".into(),
                    ..View::default()
                },
            )
        });
        assert_eq!(none.empty.as_deref(), Some("<phoenix-settings-no-match>"));
    }

    #[test]
    fn the_filter_splits_on_and_off_and_joins_the_search() {
        let mut c = Config::default();
        c.set_enabled("quiet", true).unwrap();
        assert_eq!(ids(&c, "", Filter::On), ["quiet"]);
        assert_eq!(ids(&c, "", Filter::Off), ["hello_wasm", "every_kind"]);
        assert!(ids(&c, "every", Filter::On).is_empty());
    }

    #[test]
    fn each_filter_keeps_its_own_plugins() {
        let c = Config::default();
        let view = |filter| View {
            filter,
            favorites: ["quiet".to_string()].into(),
            new: ["every_kind".to_string()].into(),
            ..View::default()
        };
        let ids = |filter| -> Vec<String> {
            with_source(&c, |s| page(s, &view(filter)))
                .cards
                .into_iter()
                .map(|c| c.id)
                .collect()
        };
        assert_eq!(ids(Filter::Favorites), ["quiet"]);
        assert_eq!(ids(Filter::New), ["every_kind"]);
        assert_eq!(ids(Filter::User), ["hello_wasm"]);
        assert!(ids(Filter::Api).is_empty(), "no API plugin among these");
        let stars: Vec<bool> = with_source(&c, |s| page(s, &view(Filter::All)))
            .cards
            .iter()
            .map(|c| c.favorite)
            .collect();
        assert_eq!(stars, [false, false, true]);
    }

    #[test]
    fn only_a_plugin_with_settings_has_a_cog_and_every_one_a_modal() {
        let c = Config::default();
        let p = with_source(&c, |s| page(s, &View::default()));
        let cog: Vec<bool> = p.cards.iter().map(|c| c.has_settings).collect();
        assert_eq!(cog, [false, true, false]);
        let quiet = with_source(&c, |s| dialog(s, "quiet")).expect("an info modal");
        assert!(quiet.fields.is_empty() && !quiet.package);
        assert_eq!(quiet.description, "Says nothing");
        assert!(
            with_source(&c, |s| dialog(s, "hello_wasm"))
                .unwrap()
                .package
        );
        assert!(with_source(&c, |s| dialog(s, "ghost")).is_none());
        let d = with_source(&c, |s| dialog(s, "every_kind")).unwrap();
        assert_eq!(d.fields.len(), 6, "every setting");
        let secret: Vec<bool> = d.fields.iter().map(|f| f.secret).collect();
        assert_eq!(secret, [false, false, false, false, false, true]);
    }

    fn draft(config: &Config, key: &str) -> Draft {
        with_source(config, |s| dialog(s, "every_kind"))
            .unwrap()
            .fields
            .into_iter()
            .find(|f| f.control.key == key)
            .unwrap()
            .draft
    }

    /// `draft`'s edit written into `config` the way a commit does, and the value read back.
    fn save(config: &mut Config, d: &Draft) -> Val {
        let edit = d.edit().unwrap().expect("a change");
        settings::apply(config, &manifests(), &edit).unwrap();
        draft(config, &d.key).value().unwrap()
    }

    #[test]
    fn an_untouched_editor_saves_nothing() {
        let c = Config::default();
        for key in ["flag", "name", "count", "mode", "items"] {
            assert_eq!(draft(&c, key).edit(), Ok(None), "{key}");
        }
    }

    #[test]
    fn a_switch_and_a_text_save_what_they_show() {
        let mut c = Config::default();
        let mut d = draft(&c, "flag");
        d.input = Input::Switch(true);
        assert_eq!(save(&mut c, &d), Val::Bool(true));
        let mut d = draft(&c, "name");
        d.input = Input::Text("  kept as typed ".into());
        assert_eq!(save(&mut c, &d), Val::Str("  kept as typed ".into()));
    }

    #[test]
    fn a_number_must_be_a_finite_number() {
        let mut c = Config::default();
        let mut d = draft(&c, "count");
        for bad in ["", "three", "inf", "NaN", "1,5"] {
            d.input = Input::Number(bad.into());
            assert_eq!(d.edit(), Err(EditError::NotANumber), "{bad:?}");
        }
        d.input = Input::Number(" 2.5 ".into());
        assert_eq!(save(&mut c, &d), Val::Float(2.5));
    }

    #[test]
    fn a_choice_must_be_one_of_the_options() {
        let mut c = Config::default();
        let mut d = draft(&c, "mode");
        let Input::Choice { options, selected } = &mut d.input else {
            panic!("a choice");
        };
        assert_eq!((options.len(), *selected), (2, Some(0)));
        *selected = Some(7);
        assert_eq!(d.edit(), Err(EditError::NotAnOption));
        let Input::Choice { selected, .. } = &mut d.input else {
            panic!("a choice");
        };
        *selected = Some(1);
        assert_eq!(save(&mut c, &d), Val::Str("y".into()));
    }

    #[test]
    fn a_list_drops_blank_items_and_refuses_line_breaks() {
        let mut c = Config::default();
        let mut d = draft(&c, "items");
        d.input = Input::List(vec!["two\nlines".into()]);
        assert_eq!(d.edit(), Err(EditError::WrongKind));
        d.input = Input::List(vec![" a ".into(), "".into(), "b\n".into()]);
        assert_eq!(
            save(&mut c, &d),
            Val::List(vec![Val::Str("a".into()), Val::Str("b".into())])
        );
        assert_eq!(
            draft(&c, "items").input,
            Input::List(vec!["a".into(), "b".into()])
        );
    }

    #[test]
    fn saving_the_shown_default_repairs_a_broken_value_and_reset_removes_it() {
        let mut c = Config::default();
        c.plugins
            .entry("every_kind".into())
            .or_default()
            .insert("count".into(), "soon".into());
        let d = draft(&c, "count");
        assert!(d.edit().unwrap().is_some());
        assert_eq!(save(&mut c, &d), Val::Int(3));
        settings::apply(&mut c, &manifests(), &d.reset()).unwrap();
        assert!(!c.plugins["every_kind"].contains_key("count"));
    }

    #[test]
    fn secrets_are_known_by_name() {
        for key in ["apiKey", "API_KEY", "tenorApiKey", "auth-token", "password"] {
            assert!(is_secret(key), "{key}");
        }
        for key in ["username", "author", "idsList", "keybind", "ignoreUsers"] {
            assert!(!is_secret(key), "{key}");
        }
    }

    #[test]
    fn removing_a_package_takes_a_confirm_and_deletes_files_and_config() {
        let t = tempfile::tempdir().unwrap();
        let store = packages::store(&t.path().join("data"), &t.path().join("config.toml"));
        let src = t.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            "id = \"hello_wasm\"\nname = \"Zed\"\nversion = \"1.0.0\"\napi = 1\n",
        )
        .unwrap();
        std::fs::write(src.join("plugin.wasm"), b"\0asm").unwrap();
        let candidate = store.stage_path(&src, &|_| Ok(())).unwrap();
        store.commit(&candidate).unwrap();

        let config = Config::default();
        let cards = with_source(&config, |s| page(s, &View::default())).cards;
        let words = |key: &str, _: &[(&str, &str)]| key.to_string();
        let card = |id: &str| cards.iter().find(|c| c.id == id).unwrap();
        assert!(ask_remove(card("quiet"), &words).is_none(), "built-in");
        let confirm = ask_remove(card("hello_wasm"), &words).unwrap();
        assert_eq!(confirm.id, "hello_wasm");

        assert_eq!(
            remove(None, &store, confirm.clone()),
            Ok("hello_wasm".into())
        );
        assert!(!store.root.join("hello_wasm").exists());
        assert!(
            !Config::load(&store.config)
                .unwrap()
                .plugins
                .contains_key("hello_wasm")
        );
        let before = std::fs::read_to_string(&store.config).unwrap();
        let builtin = RemoveConfirm {
            id: "no_track".into(),
            ..confirm
        };
        assert_eq!(remove(None, &store, builtin), Err(Error::NotAPackage));
        assert_eq!(std::fs::read_to_string(&store.config).unwrap(), before);
    }

    #[test]
    fn every_string_of_the_page_is_in_english_and_russian() {
        for lang in ["en", "ru"] {
            let tr = phoecord_i18n::Localizer::new(lang);
            for key in KEYS {
                assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
            }
        }
    }
}
