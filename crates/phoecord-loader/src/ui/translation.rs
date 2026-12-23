//! What a message row shows under a translated message (task 2.4.9): the part that does not
//! depend on GPUI. Pure data in, lines of text out; the hook is `hooks::message_row`. What is
//! known about a message comes from the `translate` plugin's `Translations`. What it shows
//! follows Vencord's Translate accessory (GPL-3.0-or-later, by Vendicated and contributors),
//! without its "Dismiss" button: nothing can be clicked yet.

use phoecord_i18n::{Args, Localizer};
use phoecord_plugins::translate::MessageTranslation;

/// The keys of the accessory's strings, so a test can check both languages have them.
pub const KEYS: &[&str] = &[
    "phoenix-translate-translating",
    "phoenix-translate-from",
    "phoenix-translate-failed",
];

/// The most bytes of one line: the client's text element store cuts a longer string.
const LINE_BYTES: usize = 1000;
/// The most lines of a translated text; more than a long message needs.
const TEXT_LINES: usize = 40;

/// `text` as lines no longer than [`LINE_BYTES`], broken at its own line ends, else at spaces,
/// else between characters. Empty lines are left out, and past [`TEXT_LINES`] the rest is `…`.
pub(crate) fn wrapped(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim_end();
        while !rest.is_empty() {
            if out.len() == TEXT_LINES {
                out.push("…".to_string());
                return out;
            }
            let mut end = rest.len().min(LINE_BYTES);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            if end < rest.len()
                && let Some(space) = rest[..end].rfind(' ').filter(|&at| at > 0)
            {
                end = space;
            }
            out.push(rest[..end].to_string());
            rest = rest[end..].trim_start();
        }
    }
    out
}

/// The lines under the message, in the user's language: the translation and where it was
/// translated from; for your own auto-translated message only the latter, its text being the
/// translation.
pub fn lines(shown: &MessageTranslation, tr: &Localizer) -> Vec<String> {
    let with = |key: &str, name: &str, value: &str| {
        let mut args = Args::new();
        args.set(name.to_string(), value.to_string());
        tr.t_args(key, &args)
    };
    match shown {
        MessageTranslation::Translating => vec![tr.t("phoenix-translate-translating")],
        MessageTranslation::Translated { native: true, .. } => vec![tr.t("phoenix-translate-mark")],
        MessageTranslation::Translated {
            text,
            source_language,
            ..
        } => {
            let mut out = wrapped(&phoecord_plugins::translate::row_text(text));
            out.push(with("phoenix-translate-from", "language", source_language));
            out
        }
        MessageTranslation::Sent {
            source_language, ..
        } => vec![with("phoenix-translate-from", "language", source_language)],
        MessageTranslation::Failed { error } => {
            wrapped(&with("phoenix-translate-failed", "error", error))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translated(text: &str) -> MessageTranslation {
        MessageTranslation::Translated {
            native: false,
            text: text.into(),
            source_language: "German".into(),
        }
    }

    #[test]
    fn a_translation_is_its_lines_and_where_it_came_from() {
        let en = Localizer::new("en");
        assert_eq!(
            lines(&translated("Hello\n\nworld"), &en),
            ["Hello", "world", "Translated from German"]
        );
    }

    #[test]
    fn your_own_auto_translated_message_only_says_where_it_came_from() {
        let sent = MessageTranslation::Sent {
            original: "Hallo".into(),
            source_language: "German".into(),
        };
        assert_eq!(
            lines(&sent, &Localizer::new("en")),
            ["Translated from German"]
        );
    }

    #[test]
    fn a_long_line_is_broken_and_an_endless_text_is_cut() {
        let long = "слово ".repeat(400);
        let out = wrapped(&long);
        assert!(out.len() > 1);
        assert!(out.iter().all(|l| l.len() <= LINE_BYTES));
        assert_eq!(out.join(" "), long.trim_end());
        let unbroken = "я".repeat(LINE_BYTES);
        assert_eq!(wrapped(&unbroken).concat(), unbroken);
        let endless = "a\n".repeat(TEXT_LINES * 2);
        let out = wrapped(&endless);
        assert_eq!(out.len(), TEXT_LINES + 1);
        assert_eq!(out.last().unwrap(), "…");
    }

    #[test]
    fn every_string_exists_in_both_languages_and_takes_its_value() {
        for lang in ["en", "ru"] {
            let tr = Localizer::new(lang);
            for key in KEYS {
                assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
            }
            let failed = MessageTranslation::Failed {
                error: "HTTP 429".into(),
            };
            let all = [
                lines(&MessageTranslation::Translating, &tr),
                lines(&translated("x"), &tr),
                lines(&failed, &tr),
            ]
            .concat()
            .join("\n");
            assert!(
                all.contains("German") && all.contains("HTTP 429"),
                "{lang}: {all}"
            );
            assert!(!all.contains("phoenix-translate-"), "{lang}: {all}");
        }
    }
}
