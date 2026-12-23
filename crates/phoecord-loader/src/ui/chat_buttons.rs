//! The buttons plugins put over the chat input, as "Manage plugin UI elements" lists them and
//! hides them: the chat bar says which there are (`hooks::chat_bar`), the Plugins page which
//! stay out of sight (kept in [`super::plugin_marks`]).

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError, RwLock};

/// One button the chat bar can show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatButton {
    /// [`id`] of its plugin and entry.
    pub id: String,
    pub label: String,
}

static OFFERED: Mutex<Vec<ChatButton>> = Mutex::new(Vec::new());
static HIDDEN: RwLock<BTreeSet<String>> = RwLock::new(BTreeSet::new());

pub fn id(plugin: &str, entry: &str) -> String {
    format!("{plugin}/{entry}")
}

/// The buttons the running plugins have now.
pub fn offer(buttons: Vec<ChatButton>) {
    *OFFERED.lock().unwrap_or_else(PoisonError::into_inner) = buttons;
}

pub fn offered() -> Vec<ChatButton> {
    OFFERED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The ids the user switched off.
pub fn hide(ids: BTreeSet<String>) {
    *HIDDEN.write().unwrap_or_else(PoisonError::into_inner) = ids;
}

/// Whether the button `id` is switched off. Called for every draw: it never waits.
pub fn hidden(id: &str) -> bool {
    HIDDEN.try_read().is_ok_and(|ids| ids.contains(id))
}
