use super::*;
use phoecord_core::{Manifest, SettingSpec};
use std::collections::HashSet;

fn ui(key: &str, vars: &[(&str, &str)]) -> String {
    if vars.is_empty() {
        return key.to_string();
    }
    let args: Vec<String> = vars.iter().map(|(k, v)| format!("{k}={v}")).collect();
    format!("{key}[{}]", args.join(","))
}

fn plain(key: &str) -> String {
    key.to_string()
}

fn text(s: &str) -> Val {
    Val::Str(s.into())
}

fn manifests(extra: usize) -> Vec<Manifest> {
    let mut every = Manifest::new("every_kind", "Every", "1.0.0", "Has every control");
    every.settings = vec![
        SettingSpec::new("flag", SettingKind::Bool, Val::Bool(false), "s-flag"),
        SettingSpec::new("name", SettingKind::Text, text("a"), "s-name"),
        SettingSpec::new("count", SettingKind::Number, Val::Int(3), "s-count"),
        SettingSpec::choice("mode", vec![text("x"), text("y")], text("x"), "s-mode"),
        SettingSpec::new("items", SettingKind::List, Val::List(vec![]), "s-items"),
        SettingSpec::new("apiKey", SettingKind::Text, text(""), "s-key"),
    ];
    let mut out = vec![
        every,
        Manifest::new("hello_wasm", "Hello", "1.0.0", "A package"),
    ];
    for i in 0..extra {
        out.push(Manifest::new(
            format!("p{i:02}"),
            format!("Plugin {i:02}"),
            "1.0.0",
            "x",
        ));
    }
    out
}

fn with_source<R>(config: &Config, extra: usize, f: impl FnOnce(&Source<'_>) -> R) -> R {
    let manifests = manifests(extra);
    f(&Source {
        manifests: &manifests,
        packages: &["hello_wasm".to_string()],
        crashed: &Default::default(),
        config,
        rights: &|_| vec!["kv".into()],
        ui: &plain,
        plugin_t: &|_, key| key.to_string(),
    })
}

fn list(state: &State, config: &Config, extra: usize) -> Vec<Node> {
    with_source(config, extra, |src| plugins(state, src, true, &ui))
}

/// Every text on the page, however deep.
fn words(nodes: &[Node]) -> Vec<String> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Title(t)
            | Node::Heading(t)
            | Node::Text(t)
            | Node::Muted(t)
            | Node::NoInput(t)
            | Node::Alert(t) => out.push(t.clone()),
            Node::Switch { label, .. } => out.push(label.clone()),
            Node::Label { text, .. } => out.push(text.clone()),
            Node::ResetSwitch { label, .. } => out.push(label.clone()),
            Node::Buttons(b) | Node::Tiles(b) => out.extend(b.iter().map(|b| b.label.clone())),
            Node::Field { value, shown, .. } => out.extend([value.clone(), shown.clone()]),
            Node::Card { children, .. } | Node::Columns(children) => out.extend(words(children)),
            Node::Plugin(tile) => {
                out.push(tile.name.clone());
                out.push(tile.description.clone());
                out.extend(tile.alert.clone());
            }
            Node::Modal(modal) => {
                out.push(modal.title.clone());
                out.extend(modal.links.iter().map(|b| b.label.clone()));
                out.extend(words(&modal.children));
            }
            Node::Banner {
                title,
                body,
                buttons,
            } => {
                out.extend([title.clone(), body.clone()]);
                out.extend(buttons.iter().map(|b| b.label.clone()));
            }
            Node::Chips(items) | Node::People(items) => out.extend(items.iter().cloned()),
            Node::Dropdown {
                label,
                options,
                open,
                ..
            } => {
                out.push(label.clone());
                if *open {
                    out.extend(options.iter().map(|b| b.label.clone()));
                }
            }
            Node::Restart {
                title,
                body,
                button,
            } => out.extend([title.clone(), body.clone(), button.label.clone()]),
            Node::Swatches(_) => {}
        }
    }
    out
}

fn has(nodes: &[Node], press: &Press) -> bool {
    presses(nodes).contains(&press)
}

/// A page's clickable things each need their own element id.
fn assert_unique(nodes: &[Node]) {
    let all = presses(nodes);
    let distinct: HashSet<&&Press> = all.iter().collect();
    assert_eq!(distinct.len(), all.len(), "{all:?}");
}

/// The page's modal: its last node, and the only one.
fn modal_of(nodes: &[Node]) -> Option<&Modal> {
    let modals = nodes.iter().filter(|n| matches!(n, Node::Modal(_))).count();
    let (_, modal) = split_modal(nodes);
    assert_eq!(
        modals,
        usize::from(modal.is_some()),
        "a modal only at the end"
    );
    modal
}

fn flag(plugin: &str, key: &str) -> Press {
    Press::Flag {
        plugin: plugin.into(),
        key: key.into(),
    }
}

#[test]
fn the_phoecord_page_has_actions_choices_the_switch_and_the_proxy_as_text() {
    let state = State::default();
    let config = Config {
        upstream: Some("socks5://127.0.0.1:1080".into()),
        ..Config::default()
    };
    let page = phoecord(&state, &config, &ui);
    assert_unique(&page);
    for press in [
        Press::Quick(QuickAction::OpenSettingsFolder),
        Press::Quick(QuickAction::SourceCode),
        Press::Quick(QuickAction::Star),
        Press::Quick(QuickAction::Community),
        Press::AskRestart,
        Press::Language(None),
        Press::Language(Some("ru".into())),
        Press::FullReady,
    ] {
        assert!(has(&page, &press), "{press:?}");
    }
    assert!(
        !has(&page, &Press::Quick(QuickAction::RestartDiscord)),
        "restart only after the confirm"
    );
    assert!(words(&page).contains(&"socks5://127.0.0.1:1080".to_string()));
}

#[test]
fn restart_asks_first_and_yes_restarts() {
    let mut state = State::default();
    assert!(state.press(&Press::Yes, true).is_none(), "nothing asked");
    assert!(state.press(&Press::AskRestart, true).is_none());
    let page = phoecord(&state, &Config::default(), &ui);
    assert_unique(&page);
    let modal = modal_of(&page).expect("asked in a modal");
    assert_eq!(modal.title, "phoenix-section-restart-title");
    assert!(has(&page, &Press::Yes) && has(&page, &Press::No) && has(&page, &Press::Close));
    assert!(matches!(
        state.press(&Press::Yes, true),
        Some(Effect::Quick(QuickAction::RestartDiscord))
    ));
    assert!(state.pending.is_none());

    state.press(&Press::AskRestart, true);
    assert!(state.press(&Press::No, true).is_none());
    assert!(state.press(&Press::Yes, true).is_none(), "said no");
    state.press(&Press::AskRestart, true);
    state.press(&Press::Quick(QuickAction::SourceCode), true);
    assert!(state.pending.is_none(), "another click leaves the confirm");
}

#[test]
fn switches_become_edits_with_the_state_they_show() {
    let mut state = State::default();
    assert!(matches!(
        state.press(&Press::Enable("quiet".into()), false),
        Some(Effect::Plugin(settings::Edit::Enable { on: false, .. }))
    ));
    assert!(matches!(
        state.press(&flag("every_kind", "flag"), true),
        Some(Effect::Plugin(settings::Edit::Set {
            value: Val::Bool(true),
            ..
        }))
    ));
    assert!(matches!(
        state.press(&Press::FullReady, false),
        Some(Effect::Own(phoecord_page::Edit::FullReady(false)))
    ));
}

#[test]
fn the_plugin_list_is_one_list_of_equal_cards_two_to_a_row_and_filtered() {
    let mut state = State::default();
    let config = Config::default();
    // More than the 12 a page of 0.9.2 held: one list, no pages.
    let page = list(&state, &config, 30);
    assert_unique(&page);
    assert!(modal_of(&page).is_none());
    assert!(has(&page, &Press::Install));
    // The filter's list opens from its bar, and picking one closes it.
    assert!(!has(&page, &Press::Filter(Filter::Favorites)));
    state.press(&Press::FilterMenu, true);
    let open = list(&state, &config, 30);
    for filter in Filter::ALL {
        assert!(has(&open, &Press::Filter(filter)));
    }
    state.press(&Press::Filter(Filter::All), true);
    assert!(!state.filter_open);
    assert!(
        page.iter().any(|n| matches!(
            n,
            Node::Field {
                id: FieldId::Search,
                shown,
                ..
            } if shown.is_empty()
        )),
        "the search's place, drawing nothing yet"
    );
    let rows: Vec<&Vec<Node>> = page
        .iter()
        .filter_map(|n| match n {
            // The two filter dropdowns are a row of their own.
            Node::Columns(c) if matches!(c.first(), Some(Node::Plugin(_))) => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 16, "32 plugins, two to a row");
    assert!(rows.iter().all(|r| r.len() == 2));
    let tiles: Vec<&PluginTile> = rows
        .iter()
        .flat_map(|r| r.iter())
        .map(|n| match n {
            Node::Plugin(tile) => tile,
            other => panic!("not a plugin card: {other:?}"),
        })
        .collect();
    // Packages first, then by name; the cog where there are settings, the info icon elsewhere.
    assert_eq!(tiles[0].name, "Hello");
    assert_eq!(tiles[0].icon, CardIcon::Info);
    assert_eq!(tiles[1].icon, CardIcon::Settings);
    assert_eq!(tiles[1].open, Press::Cog("every_kind".into()));
    assert_eq!(tiles[1].enable, Press::Enable("every_kind".into()));

    state.press(&Press::Filter(Filter::On), true);
    let on = list(&state, &config, 30);
    assert!(words(&on).contains(&"phoenix-settings-no-match".to_string()));
}

#[test]
fn a_long_description_is_cut_to_two_lines_on_the_card_and_whole_in_the_modal() {
    let long = "word ".repeat(60);
    let cut = clamp(&long, CARD_DESCRIPTION);
    assert!(cut.chars().count() <= CARD_DESCRIPTION, "{cut}");
    assert!(cut.ends_with("word…"), "cut at a space: {cut}");
    assert_eq!(clamp("  short  ", CARD_DESCRIPTION), "short");
    let one_word = "x".repeat(200);
    assert_eq!(clamp(&one_word, 10).chars().count(), 10);
    // Characters, not bytes.
    assert_eq!(clamp(&"я".repeat(200), 10).chars().count(), 10);
}

#[test]
fn while_the_proxy_has_not_answered_the_list_says_it_is_loading() {
    let page = with_source(&Config::default(), 0, |src| {
        plugins(&State::default(), src, false, &ui)
    });
    assert!(words(&page).contains(&"phoenix-section-loading".to_string()));
    assert!(!has(&page, &Press::Enable("every_kind".into())));
}

#[test]
fn the_search_text_filters_once_something_can_type_it() {
    let mut state = State::default();
    assert!(state.typed(&FieldId::Search, "every").is_none());
    let page = list(&state, &Config::default(), 0);
    assert!(has(&page, &Press::Enable("every_kind".into())));
    assert!(!has(&page, &Press::Enable("hello_wasm".into())));
}

#[test]
fn a_cog_opens_the_plugins_modal_every_time_and_x_or_escape_close_it() {
    let mut state = State::default();
    let mut config = Config::default();
    let table = config.plugins.entry("every_kind".into()).or_default();
    table.insert("apiKey".into(), "VERY-SECRET".into());
    table.insert("count".into(), "soon".into());
    let closed = list(&state, &config, 0);
    assert!(!has(&closed, &flag("every_kind", "flag")));
    assert!(modal_of(&closed).is_none());

    let cog = Press::Cog("every_kind".into());
    state.press(&cog, true);
    let open = list(&state, &config, 0);
    assert_unique(&open);
    let modal = modal_of(&open).expect("the plugin's modal");
    assert_eq!(
        (modal.title.as_str(), &modal.close),
        ("Every", &Press::Close)
    );
    assert!(words(&modal.children).contains(&"Has every control".to_string()));
    assert!(
        has(&modal.children, &flag("every_kind", "flag")),
        "the settings are in the modal"
    );
    assert!(has(&open, &flag("every_kind", "flag")));
    for index in 0..2 {
        assert!(has(
            &open,
            &Press::Choose {
                plugin: "every_kind".into(),
                key: "mode".into(),
                index
            }
        ));
    }
    let all = words(&open);
    for label in ["s-flag", "s-name", "s-count", "s-mode", "s-items", "s-key"] {
        assert!(all.contains(&label.to_string()), "{label}");
    }
    assert!(all.contains(&MASK.to_string()));
    assert!(
        !format!("{open:?}").contains("VERY-SECRET"),
        "a key never reaches the drawing"
    );
    assert!(all.contains(&"phoenix-settings-invalid".to_string()));
    assert!(all.contains(&"phoenix-section-read-only".to_string()));
    // Reset only where the file holds something.
    let reset = |key: &str| Press::Reset {
        plugin: "every_kind".into(),
        key: key.into(),
    };
    assert!(has(&open, &reset("count")) && !has(&open, &reset("name")));
    // It is the compact label-row arrow, never a button of its own.
    assert!(!words(&open).contains(&"phoenix-settings-reset".to_string()));
    assert!(format!("{open:?}").contains("Label"));
    // A flag at its default is the plain switch; off it, the label and the arrow come as one node.
    assert!(!format!("{open:?}").contains("ResetSwitch"));
    let mut off = config.clone();
    off.plugins
        .get_mut("every_kind")
        .unwrap()
        .insert("flag".into(), true.into());
    let flipped = list(&state, &off, 0);
    assert!(format!("{flipped:?}").contains("ResetSwitch"));
    assert!(has(&flipped, &reset("flag")) && has(&flipped, &flag("every_kind", "flag")));
    assert!(words(&flipped).contains(&"s-flag".to_string()));

    // 0.9.2 toggled: a second click closed what the first opened.
    state.press(&cog, true);
    assert_eq!(state.open.as_deref(), Some("every_kind"), "still open");
    state.press(&Press::Close, true);
    assert!(state.open.is_none() && !state.modal_open());
    state.press(&cog, true);
    assert!(state.escape() && !state.modal_open(), "Escape closes it");
    assert!(!state.escape(), "nothing left to close");
}

#[test]
fn a_plugin_without_settings_opens_an_info_modal() {
    let mut state = State::default();
    state.press(&Press::Cog("p00".into()), true);
    let page = list(&state, &Config::default(), 1);
    let modal = modal_of(&page).expect("info modal");
    assert_eq!(modal.title, "Plugin 00");
    assert!(words(&modal.children).contains(&"phoenix-plugins-settings-none".to_string()));
}

#[test]
fn a_plugin_read_at_start_shows_the_restart_card_and_no_modal() {
    let mut state = State::default();
    let config = Config::default();
    let at_start = crate::ui::restart::AT_START[0];
    let card = |state: &State| has(&list(state, &config, 0), &Press::RestartNow);
    assert!(matches!(
        state.press(&Press::Enable(at_start.into()), true),
        Some(Effect::Plugin(settings::Edit::Enable { on: true, .. }))
    ));
    assert!(!state.modal_open(), "nothing is popped in the user's face");
    let page = list(&state, &config, 0);
    assert!(words(&page).contains(&"phoenix-section-restart-required".to_string()));
    assert_unique(&page);
    // Other clicks and another page leave it.
    state.press(&Press::Filter(Filter::On), true);
    state.enter(SectionPage::Themes);
    state.enter(SectionPage::Plugins);
    assert!(card(&state));
    assert!(matches!(
        state.press(&Press::RestartNow, true),
        Some(Effect::Quick(QuickAction::RestartDiscord))
    ));
    // Switched back, nothing is waiting.
    state.press(&Press::Enable(at_start.into()), false);
    assert!(!card(&state));
    // A plugin switched live asks nothing.
    state.press(&Press::Enable("fake_deafen".into()), true);
    assert!(!card(&state));
}

#[test]
fn all_plugins_go_off_after_a_confirm_and_come_back_with_one_click() {
    let mut state = State::default();
    let mut config = Config::default();
    assert!(
        !has(&list(&state, &config, 2), &Press::AskAllOff),
        "none of these is on"
    );
    config.set_enabled("p00", true).unwrap();
    // The filter hides it; it goes off all the same.
    state.press(&Press::Filter(Filter::Off), true);
    let page = list(&state, &config, 2);
    assert!(has(&page, &Press::AskAllOff) && !has(&page, &Press::BackOn));
    assert!(!has(
        &with_source(&config, 2, |src| plugins(&state, src, false, &ui)),
        &Press::AskAllOff
    ));

    assert!(state.press(&Press::AskAllOff, true).is_none(), "asks first");
    let page = list(&state, &config, 2);
    assert_unique(&page);
    let modal = modal_of(&page).expect("confirm");
    assert_eq!(modal.title, "phoenix-plugins-all-off-title");
    let said = words(&modal.children);
    assert!(said.contains(&"phoenix-plugins-all-off-body[count=1]".to_string()));
    assert!(!said.iter().any(|w| w.contains("all-off-restart")));
    assert!(matches!(
        state.press(&Press::Yes, true),
        Some(Effect::Plugin(settings::Edit::AllOff))
    ));

    config.turn_all_off(["p00", "p01"]).unwrap();
    let page = list(&state, &config, 2);
    assert!(has(&page, &Press::BackOn) && !has(&page, &Press::AskAllOff));
    assert!(words(&page).contains(&"phoenix-plugins-back-on-about[count=1]".to_string()));
    // One turned on by hand meanwhile: both are there.
    config.set_enabled("p01", true).unwrap();
    let page = list(&state, &config, 2);
    assert!(has(&page, &Press::BackOn) && has(&page, &Press::AskAllOff));
    assert_unique(&page);
    assert!(matches!(
        state.press(&Press::BackOn, true),
        Some(Effect::Plugin(settings::Edit::BackOn))
    ));
}

#[test]
fn turning_all_off_says_how_many_wait_for_a_restart() {
    let mut state = State::default();
    let at_start = crate::ui::restart::AT_START[0];
    let mut config = Config::default();
    config.set_enabled(at_start, true).unwrap();
    config.set_enabled("fake_deafen", true).unwrap();
    state.press(&Press::AskAllOff, true);
    let manifests = [at_start, "fake_deafen"].map(|id| Manifest::new(id, id, "1.0.0", "x"));
    let src = Source {
        manifests: &manifests,
        packages: &[],
        crashed: &Default::default(),
        config: &config,
        rights: &|_| vec![],
        ui: &plain,
        plugin_t: &|_, key| key.to_string(),
    };
    let said = words(&plugins(&state, &src, true, &ui));
    assert!(said.contains(&"phoenix-plugins-all-off-body[count=2]".to_string()));
    assert!(said.contains(&"phoenix-plugins-all-off-restart[count=1]".to_string()));
    // Off asks for a restart, back on without one asks no more.
    state.switched(at_start);
    state.switched("fake_deafen");
    assert_eq!(state.restart.len(), 1);
    state.switched(at_start);
    assert!(state.restart.is_empty());
}

#[test]
fn the_tags_filter_picks_several_and_stays_open_while_picking() {
    use phoecord_core::Layer;
    let mut state = State::default();
    let config = Config::default();
    let names = |state: &State| {
        let page = list(state, &config, 1);
        words(&page).contains(&"Plugin 00".to_string())
    };
    assert!(names(&state));
    state.press(&Press::TagMenu, true);
    state.press(&Press::Tag(Layer::Network), true);
    assert!(
        state.tags_open && names(&state),
        "every test plugin is a network one"
    );
    state.press(&Press::Tag(Layer::Theme), true);
    assert!(!names(&state), "it has to have every picked tag");
    state.press(&Press::Tag(Layer::Theme), true);
    assert!(names(&state));
    let open = |state: &State| {
        list(state, &config, 1)
            .iter()
            .any(|n| has_dropdown(n, true))
    };
    // The dropdowns share a row: an open one is still found, so its list is faded in.
    assert!(open(&state), "tags");
    state.press(&Press::FilterMenu, true);
    assert!(!state.tags_open && state.filter_open);
    assert!(open(&state), "filter");
    state.press(&Press::FilterMenu, true);
    assert!(!open(&state));
}

#[test]
fn a_picked_option_and_typed_text_become_checked_edits() {
    let config = Config::default();
    with_source(&config, 0, |src| {
        let set = |key: &str, value: Val| {
            Ok(Some(settings::Edit::Set {
                plugin: "every_kind".into(),
                key: key.into(),
                value,
            }))
        };
        assert_eq!(choose(src, "every_kind", "mode", 1), set("mode", text("y")));
        assert_eq!(choose(src, "every_kind", "mode", 0), Ok(None), "unchanged");
        assert_eq!(
            choose(src, "every_kind", "mode", 9),
            Err(settings::EditError::NotAnOption)
        );
        assert_eq!(
            choose(src, "every_kind", "flag", 0),
            Err(settings::EditError::WrongKind)
        );
        assert_eq!(
            typed_setting(src, "every_kind", "count", "7"),
            set("count", Val::Int(7))
        );
        assert_eq!(
            typed_setting(src, "every_kind", "count", "x"),
            Err(settings::EditError::NotANumber)
        );
        assert_eq!(
            typed_setting(src, "every_kind", "items", "a\n\nb"),
            set("items", Val::List(vec![text("a"), text("b")]))
        );
        assert_eq!(
            typed_setting(src, "ghost", "x", ""),
            Err(settings::EditError::Unknown)
        );
    });
    let mut state = State::default();
    let id = FieldId::Setting {
        plugin: "every_kind".into(),
        key: "name".into(),
    };
    assert!(matches!(state.typed(&id, "b"), Some(Effect::Typed { .. })));
    assert!(matches!(
        state.typed(&FieldId::Upstream, "x"),
        Some(Effect::Own(phoecord_page::Edit::Upstream(_)))
    ));
}

#[test]
fn removing_a_package_asks_from_its_modal_and_no_goes_back_to_it() {
    let mut state = State::default();
    let ask = Press::AskRemove {
        id: "hello_wasm".into(),
        name: "Hello".into(),
    };
    assert!(
        !has(&list(&state, &Config::default(), 0), &ask),
        "only in the modal"
    );
    state.press(&Press::Cog("every_kind".into()), true);
    let builtin = list(&state, &Config::default(), 0);
    assert!(
        !builtin
            .iter()
            .any(|n| format!("{n:?}").contains("AskRemove")),
        "built-in"
    );
    state.press(&Press::Cog("hello_wasm".into()), true);
    let page = list(&state, &Config::default(), 0);
    assert!(has(&modal_of(&page).unwrap().children, &ask));
    assert!(state.press(&ask, true).is_none());
    let asked = list(&state, &Config::default(), 0);
    assert_unique(&asked);
    let modal = modal_of(&asked).unwrap();
    assert!(has(&modal.children, &Press::Yes));
    assert_eq!(modal.title, "gui-remove-title[name=Hello]");
    // No: back to the plugin's modal.
    state.press(&Press::No, true);
    assert_eq!(state.open.as_deref(), Some("hello_wasm"));
    state.press(&ask, true);
    assert!(matches!(
        state.press(&Press::Yes, true),
        Some(Effect::Remove { id, .. }) if id == "hello_wasm"
    ));
    assert!(!state.modal_open(), "the removed package's modal is gone");
}

#[test]
fn leaving_a_page_drops_what_waited_there() {
    let mut state = State::default();
    state.enter(SectionPage::PhoeCord);
    state.press(&Press::AskRestart, true);
    state.tell(true, vec!["x".into()]);
    state.enter(SectionPage::PhoeCord);
    assert!(state.pending.is_some() && state.notice.is_some());
    state.enter(SectionPage::Themes);
    assert!(state.pending.is_none() && state.notice.is_none());
}

#[test]
fn a_notice_is_on_top_until_dismissed() {
    let mut state = State::default();
    state.tell(true, vec!["it broke".into()]);
    let page = backup(&state, &ui);
    assert!(matches!(
        &page[2],
        Node::Card {
            tone: CardTone::Warning,
            ..
        }
    ));
    assert!(words(&page).contains(&"it broke".to_string()));
    state.press(&Press::Dismiss, true);
    assert!(state.notice.is_none());
}

#[test]
fn the_themes_page_marks_the_active_one_and_a_card_applies_another() {
    let entry = |id: &str, active: bool| crate::ui::themes::Entry {
        id: id.into(),
        name: id.to_uppercase(),
        preview: vec![(
            "background".into(),
            Hsla {
                h: 0.0,
                s: 0.0,
                l: 0.5,
                a: 1.0,
            },
        )],
        active,
    };
    let model = themes_page::Page {
        title: "t".into(),
        subtitle: "s".into(),
        actions: themes_page::Action::ALL
            .map(|a| (a, format!("{a:?}")))
            .to_vec(),
        active_label: "Active".into(),
        entries: vec![entry("dark", true), entry("light", false)],
        empty: None,
        note: "Needs Dark or Light".into(),
        conflict: Some("Colour theme on".into()),
        schedule: crate::ui::theme_schedule::View {
            schedule: Default::default(),
            now: None,
        },
    };
    let mut state = State::default();
    let page = themes(&state, model, &ui);
    assert_unique(&page);
    assert!(matches!(page.last(), Some(Node::Muted(t)) if t == "Needs Dark or Light"));
    assert!(
        page.iter()
            .any(|n| matches!(n, Node::Alert(t) if t == "Colour theme on"))
    );
    for action in themes_page::Action::ALL {
        assert!(has(&page, &Press::ThemeAction(action)));
    }
    assert!(has(&page, &Press::Theme("light".into())));
    assert!(!has(&page, &Press::Theme("dark".into())), "already applied");
    let cards: Vec<&Node> = page
        .iter()
        .filter_map(|n| match n {
            Node::Columns(c) => Some(c),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(cards.len(), 2, "two to a row");
    assert!(cards.iter().any(|n| matches!(
        n,
        Node::Card {
            tone: CardTone::Active,
            children,
            ..
        } if words(children).contains(&"Active".to_string())
            && children.iter().any(|c| matches!(c, Node::Swatches(s) if s.len() == 1))
    )));
    assert!(matches!(
        state.press(&Press::Theme("light".into()), true),
        Some(Effect::SelectTheme(id)) if id == "light"
    ));
}

#[test]
fn the_theme_schedule_shows_its_halves_only_while_it_is_on() {
    use crate::ui::theme_schedule::{Edit, Mode, Schedule, Slot, View};
    let entry = |id: &str| crate::ui::themes::Entry {
        id: id.into(),
        name: id.to_uppercase(),
        preview: Vec::new(),
        active: false,
    };
    let model = |mode| themes_page::Page {
        title: "t".into(),
        subtitle: "s".into(),
        actions: Vec::new(),
        active_label: "Active".into(),
        entries: vec![entry("light"), entry("midnight")],
        empty: None,
        note: "note".into(),
        conflict: None,
        schedule: View {
            schedule: Schedule {
                mode,
                night: "gone".into(),
                ..Schedule::default()
            },
            now: Some(Slot::Day),
        },
    };
    let mut state = State::default();
    state.enter(SectionPage::Themes);
    let off = themes(&state, model(Mode::Off), &ui);
    assert!(has(&off, &Press::Schedule(Edit::Mode(Mode::Time))));
    assert!(!has(&off, &Press::ScheduleMenu(Slot::Day)));

    let on = themes(&state, model(Mode::Time), &ui);
    assert_unique(&on);
    // The theme's name, or its id when its file is gone.
    let said = words(&on);
    assert!(said.contains(&"LIGHT".to_string()) && said.contains(&"gone".to_string()));
    assert!(has(&on, &Press::Schedule(Edit::Move(Slot::Night, 30))));
    let system = themes(&state, model(Mode::System), &ui);
    assert!(!has(&system, &Press::Schedule(Edit::Move(Slot::Night, 30))));

    // A half's list opens, a second click closes it, and a pick closes it and is written.
    let pick = Press::Schedule(Edit::Theme(Slot::Night, "midnight".into()));
    let opened = |state: &State| has(&themes(state, model(Mode::Time), &ui), &pick);
    let menu = Press::ScheduleMenu(Slot::Night);
    assert!(state.press(&menu, true).is_none());
    assert!(opened(&state));
    assert_unique(&themes(&state, model(Mode::Time), &ui));
    assert!(state.press(&menu, true).is_none());
    assert!(!opened(&state));
    state.press(&menu, true);
    assert!(matches!(
        state.press(&pick, true),
        Some(Effect::Own(crate::ui::phoecord_page::Edit::ThemeSchedule(Edit::Theme(Slot::Night, id))))
            if id == "midnight"
    ));
    assert!(!opened(&state));
}

#[test]
fn a_restore_shows_its_report_and_writes_only_after_yes() {
    let manifests = manifests(40);
    let mut backup_text = String::from("format = \"phoecord-backup\"\nversion = 1\n");
    for m in &manifests {
        backup_text.push_str(&format!("[plugins.{}]\nenabled = true\n", m.id));
    }
    let plan = crate::ui::backup::plan(
        &backup_text,
        &Config::default(),
        &manifests,
        std::path::Path::new("no-such-theme.toml"),
    )
    .unwrap();
    let mut state = State::default();
    let before = backup(&state, &ui);
    assert!(has(&before, &Press::Export) && has(&before, &Press::Import));
    assert!(words(&before).contains(&"phoenix-backup-warning".to_string()));
    assert!(!has(&before, &Press::Yes));

    state.pending = Some(Pending::Restore(Box::new(plan)));
    let asked = backup(&state, &ui);
    assert_unique(&asked);
    assert!(has(
        &modal_of(&asked).expect("in a modal").children,
        &Press::Yes
    ));
    let all = words(&asked);
    assert!(
        all.contains(&"phoenix-section-more[count=12]".to_string()),
        "{all:?}"
    );
    assert!(matches!(
        state.press(&Press::Yes, true),
        Some(Effect::Restore(_))
    ));
}

#[test]
fn every_string_of_the_drawing_is_in_english_and_russian() {
    for lang in ["en", "ru"] {
        let tr = phoecord_i18n::Localizer::new(lang);
        for key in KEYS {
            assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
        }
    }
}

#[test]
fn a_plugins_site_page_is_named_as_the_site_names_it() {
    assert_eq!(site_slug("ClearURLs"), "ClearURLs");
    assert_eq!(
        site_slug("WebRichPresence (arRPC)"),
        "WebRichPresence-arRPC"
    );
    assert_eq!(site_slug("  a -- b  "), "a-b");
}

#[test]
fn manage_ui_elements_opens_a_switch_for_each_button() {
    let config = Config::default();
    let mut state = State {
        buttons: vec![(
            ChatButton {
                id: "silent/toggle".into(),
                label: "Silent".into(),
            },
            false,
        )],
        ..State::default()
    };
    assert!(state.press(&Press::ManageButtons, true).is_none());
    assert!(state.modal_open());
    let page = list(&state, &config, 1);
    let modal = modal_of(&page).expect("a modal");
    assert!(modal.children.contains(&Node::Switch {
        label: "Silent".into(),
        on: false,
        press: Press::ShowButton("silent/toggle".into()),
    }));
    let effect = state.press(&Press::ShowButton("silent/toggle".into()), true);
    assert!(matches!(
        effect,
        Some(Effect::ShowButton { shown: true, .. })
    ));
    assert!(state.modal_open(), "a switch leaves the modal open");
    assert!(state.press(&Press::Close, true).is_none());
    assert!(!state.modal_open());
}

#[test]
fn a_windows_rows_and_dropdown_press_their_actions() {
    let window = phoecord_core::Modal::new("experiments", "Experiments")
        .with(ModalItem::Row {
            action: "row:1".into(),
            title: "name".into(),
            detail: "1".into(),
            tag: "User".into(),
        })
        .with(ModalItem::Choice {
            action: "var:1".into(),
            label: "Control".into(),
            open: true,
            options: vec!["Not Eligible".into(), "Control".into()],
            picked: Some(1),
        });
    let ui = |key: &str, _: &[(&str, &str)]| key.to_string();
    let nodes = plugin_window(
        &State::default(),
        "experiments",
        "n",
        Some(&window),
        false,
        &ui,
    );
    let pressed = |action: &str| Press::Window {
        plugin: "experiments".into(),
        action: action.into(),
    };
    assert!(matches!(&nodes[1], Node::Card { press: Some(p), .. } if *p == pressed("row:1")));
    let Node::Dropdown {
        open,
        toggle,
        options,
        ..
    } = &nodes[2]
    else {
        panic!("{nodes:?}");
    };
    assert!(*open && *toggle == pressed("var:1"));
    assert_eq!(options[1].press, pressed("var:1:1"));
    assert_eq!(options[1].tone, ButtonTone::Selected);
    assert_eq!(options[0].tone, ButtonTone::Plain);
}

#[test]
fn a_modal_opened_and_a_setting_reset_are_a_new_opening() {
    let mut state = State::default();
    let cog = Press::Cog("translate".into());
    state.press(&cog, false);
    let first = state.opening();
    state.press(&cog, false);
    assert_eq!(state.opening(), first, "a second click on the same icon");
    let reset = Press::Reset {
        plugin: "translate".into(),
        key: "apiKey".into(),
    };
    state.press(&reset, false);
    let reset = state.opening();
    assert_ne!(reset, first);
    state.press(&Press::Close, false);
    state.press(&cog, false);
    assert_ne!(state.opening(), reset);
}

/// The name typed for one session was saved to the next one too.
#[test]
fn what_is_typed_in_a_window_goes_with_one_press_only() {
    let mut state = State::default();
    let field = |plugin: &str| FieldId::Window {
        plugin: plugin.into(),
        field: "name".into(),
    };
    state.typed(&field("better_sessions"), "laptop");
    state.typed(&field("other"), "kept");
    let press = |plugin: &str| Press::Window {
        plugin: plugin.into(),
        action: "save".into(),
    };
    let mut sent = |plugin: &str| match state.press(&press(plugin), false) {
        Some(Effect::Window { fields, .. }) => fields.into_iter().map(|(_, v)| v).collect(),
        _ => vec!["no window effect".to_string()],
    };
    assert_eq!(sent("better_sessions"), ["laptop"]);
    assert!(sent("better_sessions").is_empty());
    assert_eq!(sent("other"), ["kept"]);
}

#[test]
fn a_windows_list_lines_and_side_pane_are_on_its_page() {
    let window = phoecord_core::Modal::new("quest_master", "QuestMaster")
        .with(ModalItem::Muted("Pick quests to run".into()))
        .with(ModalItem::Entry {
            action: "pick:1".into(),
            label: "Quest 1".into(),
            color: Some(0x5865F2),
            icon: None,
            selected: true,
        })
        .with(ModalItem::Entry {
            action: "pick:2".into(),
            label: "Quest 2".into(),
            color: None,
            icon: None,
            selected: false,
        })
        .with_side(ModalItem::Muted("Options".into()))
        .button(phoecord_core::ModalButton::new("start", "START (1)"))
        .button(phoecord_core::ModalButton::new("close", "Close"));
    let ui = |key: &str, _: &[(&str, &str)]| key.to_string();
    let nodes = plugin_window(
        &State::default(),
        "quest_master",
        "n",
        Some(&window),
        false,
        &ui,
    );
    let pressed = |action: &str| Press::Window {
        plugin: "quest_master".into(),
        action: action.into(),
    };
    assert!(
        matches!(&nodes[2], Node::Card { tone: CardTone::Active, press: Some(p), children }
        if *p == pressed("pick:1") && children == &[Node::Text("Quest 1".into())])
    );
    assert!(
        matches!(&nodes[3], Node::Card { tone: CardTone::Plain, press: Some(p), .. }
        if *p == pressed("pick:2"))
    );
    let Node::Buttons(buttons) = &nodes[4] else {
        panic!("{nodes:?}");
    };
    assert_eq!(buttons.len(), 1, "no Close on a page");
    assert_eq!(
        nodes[5],
        Node::Muted("Options".into()),
        "the side pane after the buttons"
    );
    assert_eq!(nodes.len(), 6);
}

/// The plugins with a card and their rows of `docs/PLUGINS.md`, which the site's pages are made
/// from (`site/src/lib/plugins.ts`): slug to the Layer cell.
fn site_pages() -> std::collections::HashMap<String, String> {
    const TABLES: [&str; 3] = [
        "Vencord plugins",
        "Owner's userplugins",
        "Other desktop plugins",
    ];
    let md = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/PLUGINS.md");
    let md = std::fs::read_to_string(md).unwrap();
    let mut read = false;
    let mut pages = std::collections::HashMap::new();
    for line in md.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            read = TABLES.iter().any(|t| heading.starts_with(t));
        } else if read && line.starts_with('|') {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            // No description holds a `|` before the Layer cell but an escaped one.
            let layer = cells.iter().skip(3).find(|c| {
                ["🌐", "🎨", "🖌", "⛔", "♻"]
                    .iter()
                    .any(|mark| c.starts_with(mark))
            });
            if let Some(layer) = layer {
                pages.insert(site_slug(cells[1]), layer.to_string());
            }
        }
    }
    assert!(pages.len() > 150, "docs/PLUGINS.md was not read");
    pages
}

#[test]
fn every_plugins_links_open_a_page_and_a_file_that_exist() {
    let pages = site_pages();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../phoecord-plugins/src");
    for plugin in phoecord_plugins::builtin() {
        let m = plugin.manifest();
        let file = source_file(&m.id);
        assert!(src.join(&file).is_file(), "{}: no {file}", m.id);
        // PhoeCord's own commands are no plugin of the site: their card has no page link.
        if m.id != "commands" {
            let slug = site_slug(m.vencord.as_deref().unwrap_or(&m.name));
            assert!(pages.contains_key(&slug), "{}: no page {slug}", m.id);
        }
    }
}

/// The page's tags say what the site says, and what the plugin is seen to do: every plugin but two
/// was "Network" alone, so "On screen" and "Theme" found nothing.
#[test]
fn every_plugins_layers_are_those_of_the_docs() {
    use phoecord_core::Layer;
    let pages = site_pages();
    for plugin in phoecord_plugins::builtin() {
        let m = plugin.manifest();
        let Some(cell) = pages.get(&site_slug(m.vencord.as_deref().unwrap_or(&m.name))) else {
            continue;
        };
        for (layer, mark) in [
            (Layer::Network, "🌐"),
            (Layer::Ui, "🎨"),
            (Layer::Theme, "🖌"),
        ] {
            assert_eq!(
                m.layers.contains(&layer),
                cell.contains(mark),
                "{}: {layer:?}, docs/PLUGINS.md says {cell}",
                m.id
            );
        }
        if !m.menu.is_empty() || !m.frames.is_empty() {
            assert!(m.layers.contains(&Layer::Ui), "{}: has buttons", m.id);
        }
    }
}

#[test]
fn an_accounts_switch_changes_only_its_own_id_in_the_list() {
    let accounts = [(1, "main".to_string()), (2, "alt".to_string())];
    let rows = |text: &str| {
        let mut out = Vec::new();
        account_switches(&mut out, ("p", "k"), text, &accounts, &ui);
        out.into_iter()
            .map(|node| match node {
                Node::Switch {
                    label,
                    on,
                    press: Press::Put { text, .. },
                } => (label, on, text),
                other => panic!("{other:?}"),
            })
            .collect::<Vec<_>>()
    };
    // 77 is an account that is not signed in now.
    assert_eq!(
        rows("77\n2"),
        [
            ("main".to_string(), false, "77\n2\n1".to_string()),
            ("alt".to_string(), true, "77".to_string()),
        ]
    );
    let mut none = Vec::new();
    account_switches(&mut none, ("p", "k"), "", &[], &ui);
    assert!(matches!(none[..], [Node::Muted(_)]));
}

#[test]
fn a_sounds_row_names_its_file_and_plays_only_one_that_is_set() {
    let row = |path: &str| {
        let control = settings::Control {
            key: "message".into(),
            label: "New message".into(),
            kind: SettingKind::Text,
            value: Val::Str(path.into()),
            default: Val::Str(String::new()),
            options: Vec::new(),
            stored: Stored::Set,
            text: path.into(),
            min: None,
            max: None,
        };
        let mut out = Vec::new();
        sound_row(&mut out, control, None, &ui);
        out
    };
    let named = |nodes: &[Node], text: &str| words(nodes)[0] == format!("New message: {text}");
    let presses = |nodes: &[Node]| match nodes.last() {
        Some(Node::Buttons(b)) => b.iter().map(|b| b.press.clone()).collect(),
        _ => Vec::new(),
    };
    let own = row("");
    assert!(named(&own, "phoenix-sound-own"));
    let set = row(r"C:\sounds\ping.mp3");
    assert!(named(&set, "ping.mp3"));
    if crate::hooks::sounds::PLAYS_FILES {
        let pick = Press::SoundPick("message".into());
        assert_eq!(presses(&own), std::slice::from_ref(&pick));
        let play = Press::SoundPlay {
            key: "message".into(),
            path: r"C:\sounds\ping.mp3".into(),
        };
        assert_eq!(presses(&set), [pick, play]);
    }
}
