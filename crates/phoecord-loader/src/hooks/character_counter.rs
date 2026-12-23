//! CharacterCounter (task P.29; Vencord: CharacterCounter): a small muted "152/2000" in the chat
//! input's button row, left of the buttons (pinned over the composer where that row is not
//! hooked, [`Builders::overlay`]), coloured as the count nears the limit.
//!
//! The text is the composer editor's own, read from the client's memory with no call into the
//! client ([`DraftReader`]: the editor's `RichTextState` found through the window's input handler
//! and the composer view, read by its id after every frame). The limit is the tier's
//! ([`phoecord_plugins::character_counter::limit_for`]).
//!
//! The count is drawn as pieces of fixed strings (one per digit and the slash) in a flex row,
//! like the call timer's time, because a text element's string is never freed. Each render asks
//! for the next one a third of a second on ([`Frames::request_in`]), so the count follows typing
//! even when the client does not redraw the composer for every key. Without the style layout the
//! pieces would stack, so then nothing is drawn.
//!
//! Off for the rest of the run, with its reason in the log, when a target is missing (the
//! builders, or the style layout).

use crate::hooks::abi::Memory;
use crate::hooks::composer_probe::{ComposerDump, ComposerProbe, ComposerTargeted};
use crate::hooks::element::{
    Block, Builders, Child, ElementError, Placement, holds_element, holds_nothing,
};
use crate::hooks::frames::{Frames, has_come, now_ms};
use crate::hooks::guard::LogFn;
use crate::hooks::input::Inputs;
use crate::hooks::input_handler::{Draft, DraftReader, Slot, entity_slot};
use crate::hooks::style::{Align, Direction, Edges, Hsla, Length, Style};
use crate::hooks::view_wrap::{RenderCall, ViewHook};
use phoecord_plugins::character_counter::{Counter, Tone};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The counter row's element ID (element rules: `#phoecord-char-counter`).
const ID: &str = "phoecord-char-counter";

/// How soon the composer is asked to render again.
const REFRESH: Duration = Duration::from_millis(300);

/// Where the count is pinned over the composer when the client's button row is not hooked (the
/// row draws it otherwise): left of the client's first button, vertically centred on the row. The
/// places are the chat bar's ([`crate::hooks::chat_bar::placement`], at 100 % zoom); the text is
/// about 12 px high.
fn at() -> Placement {
    let gift_hidden = crate::hooks::chat_bar::GIFT_HIDDEN.load(Ordering::Relaxed);
    let row = crate::hooks::chat_bar::placement(gift_hidden);
    Placement {
        top: row.top + (32.0 - 12.0) / 2.0,
        right: row.right + 8.0,
        ..row
    }
}

static DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// The pieces of "`count`/`limit`".
pub fn pieces(count: usize, limit: usize) -> Vec<&'static str> {
    let digits = |n| {
        Counter::digits(n)
            .into_iter()
            .map(|d| DIGITS[usize::from(d)])
    };
    digits(count)
        .chain(std::iter::once("/"))
        .chain(digits(limit))
        .collect()
}

/// The colours: Discord's muted grey, yellow, orange and red.
fn colour(tone: Tone) -> Hsla {
    Hsla::rgb(
        match tone {
            Tone::Muted => 0x949ba4,
            Tone::Yellow => 0xf0b232,
            Tone::Orange => 0xf57a31,
            Tone::Red => 0xf23f42,
        },
        1.0,
    )
}

fn row_style(tone: Tone) -> Style {
    Style {
        flex: Some(Direction::Row),
        align: Some(Align::Center),
        height: Some(Length::Px(16.0)),
        text_size: Some(12.0),
        text_color: Some(colour(tone)),
        ..Style::default()
    }
}

/// What the count in the client's button row shows (count, limit, tone); `None`: nothing.
static SHOWN: Mutex<Option<(usize, usize, Tone)>> = Mutex::new(None);
/// When the button row's render last ran ([`now_ms`], 0 never): while it does, the count is drawn
/// there, left of the buttons and as high as they are, and not pinned over the composer.
static ROW_SEEN: AtomicU32 = AtomicU32::new(0);
/// How long after its last render the button row still counts as drawing the count.
const ROW_STALE_MS: u32 = 2000;

fn row_active() -> bool {
    let seen = ROW_SEEN.load(Ordering::Acquire);
    seen != 0 && !has_come(now_ms(), seen.wrapping_add(ROW_STALE_MS))
}

/// Sets what the row shows; whether that is not what it showed.
fn show(value: Option<(usize, usize, Tone)>) -> bool {
    match SHOWN.lock() {
        Ok(mut shown) => std::mem::replace(&mut *shown, value) != value,
        Err(_) => false,
    }
}

/// The composer's entity, from its last render: what a changed draft notifies (the button row is
/// drawn inside the composer's render, and sees what the composer's hook worked out in the
/// render before).
static COMPOSER_ENTITY: AtomicU64 = AtomicU64::new(0);

/// The count's block in the button row: the same pieces, with a gap before the buttons.
fn row_style_in_row(tone: Tone) -> Style {
    Style {
        margin: Some(Edges {
            right: 8.0,
            ..Edges::default()
        }),
        ..row_style(tone)
    }
}

/// The count's element for the chat bar's row ([`crate::hooks::chat_bar::set_lead`]): built anew
/// each draw from [`SHOWN`], `None` when there is nothing to show.
pub fn lead(builders: Builders) -> crate::hooks::chat_bar::Lead {
    std::sync::Arc::new(move || {
        let (count, limit, tone) = SHOWN.lock().ok().and_then(|s| *s)?;
        let children: Vec<Child> = pieces(count, limit).into_iter().map(Child::Text).collect();
        let block = Block {
            style: Style {
                shrink: Some(0.0),
                ..row_style(tone)
            },
            children: &children,
            ..Block::default()
        };
        // SAFETY: called by the chat bar's hook right after the button row's render, on the
        // client's UI thread; the block is used once, in its row.
        match unsafe { builders.block(&block) } {
            Ok(built) if built.styled => Some(built.element),
            _ => None,
        }
    })
}

/// The count in the client's button row ([`View::ComposerButtons`]), drawn left of the buttons
/// (and of the chat bar), as high as they are, what the composer's hook last worked out
/// ([`SHOWN`]). It is drawn inside the composer's render, so the composer's hook and the draft
/// fetch ask for the renders that bring it up to date.
pub struct CounterRow<M> {
    memory: M,
    builders: Builders,
    log: LogFn,
    drawn: AtomicBool,
}

impl<M: Memory + Send + Sync + 'static> CounterRow<M> {
    /// # Safety
    /// `builders` and `frames` are the client's own, and the hook goes on the button row's render
    /// only.
    pub unsafe fn new(memory: M, builders: Builders, log: LogFn) -> Self {
        CounterRow {
            memory,
            builders,
            log,
            drawn: AtomicBool::new(false),
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for CounterRow<M> {
    fn after(&self, call: &RenderCall) {
        ROW_SEEN.store(now_ms().max(1), Ordering::Release);
        // The chat bar's hook (which runs first) put the count at the head of its own row.
        if crate::hooks::chat_bar::LEAD_TAKEN.swap(false, Ordering::AcqRel) {
            return;
        }
        let shown = SHOWN.lock().ok().and_then(|s| *s);
        let Some((count, limit, tone)) = shown else {
            return;
        };
        if !holds_element(&self.memory, call.out) && !holds_nothing(&self.memory, call.out) {
            return;
        }
        let children: Vec<Child> = pieces(count, limit).into_iter().map(Child::Text).collect();
        let block = Block {
            style: row_style_in_row(tone),
            children: &children,
            ..Block::default()
        };
        // SAFETY: the contract of `new`: this runs right after the button row's render, on the
        // client's UI thread; the block is used once, right here.
        let drawn = unsafe {
            match self.builders.block(&block) {
                Ok(built) if built.styled => {
                    self.builders
                        .beside(&self.memory, call.out, &[built.element], 0.0)
                }
                Ok(_) => return,
                Err(e) => Err(e),
            }
        };
        match drawn {
            Ok(true) => {
                if !self.drawn.swap(true, Ordering::AcqRel) {
                    (self.log)("character counter: drawn in the button row (left of the buttons)");
                }
            }
            Ok(false) => {}
            Err(e) => {
                if !self.drawn.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!(
                        "character counter: nothing added to the button row: {e:?}"
                    ));
                }
            }
        }
    }
}

/// The draft, read from memory by [`DraftReader`]: the render lets it check the composer view
/// ([`Fetcher::prepare`]) and takes the last text read ([`Fetcher::take_result`]); the text is
/// read after frames ([`spawn_fetch`]). Nothing here calls client code.
pub struct Fetcher {
    reader: Mutex<Option<DraftReader>>,
    /// The last draft read; `None`: nothing to show.
    text: Mutex<Option<String>>,
    /// When the render last let the reader check the view, and the text was last read
    /// ([`now_ms`], 0 never).
    prepared: AtomicU32,
    fetched: AtomicU32,
    /// The composer's entity ([`Fetcher::set_composer`]), 0 until it was drawn.
    composer: AtomicU64,
}

/// How often the composer view is looked at, and the draft read (memory reads only).
const PREPARE_EVERY: u32 = 1000;
const FETCH_EVERY: u32 = 50;

impl Fetcher {
    pub(crate) fn new(reader: Option<DraftReader>) -> Self {
        Fetcher {
            reader: Mutex::new(reader),
            text: Mutex::new(None),
            prepared: AtomicU32::new(0),
            fetched: AtomicU32::new(0),
            composer: AtomicU64::new(0),
        }
    }

    /// The composer's entity, from its draw: [`Self::read`] checks an editor against it without
    /// waiting for its next draw.
    pub(crate) fn set_composer(&self, entity: u64) {
        self.composer.store(entity, Ordering::Release);
    }

    pub(crate) fn describe(&self) -> String {
        self.reader
            .lock()
            .ok()
            .and_then(|r| r.as_ref().map(|r| r.describe()))
            .unwrap_or_else(|| "no reader".to_owned())
    }

    /// Lets the reader check what the composer view `view` reaches (reads only).
    pub(crate) fn prepare(&self, mem: &dyn Memory, view: usize, app: usize, log: &LogFn) {
        let now = now_ms();
        let last = self.prepared.load(Ordering::Acquire);
        if last != 0 && !has_come(now, last.wrapping_add(PREPARE_EVERY)) {
            return;
        }
        self.prepared.store(now.max(1), Ordering::Release);
        if let Ok(mut reader) = self.reader.try_lock()
            && let Some(reader) = reader.as_mut()
        {
            reader.prepare(mem, view, app, log);
        }
    }

    /// Reads the draft after a frame, at most every `every` ms; whether the text shown changed.
    pub(crate) fn read(
        &self,
        mem: &dyn Memory,
        app: usize,
        window: usize,
        every: u32,
        log: &LogFn,
    ) -> bool {
        let now = now_ms();
        let last = self.fetched.load(Ordering::Acquire);
        if last != 0 && !has_come(now, last.wrapping_add(every)) {
            return false;
        }
        self.fetched.store(now.max(1), Ordering::Release);
        self.round(mem, app, window, false, log)
    }

    /// Reads the draft now, looking for the editor to the end when none is known: for a click.
    pub(crate) fn read_now(&self, mem: &dyn Memory, app: usize, window: usize, log: &LogFn) {
        self.round(mem, app, window, true, log);
    }

    fn round(&self, mem: &dyn Memory, app: usize, window: usize, hurry: bool, log: &LogFn) -> bool {
        let Ok(mut guard) = self.reader.try_lock() else {
            return false;
        };
        let Some(reader) = guard.as_mut() else {
            return false;
        };
        if hurry {
            reader.hurry();
        }
        let mut draft = reader.fetch(mem, app, window, log);
        let composer = self.composer.load(Ordering::Acquire) as usize;
        if draft == Draft::Nothing
            && let Slot::Live { state, .. } = entity_slot(mem, app, composer)
            && reader.check(mem, state, app, log)
        {
            draft = reader.fetch(mem, app, window, log);
        }
        drop(guard);
        self.store(draft)
    }

    /// Stores what a read gave; whether the text shown changed.
    pub(crate) fn store(&self, draft: Draft) -> bool {
        let new = match draft {
            Draft::Text(text) => Some(text),
            Draft::Nothing => None,
            Draft::Keep => return false,
        };
        self.text
            .lock()
            .is_ok_and(|mut t| std::mem::replace(&mut *t, new.clone()) != new)
    }

    /// The last draft read.
    pub(crate) fn take_result(&self) -> Option<String> {
        self.text.lock().ok().and_then(|t| t.clone())
    }
}

/// Registers the read on the watch chain ([`crate::hooks::frames::add_task`]): after a frame, at
/// most every [`FETCH_EVERY`] ms. It reads memory only; a changed draft notifies the composer so
/// it is drawn again.
pub fn spawn_fetch<M: Memory + Send + Sync + 'static>(
    fetcher: Arc<Fetcher>,
    memory: M,
    log: LogFn,
) {
    let ran = AtomicBool::new(false);
    crate::hooks::frames::add_task(move |app, window| {
        if !ran.swap(true, Ordering::AcqRel) {
            log("character counter: the draft is read after frames");
        }
        let changed = fetcher.read(&memory, app, window, FETCH_EVERY, &log);
        // A changed draft draws the composer again at once, outside any draw, whether or not
        // the composer's own refresh is running.
        let entity = COMPOSER_ENTITY.load(Ordering::Acquire);
        if changed && entity != 0 {
            // SAFETY: the watch chain runs after a frame on the client's UI thread with its
            // app; the id is the one the composer's render was given.
            unsafe { crate::hooks::frames::notify(app, entity) };
        }
    });
}

impl<M> CharacterCounterHook<M> {
    /// The fetcher of the draft, to register with [`spawn_fetch`].
    pub fn fetcher(&self) -> Arc<Fetcher> {
        self.handler.clone()
    }
}

/// What the hook reads: whether `colorEffects` is on and the account's tier.
pub struct Settings {
    pub effects: bool,
    pub tier: Box<dyn Fn() -> Option<i64> + Send + Sync>,
    /// Whether the plugin is still on (switched off on the settings page mid-run).
    pub enabled: Box<dyn Fn() -> bool + Send + Sync>,
}

/// The surface.
pub struct CharacterCounterHook<M> {
    memory: M,
    builders: Builders,
    frames: Option<Frames>,
    /// The client's text field functions: only the `PHOECORD_DEBUG_COMPOSER` probes use them.
    inputs: Option<Inputs>,
    /// `PHOECORD_DEBUG_COMPOSER`'s probe, when asked for.
    probe: Mutex<Option<ComposerProbe>>,
    /// `PHOECORD_DEBUG_COMPOSER`'s dump of the rich text state, when asked for.
    dump: Mutex<Option<ComposerDump>>,
    /// `PHOECORD_DEBUG_COMPOSER`'s targeted dump of the paths the marker was seen at.
    targeted: Mutex<Option<ComposerTargeted>>,
    /// The draft, read from memory.
    handler: Arc<Fetcher>,
    settings: Settings,
    log: LogFn,
    off: AtomicBool,
    drawn: AtomicBool,
    /// Renders seen, and the log lines about reading, so a quiet run still says where it is.
    renders: AtomicU32,
    asked_in_vain: AtomicBool,
    reads: AtomicU32,
    /// When the next frame is due ([`now_ms`]); 0 when none is pending.
    due: AtomicU32,
}

impl<M: Memory + Send + Sync + 'static> CharacterCounterHook<M> {
    /// # Safety
    /// `builders` (with text, styling and layout), `inputs` and `frames` must be the client's own
    /// functions, and the hook registered only on `ComposerView`'s render in that client.
    /// `reader` is the draft's reader (`None`: only text stored by a test is drawn).
    pub unsafe fn new(
        memory: M,
        builders: Builders,
        frames: Option<Frames>,
        inputs: Option<Inputs>,
        reader: Option<DraftReader>,
        settings: Settings,
        log: LogFn,
    ) -> Self {
        let frames_on = frames.is_some();
        let hook = CharacterCounterHook {
            memory,
            builders,
            frames,
            inputs,
            probe: Mutex::new(ComposerProbe::from_env()),
            dump: Mutex::new(ComposerDump::from_env()),
            targeted: Mutex::new(ComposerTargeted::from_env()),
            handler: Arc::new(Fetcher::new(reader)),
            settings,
            log,
            off: AtomicBool::new(false),
            drawn: AtomicBool::new(false),
            renders: AtomicU32::new(0),
            asked_in_vain: AtomicBool::new(false),
            reads: AtomicU32::new(0),
            due: AtomicU32::new(0),
        };
        (hook.log)(&format!(
            "character counter: on, waiting for the composer (frame requests: {})",
            if frames_on { "on" } else { "off" }
        ));
        hook
    }

    fn turn_off(&self, why: &str) {
        let _ = show(None);
        if !self.off.swap(true, Ordering::AcqRel) {
            (self.log)(&format!("character counter: off ({why})"));
        }
    }

    /// Sets what the button row shows; the row was drawn inside this render with what the render
    /// before set, so a change asks for one more render.
    fn show_now(&self, call: &RenderCall, value: Option<(usize, usize, Tone)>) {
        if show(value)
            && let Some(frames) = &self.frames
        {
            // SAFETY: the window and context of the render that is running now.
            let _ = unsafe { frames.request(&self.memory, call.window, call.cx) };
        }
    }

    fn ask_for_next_frame(&self, call: &RenderCall, every: Duration) {
        let Some(frames) = &self.frames else {
            return;
        };
        let now = now_ms();
        let due = self.due.load(Ordering::Acquire);
        if due != 0 && !has_come(now, due) {
            return;
        }
        let deadline = now.wrapping_add(every.as_millis() as u32).max(1);
        // SAFETY: the window and context of the render that is running now.
        match unsafe { frames.request_in(&self.memory, call.window, call.cx, every) } {
            Ok(_) => self.due.store(deadline, Ordering::Release),
            Err(e) => {
                if !self.asked_in_vain.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!(
                        "character counter: the next frame could not be asked for ({e:?}); \
                         the count moves only when the composer is drawn"
                    ));
                }
            }
        }
    }
}

impl<M: Memory + Send + Sync + 'static> ViewHook for CharacterCounterHook<M> {
    fn after(&self, call: &RenderCall) {
        if let Some(inputs) = &self.inputs
            && let Ok(mut targeted) = self.targeted.lock()
            && let Some(targeted) = targeted.as_mut()
            && let Some(app) = self.memory.word(call.cx)
        {
            self.ask_for_next_frame(call, crate::hooks::composer_probe::EVERY);
            // SAFETY: as for the probe below.
            unsafe {
                targeted.run(
                    inputs,
                    &self.memory,
                    (call.state, app, call.window),
                    &self.log,
                );
            }
        }
        if let Some(inputs) = &self.inputs
            && let Ok(mut dump) = self.dump.lock()
            && let Some(dump) = dump.as_mut()
            && let Some(app) = self.memory.word(call.cx)
        {
            self.ask_for_next_frame(call, crate::hooks::composer_probe::EVERY);
            // SAFETY: as for the probe below.
            unsafe {
                dump.run(
                    inputs,
                    &self.memory,
                    (call.state, app, call.window),
                    &self.log,
                );
            }
        }
        if let Some(inputs) = &self.inputs
            && let Ok(mut probe) = self.probe.lock()
            && let Some(probe) = probe.as_mut()
            && let Some(app) = self.memory.word(call.cx)
        {
            // Typing re-renders only the editor's entity, so the composer asks for its own render.
            self.ask_for_next_frame(call, crate::hooks::composer_probe::EVERY);
            // SAFETY: `new`'s contract: this runs right after `ComposerView`'s render, with that
            // render's arguments, and `inputs` are the client's own.
            unsafe {
                probe.run(
                    inputs,
                    &self.memory,
                    (call.state, app, call.window),
                    &self.log,
                );
            }
        }
        if self.off.load(Ordering::Acquire) || !(self.settings.enabled)() {
            let _ = show(None);
            return;
        }
        self.ask_for_next_frame(call, REFRESH);
        if let Some(entity) = crate::hooks::frames::entity_of(&self.memory, call.cx) {
            COMPOSER_ENTITY.store(entity, Ordering::Release);
            self.fetcher().set_composer(entity);
        }
        // The render's `&mut Context` starts with the `&mut App`.
        let Some(app) = self.memory.word(call.cx) else {
            return self.turn_off("the render's context is not readable");
        };
        let renders = self.renders.fetch_add(1, Ordering::AcqRel) + 1;
        if renders == 1 {
            (self.log)("character counter: first composer render");
        }
        if renders == 20 && !crate::hooks::frames::watching(now_ms()) {
            (self.log)("character counter: the frame watch is not running, the draft is not read");
        }
        // Reads only: the composer view is valid during its render.
        self.handler
            .prepare(&self.memory, call.state, app, &self.log);
        let Some(text) = self.handler.take_result() else {
            // A few lines, not one a render: where it stands while nothing is read.
            if matches!(renders, 2 | 5 | 20 | 100) {
                (self.log)(&format!(
                    "character counter: nothing to read yet ({}, renders {renders})",
                    self.handler.describe()
                ));
            }
            self.show_now(call, None);
            return;
        };
        if !text.is_empty() && self.reads.fetch_add(1, Ordering::AcqRel) == 0 {
            (self.log)(&format!(
                "character counter: first read, {} bytes ({})",
                text.len(),
                self.handler.describe()
            ));
        }
        let Some(counter) = Counter::of(&text, (self.settings.tier)(), self.settings.effects)
        else {
            self.show_now(call, None);
            return;
        };
        // The button row draws the count, left of the buttons, while its render runs.
        if row_active() {
            self.show_now(call, Some((counter.count, counter.limit, counter.tone)));
            if !self.drawn.swap(true, Ordering::AcqRel) {
                (self.log)("character counter: drawn (in the button row)");
            }
            return;
        }
        show(None);
        // Checked before anything is built: an element made for nothing would never be dropped.
        if !holds_element(&self.memory, call.out) {
            return self.turn_off("the render's output is not an element");
        }
        let children: Vec<Child> = pieces(counter.count, counter.limit)
            .into_iter()
            .map(Child::Text)
            .collect();
        let block = Block {
            style: row_style(counter.tone),
            children: &children,
            ..Block::default()
        };
        // SAFETY: as above; the row is used once, right here.
        let drawn = unsafe {
            match self.builders.block(&block) {
                Ok(built) if built.styled => {
                    self.builders
                        .overlay_named(&self.memory, call.out, &[built.element], at(), ID)
                }
                Ok(_) => return self.turn_off("the style layout is not in this client"),
                Err(e) => Err::<bool, ElementError>(e),
            }
        };
        match drawn {
            Ok(true) => {
                if !self.drawn.swap(true, Ordering::AcqRel) {
                    (self.log)(&format!(
                        "character counter: drawn over the composer ({})",
                        self.handler.describe()
                    ));
                }
            }
            Ok(false) => self.turn_off("the counter cannot be pinned in this client"),
            Err(e) => self.turn_off(&format!("nothing added: {e:?}")),
        }
    }
}

#[cfg(test)]
// Two tests run on Windows only (see below); their helpers are unused elsewhere.
#[cfg_attr(not(windows), allow(dead_code, unused_imports))]
mod tests {
    use super::*;
    use crate::found::View;
    use crate::hooks::element::stand_in;
    use crate::hooks::input::stand_in::All;
    use std::sync::{Arc, Mutex};

    fn call(cx: usize, out: usize) -> RenderCall {
        RenderCall {
            view: View::Composer,
            out,
            state: 0x5000,
            window: 0x11,
            cx,
        }
    }

    fn texts() -> Vec<String> {
        stand_in::take()
            .into_iter()
            .filter_map(|c| match c {
                stand_in::Call::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }

    /// A hook with no reader (the stand-in client has no image): the tests store the drafts a
    /// reader would.
    fn hook(
        builders: Builders,
        tier: Option<i64>,
    ) -> (CharacterCounterHook<All>, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let log: LogFn = Arc::new(move |line: &str| sink.lock().unwrap().push(line.into()));
        let settings = Settings {
            effects: true,
            tier: Box::new(move || tier),
            enabled: Box::new(|| true),
        };
        // SAFETY: stand-ins; nothing is registered in a client.
        let hook =
            unsafe { CharacterCounterHook::new(All, builders, None, None, None, settings, log) };
        (hook, lines)
    }

    #[test]
    fn the_hook_says_it_is_on_and_that_nothing_is_read_yet() {
        let app = Box::new([0xA99usize, 0]);
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let (hook, lines) = hook(stand_in::BUILDERS, Some(2));
        assert!(lines.lock().unwrap()[0].starts_with("character counter: on, waiting"));
        for _ in 0..2 {
            hook.after(&call(app.as_ptr() as usize, (&raw mut out) as usize));
        }
        let all = lines.lock().unwrap().join("\n");
        assert!(all.contains("first composer render"), "{all}");
        assert!(
            all.contains("nothing to read yet (no reader, renders 2)"),
            "{all}"
        );
        assert_eq!(out, [0x11, 0x22, 0x33, 0], "nothing is drawn");
    }

    #[test]
    fn a_read_that_keeps_leaves_the_draft_and_nothing_clears_it() {
        let fetcher = Fetcher::new(None);
        assert!(!fetcher.store(Draft::Keep));
        assert_eq!(fetcher.take_result(), None);
        assert!(fetcher.store(Draft::Text("ab".into())));
        assert!(
            !fetcher.store(Draft::Text("ab".into())),
            "the same text is no change"
        );
        assert!(!fetcher.store(Draft::Keep));
        assert_eq!(fetcher.take_result().as_deref(), Some("ab"));
        assert!(fetcher.store(Draft::Nothing));
        assert_eq!(fetcher.take_result(), None);
    }

    // The stand-in context is read through the Windows memory check; on Linux the loader's
    // readability check refuses stack stand-ins (CI ubuntu), and the hook only runs on Windows today.
    #[cfg(windows)]
    #[test]
    fn the_draft_read_is_drawn_as_digit_pieces_and_nothing_when_empty() {
        let app = Box::new([0xA99usize, 0]);
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let at = (&raw mut out) as usize;
        let (hook, lines) = hook(stand_in::BUILDERS, Some(2));
        let c = call(app.as_ptr() as usize, at);
        stand_in::take();
        hook.fetcher().store(Draft::Text(String::new()));
        hook.after(&c);
        assert!(texts().is_empty(), "an empty composer draws nothing");
        assert_eq!(out, [0x11, 0x22, 0x33, 0]);
        // "hé😀": 4 UTF-16 units, as Vencord counts.
        hook.fetcher().store(Draft::Text("h\u{e9}\u{1f600}".into()));
        hook.after(&c);
        assert_eq!(texts(), ["4", "/", "4", "0", "0", "0"]);
        assert_ne!(out, [0x11, 0x22, 0x33, 0]);
        let all = lines.lock().unwrap().join("\n");
        assert!(all.contains("drawn over the composer"), "{all}");
        assert!(all.contains("first read, 7 bytes"), "{all}");
    }

    #[test]
    fn pieces_spell_count_and_limit() {
        assert_eq!(pieces(152, 2000), ["1", "5", "2", "/", "2", "0", "0", "0"]);
        assert_eq!(pieces(4, 4000), ["4", "/", "4", "0", "0", "0"]);
    }

    // As above: the stand-in context is read through the Windows memory check.
    #[cfg(windows)]
    #[test]
    fn without_the_style_layout_nothing_is_drawn() {
        let app = Box::new([0xA99usize, 0]);
        let plain = Builders {
            layout: false,
            ..stand_in::BUILDERS
        };
        let mut out = [0x11u64, 0x22, 0x33, 0];
        let (hook, lines) = hook(plain, None);
        hook.fetcher().store(Draft::Text("x".into()));
        hook.after(&call(app.as_ptr() as usize, (&raw mut out) as usize));
        assert_eq!(out, [0x11, 0x22, 0x33, 0]);
        let all = lines.lock().unwrap().join("\n");
        assert!(all.contains("off (the style layout"), "{all}");
    }
}
