//! A modal a plugin opens (task 2.3.12): a title, a body of text and fields, and buttons. Plain
//! data, so it crosses the WASM boundary and the loader's IPC unchanged; the loader draws it over
//! the client's window (`phoecord-loader`, `ui::modal`), and what the user does with it comes
//! back as the plugin's [`UiEvent::ModalField`](crate::UiEvent::ModalField),
//! [`UiEvent::ModalAction`](crate::UiEvent::ModalAction) and
//! [`UiEvent::ModalClosed`](crate::UiEvent::ModalClosed).
//!
//! A plugin opens one with [`Host::open_modal`](crate::Host::open_modal) and closes it with
//! [`Host::close_modal`](crate::Host::close_modal); the user closes it with Escape, a click
//! outside it or one of its buttons.

/// The most items in a body, and the most buttons: more are refused by [`Modal::check`].
pub const MAX_PARTS: usize = 32;
/// The most characters of any one text of a modal; longer texts are refused by [`Modal::check`].
pub const MAX_TEXT: usize = 4000;
/// The longest side of a [`ModalItem::Image`], in pixels; a larger one is refused.
pub const MAX_IMAGE_SIDE: u32 = 2048;
/// The most list lines ([`ModalItem::Entry`] and [`ModalItem::Flag`]) in a body, and in the side
/// pane ([`Modal::side`]); they do not count against [`MAX_PARTS`] (P.1: a server has up to 250
/// roles, a role 50-odd permissions).
pub const MAX_ROWS: usize = 256;

/// One part of a modal's body.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModalItem {
    /// Text in the client's own colour.
    Text(String),
    /// Secondary text.
    Muted(String),
    /// Text that warns.
    Alert(String),
    /// A text field with a label above it. What the user typed comes back as
    /// [`UiEvent::ModalField`](crate::UiEvent::ModalField) with `id` before each action, as long
    /// as it is not empty. A new field is empty: the client's text field cannot be given a value.
    Field { id: String, label: String },
    /// A picture from an `https` URL, `width` by `height` pixels (task 2.4.10). The client loads
    /// and draws it as it does its own pictures; where the host cannot build an image element
    /// the link is shown as text instead.
    Image {
        url: String,
        width: u32,
        height: u32,
    },
    /// A clickable row of a list: a title, a secondary line and a short tag on it. A click comes
    /// back as [`UiEvent::ModalAction`](crate::UiEvent::ModalAction) with `action`. Drawn as a
    /// card by a settings page; a modal shows it as text.
    Row {
        action: String,
        title: String,
        detail: String,
        tag: String,
    },
    /// A dropdown: a bar with `label` that, `open`, lists `options` under it, `picked` marked. A
    /// click on the bar comes back as `action`, one on option `i` as `action:i`. Drawn by a
    /// settings page; a modal shows its label as text.
    Choice {
        action: String,
        label: String,
        open: bool,
        options: Vec<String>,
        picked: Option<usize>,
    },
    /// A line of a list to pick from (P.1, PermissionsViewer's left pane): a dot of `color`
    /// (`0xRRGGBB`; none without), a small picture from an `https` URL (`icon`, 20 by 20), the
    /// label, highlighted when `selected`. A click comes back as
    /// [`UiEvent::ModalAction`](crate::UiEvent::ModalAction) with `action`; the modal stays open.
    /// Where a host cannot draw it, the label is shown as text.
    Entry {
        action: String,
        label: String,
        color: Option<u32>,
        icon: Option<String>,
        selected: bool,
    },
    /// A line of a list of permissions or switches (P.1): a box with ✓ (`Some(true)`, green), ✕
    /// (`Some(false)`, red) or nothing (`None`), the label, and at the right an ⓘ when `info` is
    /// given, whose click comes back as [`UiEvent::ModalAction`](crate::UiEvent::ModalAction)
    /// with that action (the modal stays open). `note`, when given, is shown under the line (what
    /// the ⓘ explains). Where a host cannot draw it, the label is shown as text.
    Flag {
        label: String,
        state: Option<bool>,
        info: Option<String>,
        note: Option<String>,
    },
}

impl ModalItem {
    /// Whether this is a list line ([`ModalItem::Entry`], [`ModalItem::Flag`]), counted against
    /// [`MAX_ROWS`] instead of [`MAX_PARTS`].
    pub fn is_row(&self) -> bool {
        matches!(self, ModalItem::Entry { .. } | ModalItem::Flag { .. })
    }

    /// The action a click on this item reports, for those that take clicks in a modal: an
    /// entry's, a flag's ⓘ.
    pub fn click_action(&self) -> Option<&str> {
        match self {
            ModalItem::Entry { action, .. } => Some(action),
            ModalItem::Flag { info, .. } => info.as_deref(),
            _ => None,
        }
    }
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ButtonTone {
    /// A filled button in the accent colour.
    Primary,
    /// A grey button.
    #[default]
    Plain,
    /// A red button.
    Danger,
    /// Not in the foot but a ✕ in the panel's top right corner (P.1, Vencord's modal close); the
    /// label is not shown. A host that has no corner draws it as a plain button.
    Corner,
}

/// A button at the foot of a modal.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModalButton {
    /// Comes back as [`UiEvent::ModalAction::action`](crate::UiEvent::ModalAction).
    pub id: String,
    pub label: String,
    pub tone: ButtonTone,
    /// Whether the modal stays open after the click (a "Copy" button); it closes by default.
    pub keep_open: bool,
}

impl ModalButton {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> ModalButton {
        ModalButton {
            id: id.into(),
            label: label.into(),
            tone: ButtonTone::Plain,
            keep_open: false,
        }
    }

    pub fn tone(mut self, tone: ButtonTone) -> ModalButton {
        self.tone = tone;
        self
    }

    /// The modal stays open when this button is clicked.
    pub fn keep_open(mut self) -> ModalButton {
        self.keep_open = true;
        self
    }
}

/// A modal, as [`Host::open_modal`](crate::Host::open_modal) takes it. Built with [`Modal::new`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Modal {
    /// Names the modal in the plugin's events and in `close_modal`. Opening a modal with the id of
    /// one of the plugin's that is open replaces it.
    pub id: String,
    pub title: String,
    pub body: Vec<ModalItem>,
    pub buttons: Vec<ModalButton>,
    /// A pane on the left of the body (P.1): when not empty the panel is drawn wide, this pane
    /// and the body side by side, each scrolling on its own (Vencord's PermissionsViewer modal).
    /// Usually [`ModalItem::Entry`] lines. A host that cannot draw two panes puts it above the
    /// body.
    pub side: Vec<ModalItem>,
}

/// Why [`Modal::check`] refused a modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModalError {
    /// The id is empty.
    NoId,
    /// More than [`MAX_PARTS`] body items or buttons.
    TooMany,
    /// A text longer than [`MAX_TEXT`] characters.
    TooLong,
    /// Two fields or two buttons share an id.
    Duplicate(String),
    /// An image whose URL is not `https`, or whose size is zero or above [`MAX_IMAGE_SIDE`].
    BadImage,
}

impl std::fmt::Display for ModalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModalError::NoId => f.write_str("the modal has no id"),
            ModalError::TooMany => write!(f, "more than {MAX_PARTS} body items or buttons"),
            ModalError::TooLong => write!(f, "a text of more than {MAX_TEXT} characters"),
            ModalError::Duplicate(id) => write!(f, "two fields or two buttons are called {id}"),
            ModalError::BadImage => write!(
                f,
                "an image that is not https, or not 1 to {MAX_IMAGE_SIDE} pixels a side"
            ),
        }
    }
}

impl std::error::Error for ModalError {}

impl Modal {
    /// A modal with a title and nothing else: add [`Modal::with`] items and [`Modal::button`]s.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Modal {
        Modal {
            id: id.into(),
            title: title.into(),
            body: Vec::new(),
            buttons: Vec::new(),
            side: Vec::new(),
        }
    }

    /// An item of the left pane ([`Modal::side`]).
    pub fn with_side(mut self, item: ModalItem) -> Modal {
        self.side.push(item);
        self
    }

    /// The actions of the items that take clicks ([`ModalItem::click_action`]): the side pane's
    /// first, then the body's, in order. A host numbers its clicks by this list.
    pub fn item_actions(&self) -> Vec<&str> {
        self.side
            .iter()
            .chain(&self.body)
            .filter_map(ModalItem::click_action)
            .collect()
    }

    pub fn with(mut self, item: ModalItem) -> Modal {
        self.body.push(item);
        self
    }

    pub fn text(self, text: impl Into<String>) -> Modal {
        self.with(ModalItem::Text(text.into()))
    }

    pub fn field(self, id: impl Into<String>, label: impl Into<String>) -> Modal {
        self.with(ModalItem::Field {
            id: id.into(),
            label: label.into(),
        })
    }

    /// A picture from an `https` URL ([`ModalItem::Image`]).
    pub fn image(self, url: impl Into<String>, width: u32, height: u32) -> Modal {
        self.with(ModalItem::Image {
            url: url.into(),
            width,
            height,
        })
    }

    pub fn button(mut self, button: ModalButton) -> Modal {
        self.buttons.push(button);
        self
    }

    /// Whether a host may show this modal: it has an id, a bounded size and no two fields or
    /// buttons with one id.
    pub fn check(&self) -> Result<(), ModalError> {
        if self.id.is_empty() {
            return Err(ModalError::NoId);
        }
        let too_many = |items: &[ModalItem]| {
            let rows = items.iter().filter(|i| i.is_row()).count();
            rows > MAX_ROWS || items.len() - rows > MAX_PARTS
        };
        if too_many(&self.body) || too_many(&self.side) || self.buttons.len() > MAX_PARTS {
            return Err(ModalError::TooMany);
        }
        let items = || self.side.iter().chain(&self.body);
        let long = |s: &str| s.chars().count() > MAX_TEXT;
        let texts_long = long(&self.title)
            || self.buttons.iter().any(|b| long(&b.label))
            || items().any(|item| match item {
                ModalItem::Text(t) | ModalItem::Muted(t) | ModalItem::Alert(t) => long(t),
                ModalItem::Field { label, .. } => long(label),
                ModalItem::Image { url, .. } => long(url),
                ModalItem::Row {
                    title, detail, tag, ..
                } => long(title) || long(detail) || long(tag),
                ModalItem::Choice { label, options, .. } => {
                    long(label) || options.len() > MAX_PARTS || options.iter().any(|o| long(o))
                }
                ModalItem::Entry {
                    action,
                    label,
                    icon,
                    ..
                } => long(action) || long(label) || icon.as_deref().is_some_and(long),
                ModalItem::Flag {
                    label, info, note, ..
                } => {
                    long(label)
                        || info.as_deref().is_some_and(long)
                        || note.as_deref().is_some_and(long)
                }
            });
        if texts_long {
            return Err(ModalError::TooLong);
        }
        let side = |n: u32| (1..=MAX_IMAGE_SIDE).contains(&n);
        let bad_url = |url: &str| !url.starts_with("https://") || url.len() <= "https://".len();
        let bad_image = items().any(|item| match item {
            ModalItem::Image { url, width, height } => {
                bad_url(url) || !side(*width) || !side(*height)
            }
            ModalItem::Entry {
                icon: Some(url), ..
            } => bad_url(url),
            _ => false,
        });
        if bad_image {
            return Err(ModalError::BadImage);
        }
        let mut fields = std::collections::HashSet::new();
        for item in items() {
            if let ModalItem::Field { id, .. } = item
                && !fields.insert(id.as_str())
            {
                return Err(ModalError::Duplicate(id.clone()));
            }
        }
        let mut buttons = std::collections::HashSet::new();
        for button in &self.buttons {
            if !buttons.insert(button.id.as_str()) {
                return Err(ModalError::Duplicate(button.id.clone()));
            }
        }
        Ok(())
    }
}

/// How a modal was closed, as [`UiEvent::ModalClosed`](crate::UiEvent::ModalClosed) says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CloseReason {
    /// The user pressed Escape.
    Escape,
    /// The user clicked outside the modal.
    Outside,
    /// The user clicked one of its buttons (after its `ModalAction`).
    Button,
    /// Another modal with the same id replaced it.
    Replaced,
}

impl CloseReason {
    pub const ALL: [CloseReason; 4] = [
        CloseReason::Escape,
        CloseReason::Outside,
        CloseReason::Button,
        CloseReason::Replaced,
    ];

    /// The stable name in an event's payload.
    pub fn name(self) -> &'static str {
        match self {
            CloseReason::Escape => "escape",
            CloseReason::Outside => "outside",
            CloseReason::Button => "button",
            CloseReason::Replaced => "replaced",
        }
    }

    pub fn from_name(name: &str) -> Option<CloseReason> {
        CloseReason::ALL.into_iter().find(|r| r.name() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_built_modal_passes_its_check() {
        let modal = Modal::new("raw", "Raw message")
            .text("hello")
            .field("note", "Note")
            .button(ModalButton::new("copy", "Copy").keep_open())
            .button(ModalButton::new("close", "Close").tone(ButtonTone::Primary));
        assert_eq!(modal.check(), Ok(()));
        assert!(modal.buttons[0].keep_open && !modal.buttons[1].keep_open);
    }

    #[test]
    fn a_modal_that_is_empty_of_id_too_big_or_duplicated_is_refused() {
        assert_eq!(Modal::new("", "t").check(), Err(ModalError::NoId));
        let mut many = Modal::new("a", "t");
        for i in 0..=MAX_PARTS {
            many = many.text(i.to_string());
        }
        assert_eq!(many.check(), Err(ModalError::TooMany));
        let long = Modal::new("a", "x".repeat(MAX_TEXT + 1));
        assert_eq!(long.check(), Err(ModalError::TooLong));
        let fields = Modal::new("a", "t").field("f", "1").field("f", "2");
        assert_eq!(fields.check(), Err(ModalError::Duplicate("f".into())));
        let buttons = Modal::new("a", "t")
            .button(ModalButton::new("b", "1"))
            .button(ModalButton::new("b", "2"));
        assert_eq!(buttons.check(), Err(ModalError::Duplicate("b".into())));
    }

    #[test]
    fn close_reasons_keep_their_names() {
        for reason in CloseReason::ALL {
            assert_eq!(CloseReason::from_name(reason.name()), Some(reason));
        }
        assert_eq!(CloseReason::from_name("timeout"), None);
    }

    #[test]
    fn an_image_must_be_https_and_of_a_bounded_size() {
        let ok = Modal::new("m", "t").image("https://cdn.discordapp.com/a.png", 64, 64);
        assert_eq!(ok.check(), Ok(()));
        for (url, w, h) in [
            ("http://cdn.discordapp.com/a.png", 64, 64),
            ("https://", 64, 64),
            ("https://cdn.discordapp.com/a.png", 0, 64),
            ("https://cdn.discordapp.com/a.png", 64, MAX_IMAGE_SIDE + 1),
        ] {
            let bad = Modal::new("m", "t").image(url, w, h);
            assert_eq!(bad.check(), Err(ModalError::BadImage), "{url} {w}x{h}");
        }
    }

    fn entry(n: usize) -> ModalItem {
        ModalItem::Entry {
            action: format!("pick:{n}"),
            label: format!("role {n}"),
            color: Some(0xff0000),
            icon: None,
            selected: n == 0,
        }
    }

    fn flag(n: usize) -> ModalItem {
        ModalItem::Flag {
            label: format!("perm {n}"),
            state: Some(n.is_multiple_of(2)),
            info: Some(format!("info:{n}")),
            note: None,
        }
    }

    #[test]
    fn two_panes_hold_up_to_max_rows_lines_each_beside_the_parts() {
        let mut modal = Modal::new("m", "t").text("head");
        for n in 0..MAX_ROWS {
            modal = modal.with_side(entry(n)).with(flag(n));
        }
        assert_eq!(modal.check(), Ok(()));
        assert_eq!(
            modal.clone().with(flag(0)).check(),
            Err(ModalError::TooMany)
        );
        assert_eq!(
            modal.clone().with_side(entry(0)).check(),
            Err(ModalError::TooMany)
        );
        // Clicks are numbered side first, then body, only for what takes them.
        let actions = modal.item_actions();
        assert_eq!(actions.len(), 2 * MAX_ROWS);
        assert_eq!((actions[0], actions[MAX_ROWS]), ("pick:0", "info:0"));
        let quiet = ModalItem::Flag {
            label: "x".into(),
            state: None,
            info: None,
            note: Some("why".into()),
        };
        assert_eq!(quiet.click_action(), None);
        assert!(quiet.is_row() && !ModalItem::Text("t".into()).is_row());
    }

    #[test]
    fn a_side_pane_is_checked_as_the_body_is() {
        let long = Modal::new("m", "t").with_side(ModalItem::Text("x".repeat(MAX_TEXT + 1)));
        assert_eq!(long.check(), Err(ModalError::TooLong));
        let icon = |url: &str| {
            Modal::new("m", "t").with_side(ModalItem::Entry {
                action: "a".into(),
                label: "l".into(),
                color: None,
                icon: Some(url.into()),
                selected: false,
            })
        };
        assert_eq!(icon("https://cdn.discordapp.com/r.webp").check(), Ok(()));
        assert_eq!(icon("http://x/r.webp").check(), Err(ModalError::BadImage));
        let fields = Modal::new("m", "t")
            .field("f", "1")
            .with_side(ModalItem::Field {
                id: "f".into(),
                label: "2".into(),
            });
        assert_eq!(fields.check(), Err(ModalError::Duplicate("f".into())));
    }
}
