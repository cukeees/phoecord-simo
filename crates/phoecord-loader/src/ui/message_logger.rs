//! What a message row shows for a logged message (task 2.3.4).
//!
//! Pure data in, accessory out. The row is `chat::row_view::RowView`; its render function is
//! located by [`crate::found::View::MessageRow`]. The hook on it is `hooks::message_row`, on the
//! view-render wrap of task 2.3.10; it wraps the element the client drew and does not rewrite the
//! message's content. What is logged about a message comes from the `message_logger` plugin's
//! `Marks`.

#[cfg(feature = "dll")]
use phoecord_i18n::{Args, Localizer};

/// The keys of the row's strings, so a test can check both languages have them.
#[cfg(feature = "dll")]
pub const KEYS: &[&str] = &[
    "phoenix-message-deleted",
    "phoenix-message-edited",
    "phoenix-message-was",
];

/// The most characters of an earlier version a row shows, as many as the plugin's text marks do.
#[cfg(feature = "dll")]
const HISTORY_CHARS: usize = 300;

/// What accessory, if any, a message row should show. `history` is what the message said
/// before, oldest first, shown while the pointer is over the row; the current content is not
/// part of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accessory {
    /// The message struck through, and a "deleted" indicator.
    Deleted { history: Vec<String> },
    /// An "edited" indicator.
    Edited { history: Vec<String> },
}

/// A message's logged state (a `Mark` of the `message_logger` plugin).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageState {
    pub deleted: bool,
    /// Earlier versions, oldest first; empty if the message was never edited.
    pub history: Vec<String>,
}

impl Accessory {
    /// The line the row always shows.
    #[cfg(feature = "dll")]
    pub fn label(&self, tr: &Localizer) -> String {
        tr.t(match self {
            Accessory::Deleted { .. } => "phoenix-message-deleted",
            Accessory::Edited { .. } => "phoenix-message-edited",
        })
    }

    /// The lines shown on hover: what the message said before, oldest first, each on one line.
    /// A version without text is left out.
    #[cfg(feature = "dll")]
    pub fn earlier(&self, tr: &Localizer) -> Vec<String> {
        let (Accessory::Deleted { history } | Accessory::Edited { history }) = self;
        history
            .iter()
            .filter_map(|old| {
                let mut flat = old.split_whitespace().collect::<Vec<_>>().join(" ");
                if let Some((end, _)) = flat.char_indices().nth(HISTORY_CHARS) {
                    flat.truncate(end);
                    flat.push('…');
                }
                (!flat.is_empty()).then(|| {
                    let mut args = Args::new();
                    args.set("text", flat);
                    tr.t_args("phoenix-message-was", &args)
                })
            })
            .collect()
    }

    /// `None` for an untouched message. A deleted message stays deleted whatever was edited
    /// before; its earlier versions come with it.
    pub fn for_message(state: &MessageState) -> Option<Accessory> {
        let history = state.history.clone();
        if state.deleted {
            return Some(Accessory::Deleted { history });
        }
        (!history.is_empty()).then_some(Accessory::Edited { history })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_message_has_no_accessory() {
        assert_eq!(Accessory::for_message(&MessageState::default()), None);
    }

    #[test]
    fn edited_message_carries_its_history_oldest_first() {
        let state = MessageState {
            deleted: false,
            history: vec!["first".into(), "second".into()],
        };
        assert_eq!(
            Accessory::for_message(&state),
            Some(Accessory::Edited {
                history: vec!["first".into(), "second".into()]
            })
        );
    }

    #[test]
    fn a_deleted_message_is_deleted_and_keeps_its_edit_history() {
        let state = MessageState {
            deleted: true,
            history: vec!["edited once".into()],
        };
        assert_eq!(
            Accessory::for_message(&state),
            Some(Accessory::Deleted {
                history: vec!["edited once".into()]
            })
        );
    }

    #[cfg(feature = "dll")]
    mod lines {
        use super::*;
        use phoecord_i18n::Localizer;

        fn edited(history: &[&str]) -> Accessory {
            Accessory::Edited {
                history: history.iter().map(|s| s.to_string()).collect(),
            }
        }

        fn deleted(history: &[&str]) -> Accessory {
            Accessory::Deleted {
                history: history.iter().map(|s| s.to_string()).collect(),
            }
        }

        #[test]
        fn each_kind_has_its_own_label() {
            let en = Localizer::new("en");
            assert_eq!(deleted(&[]).label(&en), "Deleted");
            assert_eq!(edited(&["a"]).label(&en), "Edited");
        }

        #[test]
        fn the_earlier_versions_are_listed_oldest_first_one_line_each() {
            let en = Localizer::new("en");
            for accessory in [
                edited(&["first", "two\n  lines"]),
                deleted(&["first", "two\n  lines"]),
            ] {
                assert_eq!(accessory.earlier(&en), ["Was: first", "Was: two lines"]);
            }
        }

        #[test]
        fn an_empty_version_is_left_out_and_a_long_one_is_cut() {
            let long = "я".repeat(HISTORY_CHARS + 1);
            let lines = edited(&["", " \n ", &long]).earlier(&Localizer::new("en"));
            assert_eq!(lines, [format!("Was: {}…", "я".repeat(HISTORY_CHARS))]);
        }

        #[test]
        fn every_string_exists_in_both_languages_and_takes_its_value() {
            for lang in ["en", "ru"] {
                let tr = Localizer::new(lang);
                for key in KEYS {
                    assert!(tr.try_t(key).is_some(), "{lang}: {key} missing");
                }
                let mut lines = vec![deleted(&[]).label(&tr), edited(&[]).label(&tr)];
                lines.extend(edited(&["earlier"]).earlier(&tr));
                let all = lines.join("\n");
                assert!(all.contains("earlier"), "{lang}: {all}");
                assert!(!all.contains("phoenix-message-"), "{lang}: {all}");
            }
            assert_eq!(deleted(&[]).label(&Localizer::new("ru")), "Удалено");
        }
    }
}
