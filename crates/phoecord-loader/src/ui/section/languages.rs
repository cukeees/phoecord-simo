//! A bounded list inside the existing settings modal. Search never commits
//! text to the config. Buttons carry actual codes, not filtered list indices.
use super::{ButtonTone, Effect, FieldId, Node, Press, Ui, button};
use phoecord_plugins::translate::GOOGLE_LANGUAGES;
const PAGE: usize = 5;

#[derive(Default)]
pub(super) struct Picker {
    open: String,
    query: String,
    page: usize,
}

pub(super) fn supported(key: &str) -> bool {
    matches!(
        key,
        "sentInput" | "receivedInput" | "sentOutput" | "receivedOutput"
    )
}

fn codes(key: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let output = key.ends_with("Output");
    std::iter::once(("interface", "Interface"))
        .filter(move |_| output)
        .chain(
            GOOGLE_LANGUAGES
                .iter()
                .copied()
                .filter(move |(code, _)| !output || *code != "auto"),
        )
}

fn label(code: &str, ui: Ui<'_>) -> String {
    let name = ui(
        &format!("phoenix-translate-lang-{}", code.to_ascii_lowercase()),
        &[],
    );
    if code == "interface" {
        name
    } else {
        format!("{name} · {code}")
    }
}

impl Picker {
    pub(super) fn press(&mut self, press: &Press) -> Option<Effect> {
        match press {
            Press::LanguageMenu(key) if supported(key) => {
                let expand = &self.open != key;
                *self = Self::default();
                if expand {
                    self.open = key.clone();
                }
            }
            Press::LanguagePage(key, page)
                if key == &self.open && *page <= GOOGLE_LANGUAGES.len() / PAGE =>
            {
                self.page = *page;
            }
            Press::LanguagePick(key, code)
                if key == &self.open && supported(key) && codes(key).any(|(c, _)| c == code) =>
            {
                *self = Self::default();
                return Some(Effect::Typed {
                    plugin: "translate".into(),
                    key: key.clone(),
                    text: code.clone(),
                });
            }
            _ => {}
        }
        None
    }

    pub(super) fn search(&mut self, key: &str, text: &str) {
        if key == self.open {
            self.query = text.to_owned();
            self.page = 0;
        }
    }

    pub(super) fn draw(&self, nodes: &mut Vec<Node>, key: &str, current: &str, ui: Ui<'_>) {
        let expanded = self.open == key;
        let shown = codes(key)
            .find(|(code, _)| code.eq_ignore_ascii_case(current))
            .map_or_else(|| current.to_owned(), |(code, _)| label(code, ui));
        let arrow = if expanded { "▴" } else { "▾" };
        nodes.push(Node::Buttons(vec![button(
            format!("{shown}  {arrow}"),
            ButtonTone::Plain,
            Press::LanguageMenu(key.into()),
        )]));
        if !expanded {
            return;
        }
        nodes.push(Node::Muted(ui("phoenix-translate-search", &[])));
        nodes.push(Node::Field {
            id: FieldId::LanguageSearch(key.into()),
            value: self.query.clone(),
            shown: self.query.clone(),
        });
        let query = phoecord_i18n::fold(self.query.trim());
        let mut matches: Vec<_> = codes(key)
            .filter_map(|(code, english)| {
                let text = label(code, ui);
                (phoecord_i18n::fold(&text).contains(&query)
                    || phoecord_i18n::fold(english).contains(&query)
                    || code.eq_ignore_ascii_case(&query))
                .then_some((code, text))
            })
            .collect();
        matches.sort_by_key(|(code, _)| !code.eq_ignore_ascii_case(&query));
        if matches.is_empty() {
            nodes.push(Node::Muted(ui("phoenix-translate-empty", &[])));
            return;
        }
        let pages = matches.len().div_ceil(PAGE);
        let page = self.page.min(pages - 1);
        for (code, text) in matches.into_iter().skip(page * PAGE).take(PAGE) {
            let tone = if code == current {
                ButtonTone::Selected
            } else {
                ButtonTone::Plain
            };
            nodes.push(Node::Buttons(vec![button(
                text,
                tone,
                Press::LanguagePick(key.into(), code.into()),
            )]));
        }
        if pages > 1 {
            let go = |text: &str, p| {
                button(
                    text.into(),
                    ButtonTone::Plain,
                    Press::LanguagePage(key.into(), p),
                )
            };
            nodes.push(Node::Buttons(vec![
                go("‹", (page + pages - 1) % pages),
                go(&format!("{} / {pages}", page + 1), page),
                go("›", (page + 1) % pages),
            ]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_never_saves_partial_codes_or_crosses_fields() {
        let mut picker = Picker::default();
        let key = "sentOutput".to_string();
        let ru = phoecord_i18n::Localizer::new("ru");
        assert!(picker.press(&Press::LanguageMenu(key.clone())).is_none());
        for query in ["русс", "Russian", "ru"] {
            picker.search(&key, query);
            let mut nodes = vec![];
            picker.draw(&mut nodes, &key, "interface", &|id, _| ru.t(id));
            assert!(nodes.iter().any(
                |node| matches!(node,Node::Buttons(b) if b.iter().any(|v|v.label=="Русский · ru"))
            ));
        }
        let pick = |key: &str, code: &str| Press::LanguagePick(key.into(), code.into());
        assert!(picker.press(&pick("sentInput", "ru")).is_none());
        assert!(picker.press(&pick(&key, "auto")).is_none());
        assert!(
            matches!(picker.press(&pick(&key,"ru")),Some(Effect::Typed{text,..}) if text=="ru")
        );
        assert!(picker.press(&pick(&key, "ru")).is_none());
    }
    #[test]
    fn search_finds_a_turkish_name_typed_in_lower_case() {
        let mut picker = Picker::default();
        let key = "sentOutput".to_string();
        let tr = phoecord_i18n::Localizer::new("tr");
        assert!(picker.press(&Press::LanguageMenu(key.clone())).is_none());
        for query in ["ingilizce", "İNGİLİZCE", "English"] {
            picker.search(&key, query);
            let mut nodes = vec![];
            picker.draw(&mut nodes, &key, "interface", &|id, _| tr.t(id));
            assert!(nodes.iter().any(
                |node| matches!(node,Node::Buttons(b) if b.iter().any(|v|v.label=="İngilizce · en"))
            ));
        }
    }
    #[test]
    fn languages_are_localized_and_target_never_offers_source_detection() {
        for lang in ["ru", "en", "pl", "es", "tr"] {
            let l = phoecord_i18n::Localizer::new(lang);
            for k in ["sentInput", "receivedOutput"] {
                for (code, _) in codes(k) {
                    assert!(
                        l.try_t(&format!(
                            "phoenix-translate-lang-{}",
                            code.to_ascii_lowercase()
                        ))
                        .is_some(),
                        "{lang} {code}"
                    );
                    assert_ne!(
                        code,
                        if k.ends_with("Input") {
                            "interface"
                        } else {
                            "auto"
                        }
                    );
                }
            }
        }
    }
}
