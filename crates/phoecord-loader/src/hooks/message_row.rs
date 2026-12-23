//! MessageLogger's hook on the message row (task 2.3.4), on the view-render wrap of 2.3.10: after
//! `RowView`'s render, the row of a deleted or edited message is marked through the shared
//! [`Builders::mark`]. The hook does not touch the message's text.
//!
//! A deleted message's element is struck through and dimmed, with "Deleted" after it. An edited
//! one gets "Edited". What the message said before ([`Accessory::earlier`], in the user's
//! language) is invisible until the pointer is over the row; it keeps its room meanwhile, as a
//! hover cannot change layout. Without the style functions ([`Builders::styling`]) nothing is
//! struck through and every line is always shown. While the hook is on, the `message_logger`
//! plugin leaves the message's text alone (`Marks::show_in_rows`).
//!
//! **Translate** (2.4.9) has a hook of its own on the same render, [`TranslationRowHook`]: for a
//! message the `translate` plugin keeps something for, [`translation::lines`] go under the row's
//! element as unstyled text, through [`Builders::append`]. Vencord's "Dismiss" is not drawn:
//! nothing can be clicked. A new translation shows when the client next draws the row.
//!
//! The id's offset is from the private recon note `re-2-3-10-render-abi-2026-11-29.md`, "Live
//! read" (build 0.1.0.2208). A row whose id does not look like a snowflake, or whose element
//! does not look like one, is left as the client drew it. Not run live (2.5.1); only the offset
//! was read live, for the note.

use crate::found::View;
use crate::hooks::abi::Memory;
use crate::hooks::element::{Builders, Child, Marking, intern};
use crate::hooks::view_wrap::{RenderCall, ViewHook, ViewHooks};
use crate::ui::context_menu::plausible_snowflake;
use crate::ui::message_logger::{Accessory, MessageState};
use crate::ui::translation;
use phoecord_i18n::Localizer;
use phoecord_plugins::translate::MessageTranslation;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Where `RowView` (the view, [`RenderCall::state`]) keeps its message's id, a `u64`:
/// `re-2-3-10-render-abi-2026-11-29.md`, "Live read" (checked against "Copy Message ID" on
/// 0.1.0.2208). Not checked on server-channel rows.
pub const ROW_MESSAGE_ID: usize = 0x88;

/// The offset [`row_message`] reads, 0 when no row's id is known on this build: what
/// [`configure`] chose. 0.1.0.x and Linux keep [`ROW_MESSAGE_ID`].
static ROW_ID: AtomicUsize = AtomicUsize::new(ROW_MESSAGE_ID);

/// The id of the message the row at `view` draws; `None` when it cannot be read, does not look
/// like a snowflake or no row's id is known on this build.
pub fn row_message(memory: &impl Memory, view: usize) -> Option<u64> {
    let offset = ROW_ID.load(Ordering::Acquire);
    if offset == 0 {
        return None;
    }
    let id = memory.word(view.checked_add(offset)?)? as u64;
    plausible_snowflake(id).then_some(id)
}

/// Which render the message row hooks wrap on this build, and where they read its message id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowTarget {
    /// `RowView`'s render, the id at [`ROW_MESSAGE_ID`] (read live on 0.1.0.2208; 0.1.0.2498).
    RowView,
    /// The reference mod `MessageRow::render` found structurally (2.0.x): the id at its row's offset,
    /// the window and the app at the arguments it names.
    Structural(phoecord_sigs::table::MessageRowLayout),
    /// No row's id is known: the row hooks draw nothing (MessageLogger writes into the text).
    Off(String),
}

/// The builds whose `RowView` id offset was read live.
const ROW_VIEW_BUILDS: &[&str] = &["0.1.0.2208", "0.1.0.2498"];

/// Chooses the row target for `build` from what the structural locators decoded (`row`), and
/// makes [`row_message`] read its offset. The argument indexes are the running ISA's (the
/// locator reads them per ABI): Win64's on Windows, System V's on Linux.
pub fn configure(
    build: Option<&str>,
    row: Option<Result<phoecord_sigs::table::MessageRowLayout, String>>,
) -> RowTarget {
    let target = choose(build, row);
    ROW_ID.store(
        match &target {
            RowTarget::RowView => ROW_MESSAGE_ID,
            RowTarget::Structural(layout) => layout.id,
            RowTarget::Off(_) => 0,
        },
        Ordering::Release,
    );
    target
}

/// [`configure`]'s choice, without making it.
pub fn choose(
    build: Option<&str>,
    row: Option<Result<phoecord_sigs::table::MessageRowLayout, String>>,
) -> RowTarget {
    match (build, row) {
        (Some(b), _) if ROW_VIEW_BUILDS.contains(&b) => RowTarget::RowView,
        (_, Some(Ok(layout))) if layout.id != 0 => RowTarget::Structural(layout),
        (_, Some(Err(why))) => RowTarget::Off(why),
        _ => RowTarget::Off("the message row was not decoded on this build".into()),
    }
}

/// Where the message's text starts in the reference mod 2.0.x row, in pixels from its left edge: Discord's
/// cozy layout, a 40 px avatar 16 px in and the text at 72 px, the same for a message under
/// another of its author's (live screenshot on 2.0.101321, 2026-12-13: what PhoeCord drew under
/// the message sat at the row's left edge).
pub const ROW_TEXT_COLUMN: f32 = 72.0;

/// Where the message's text starts in the row the hooks wrap on this build: `0.0` where it is
/// not known or the row is `RowView`'s, whose lines were drawn as they are.
pub fn text_column() -> f32 {
    match ROW_ID.load(Ordering::Acquire) {
        0 | ROW_MESSAGE_ID => 0.0,
        _ => ROW_TEXT_COLUMN,
    }
}

/// Whether the row hooks can tell which message a row draws on this build.
pub fn rows_known() -> bool {
    ROW_ID.load(Ordering::Acquire) != 0
}

/// What the built-in `message_logger` shows about a message.
pub fn logged(id: u64) -> Option<MessageState> {
    let mark = phoecord_plugins::message_logger::shared_marks().get(id)?;
    Some(MessageState {
        deleted: mark.deleted,
        history: mark.history.into_iter().map(|v| v.content).collect(),
    })
}

/// What the built-in `translate` keeps for a message.
pub fn translated(id: u64) -> Option<MessageTranslation> {
    phoecord_plugins::translate::shared_translations().get(id)
}

/// The translation accessory on [`View::MessageRow`]. `translations` is what goes under a
/// message.
pub struct TranslationRowHook<M, T> {
    memory: M,
    builders: Builders,
    strings: Localizer,
    translations: T,
}

impl<M, T> TranslationRowHook<M, T>
where
    M: Memory + Send + Sync + 'static,
    T: Fn(u64) -> Option<MessageTranslation> + Send + Sync + 'static,
{
    /// # Safety
    /// As [`MessageRowHook::new`].
    pub unsafe fn new(memory: M, builders: Builders, strings: Localizer, translations: T) -> Self {
        TranslationRowHook {
            memory,
            builders,
            strings,
            translations,
        }
    }
}

impl<M, T> ViewHook for TranslationRowHook<M, T>
where
    M: Memory + Send + Sync + 'static,
    T: Fn(u64) -> Option<MessageTranslation> + Send + Sync + 'static,
{
    fn after(&self, call: &RenderCall) {
        let Some(id) = row_message(&self.memory, call.state) else {
            return;
        };
        let Some(shown) = (self.translations)(id) else {
            return;
        };
        // A line the bounded string store has no room for is left out.
        let lines: Vec<Child> = translation::lines(&shown, &self.strings)
            .iter()
            .filter_map(|line| intern(line))
            .map(Child::Text)
            .collect();
        // SAFETY: what `new` requires of the builders and of when this runs. A refusal leaves
        // the row as it was.
        let _ = unsafe { self.builders.append(&self.memory, call.out, &lines) };
    }
}

/// Registers the translation accessory for every render of the message row. Add it after
/// [`add`], so the marks of a logged message stay inside the row.
///
/// # Safety
/// As [`add`].
pub unsafe fn add_translations<M, T>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    strings: Localizer,
    translations: T,
) where
    M: Memory + Send + Sync + 'static,
    T: Fn(u64) -> Option<MessageTranslation> + Send + Sync + 'static,
{
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { TranslationRowHook::new(memory, builders, strings, translations) };
    hooks.add(View::MessageRow, hook);
}

/// The [`ViewHook`] of [`View::MessageRow`]. `states` is what is logged about a message.
pub struct MessageRowHook<M, S> {
    memory: M,
    builders: Builders,
    strings: Localizer,
    states: S,
}

impl<M, S> MessageRowHook<M, S>
where
    M: Memory + Send + Sync + 'static,
    S: Fn(u64) -> Option<MessageState> + Send + Sync + 'static,
{
    /// # Safety
    /// `builders` must be the client's own functions (or stand-ins with their effects), and the
    /// hook's `after` may run only right after `RowView`'s render, on the thread that drew it,
    /// with the [`RenderCall::out`] that render wrote.
    pub unsafe fn new(memory: M, builders: Builders, strings: Localizer, states: S) -> Self {
        MessageRowHook {
            memory,
            builders,
            strings,
            states,
        }
    }
}

impl<M, S> ViewHook for MessageRowHook<M, S>
where
    M: Memory + Send + Sync + 'static,
    S: Fn(u64) -> Option<MessageState> + Send + Sync + 'static,
{
    fn after(&self, call: &RenderCall) {
        let Some(id) = row_message(&self.memory, call.state) else {
            return;
        };
        let Some(accessory) = (self.states)(id).and_then(|state| Accessory::for_message(&state))
        else {
            return;
        };
        // A line the bounded string store has no room for is left out.
        let text = |line: &str| intern(line).map(Child::Text);
        let label: Vec<Child> = text(&accessory.label(&self.strings)).into_iter().collect();
        let earlier: Vec<Child> = accessory
            .earlier(&self.strings)
            .iter()
            .filter_map(|line| text(line))
            .collect();
        let marking = Marking {
            struck: matches!(accessory, Accessory::Deleted { .. }),
            lines: &label,
            on_hover: &earlier,
        };
        // SAFETY: what `new` requires of the builders and of when this runs. A refusal (no
        // element at `out`, no text element) leaves the row as the client drew it.
        let marked = unsafe { self.builders.mark(&self.memory, call.out, &marking) };
        #[cfg(not(test))]
        if marking.struck {
            say_first_deleted_row(id, &marked);
        }
        let _ = marked;
    }
}

/// Says once per launch how the first row of a deleted message was drawn (MessageLogger), so a
/// report of messages that "just vanish" shows whether a row drew one.
#[cfg(not(test))]
fn say_first_deleted_row<T, E: std::fmt::Debug>(id: u64, marked: &Result<T, E>) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, Ordering::Relaxed) {
        crate::log::Logger::from_env().log(&match marked {
            Ok(_) => {
                format!("message rows: first deleted message drawn red (message {id}; said once)")
            }
            Err(e) => format!(
                "message rows: first deleted message not marked ({e:?}; message {id}; said once)"
            ),
        });
    }
}

/// Registers the hook for every render of the message row.
///
/// # Safety
/// As [`MessageRowHook::new`]; the registry must run it on `RowView`'s render.
pub unsafe fn add<M, S>(
    hooks: &mut ViewHooks,
    memory: M,
    builders: Builders,
    strings: Localizer,
    states: S,
) where
    M: Memory + Send + Sync + 'static,
    S: Fn(u64) -> Option<MessageState> + Send + Sync + 'static,
{
    // SAFETY: forwarded from the caller's contract.
    let hook = unsafe { MessageRowHook::new(memory, builders, strings, states) };
    hooks.add(View::MessageRow, hook);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hooks::element::{HOVER_GROUP, stand_in};
    use std::collections::HashMap;

    const STATE: usize = 0x5000;
    /// A snowflake of late 2026.
    const ID: u64 = 1_576_002_719_922_262_037;
    const ORIGINAL: [u64; 4] = [0x11, 0x22, 0x33, 0];

    /// Stand-in client memory: words at addresses, everything else unreadable.
    #[derive(Default)]
    struct Words(HashMap<usize, u64>);

    impl Memory for Words {
        fn read(&self, addr: usize, buf: &mut [u8]) -> bool {
            buf.chunks_mut(8).enumerate().all(|(i, chunk)| {
                self.0.get(&(addr + i * 8)).is_some_and(|word| {
                    chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
                    true
                })
            })
        }
    }

    /// The memory of a row of message `id` whose render left `ORIGINAL` at `out`.
    fn row(id: u64, out: usize) -> Words {
        let mut words = Words::default();
        words.0.insert(STATE + ROW_MESSAGE_ID, id);
        for (i, word) in ORIGINAL.into_iter().enumerate() {
            words.0.insert(out + i * 8, word);
        }
        words
    }

    fn deleted(id: u64) -> Option<MessageState> {
        (id == ID).then(|| MessageState {
            deleted: true,
            history: Vec::new(),
        })
    }

    fn edited(id: u64) -> Option<MessageState> {
        (id == ID).then(|| MessageState {
            deleted: false,
            history: vec!["before".into()],
        })
    }

    /// Runs the hook after a render that left `ORIGINAL`, over the memory `memory` makes for
    /// that output. Returns the output's address and what it holds afterwards.
    fn run(
        memory: impl FnOnce(usize) -> Words,
        states: fn(u64) -> Option<MessageState>,
    ) -> (usize, [u64; 4]) {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let call = RenderCall {
            view: View::MessageRow,
            out: at,
            window: 0,
            state: STATE,
            cx: 0,
        };
        stand_in::take();
        // SAFETY: the builders are the stand-ins and `call.out` is four writable words.
        let hook = unsafe {
            MessageRowHook::new(memory(at), stand_in::BUILDERS, Localizer::new("en"), states)
        };
        hook.after(&call);
        (at, out)
    }

    #[test]
    fn it_registers_on_the_message_row_only() {
        let mut hooks = ViewHooks::new();
        // SAFETY: the builders are the stand-ins, and nothing runs the hook.
        unsafe {
            add(
                &mut hooks,
                Words::default(),
                stand_in::BUILDERS,
                Localizer::new("en"),
                deleted,
            )
        };
        assert_eq!(hooks.views(), [View::MessageRow]);
    }

    #[test]
    fn the_rows_message_id_is_read_only_when_it_looks_like_one() {
        assert_eq!(row_message(&row(ID, 0x9000), STATE), Some(ID));
        assert_eq!(row_message(&row(7, 0x9000), STATE), None);
        assert_eq!(row_message(&Words::default(), STATE), None);
    }

    /// The text of each `Call::Text`, in the order made.
    fn written(calls: &[stand_in::Call]) -> Vec<String> {
        calls
            .iter()
            .filter_map(|call| match call {
                stand_in::Call::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_deleted_messages_row_is_struck_through_and_labelled() {
        stand_in::take_looks();
        let (_, out) = run(|at| row(ID, at), deleted);
        assert_ne!(out, ORIGINAL);
        assert_eq!(written(&stand_in::take()), ["Deleted"]);
        let looks = stand_in::take_looks();
        assert_eq!(looks.iter().filter(|look| look.struck).count(), 1);
        assert!(looks.iter().all(|look| look.group_hover.is_none()));
    }

    #[test]
    fn an_edited_messages_row_shows_its_history_on_hover_only() {
        stand_in::take_looks();
        let (_, out) = run(|at| row(ID, at), edited);
        assert_ne!(out, ORIGINAL);
        assert_eq!(written(&stand_in::take()), ["Edited", "Was: before"]);
        let looks = stand_in::take_looks();
        assert!(looks.iter().all(|look| !look.struck));
        let [hidden, root] = &looks[..] else {
            panic!("two divs: {looks:?}");
        };
        assert_eq!(hidden.opacity, Some(0.0));
        assert!(hidden.group_hover.is_some());
        assert_eq!(root.group.as_deref(), Some(HOVER_GROUP));
    }

    /// As `run`, for the translation accessory in Russian.
    fn run_translation(
        translations: fn(u64) -> Option<MessageTranslation>,
    ) -> ([u64; 4], Vec<stand_in::Call>) {
        let mut out = ORIGINAL;
        let at = (&raw mut out) as usize;
        let call = RenderCall {
            view: View::MessageRow,
            out: at,
            window: 0,
            state: STATE,
            cx: 0,
        };
        stand_in::take();
        // SAFETY: the builders are the stand-ins and `call.out` is four writable words.
        let hook = unsafe {
            TranslationRowHook::new(
                row(ID, at),
                stand_in::BUILDERS,
                Localizer::new("ru"),
                translations,
            )
        };
        hook.after(&call);
        (out, stand_in::take())
    }

    #[test]
    fn a_translated_message_gets_its_translation_under_the_row() {
        let (out, calls) = run_translation(|id| {
            (id == ID).then(|| MessageTranslation::Translated {
                native: false,
                text: "Привет".into(),
                source_language: "German".into(),
            })
        });
        assert_ne!(out, ORIGINAL);
        assert_eq!(written(&calls), ["Привет", "Переведено с языка: German"]);
    }

    #[test]
    fn a_row_without_a_translation_is_left_alone() {
        let (out, calls) = run_translation(|_| None);
        assert_eq!(out, ORIGINAL);
        assert!(calls.is_empty());
    }

    #[test]
    fn a_row_without_a_marked_message_is_left_alone() {
        let cases: [fn(usize) -> Words; 3] = [
            |at| row(ID + 1, at), // nothing logged about it
            |at| row(7, at),      // no snowflake where the id is
            |_| Words::default(), // nothing readable
        ];
        for memory in cases {
            let (_, out) = run(memory, deleted);
            assert_eq!(out, ORIGINAL);
            assert!(stand_in::take().is_empty(), "no client function is called");
        }
    }

    #[test]
    fn the_row_target_is_rowview_on_the_old_builds_and_the_structural_row_on_2_0() {
        use phoecord_sigs::table::MessageRowLayout;
        let stable = MessageRowLayout {
            render: 0x0e46_4865,
            id: 0x7d0,
            window: 9,
            app: 10,
            rc: 0x7b8,
            value: 0x10,
            message_id: 0x1e8,
        };
        assert_eq!(
            choose(Some("0.1.0.2208"), Some(Ok(stable))),
            RowTarget::RowView
        );
        assert_eq!(
            choose(Some("2.0.101321"), Some(Ok(stable))),
            RowTarget::Structural(stable)
        );
        assert!(matches!(
            choose(Some("2.0.101321"), Some(Err("no helper".into()))),
            RowTarget::Off(why) if why == "no helper"
        ));
        assert!(matches!(choose(Some("2.0.1"), None), RowTarget::Off(_)));
    }
}
