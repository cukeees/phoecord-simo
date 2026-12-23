//! The message box's draft for a plugin that asks for it on a click (PreviewMessage): the reader
//! CharacterCounter uses ([`super::input_handler::DraftReader`], memory reads only, nothing of
//! the client is called), without drawing anything.
//!
//! [`DraftWatch`] on `ComposerView`'s render lets the reader check which editor is the composer's;
//! the text is read after frames ([`watch`]) and [`current`] gives the last one. While the plugin
//! is off nothing is read and the last text is dropped. The text is never logged.

use crate::hooks::abi::Memory;
use crate::hooks::character_counter::Fetcher;
use crate::hooks::guard::LogFn;
use crate::hooks::input_handler::{Draft, DraftReader};
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// How often the draft is read at most, in milliseconds: often enough for a click after typing.
const EVERY: u32 = 150;

/// The app and the window of the last frame.
static APP: AtomicUsize = AtomicUsize::new(0);
static WINDOW: AtomicUsize = AtomicUsize::new(0);

static DRAFT: OnceLock<Arc<Fetcher>> = OnceLock::new();

/// The text in the message box now; `None` when it is empty, or when nothing reads it here.
pub fn current() -> Option<String> {
    text_of(DRAFT.get()?)
}

/// As [`current`], read at this moment. On the client's UI thread only.
pub fn now(memory: &dyn Memory, log: &LogFn) -> Option<String> {
    let fetcher = DRAFT.get()?;
    let (app, window) = (APP.load(Ordering::Acquire), WINDOW.load(Ordering::Acquire));
    if app != 0 && window != 0 {
        fetcher.read_now(memory, app, window, log);
    }
    text_of(fetcher)
}

/// What the reader knows, for the log; nothing of the text.
pub fn describe() -> String {
    DRAFT
        .get()
        .map_or_else(|| "no reader".to_owned(), |f| f.describe())
}

fn text_of(fetcher: &Fetcher) -> Option<String> {
    fetcher.take_result().filter(|t| !t.trim().is_empty())
}

/// Whether the plugin that asked for the draft is on now.
pub type Enabled = Arc<dyn Fn() -> bool + Send + Sync>;

/// On the composer's render: the reader checks the composer view it is drawn from.
pub struct DraftWatch<M> {
    memory: M,
    fetcher: Arc<Fetcher>,
    enabled: Enabled,
    log: LogFn,
}

impl<M: Memory + Send + Sync + 'static> ViewHook for DraftWatch<M> {
    fn after(&self, call: &RenderCall) {
        if !(self.enabled)() {
            return;
        }
        // The render's `&mut Context` starts with the `&mut App`.
        if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
            self.fetcher.set_composer(entity);
        }
        if let Some(app) = self.memory.word(call.cx) {
            self.fetcher
                .prepare(&self.memory, call.state, app, &self.log);
        }
    }
}

/// One round after a frame.
fn round(fetcher: &Fetcher, memory: &dyn Memory, at: (usize, usize), on: bool, log: &LogFn) {
    if on {
        fetcher.read(memory, at.0, at.1, EVERY, log);
    } else {
        fetcher.store(Draft::Nothing);
    }
}

/// Reads the draft with `reader` after frames while `enabled`, for [`current`]; the hook to
/// register on `ComposerView`'s render.
pub fn watch<M: Memory + Clone + Send + Sync + 'static>(
    memory: M,
    reader: DraftReader,
    enabled: Enabled,
    log: LogFn,
) -> DraftWatch<M> {
    let fetcher = DRAFT
        .get_or_init(|| Arc::new(Fetcher::new(Some(reader))))
        .clone();
    let hook = DraftWatch {
        memory: memory.clone(),
        fetcher: fetcher.clone(),
        enabled: enabled.clone(),
        log: log.clone(),
    };
    crate::hooks::frames::add_task(move |app, window| {
        APP.store(app, Ordering::Release);
        WINDOW.store(window, Ordering::Release);
        round(&fetcher, &memory, (app, window), enabled(), &log);
    });
    hook
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoMemory;

    impl Memory for NoMemory {
        fn read(&self, _: usize, _: &mut [u8]) -> bool {
            false
        }
    }

    #[test]
    fn only_a_text_with_something_in_it_is_a_draft() {
        let f = Fetcher::new(None);
        assert_eq!(text_of(&f), None);
        f.store(Draft::Text(" \n".into()));
        assert_eq!(text_of(&f), None);
        f.store(Draft::Text(" hi\n".into()));
        assert_eq!(text_of(&f).as_deref(), Some(" hi\n"), "kept as typed");
    }

    #[test]
    fn switched_off_nothing_is_read_and_the_last_text_goes() {
        let f = Fetcher::new(None);
        let log: LogFn = Arc::new(|_: &str| {});
        f.store(Draft::Text("hi".into()));
        round(&f, &NoMemory, (1, 1), true, &log);
        assert_eq!(text_of(&f).as_deref(), Some("hi"), "no reader: kept");
        round(&f, &NoMemory, (1, 1), false, &log);
        assert_eq!(text_of(&f), None);
    }
}
