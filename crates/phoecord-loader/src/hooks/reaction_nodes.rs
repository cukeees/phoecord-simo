//! WhoReacted inside Phoenix's own reaction button. The component lives longer
//! than the message-row draw, so refresh the button entity, not the whole row.
//! The view supplies the message and key; its nested contents builder supplies
//! the live horizontal node, after the emoji and count but before any listeners.

use super::{
    ProcessMemory,
    frames::{self, Frames},
    guard::{Breaker, LogFn},
    node_image::Images,
    reactions::{REFRESH, Remote},
};
use crate::{hook::HookSet, log::Logger, ui::context_menu::plausible_snowflake};
use phoecord_plugins::{
    state::Bounded,
    who_reacted::{MAX_NAME, PLUGIN_ID, Shown, avatar_url},
};
use phoecord_sigs::locate::reaction_nodes::{DRAW, Layout};
use phoecord_transport::config::{Config, Paths};
use std::{
    cell::Cell,
    sync::{Arc, Mutex, OnceLock},
    time::Instant,
};

const SIDE: f32 = 16.;
type Render = unsafe extern "C-unwind" fn(usize, usize, usize, usize) -> usize;
type Contents = unsafe extern "C-unwind" fn(usize, usize) -> usize;

struct State {
    render: Render,
    contents: Contents,
    vtable: usize,
    layout: Layout,
    images: Images,
    frames: Frames,
    scheduled: Mutex<Bounded<u64, Instant>>,
    remote: Arc<Remote>,
    log: LogFn,
}

static STATE: OnceLock<State> = OnceLock::new();
static BREAKER: Breaker = Breaker::new(PLUGIN_ID);

struct Button {
    capture: usize,
    avatars: Vec<String>,
}

// Only the matching nested call can consume this, at most once. Restore an
// enclosing button even if a render unwinds or another view is rendered inside.
thread_local! { static BUTTON: Cell<Option<Button>> = const { Cell::new(None) }; }
struct Scope(Option<Button>);
impl Drop for Scope {
    fn drop(&mut self) {
        BUTTON.set(self.0.take());
    }
}

/// The key is the native element name, not the position of the reaction in the
/// message. No partial matches, super reactions or guesses based on the count.
fn emoji_key(key: &str, message: u64) -> Option<&str> {
    let key = key.strip_prefix("reaction-")?.strip_suffix("-n")?;
    let (id, emoji) = key.split_once('-')?;
    (id.parse::<u64>().ok()? == message && !emoji.is_empty()).then_some(emoji)
}

fn group<'a>(emoji: &str, shown: &'a [Shown]) -> Option<&'a Shown> {
    let mut matches = shown.iter().filter(|g| match g.emoji.id {
        None => g.emoji.name == emoji,
        Some(id) => emoji.parse::<u64>() == Ok(id),
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn key(capture: usize, layout: Layout) -> Option<String> {
    let mut text = [0u8; 24];
    if !ProcessMemory.read(capture.checked_add(layout.key())?, &mut text) {
        return None;
    }
    // SAFETY: decode only the local copy. Read any referenced bytes through the
    // process reader, including Arc strings where the first two words are counts.
    let (_, ptr, len) = unsafe { super::element_rules::path::shared_text(text.as_ptr()) }?;
    if len == 0 || len > MAX_NAME + 64 {
        return None;
    }
    let mut bytes = vec![0; len];
    ProcessMemory
        .read(ptr, &mut bytes)
        .then(|| String::from_utf8(bytes).ok())?
}

impl State {
    fn button(&self, view: usize) -> Option<(Button, bool)> {
        if crate::start::engine().is_some_and(|engine| !engine.cfg().is_enabled(PLUGIN_ID)) {
            return None;
        }
        let cell = ProcessMemory.word(view)?;
        if ProcessMemory.word(cell.checked_add(DRAW + 8)?)? != self.vtable {
            return None;
        }
        let capture = ProcessMemory
            .word(cell.checked_add(DRAW)?)?
            .checked_add(16)?;
        let message = ProcessMemory.word(capture.checked_add(self.layout.message())?)? as u64;
        if !plausible_snowflake(message) {
            return None;
        }
        let key = key(capture, self.layout)?;
        let emoji = emoji_key(&key, message)?;
        let (shown, waiting) = self.remote.show(message, Instant::now())?;
        let avatars = group(emoji, &shown)
            .into_iter()
            .flat_map(|g| &g.avatars)
            .map(|(id, hash)| avatar_url(*id, hash.as_deref()))
            .collect();
        Some((Button { capture, avatars }, waiting))
    }

    /// # Safety
    /// `window` and `cx` are the hosted view's live render arguments.
    unsafe fn refresh(&self, window: usize, cx: usize) {
        let Some(id) = frames::entity_of(&ProcessMemory, cx) else {
            return;
        };
        let now = Instant::now();
        let Ok(mut requests) = self.scheduled.try_lock() else {
            return;
        };
        if requests.get(&id).is_some_and(|&due| due > now) {
            return;
        }
        // SAFETY: this render is still on the UI thread with its own entity.
        if unsafe { self.frames.request_in(&ProcessMemory, window, cx, REFRESH) }.is_ok() {
            requests.insert(id, now + REFRESH);
        }
    }
}

unsafe extern "C-unwind" fn render(out: usize, view: usize, window: usize, cx: usize) -> usize {
    let state = STATE.get().expect("prepared before install");
    let info = BREAKER.guard(&state.log, || None, || state.button(view));
    let waiting = info.as_ref().is_some_and(|(_, waiting)| *waiting);
    let scope = Scope(BUTTON.replace(info.map(|(button, _)| button)));
    // SAFETY: pass all arguments once to the original hosted renderer.
    let result = unsafe { (state.render)(out, view, window, cx) };
    drop(scope);
    if waiting {
        // SAFETY: the window and entity context are still the caller's.
        BREAKER.guard(&state.log, || (), || unsafe { state.refresh(window, cx) });
    }
    result
}

fn take_button(parts: usize, layout: Layout) -> Option<Button> {
    let button = BUTTON.take()?;
    if parts
        .checked_add(layout.parts_state())
        .and_then(|p| ProcessMemory.word(p))
        != Some(button.capture)
    {
        BUTTON.set(Some(button));
        return None;
    }
    Some(button)
}

unsafe extern "C-unwind" fn contents(row: usize, parts: usize) -> usize {
    let state = STATE.get().expect("prepared before install");
    let button = BREAKER.guard(&state.log, || None, || take_button(parts, state.layout));
    // SAFETY: the client consumes its own parts and returns the row to continue building.
    let mut node = unsafe { (state.contents)(row, parts) };
    if let Some(button) = button {
        for url in button.avatars {
            if node == 0 {
                break;
            }
            // SAFETY: the live node belongs to this call. Retain the returned owner
            // after every push; never reuse a consumed handle on a later failure.
            node = unsafe { state.images.append(node, &url, SIDE, true) };
        }
    }
    node
}

/// # Safety
/// `scan` and `base` must refer to this running Linux image before hook installation.
pub unsafe fn prepare(
    log: &Logger,
    set: &mut HookSet,
    scan: &crate::found::Scan<'_>,
    base: usize,
) -> bool {
    if super::skip::skipped(PLUGIN_ID)
        || !Config::load(&Paths::resolve().config).is_ok_and(|c| c.is_enabled(PLUGIN_ID))
    {
        return false;
    }
    let before = set.len();
    let mut try_prepare = || -> Result<State, String> {
        let target = scan
            .structural
            .ok_or("no structural locators")?
            .targets
            .layouts
            .reaction_nodes
            .as_ref()
            .map_err(Clone::clone)?;
        let f = scan.frame_requests().map_err(|e| e.to_string())?;
        let remote = Remote::start(None).ok_or("no IPC worker")?;
        // SAFETY: optional unique structural matches, at the expected System V ABIs.
        // The set is not enabled until both trampolines are saved in STATE.
        unsafe {
            let draw = set
                .add(
                    (base + target.render) as *const (),
                    render as Render as *const (),
                )
                .map_err(|e| e.to_string())?;
            let inner = set
                .add(
                    (base + target.contents) as *const (),
                    contents as Contents as *const (),
                )
                .map_err(|e| e.to_string())?;
            Ok(State {
                render: std::mem::transmute::<usize, Render>(draw.original() as usize),
                contents: std::mem::transmute::<usize, Contents>(inner.original() as usize),
                images: Images::at(base, target.image),
                vtable: base + target.vtable,
                layout: target.layout,
                frames: Frames::at(
                    base + f.rva as usize,
                    base + f.target.notify_rva as usize,
                    f.target.callbacks,
                ),
                scheduled: Mutex::new(Bounded::new(512)),
                remote,
                log: Arc::new(|line| Logger::from_env().log(line)),
            })
        }
    };
    match try_prepare().and_then(|s| STATE.set(s).map_err(|_| "already prepared".to_owned())) {
        Ok(()) => {
            log.log("who_reacted: prepared native reaction buttons");
            true
        }
        Err(e) => {
            let _ = set.roll_back(before);
            log.log(&format!("who_reacted: native buttons unchanged ({e})"));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugins::who_reacted::Emoji;

    #[test]
    fn a_button_matches_one_normal_reaction_by_message_and_emoji_not_position() {
        let make = |name: &str, id, user| Shown {
            emoji: Emoji {
                name: name.into(),
                id,
                animated: false,
            },
            count: 1,
            avatars: vec![(user, None)],
            more: 0,
        };
        let shown = [
            make("party", Some(8), 10),
            make("❤️", None, 11),
            make("party", Some(9), 12),
        ];
        let find = |key| group(emoji_key(key, 42)?, &shown);
        assert_eq!(find("reaction-42-9-n"), Some(&shown[2]));
        assert_eq!(find("reaction-42-❤️-n"), Some(&shown[1]));
        for wrong in [
            "reaction-41-9-n",
            "reaction-42-9-b",
            "reaction-42-party-n",
            "reaction-42--n",
            "reaction-count-42-9-n",
        ] {
            assert_eq!(find(wrong), None);
        }
        assert_eq!(group("8", &[shown[0].clone(), shown[0].clone()]), None);
    }

    #[test]
    fn nested_draws_can_only_append_once_to_their_own_contents() {
        let scope = |capture| {
            Scope(BUTTON.replace(Some(Button {
                capture,
                avatars: vec![],
            })))
        };
        for layout in [Layout::Original, Layout::Expanded] {
            let state = layout.parts_state() / 8;
            let mut parts = [0usize; Layout::Expanded.parts_state() / 8 + 1];
            let at = parts.as_ptr() as usize;
            let outer = scope(1);
            let nested = scope(2);
            parts[state] = 1;
            assert!(take_button(at, layout).is_none());
            parts[state] = 2;
            assert_eq!(take_button(at, layout).unwrap().capture, 2);
            assert!(take_button(at, layout).is_none());
            drop(nested);
            parts[state] = 1;
            assert_eq!(take_button(at, layout).unwrap().capture, 1);
            drop(outer);
            assert!(BUTTON.take().is_none());
            std::hint::black_box(parts);
        }
    }
}
