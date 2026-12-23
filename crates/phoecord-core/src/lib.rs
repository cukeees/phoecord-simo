//! PhoeCord core: the shared value model and the Plugin API.
//!
//! Every other crate depends on this one and on nothing else of ours. It must stay small, free of
//! I/O (the exceptions: [`portable`] looks for `portable.txt` beside the executable, [`atomic`]
//! replaces a file) and stable: third-party plugins are built against the API defined in [`plugin`].

pub mod archived;
pub mod atomic;
pub mod client_link;
pub mod etf;
pub mod message_facts;
pub mod modal;
pub mod plugin;
pub mod portable;
pub mod route;
pub mod stall;
mod val;
pub mod verbose;

pub use modal::{
    ButtonTone, CloseReason, MAX_IMAGE_SIDE, MAX_ROWS, Modal, ModalButton, ModalError, ModalItem,
};
pub use plugin::{
    ChainHost, Event, EventKind, FilePart, FrameScript, Host, HostResponse, LOCAL_DELETE_EVENT,
    Layer, Manifest, MenuEntry, MenuKind, MenuWhen, MessageCommand, Plugin, SettingKind,
    SettingSpec, TIMER_EVENT, UiEvent, Verdict,
};
pub use val::Val;
