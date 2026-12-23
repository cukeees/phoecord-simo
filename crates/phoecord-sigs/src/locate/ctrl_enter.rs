//! What CtrlEnterSend (P.87) hooks: GPUI's translated key-down dispatcher, the rich-text
//! editors' focus observer, the render drawing the message box, and `Div::id`, through which the
//! box's own ids (`composer-field`, `autocomplete-listbox`) are seen.
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! Each piece is located by an existing locator, this module
//! only joins them. All addresses are image addresses; [`crate::targets::Targets`] turns them
//! into RVAs.

use crate::{
    Found,
    index::Index,
    locate::gpui::{
        KeyDown,
        composer_input::{self, ObserverArgs},
    },
};

/// Every address and layout the hooks need.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CtrlEnter {
    /// The translated key-down dispatcher and the destructor of the event it owns.
    pub dispatch: usize,
    pub drop_event: usize,
    pub key_down: KeyDown,
    /// The caret's focus observer, and where it keeps what the hook reads.
    pub observer: usize,
    pub observer_args: ObserverArgs,
    pub entity: usize,
    pub handle: usize,
    pub focused: usize,
    /// The render drawing the message box (the field's render, or the button row's where that
    /// one still draws it), and the editor `Entity` in its pane.
    pub render: usize,
    pub editor: usize,
    /// Whether `render` is the button row's, which other hooks of the loader also wrap.
    pub bar: bool,
    /// `Div::id`.
    pub div_id: usize,
}

/// The pieces, each failing alone with its own reason.
pub fn ctrl_enter(ix: &Index<'_>) -> Found<CtrlEnter> {
    let keys =
        crate::locate::gpui::keystroke_dispatch(ix).map_err(|e| format!("key dispatch: {e}"))?;
    let focus = composer_input::focus(ix).map_err(|e| format!("editor focus: {e}"))?;
    let message_box =
        composer_input::message_box(ix).map_err(|e| format!("message box render: {e}"))?;
    let gpui = crate::locate::gpui::gpui(ix).map_err(|e| format!("needs the builders ({e})"))?;
    let layouts = crate::locate::gpui_layout::gpui_layouts(ix, &gpui)
        .map_err(|e| format!("needs the layouts ({e})"))?;
    let modal = crate::locate::modal::modal(ix, gpui.div_into_any, &layouts.div)
        .map_err(|e| format!("Div::id: {e}"))?;
    Ok(CtrlEnter {
        dispatch: keys.dispatch,
        drop_event: keys.drop_event,
        key_down: keys.key_down,
        observer: focus.observer,
        observer_args: focus.args,
        entity: focus.entity,
        handle: focus.handle,
        focused: focus.focused,
        render: message_box.render,
        editor: message_box.editor,
        bar: message_box.bar,
        div_id: modal.div_id,
    })
}
