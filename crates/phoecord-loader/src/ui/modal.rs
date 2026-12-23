//! The modals plugins open (task 2.3.12), as plain data: which are open, what the top one shows,
//! what a click or Escape does to them, and what each of those tells the plugin. No GPUI here;
//! `hooks::modal` draws [`Modals::top`] over the client's layer stack and feeds clicks and Escape
//! back.
//!
//! **Stack.** Modals are kept in the order they were opened; the last is on top and the only one
//! that takes clicks, Escape and a click outside. Closing the top shows the one below.
//!
//! **What the plugin hears** ([`Outgoing`], collected by [`Modals::take_outgoing`] for the
//! transport to deliver off the UI thread): for each non-empty text field a
//! [`Outgoing::Field`], then a [`Outgoing::Action`] (a button) or [`Outgoing::Closed`] (Escape,
//! a click outside, a replacing modal). A modal the plugin closes itself ([`Modals::close`]) says
//! nothing.
//!
//! **Keys.** A click is reported as a number ([`click_key`]) that names the modal it was drawn
//! for and what was clicked, so a click on a frame that is already gone does nothing.

use phoecord_core::{CloseReason, Modal, ModalButton, ModalItem, UiEvent};
use phoecord_transport::modal::ModalSink;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Modals open at once, all plugins together.
pub const MAX_OPEN: usize = 8;
/// Modals open at once for one plugin.
pub const MAX_PER_PLUGIN: usize = 3;
/// The most fields open at once in all modals; a field past that is drawn as its label only. The
/// numbers of a closed modal's fields are given out again ([`FieldKey`]).
pub const MAX_FIELDS: usize = 200;

/// What the click key's low bits hold: `0` the area outside the panel, `1 + n` the n-th button
/// (`n` below [`BUTTON_SLOTS`]), `1 + BUTTON_SLOTS + n` the n-th clickable list line
/// ([`Modal::item_actions`]).
const SLOTS: usize = 1024;
/// How many buttons a click key can name.
const BUTTON_SLOTS: usize = 64;
/// Modal numbers wrap here in a key. Two things follow: a key never leaves the range the click
/// route keeps for the modals ([`KEY_SPAN`]), and a session's modals share few keys, each of
/// which has a box for the life of the process (`hooks::click::CALLBACKS`). Far more than
/// [`MAX_OPEN`], so no two open modals share one.
const SEQ_WRAP: u64 = 64;
/// Every [`click_key`] is below this.
pub const KEY_SPAN: usize = SEQ_WRAP as usize * SLOTS;

/// The key a click on `slot` of the modal numbered `seq` reports ([`Slot`]).
pub fn click_key(seq: u64, slot: Slot) -> usize {
    let slot = match slot {
        Slot::Outside => 0,
        Slot::Button(n) => 1 + n.min(BUTTON_SLOTS - 1),
        Slot::Item(n) => 1 + BUTTON_SLOTS + n.min(SLOTS - BUTTON_SLOTS - 2),
    };
    (seq % SEQ_WRAP) as usize * SLOTS + slot
}

/// What a click key says was clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Outside,
    Button(usize),
    /// The n-th line that takes clicks, side pane first ([`Modal::item_actions`]): an entry, a
    /// flag's ⓘ.
    Item(usize),
}

/// Something that happened to a modal, for the plugin that opened it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outgoing {
    Field {
        plugin: String,
        modal: String,
        field: String,
        value: String,
    },
    Action {
        plugin: String,
        modal: String,
        action: String,
    },
    Closed {
        plugin: String,
        modal: String,
        reason: CloseReason,
    },
}

struct Open {
    plugin: String,
    modal: Modal,
    /// Its number: new for every opening, but kept by a modal that replaces one of the same
    /// plugin and id, so a window drawn again and again takes no new click keys.
    seq: u64,
    /// Whether [`Modals::top`] gave out this content. Until then what is on screen under this
    /// number is what the modal replaced: a click there, or text typed there, is not for it.
    shown: bool,
    /// The key of each field's state in the client's text input, by field id.
    field_keys: HashMap<String, FieldKey>,
    typed: HashMap<String, String>,
}

/// Which state of the client's text input a field uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldKey {
    /// The state's number, given out again once its modal is gone.
    pub state: usize,
    /// The opening it is for: a state whose opening changed has to start blank
    /// (`hooks::input::Fields::opened`).
    pub opening: u64,
}

/// One part of the top modal's body, ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawnItem {
    pub item: ModalItem,
    /// For a field: what the user has typed so far.
    pub typed: String,
    /// For a field: its state's number in the text input; `None` past [`MAX_FIELDS`].
    pub field_key: Option<FieldKey>,
}

/// What the top modal looks like now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModalView {
    pub seq: u64,
    pub title: String,
    pub body: Vec<DrawnItem>,
    /// The left pane (P.1); empty for a modal of one pane.
    pub side: Vec<DrawnItem>,
    pub buttons: Vec<ModalButton>,
}

/// The open modals of the process.
#[derive(Default)]
pub struct Modals {
    open: Vec<Open>,
    out: Vec<Outgoing>,
    next_seq: u64,
    next_field: usize,
    /// Field numbers of modals that are gone.
    free_fields: Vec<usize>,
    /// Counts the openings, replacing ones too ([`FieldKey::opening`]).
    openings: u64,
    /// Counts every change, so a hook can tell whether it has to draw again.
    version: u64,
}

/// The one set of the process: the hook draws it, the plugins' host feeds it.
pub fn shared() -> Arc<Mutex<Modals>> {
    static SHARED: OnceLock<Arc<Mutex<Modals>>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

impl Modals {
    pub fn new() -> Modals {
        Modals::default()
    }

    /// Opens `modal` for `plugin` on top of the others. One of the plugin's with the same id is
    /// replaced (its plugin hears [`CloseReason::Replaced`]). `Err` when it fails
    /// [`Modal::check`], or too many are open.
    pub fn open(&mut self, plugin: &str, modal: Modal) -> Result<(), String> {
        modal.check().map_err(|e| e.to_string())?;
        let mut replaced = None;
        if let Some(at) = self.find(plugin, &modal.id) {
            replaced = Some(self.open[at].seq);
            self.finish(at, Some(CloseReason::Replaced));
        }
        let mine = self.open.iter().filter(|o| o.plugin == plugin).count();
        if mine >= MAX_PER_PLUGIN {
            return Err(format!("{plugin} has {MAX_PER_PLUGIN} modals open already"));
        }
        if self.open.len() >= MAX_OPEN {
            return Err(format!("{MAX_OPEN} modals are open already"));
        }
        self.openings += 1;
        let mut field_keys = HashMap::new();
        for item in modal.side.iter().chain(&modal.body) {
            if let ModalItem::Field { id, .. } = item
                && !field_keys.contains_key(id)
                && let Some(state) = self.field_state()
            {
                let opening = self.openings;
                field_keys.insert(id.clone(), FieldKey { state, opening });
            }
        }
        let seq = replaced.unwrap_or_else(|| {
            self.next_seq += 1;
            self.next_seq
        });
        self.open.push(Open {
            plugin: plugin.to_string(),
            modal,
            seq,
            shown: false,
            field_keys,
            typed: HashMap::new(),
        });
        self.version += 1;
        Ok(())
    }

    /// A field number no open modal uses.
    fn field_state(&mut self) -> Option<usize> {
        self.free_fields.pop().or_else(|| {
            (self.next_field < MAX_FIELDS).then(|| {
                self.next_field += 1;
                self.next_field
            })
        })
    }

    /// Takes the modal at `at` out of the stack; its field numbers are free again.
    fn take(&mut self, at: usize) -> Open {
        let open = self.open.remove(at);
        self.free_fields
            .extend(open.field_keys.values().map(|k| k.state));
        open
    }

    /// Closes the plugin's modal `id` without telling the plugin; `false` if it is not open.
    pub fn close(&mut self, plugin: &str, id: &str) -> bool {
        match self.find(plugin, id) {
            Some(at) => {
                self.finish(at, None);
                true
            }
            None => false,
        }
    }

    /// Closes the top modal as the user did (`Escape` or `Outside`); `false` when none is open.
    pub fn dismiss_top(&mut self, reason: CloseReason) -> bool {
        match self.open.len().checked_sub(1) {
            Some(at) => {
                self.finish(at, Some(reason));
                true
            }
            None => false,
        }
    }

    /// A click reported with `key` ([`click_key`]). Does nothing, and says so with `false`, for a
    /// key of a modal that is not on top any more, and until the content that is there now was
    /// drawn ([`Modals::top`]). A button tells the plugin and closes the modal
    /// unless it keeps it open; the outside of the panel closes it.
    pub fn click(&mut self, key: usize) -> bool {
        let Some(top) = self.open.last() else {
            return false;
        };
        if !top.shown || (top.seq % SEQ_WRAP) as usize != key / SLOTS {
            return false;
        }
        match key % SLOTS {
            0 => self.dismiss_top(CloseReason::Outside),
            slot if slot > BUTTON_SLOTS => {
                // A list line (an entry, a flag's ⓘ): the plugin hears its action and the
                // modal stays; the plugin draws it again as it wants.
                let n = slot - 1 - BUTTON_SLOTS;
                let Some(action) = top.modal.item_actions().get(n).map(|a| a.to_string()) else {
                    return false;
                };
                let top = self.open.last().expect("checked above");
                self.out.push(Outgoing::Action {
                    plugin: top.plugin.clone(),
                    modal: top.modal.id.clone(),
                    action,
                });
                self.version += 1;
                true
            }
            slot => {
                let Some(button) = top.modal.buttons.get(slot - 1) else {
                    return false;
                };
                let (action, keep) = (button.id.clone(), button.keep_open);
                let at = self.open.len() - 1;
                self.say_fields(at);
                let top = &self.open[at];
                self.out.push(Outgoing::Action {
                    plugin: top.plugin.clone(),
                    modal: top.modal.id.clone(),
                    action,
                });
                if keep {
                    self.version += 1;
                } else {
                    self.finish_quiet(at, CloseReason::Button);
                }
                true
            }
        }
    }

    /// What the user typed into a field of the modal numbered `seq`. A modal that is gone, or
    /// was replaced since it was drawn, is ignored.
    pub fn typed(&mut self, seq: u64, field: &str, text: &str) {
        if let Some(open) = self.open.iter_mut().find(|o| o.shown && o.seq == seq) {
            open.typed.insert(field.to_string(), text.to_string());
        }
    }

    /// The top modal as it is drawn, or `None` when none is open. To be drawn: from now on a
    /// click with its number is one on this content.
    pub fn top(&mut self) -> Option<ModalView> {
        let top = self.open.last_mut()?;
        top.shown = true;
        let top = &*top;
        let drawn = |item: &ModalItem| DrawnItem {
            typed: match item {
                ModalItem::Field { id, .. } => top.typed.get(id).cloned().unwrap_or_default(),
                _ => String::new(),
            },
            field_key: match item {
                ModalItem::Field { id, .. } => top.field_keys.get(id).copied(),
                _ => None,
            },
            item: item.clone(),
        };
        Some(ModalView {
            seq: top.seq,
            title: top.modal.title.clone(),
            body: top.modal.body.iter().map(drawn).collect(),
            side: top.modal.side.iter().map(drawn).collect(),
            buttons: top.modal.buttons.clone(),
        })
    }

    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }

    pub fn len(&self) -> usize {
        self.open.len()
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }

    /// Changes whenever a modal opens, closes or a button keeps one open.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// What happened since the last call, in order.
    pub fn take_outgoing(&mut self) -> Vec<Outgoing> {
        std::mem::take(&mut self.out)
    }

    fn find(&self, plugin: &str, id: &str) -> Option<usize> {
        self.open
            .iter()
            .position(|o| o.plugin == plugin && o.modal.id == id)
    }

    /// The `Field` events of the modal at `at`: each non-empty field, in body order.
    fn say_fields(&mut self, at: usize) {
        let open = &self.open[at];
        for item in &open.modal.body {
            if let ModalItem::Field { id, .. } = item
                && let Some(value) = open.typed.get(id).filter(|v| !v.is_empty())
            {
                self.out.push(Outgoing::Field {
                    plugin: open.plugin.clone(),
                    modal: open.modal.id.clone(),
                    field: id.clone(),
                    value: value.clone(),
                });
            }
        }
    }

    /// Removes the modal at `at`; with a reason, tells the plugin its fields and the close.
    fn finish(&mut self, at: usize, reason: Option<CloseReason>) {
        match reason {
            Some(reason) => {
                self.say_fields(at);
                self.finish_quiet(at, reason);
            }
            None => {
                self.take(at);
                self.version += 1;
            }
        }
    }

    /// Removes the modal at `at` and tells the plugin it closed, without its fields (a button
    /// already said them).
    fn finish_quiet(&mut self, at: usize, reason: CloseReason) {
        let open = self.take(at);
        self.out.push(Outgoing::Closed {
            plugin: open.plugin,
            modal: open.modal.id,
            reason,
        });
        self.version += 1;
    }
}

impl Outgoing {
    /// The plugin this is for.
    pub fn plugin(&self) -> &str {
        match self {
            Outgoing::Field { plugin, .. }
            | Outgoing::Action { plugin, .. }
            | Outgoing::Closed { plugin, .. } => plugin,
        }
    }

    /// The `UiEvent` the plugin gets.
    pub fn event(&self) -> UiEvent<'_> {
        match self {
            Outgoing::Field {
                modal,
                field,
                value,
                ..
            } => UiEvent::ModalField {
                modal,
                field,
                value,
            },
            Outgoing::Action { modal, action, .. } => UiEvent::ModalAction { modal, action },
            Outgoing::Closed { modal, reason, .. } => UiEvent::ModalClosed {
                modal,
                reason: *reason,
            },
        }
    }
}

static AVAILABLE: AtomicBool = AtomicBool::new(false);

/// A plugin opened or closed a modal since the root view last drew: it has to draw again. A
/// plugin does that on its own thread, which cannot mark the client's view dirty (2.4.10).
static REDRAW: AtomicBool = AtomicBool::new(false);

/// Whether the root view has to draw again for a plugin's modal; asking clears it.
pub fn take_redraw() -> bool {
    REDRAW.swap(false, Ordering::Relaxed)
}

/// Says whether a modal can be drawn in this process (the hook on the root view is installed).
/// Until it is, [`SharedSink`] refuses, so a plugin is told instead of waiting for a modal that
/// never shows.
pub fn set_available(on: bool) {
    AVAILABLE.store(on, Ordering::Relaxed);
}

/// What `Host::open_modal` of the plugins in this process opens its modals with: the shared set.
pub struct SharedSink;

impl ModalSink for SharedSink {
    fn open(&self, plugin: &str, modal: Modal) -> Result<(), String> {
        if crate::ui::plugin_pages::take(plugin, &modal) {
            // A real window of it left from a title bar click goes: the window is its page now.
            with_shared(|m| m.close(plugin, &modal.id));
            REDRAW.store(true, Ordering::Relaxed);
            return Ok(());
        }
        if !AVAILABLE.load(Ordering::Relaxed) {
            return Err("modals are off in this client (the root view is not hooked)".into());
        }
        with_shared(|m| m.open(plugin, modal))?;
        REDRAW.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn close(&self, plugin: &str, id: &str) {
        // A page's plugin may have both: its page and a real window from a title bar click.
        let page = crate::ui::plugin_pages::drop_window(plugin);
        if with_shared(|m| m.close(plugin, id)) || page {
            REDRAW.store(true, Ordering::Relaxed);
        }
    }
}

/// Runs `f` on the shared set, whether or not a panic poisoned it.
pub fn with_shared<T>(f: impl FnOnce(&mut Modals) -> T) -> T {
    let shared = shared();
    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
    f(&mut guard)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(id: &str) -> Modal {
        Modal::new(id, "Title")
            .text("body")
            .field("note", "Note")
            .button(ModalButton::new("ok", "OK"))
            .button(ModalButton::new("copy", "Copy").keep_open())
    }

    fn names(out: &[Outgoing]) -> Vec<String> {
        out.iter()
            .map(|o| match o {
                Outgoing::Field { field, value, .. } => format!("field {field}={value}"),
                Outgoing::Action { action, .. } => format!("action {action}"),
                Outgoing::Closed { reason, .. } => format!("closed {}", reason.name()),
            })
            .collect()
    }

    #[test]
    fn a_plugin_opens_a_modal_and_closes_it_without_hearing_of_it() {
        let mut m = Modals::new();
        assert!(!m.is_open());
        m.open("raw", form("a")).unwrap();
        assert_eq!(m.top().unwrap().title, "Title");
        assert!(m.close("raw", "a"));
        assert!(!m.close("raw", "a"));
        assert!(m.is_empty());
        assert!(m.take_outgoing().is_empty());
    }

    #[test]
    fn escape_closes_the_top_modal_alone_and_the_plugin_hears_it() {
        let mut m = Modals::new();
        m.open("raw", form("below")).unwrap();
        m.open("raw", form("above")).unwrap();
        assert!(m.dismiss_top(CloseReason::Escape));
        assert_eq!(m.len(), 1);
        assert_eq!(names(&m.take_outgoing()), ["closed escape"]);
        assert!(m.dismiss_top(CloseReason::Escape));
        assert!(!m.dismiss_top(CloseReason::Escape));
    }

    #[test]
    fn a_click_outside_closes_it_and_a_click_on_a_stale_key_does_nothing() {
        let mut m = Modals::new();
        m.open("raw", form("a")).unwrap();
        let old = m.top().unwrap().seq;
        m.open("raw", form("b")).unwrap();
        let new = m.top().unwrap().seq;
        assert!(!m.click(click_key(old, Slot::Outside)), "not on top");
        assert_eq!(m.len(), 2);
        assert!(m.click(click_key(new, Slot::Outside)));
        assert_eq!(names(&m.take_outgoing()), ["closed outside"]);
        assert_eq!(m.top().unwrap().seq, old);
    }

    #[test]
    fn a_button_says_the_typed_fields_then_its_action_then_closes() {
        let mut m = Modals::new();
        m.open("raw", form("a")).unwrap();
        let seq = m.top().unwrap().seq;
        m.typed(seq, "note", "hello");
        m.typed(seq + 9, "note", "to a modal that is not there");
        assert!(m.click(click_key(seq, Slot::Button(0))));
        assert_eq!(
            names(&m.take_outgoing()),
            ["field note=hello", "action ok", "closed button"]
        );
        assert!(m.is_empty());
    }

    #[test]
    fn a_button_that_keeps_the_modal_open_leaves_it_and_an_empty_field_says_nothing() {
        let mut m = Modals::new();
        m.open("raw", form("a")).unwrap();
        let seq = m.top().unwrap().seq;
        let before = m.version();
        assert!(m.click(click_key(seq, Slot::Button(1))));
        assert!(m.is_open());
        assert!(m.version() > before);
        assert_eq!(names(&m.take_outgoing()), ["action copy"]);
        assert!(!m.click(click_key(seq, Slot::Button(5))), "no such button");
    }

    #[test]
    fn opening_a_modal_with_the_same_id_replaces_it_and_tells_the_plugin() {
        let mut m = Modals::new();
        m.open("raw", form("a")).unwrap();
        let first = m.top().unwrap().seq;
        m.open("raw", form("a")).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(
            m.top().unwrap().seq,
            first,
            "the same number, so no new keys"
        );
        assert_eq!(names(&m.take_outgoing()), ["closed replaced"]);
        // Another plugin's modal of the same id is its own.
        m.open("other", form("a")).unwrap();
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn a_click_or_text_from_before_a_replacement_is_not_for_the_new_content() {
        let mut m = Modals::new();
        m.open("raw", form("a")).unwrap();
        let seq = m.top().unwrap().seq;
        let danger = Modal::new("a", "Sure?")
            .field("note", "Note")
            .button(ModalButton::new("delete", "Delete"));
        m.open("raw", danger).unwrap();
        m.take_outgoing();
        // The old content is still on screen: its OK is in the place of the new Delete.
        m.typed(seq, "note", "old");
        for slot in [Slot::Button(0), Slot::Outside, Slot::Item(0)] {
            assert!(!m.click(click_key(seq, slot)), "{slot:?}");
        }
        assert!(m.take_outgoing().is_empty());
        let view = m.top().unwrap();
        assert_eq!((view.seq, view.body[0].typed.as_str()), (seq, ""));
        assert!(m.click(click_key(seq, Slot::Button(0))));
        assert_eq!(
            names(&m.take_outgoing()),
            ["action delete", "closed button"]
        );
    }

    #[test]
    fn a_long_session_of_modals_keeps_to_few_keys_in_the_modals_range() {
        let mut m = Modals::new();
        let mut keys = std::collections::HashSet::new();
        for i in 0..5000 {
            // Redrawn under one id, and now and then another one opened and closed.
            m.open("quests", form("window")).unwrap();
            if i % 2 == 0 {
                m.open("raw", form("a")).unwrap();
            }
            let view = m.top().unwrap();
            for slot in [Slot::Outside, Slot::Button(0), Slot::Button(1)] {
                keys.insert(click_key(view.seq, slot));
            }
            assert!(view.body[1].field_key.is_some(), "opening {i}");
            m.close("raw", "a");
            m.take_outgoing();
        }
        assert!(keys.len() <= 3 * SEQ_WRAP as usize, "{}", keys.len());
        assert!(keys.iter().all(|&k| k < KEY_SPAN));
        let last = click_key(u64::MAX, Slot::Item(usize::MAX));
        assert!(last < KEY_SPAN, "{last}");
    }

    #[test]
    fn limits_and_bad_modals_are_refused() {
        let mut m = Modals::new();
        assert!(m.open("raw", Modal::new("", "t")).is_err());
        for i in 0..MAX_PER_PLUGIN {
            m.open("raw", form(&i.to_string())).unwrap();
        }
        assert!(m.open("raw", form("one more")).is_err());
        for i in 0..MAX_OPEN - MAX_PER_PLUGIN {
            m.open(&format!("p{i}"), form("a")).unwrap();
        }
        assert!(m.open("late", form("a")).is_err());
        assert_eq!(m.len(), MAX_OPEN);
    }

    #[test]
    fn a_field_gets_its_own_state_each_time_a_modal_opens() {
        let mut m = Modals::new();
        m.open("raw", form("a")).unwrap();
        let first = m.top().unwrap().body[1].field_key;
        m.close("raw", "a");
        m.open("raw", form("a")).unwrap();
        let second = m.top().unwrap().body[1].field_key;
        assert!(first.is_some() && second.is_some() && first != second);
        assert_eq!(m.top().unwrap().body[0].field_key, None, "text has none");
    }

    #[test]
    fn what_the_plugin_hears_is_its_ui_event() {
        let said = [
            Outgoing::Field {
                plugin: "p".into(),
                modal: "m".into(),
                field: "f".into(),
                value: "v".into(),
            },
            Outgoing::Action {
                plugin: "p".into(),
                modal: "m".into(),
                action: "ok".into(),
            },
            Outgoing::Closed {
                plugin: "p".into(),
                modal: "m".into(),
                reason: CloseReason::Escape,
            },
        ];
        let names: Vec<&str> = said.iter().map(|o| o.event().name()).collect();
        assert_eq!(names, ["modal_field", "modal_action", "modal_closed"]);
        assert!(said.iter().all(|o| o.plugin() == "p"));
    }

    #[test]
    fn the_sink_refuses_until_the_root_view_is_hooked() {
        // The only test that touches the flag and the shared set.
        set_available(false);
        let refused = SharedSink.open("sink-test", form("a"));
        assert!(refused.unwrap_err().contains("not hooked"));
        set_available(true);
        assert_eq!(SharedSink.open("sink-test", form("a")), Ok(()));
        assert!(with_shared(|m| m.close("sink-test", "a")));
        SharedSink.close("sink-test", "a");
        set_available(false);
    }

    /// Opens a modal on a menu click and answers each thing the user does with a local payload.
    struct Demo(phoecord_core::Manifest);

    impl phoecord_core::Plugin for Demo {
        fn manifest(&self) -> &phoecord_core::Manifest {
            &self.0
        }
        fn wants(&self, e: &phoecord_core::EventKind) -> bool {
            matches!(e, phoecord_core::EventKind::Ui { .. })
        }
        fn on_event(
            &self,
            host: &mut dyn phoecord_core::Host,
            e: phoecord_core::Event<'_>,
        ) -> phoecord_core::Verdict {
            use phoecord_core::{Event, Val};
            let say = |host: &mut dyn phoecord_core::Host, what: String| {
                host.emit_dispatch(Val::Str(what));
            };
            match e {
                Event::Ui(UiEvent::MenuAction { .. }) => {
                    let opened = host.open_modal(form("demo"));
                    say(host, format!("opened {}", opened.is_ok()));
                }
                Event::Ui(UiEvent::ModalField { field, value, .. }) => {
                    say(host, format!("field {field}={value}"))
                }
                Event::Ui(UiEvent::ModalAction { action, .. }) => {
                    say(host, format!("action {action}"))
                }
                Event::Ui(UiEvent::ModalClosed { reason, .. }) => {
                    say(host, format!("closed {}", reason.name()))
                }
                _ => {}
            }
            phoecord_core::Verdict::Pass
        }
    }

    /// A plugin opens a modal from a menu click; the user closes it; the plugin hears how.
    fn round_trip(user: impl FnOnce(&mut Modals)) -> Vec<String> {
        use phoecord_transport::config::Config;
        use phoecord_transport::host::Shared;
        use phoecord_transport::menu::MenuClick;
        let mut manifest = phoecord_core::Manifest::new("demo", "Demo", "0", "");
        manifest.menu = vec![phoecord_core::MenuEntry::new("show", "show")];
        let mut shared = Shared::new(
            std::env::temp_dir().join(format!("phoecord-test-modal-loop-{}", std::process::id())),
        );
        // Not `SharedSink`: the process-wide set belongs to another test.
        struct Own(Arc<Mutex<Modals>>);
        impl ModalSink for Own {
            fn open(&self, plugin: &str, modal: Modal) -> Result<(), String> {
                self.0.lock().unwrap().open(plugin, modal)
            }
            fn close(&self, plugin: &str, id: &str) {
                self.0.lock().unwrap().close(plugin, id);
            }
        }
        let modals = Arc::new(Mutex::new(Modals::new()));
        shared.modals = Arc::new(Own(modals.clone()));
        let engine = phoecord_transport::Engine::new(
            phoecord_plugin_runtime::Chain::new(vec![Box::new(Demo(manifest))]),
            shared,
            Config::default(),
        );
        engine.chain.set_enabled(["demo".to_string()]);
        let click = MenuClick::Message {
            channel_id: 1,
            message_id: 2,
        };
        let mut heard: Vec<String> = Vec::new();
        let opened = engine.menu_action("demo", "show", click).unwrap();
        heard.extend(
            opened
                .locals
                .iter()
                .filter_map(|v| v.as_str().map(String::from)),
        );
        assert!(modals.lock().unwrap().is_open(), "the modal is on screen");
        user(&mut modals.lock().unwrap());
        let said = modals.lock().unwrap().take_outgoing();
        for one in &said {
            let effects = engine.modal_event(one.plugin(), one.event()).unwrap();
            heard.extend(
                effects
                    .locals
                    .iter()
                    .filter_map(|v| v.as_str().map(String::from)),
            );
        }
        assert!(!modals.lock().unwrap().is_open(), "the modal is closed");
        heard
    }

    #[test]
    fn a_plugin_opens_a_modal_and_escape_closes_it() {
        let heard = round_trip(|m| {
            m.dismiss_top(CloseReason::Escape);
        });
        assert_eq!(heard, ["opened true", "closed escape"]);
    }

    #[test]
    fn a_click_outside_closes_it_for_the_plugin_too() {
        let heard = round_trip(|m| {
            let seq = m.top().unwrap().seq;
            assert!(m.click(click_key(seq, Slot::Outside)));
        });
        assert_eq!(heard, ["opened true", "closed outside"]);
    }

    #[test]
    fn a_button_tells_the_plugin_its_fields_and_action() {
        let heard = round_trip(|m| {
            let seq = m.top().unwrap().seq;
            m.typed(seq, "note", "hi");
            assert!(m.click(click_key(seq, Slot::Button(0))));
        });
        assert_eq!(
            heard,
            ["opened true", "field note=hi", "action ok", "closed button"]
        );
    }

    fn two_panes() -> Modal {
        let entry = |n: usize| ModalItem::Entry {
            action: format!("pick:{n}"),
            label: format!("role {n}"),
            color: None,
            icon: None,
            selected: false,
        };
        Modal::new("two", "Two")
            .with_side(entry(0))
            .with_side(entry(1))
            .with(ModalItem::Flag {
                label: "Send".into(),
                state: Some(true),
                info: Some("info:11".into()),
                note: None,
            })
            .with(ModalItem::Flag {
                label: "Quiet".into(),
                state: None,
                info: None,
                note: None,
            })
            .button(ModalButton::new("close", "Close"))
    }

    #[test]
    fn a_click_on_a_list_line_tells_the_plugin_and_keeps_the_modal_open() {
        let mut m = Modals::new();
        m.open("p", two_panes()).unwrap();
        let view = m.top().unwrap();
        assert_eq!((view.side.len(), view.body.len()), (2, 2));
        let seq = view.seq;
        let before = m.version();
        // Numbered side first, then the body, only for the lines that take clicks.
        for (n, action) in [(1, "pick:1"), (2, "info:11"), (0, "pick:0")] {
            assert!(m.click(click_key(seq, Slot::Item(n))));
            assert_eq!(names(&m.take_outgoing()), [format!("action {action}")]);
            assert!(m.is_open());
        }
        assert!(m.version() > before);
        assert!(
            !m.click(click_key(seq, Slot::Item(3))),
            "the quiet flag has none"
        );
        assert!(!m.click(click_key(seq + 1, Slot::Item(0))), "a stale key");
        assert!(m.take_outgoing().is_empty());
    }

    #[test]
    fn items_buttons_and_the_outside_never_share_a_key() {
        let keys = [
            click_key(1, Slot::Outside),
            click_key(1, Slot::Button(0)),
            click_key(1, Slot::Button(BUTTON_SLOTS - 1)),
            click_key(1, Slot::Item(0)),
            click_key(1, Slot::Item(2 * 256 - 1)),
            click_key(2, Slot::Outside),
        ];
        let mut sorted = keys.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), keys.len());
        assert!(click_key(1, Slot::Item(2 * 256 - 1)) < click_key(2, Slot::Outside));
    }

    #[test]
    fn click_keys_name_the_modal_and_the_slot() {
        assert_ne!(click_key(1, Slot::Outside), click_key(2, Slot::Outside));
        assert_ne!(click_key(1, Slot::Outside), click_key(1, Slot::Button(0)));
        assert_eq!(click_key(3, Slot::Button(2)) % SLOTS, 3);
    }
}
