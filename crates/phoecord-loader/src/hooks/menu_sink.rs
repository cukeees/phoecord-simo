//! What the menu hooks show and where their clicks go: shared by the context menus (Windows x64
//! only), the chat bar's buttons and the chat's plugin keys (`hooks::chat_bar`,
//! `hooks::shortcut`), so it builds on every target.

use phoecord_transport::menu::MenuClick;

/// One plugin entry to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub plugin: String,
    pub entry: String,
    pub label: String,
    /// The menu it goes in (`message`, `user`, `channel`, `server`; `chat_bar` is the chat bar's,
    /// `hooks::chat_bar`).
    pub menu: String,
    /// The client icon a context menu shows beside it, by name (`Copy`); `None`: no icon.
    pub icon: Option<String>,
    /// The condition it is drawn under (`phoecord_core::MenuWhen::name`); `None`: always.
    pub when: Option<String>,
}

/// Where the hook gets its entries and sends its clicks: the engine of an in-process launch, or
/// the proxy over the loader IPC.
pub trait MenuSink: Send + Sync {
    /// The entries of the plugins that run now. May block (IPC); called on a background thread.
    fn items(&self) -> Vec<Item>;
    /// [`MenuSink::items`], `None` when they could not be asked for, so a surface can keep what
    /// it shows.
    fn try_items(&self) -> Option<Vec<Item>> {
        Some(self.items())
    }
    /// A click on `plugin`'s `entry`, with the ids of its menu. Called on a thread of its own.
    fn click(&self, plugin: &str, entry: &str, click: MenuClick);
}
