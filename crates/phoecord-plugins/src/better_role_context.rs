//! BetterRoleContext: more entries in a role's right-click menu (Vencord: BetterRoleContext).
//!
//! Ported from Vencord `src/plugins/betterRoleContext/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2024 Vendicated and contributors; authors Ven, goodbee, nightmaresan). Around "Copy Role ID"
//! it puts "Edit Role" (for who may manage roles), "Copy Role Color" (for a role with a colour)
//! and "View Role Icon" (for a role with a picture, in the format of `roleIconFileFormat`).
//!
//! The entries are drawn and answered by the loader, in the client's own role menus
//! (`phoecord_loader::hooks::role_menu`, Windows with Discord 2.0.x). This plugin feeds the names
//! model they read ([`crate::names::Names::role`]) and opens a role's picture in the browser when
//! the picture's window asks for it.
//!
//! Not ported: "View Role Members" (its list needs a request of its own), and a menu on the member
//! list's role headers, where the client has none.

use crate::names::{EVENTS, Names, RoleFacts, plausible_hash, shared_names};
use crate::outside;
use crate::state::is_one_of;
use phoecord_core::{
    ButtonTone, Event, EventKind, Host, Manifest, Modal, ModalButton, ModalItem, Plugin, UiEvent,
    Verdict,
};
use std::sync::Arc;

pub const PLUGIN_ID: &str = "better_role_context";
/// The setting for the picture's format.
pub const KEY_FORMAT: &str = "roleIconFileFormat";
/// The formats it offers, the first being the default.
pub const FORMATS: [&str; 3] = ["png", "webp", "jpg"];

/// The window of a role's picture, its buttons, and the picture's side in it, as Vencord's.
const WINDOW: &str = "role_icon";
const OPEN: &str = "open:";
const CLOSE: &str = "close";
pub const SIDE: u32 = 128;

/// An entry this plugin adds to a role's menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    EditRole,
    CopyColor,
    ViewIcon,
}

impl Entry {
    pub const ALL: [Entry; 3] = [Entry::EditRole, Entry::CopyColor, Entry::ViewIcon];

    /// The label's key in the plugin's strings.
    pub fn label(self) -> &'static str {
        match self {
            Entry::EditRole => "menu-edit-role",
            Entry::CopyColor => "menu-copy-role-color",
            Entry::ViewIcon => "menu-view-role-icon",
        }
    }

    /// The client's icon beside it: a pencil, a palette and a picture, as Vencord draws them.
    pub fn icon(self) -> &'static str {
        match self {
            Entry::EditRole => "Pencil",
            Entry::CopyColor => "PaintPalette",
            Entry::ViewIcon => "Image",
        }
    }
}

/// The entries before and after "Copy Role ID" for `role`, in Vencord's order. `editable`: the
/// menu has no entry of its own that opens the role's settings.
pub fn entries(role: &RoleFacts, editable: bool) -> (Vec<Entry>, Vec<Entry>) {
    let mut before = Vec::new();
    if editable && role.can_edit {
        before.push(Entry::EditRole);
    }
    if role.color != 0 {
        before.push(Entry::CopyColor);
    }
    let after = role.icon.iter().map(|_| Entry::ViewIcon).collect();
    (before, after)
}

/// A role's colour as Vencord copies it.
pub fn color_text(color: u32) -> String {
    format!("#{:06x}", color & 0x00ff_ffff)
}

/// The format `value` names; anything else is the default.
pub fn format_of(value: Option<&str>) -> &'static str {
    FORMATS
        .into_iter()
        .find(|format| value == Some(*format))
        .unwrap_or(FORMATS[0])
}

/// The link of a role's picture.
pub fn icon_url(role: u64, hash: &str, format: &str) -> String {
    format!("https://cdn.discordapp.com/role-icons/{role}/{hash}.{format}")
}

/// The window with a role's picture; `t` looks a string of this plugin up.
pub fn window(t: impl Fn(&str) -> String, role: u64, hash: &str, format: &str) -> Modal {
    let url = icon_url(role, hash, format);
    Modal::new(WINDOW, t(Entry::ViewIcon.label()))
        .image(url.clone(), SIDE, SIDE)
        .with(ModalItem::Muted(url))
        .button(
            ModalButton::new(format!("{OPEN}{role}/{hash}.{format}"), t("window-open"))
                .tone(ButtonTone::Primary)
                .keep_open(),
        )
        .button(ModalButton::new(CLOSE, t("window-close")))
}

/// The link the window's button `action` opens; `None` for any other action. The window is drawn
/// in another process than the one that answers it, so the button names the picture.
fn asked(action: &str) -> Option<String> {
    let (role, file) = action.strip_prefix(OPEN)?.split_once('/')?;
    let (hash, format) = file.split_once('.')?;
    let format = FORMATS.into_iter().find(|known| *known == format)?;
    plausible_hash(hash).then_some(())?;
    Some(icon_url(role.parse().ok()?, hash, format))
}

pub struct BetterRoleContext {
    manifest: Manifest,
    names: Arc<Names>,
}

impl BetterRoleContext {
    pub fn new() -> BetterRoleContext {
        BetterRoleContext::with_model(shared_names())
    }

    pub fn with_model(names: Arc<Names>) -> BetterRoleContext {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "BetterRoleContext",
            env!("CARGO_PKG_VERSION"),
            "Adds options to copy role color / edit role / view role icon when right clicking roles in the user profile",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Ven".into(), "goodbee".into(), "nightmaresan".into()];
        m.vencord = Some("BetterRoleContext".into());
        BetterRoleContext { manifest: m, names }
    }
}

impl Default for BetterRoleContext {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for BetterRoleContext {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::Dispatch { name } => is_one_of(name, EVENTS),
            EventKind::Ui { name } => *name == "modal_action",
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::Dispatch { name, payload, .. } => self.names.observe(name, payload),
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => {
                if let Some(url) = asked(action) {
                    let title = host.t(Entry::ViewIcon.label(), &[]);
                    outside::open_or_tell(host, &title, &url);
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef";

    fn role(color: u32, icon: bool, can_edit: bool) -> RoleFacts {
        RoleFacts {
            guild: 10,
            color,
            icon: icon.then(|| HASH.to_string()),
            can_edit,
            me: Some(1),
        }
    }

    #[test]
    fn the_entries_are_those_that_apply_in_vencords_order() {
        assert_eq!(
            entries(&role(255, true, true), true),
            (
                vec![Entry::EditRole, Entry::CopyColor],
                vec![Entry::ViewIcon]
            )
        );
        assert_eq!(entries(&role(0, false, false), true), (vec![], vec![]));
        // The mention's menu has "Open in Server Settings" already.
        assert_eq!(
            entries(&role(255, false, true), false),
            (vec![Entry::CopyColor], vec![])
        );
    }

    #[test]
    fn a_colour_is_copied_as_vencord_does() {
        assert_eq!(color_text(0x00000a), "#00000a");
        assert_eq!(color_text(0x1abc9c), "#1abc9c");
    }

    #[test]
    fn an_unknown_format_is_png() {
        assert_eq!(format_of(Some("jpg")), "jpg");
        assert_eq!(format_of(Some("gif")), "png");
        assert_eq!(format_of(None), "png");
    }

    #[test]
    fn the_windows_button_opens_the_picture_it_shows() {
        let modal = window(|key| key.to_string(), 301, HASH, "webp");
        assert_eq!(modal.check(), Ok(()));
        let url = format!("https://cdn.discordapp.com/role-icons/301/{HASH}.webp");
        assert_eq!(asked(&modal.buttons[0].id), Some(url));
        assert_eq!(asked(&modal.buttons[1].id), None);
    }

    #[test]
    fn a_button_that_names_no_picture_opens_nothing() {
        for bad in [
            format!("open:x/{HASH}.png"),
            format!("open:1/{HASH}.exe"),
            "open:1/../../evil.png".to_string(),
            format!("open:1/{HASH}"),
        ] {
            assert_eq!(asked(&bad), None, "{bad}");
        }
    }
}
