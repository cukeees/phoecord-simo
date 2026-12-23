//! UI hooks inside Phoenix (Phase 2, stage 2.3): the pure parts, tested on plain data.
//!
//! `account` (2.3.17) picks the plugin switches `hooks::account` puts on the account panel.
//! `context_menu` (2.3.5, 2.3.11) is wired into a live hook (`hooks::context_menu`).
//! `toolbox` (2.3.23) is what `hooks::toolbox` pins over the title bar.
//! `message_logger` (2.3.4) is what a message row shows for a logged message; its hook is
//! `hooks::message_row`.
//! `modal` (2.3.12) is the modals plugins open: the stack, clicks, Escape and what the plugin
//! hears; `hooks::modal` draws the top one over the layer stack.
//! `overlay` (2.3.21) is the content of PhoeCord's overlay over the whole client (toasts and
//! notices); its hook (`hooks::overlay`) writes the cards' text after the root view's element.
//! `settings` (2.3.3) is the PhoeCord settings tab as plain data: the page, its controls and the
//! edits written to `config.toml`. `settings_view` flattens it into the lines of text and the
//! switch rows that `hooks::settings_page` draws inside Phoenix (`hooks::switch`,
//! `hooks::settings_host`).
//! `packages` (2.3.3) installs and removes local WASM packages from that tab: the confirm and
//! remove dialogs as plain data, the store calls, and loading the result into the engine.
//! `profile` (2.3.14) is what plugins add to a profile, as data, with its view-render hook
//! (`hooks::profile` on Phoenix, which writes it as unstyled text).
//! `translation` (2.4.9) is the lines under a translated message, drawn by `hooks::message_row`.
//! `name` (2.3.13) is what the name plugins change about one name in one place (text, colour,
//! icons after it); the hooks on the renders that draw names ask it.
//! `lists` (2.3.19) is the order PinDMs and BetterFolders give the DM list and the rail, and a
//! pinned DM's mark; `hooks::lists` hands it to the client.
//! `labels` (2.4.9) names, in PhoeCord's strings, what the top plugins' models hand a UI.
//! `themes` (2.3.22) is the themes page in that same settings tab: list, preview, switch and
//! import, over `themes/*.toml` and `crate::theme`; needs no Phoenix function of its own.
//! `phoecord_page`, `plugins_page`, `themes_page` and `backup` (2.3.24) are the four pages of
//! PhoeCord's own settings section as plain data; `system` (open a folder or link, restart the
//! client) and `file_dialog` are what they ask of Windows. `section` lays the four pages out
//! and says what a click does; `hooks::section_draw` draws them.

#[cfg(feature = "dll")]
pub mod account;
#[cfg(feature = "dll")]
pub mod accounts;
pub mod actions;
#[cfg(feature = "dll")]
pub mod avatar_zoom;
#[cfg(feature = "dll")]
pub mod backup;
#[cfg(feature = "dll")]
pub mod call_timer;
/// The chat bar buttons plugins add, and which are switched off.
pub mod chat_buttons;
pub mod clipboard;
pub mod clock;
pub mod context_menu;
#[cfg(feature = "dll")]
pub mod contrast;
#[cfg(all(any(feature = "dll", feature = "player"), windows))]
pub mod file_dialog;
/// The settings section's dialogs on Linux (3.4.4): `zenity` or `kdialog`.
#[cfg(all(any(feature = "dll", feature = "player"), target_os = "linux"))]
#[path = "file_dialog_unix.rs"]
pub mod file_dialog;
/// The same on macOS (P.89): the system's own dialogs, through `osascript`.
#[cfg(all(any(feature = "dll", feature = "player"), target_os = "macos"))]
#[path = "file_dialog_mac.rs"]
pub mod file_dialog;
/// ImageZoom in the client's media viewer (task 2.3.18): the zoom and lens decisions.
#[cfg(feature = "dll")]
pub mod image_zoom;
pub mod kit;
#[cfg(feature = "dll")]
pub mod labels;
#[cfg(feature = "dll")]
pub mod lists;
pub mod message_logger;
#[cfg(feature = "dll")]
pub mod modal;
pub mod motion;
#[cfg(feature = "dll")]
pub mod name;
/// oneko's cat as plain data (P.79).
pub mod oneko;
#[cfg(feature = "dll")]
pub mod overlay;
#[cfg(feature = "dll")]
pub mod packages;
#[cfg(feature = "dll")]
pub mod phoecord_page;
#[cfg(feature = "dll")]
pub mod plugin_marks;
#[cfg(feature = "dll")]
pub mod plugin_pages;
#[cfg(feature = "dll")]
pub mod plugins_page;
#[cfg(feature = "dll")]
pub mod profile;
#[cfg(feature = "dll")]
pub mod profile_ui;
#[cfg(feature = "dll")]
pub mod restart;
#[cfg(feature = "dll")]
pub mod row_extras;
#[cfg(feature = "dll")]
pub mod row_ui;
#[cfg(feature = "dll")]
pub mod section;
#[cfg(feature = "dll")]
pub mod settings;
#[cfg(feature = "dll")]
pub mod settings_view;
/// The `showButton` switch of the plugins' own buttons.
#[cfg(feature = "dll")]
pub mod show_button;
#[cfg(feature = "dll")]
pub mod spotify_icons;
#[cfg(feature = "dll")]
pub mod spotify_player;
#[cfg(feature = "dll")]
pub mod system;
pub mod theme_hint;
#[cfg(feature = "dll")]
pub mod theme_schedule;
pub mod themes;
#[cfg(feature = "dll")]
pub mod themes_page;
#[cfg(feature = "dll")]
pub mod toolbox;
#[cfg(feature = "dll")]
pub mod transitions;
#[cfg(feature = "dll")]
pub mod translation;
/// PhoeCord's own updates as overlay toasts (2.4.5, 2026-12-11).
#[cfg(feature = "dll")]
pub mod update_notice;
#[cfg(feature = "dll")]
pub mod voice;
