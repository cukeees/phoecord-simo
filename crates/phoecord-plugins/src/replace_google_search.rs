//! ReplaceGoogleSearch: search a message's text with other engines (Vencord: ReplaceGoogleSearch).
//!
//! Ported from Vencord `src/plugins/replaceGoogleSearch/index.tsx` (GPL-3.0-or-later, Copyright
//! (c) 2024 Vendicated and contributors; authors Moxxie, Ethan). Vencord replaces "Search with
//! Google" in the message menu, shown for a text selection, with "Search Text", a submenu of eleven
//! engines (and a custom one, `customEngineName` and `customEngineURL`), or, when
//! `replacementEngine` names one, with "Search with <engine>". The text is trimmed, encoded as
//! `encodeURIComponent` does and appended to the engine's link.
//!
//! Here (task P.55) Phoenix's message menu has no selection and no "Search with Google", so the
//! entry "Search Text" is added to it and searches the message's text, asked from Discord. Its
//! submenu is a window: the text, a field to search a part of it instead (it stands for the
//! selection), a button per engine and "Close". With a replacement engine set, the entry searches
//! with it at once, as Vencord's single entry does; its label stays "Search Text", because a menu
//! entry's label is fixed. Without a window the first engine (Google) is opened.

use crate::outside::{self, encode_uri_component};
use phoecord_core::plugin::HostResponse;
use phoecord_core::{
    CloseReason, Event, EventKind, Host, Manifest, MenuEntry, Modal, ModalButton, Plugin, UiEvent,
    Val, Verdict,
};
use std::sync::Mutex;

const PLUGIN_ID: &str = "replace_google_search";
/// The message menu entry (Vencord's `vc-search-text`).
const MENU_SEARCH: &str = "search_text";
/// The window standing for the submenu, its field and its close button.
const WINDOW: &str = "search_text";
const FIELD: &str = "part";
const BUTTON_CLOSE: &str = "close";
/// `replacementEngine`'s values that are not an engine.
pub const OFF: &str = "off";
pub const CUSTOM: &str = "custom";
/// The most characters of the message shown in the window.
const PREVIEW: usize = 300;

/// Vencord's engines, in its order.
pub const ENGINES: [(&str, &str); 11] = [
    ("Google", "https://www.google.com/search?q="),
    ("DuckDuckGo", "https://duckduckgo.com/?q="),
    ("Brave", "https://search.brave.com/search?q="),
    ("Bing", "https://www.bing.com/search?q="),
    ("Yahoo", "https://search.yahoo.com/search?p="),
    ("Yandex", "https://yandex.com/search/?text="),
    ("GitHub", "https://github.com/search?q="),
    ("Reddit", "https://www.reddit.com/search?q="),
    ("Wikipedia", "https://wikipedia.org/w/index.php?search="),
    ("Startpage", "https://www.startpage.com/sp/search?query="),
    ("Kagi", "https://kagi.com/search?q="),
];

/// `replacementEngine`'s options: off, custom, then each engine (Vencord's order).
pub fn replacement_options() -> Vec<Val> {
    [OFF, CUSTOM]
        .into_iter()
        .chain(ENGINES.iter().map(|(n, _)| *n))
        .map(|v| Val::Str(v.into()))
        .collect()
}

/// The page `engine` opens for `text` (Vencord's `search`).
pub fn search_url(engine: &str, text: &str) -> String {
    format!("{engine}{}", encode_uri_component(text.trim()))
}

fn text_setting(host: &dyn Host, key: &str) -> Option<String> {
    host.setting(key)
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|s| !s.trim().is_empty())
}

/// The engines on offer: Vencord's, then the custom one when it has a name and a link.
pub fn engines(host: &dyn Host) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = ENGINES
        .iter()
        .map(|(n, u)| (n.to_string(), u.to_string()))
        .collect();
    if let (Some(name), Some(url)) = (
        text_setting(host, "customEngineName"),
        text_setting(host, "customEngineURL"),
    ) {
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some(e) => e.1 = url,
            None => out.push((name, url)),
        }
    }
    out
}

/// The engine `replacementEngine` names, when it names a usable one (Vencord's
/// `hasValidReplacementEngine`).
pub fn replacement(host: &dyn Host) -> Option<(String, String)> {
    let chosen = text_setting(host, "replacementEngine")?;
    let all = engines(host);
    let name = match chosen.as_str() {
        OFF => return None,
        CUSTOM => text_setting(host, "customEngineName")?,
        other => other.to_string(),
    };
    if chosen == CUSTOM && text_setting(host, "customEngineURL").is_none() {
        return None;
    }
    all.into_iter().find(|(n, _)| *n == name)
}

fn button_id(name: &str) -> String {
    format!("search-content-{name}")
}

/// The message `id` in `channel`, from Discord.
fn fetch(host: &mut dyn Host, channel: u64, id: u64) -> Option<Val> {
    let route = format!("/channels/{channel}/messages?limit=1&around={id}");
    match host.rest("GET", &route, None).ok()? {
        HostResponse {
            status: 200..=299,
            body: Some(page),
            ..
        } => page
            .as_list()
            .iter()
            .find(|m| m.id_at(&["id"]) == Some(id))
            .cloned(),
        _ => None,
    }
}

#[derive(Default)]
struct Open {
    text: String,
    part: Option<String>,
}

pub struct ReplaceGoogleSearch {
    manifest: Manifest,
    /// The text of the open window, and the part typed in its field.
    window: Mutex<Option<Open>>,
}

impl ReplaceGoogleSearch {
    pub fn new() -> ReplaceGoogleSearch {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "ReplaceGoogleSearch",
            env!("CARGO_PKG_VERSION"),
            "Replaces the Google search with different Engine(s)",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Moxxie".into(), "Ethan".into()];
        m.vencord = Some("ReplaceGoogleSearch".into());
        m.menu = vec![MenuEntry::new(MENU_SEARCH, "menu-search-text").with_icon("MagnifyingGlass")];
        ReplaceGoogleSearch {
            manifest: m,
            window: Mutex::new(None),
        }
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Option<Open>> {
        self.window.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn click(&self, host: &mut dyn Host, channel: u64, id: u64) {
        let title = host.t("menu-search-text", &[]);
        let text = fetch(host, channel, id)
            .and_then(|m| m.str_at(&["content"]).map(str::to_string))
            .filter(|t| !t.trim().is_empty());
        let Some(text) = text else {
            let body = host.t("search-text-none", &[]);
            host.notify(&title, &body);
            return;
        };
        if let Some((_, url)) = replacement(host) {
            outside::open_or_tell(host, &title, &search_url(&url, &text));
            return;
        }
        let shown: String = text.chars().take(PREVIEW).collect();
        let mut modal = Modal::new(WINDOW, title.clone())
            .text(if shown.len() < text.len() {
                format!("{shown}…")
            } else {
                shown
            })
            .field(FIELD, host.t("search-text-part", &[]));
        for (name, _) in engines(host) {
            modal = modal.button(ModalButton::new(button_id(&name), name).keep_open());
        }
        modal = modal.button(ModalButton::new(
            BUTTON_CLOSE,
            host.t("search-text-close", &[]),
        ));
        if host.open_modal(modal).is_ok() {
            *self.kept() = Some(Open { text, part: None });
            return;
        }
        outside::open_or_tell(host, &title, &search_url(ENGINES[0].1, &text));
    }

    fn press(&self, host: &mut dyn Host, action: &str) {
        let query = {
            let mut kept = self.kept();
            let Some(open) = kept.as_mut() else { return };
            // A field's value comes before each press; none means it is empty now.
            open.part.take().unwrap_or_else(|| open.text.clone())
        };
        let title = host.t("menu-search-text", &[]);
        if let Some((_, url)) = engines(host)
            .into_iter()
            .find(|(n, _)| button_id(n) == action)
        {
            outside::open_or_tell(host, &title, &search_url(&url, &query));
        }
    }
}

impl Default for ReplaceGoogleSearch {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for ReplaceGoogleSearch {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(
            event,
            EventKind::Ui { name }
                if matches!(*name, "menu_action" | "modal_field" | "modal_action" | "modal_closed")
        )
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_SEARCH,
                channel_id,
                message_id,
            }) => self.click(host, channel_id, message_id),
            Event::Ui(UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD,
                value,
            }) => {
                if let Some(open) = self.kept().as_mut()
                    && !value.trim().is_empty()
                {
                    open.part = Some(value.to_string());
                }
            }
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.press(host, action),
            // Two clicks on the entry while Discord answers open it twice: the second replaces the
            // first, and stays open.
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason,
            }) if reason != CloseReason::Replaced => *self.kept() = None,
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const CHANNEL: u64 = 10;
    const ID: u64 = 20;

    fn host_with(content: &str, draws: bool) -> Rec {
        let mut host = Rec {
            draws_modals: draws,
            ..Rec::default()
        };
        let mut ok = HostResponse::new(200);
        ok.body = Some(j(&format!(r#"[{{"id":"{ID}","content":{content:?}}}]"#)));
        host.rest_answers.insert(
            format!("GET /channels/{CHANNEL}/messages?limit=1&around={ID}"),
            ok,
        );
        host
    }

    fn click(p: &ReplaceGoogleSearch, host: &mut Rec) {
        p.on_event(
            host,
            Event::Ui(UiEvent::MenuAction {
                entry: MENU_SEARCH,
                channel_id: CHANNEL,
                message_id: ID,
            }),
        );
    }

    fn press(p: &ReplaceGoogleSearch, host: &mut Rec, action: &str) {
        p.on_event(
            host,
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }),
        );
    }

    #[test]
    fn links_are_made_as_vencord_makes_them() {
        assert_eq!(
            search_url(ENGINES[1].1, "  rust & gpui "),
            "https://duckduckgo.com/?q=rust%20%26%20gpui"
        );
        let names: Vec<&str> = ENGINES.iter().map(|(n, _)| *n).collect();
        assert_eq!(names.len(), 11);
        assert_eq!(replacement_options().len(), 13);
        let mut host = Rec::default();
        assert_eq!(engines(&host).len(), 11);
        host.settings
            .insert("customEngineName".into(), Val::Str("Mojeek".into()));
        host.settings.insert(
            "customEngineURL".into(),
            Val::Str("https://www.mojeek.com/search?q=".into()),
        );
        assert_eq!(engines(&host).last().unwrap().0, "Mojeek");
        assert_eq!(replacement(&host), None);
        host.settings
            .insert("replacementEngine".into(), Val::Str(CUSTOM.into()));
        assert_eq!(replacement(&host).unwrap().0, "Mojeek");
        host.settings
            .insert("replacementEngine".into(), Val::Str("Kagi".into()));
        assert_eq!(replacement(&host).unwrap().1, "https://kagi.com/search?q=");
        host.settings.remove("customEngineURL");
        host.settings
            .insert("replacementEngine".into(), Val::Str(CUSTOM.into()));
        assert_eq!(replacement(&host), None);
    }

    #[test]
    fn every_engine_of_the_dropdown_has_a_name_in_both_languages() {
        for ftl in [
            include_str!("../i18n/en/replace_google_search.ftl"),
            include_str!("../i18n/ru/replace_google_search.ftl"),
        ] {
            for engine in [OFF, CUSTOM]
                .into_iter()
                .chain(ENGINES.iter().map(|(n, _)| *n))
            {
                let key = format!("setting-replacement-engine-option-{engine} = ");
                assert!(ftl.lines().any(|l| l.starts_with(&key)), "{key}");
            }
        }
    }

    #[test]
    fn the_window_searches_the_text_or_the_part_typed() {
        let p = ReplaceGoogleSearch::new();
        let mut host = host_with("hello world", true);
        click(&p, &mut host);
        let modal = &host.modals[0];
        assert_eq!(modal.check(), Ok(()));
        assert_eq!(modal.buttons.len(), 12);
        assert_eq!(modal.buttons[0].id, "search-content-Google");
        // No opener in tests: each page is shown instead.
        press(&p, &mut host, "search-content-Bing");
        assert_eq!(
            host.notes[0].1,
            "https://www.bing.com/search?q=hello%20world"
        );
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ModalField {
                modal: WINDOW,
                field: FIELD,
                value: "world",
            }),
        );
        press(&p, &mut host, "search-content-Wikipedia");
        assert_eq!(
            host.notes[1].1,
            "https://wikipedia.org/w/index.php?search=world"
        );
        // The field was emptied: the whole text again.
        press(&p, &mut host, "search-content-Google");
        assert_eq!(
            host.notes[2].1,
            "https://www.google.com/search?q=hello%20world"
        );
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason: phoecord_core::CloseReason::Escape,
            }),
        );
        press(&p, &mut host, "search-content-Google");
        assert_eq!(host.notes.len(), 3);
    }

    #[test]
    fn a_window_opened_twice_still_answers() {
        let p = ReplaceGoogleSearch::new();
        let mut host = host_with("rust", true);
        click(&p, &mut host);
        click(&p, &mut host);
        p.on_event(
            &mut host,
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Replaced,
            }),
        );
        press(&p, &mut host, "search-content-Bing");
        assert_eq!(host.notes.len(), 1);
    }

    #[test]
    fn a_replacement_engine_searches_at_once_and_an_empty_message_is_said() {
        let p = ReplaceGoogleSearch::new();
        let mut host = host_with("rust", true);
        host.settings
            .insert("replacementEngine".into(), Val::Str("DuckDuckGo".into()));
        click(&p, &mut host);
        assert!(host.modals.is_empty());
        assert_eq!(host.notes[0].1, "https://duckduckgo.com/?q=rust");

        let mut no_window = host_with("rust", false);
        click(&p, &mut no_window);
        assert_eq!(no_window.notes[0].1, "https://www.google.com/search?q=rust");

        let mut empty = host_with("   ", true);
        click(&p, &mut empty);
        assert_eq!(empty.notes[0].1, "This message has no text to search.");
    }
}
