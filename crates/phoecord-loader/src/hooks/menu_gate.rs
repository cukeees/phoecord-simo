//! Which plugin entries a context menu draws for its target (the loader's side of
//! [`phoecord_plugins::menu_gate`]): "Download voice message" on voice messages only, MessageLogger's
//! history entries on messages it kept something of, "Voice Tools" on voice channels.
//!
//! The data is in the plugins' statics. In an in-process launch they are this process's, read at
//! once. On the proxy transport (the default on Stable) the plugins run in the proxy, which sees
//! the gateway and the history the client loads, so the loader keeps its own copy of the sets the
//! gate decides from ([`Sets`]): the proxy pushes them over a connection the loader keeps open
//! (`menu.gate.sub`, then `menu.gate.push` lines: each set whole, then the differences), and a
//! menu is decided from the copy at once, on its first frame, with nothing to wait for. A target
//! the copy does not know is not in a set, so an entry gated on it is left out: it never flickers
//! in and out. Until the first push (or against an older proxy that never pushes) the entry is
//! asked per target (`menu.show.get`): off the UI thread, kept for a moment ([`STALE`]), and the
//! first one waited for a few milliseconds ([`WAIT`]); an answer that does not come leaves it out.

use super::ask::{self, Asked};
use crate::ipc::{self, Msg};
use phoecord_core::MenuWhen;
use phoecord_plugins::menu_gate::{self, Kind};
use std::collections::{HashSet, VecDeque};
use std::io::BufRead;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// How long before the loader tries the push connection again, at first and at most.
const RECONNECT: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// One set of ids, the oldest first, never more than its kind's cap.
#[derive(Default)]
struct IdSet {
    set: HashSet<u64>,
    order: VecDeque<u64>,
    /// The proxy said the whole set: what is not in it is known not to be.
    known: bool,
}

impl IdSet {
    fn add(&mut self, id: u64, cap: usize) {
        if self.set.insert(id) {
            self.order.push_back(id);
            while self.order.len() > cap {
                if let Some(old) = self.order.pop_front() {
                    self.set.remove(&old);
                }
            }
        }
    }

    fn remove(&mut self, id: u64) {
        if self.set.remove(&id) {
            self.order.retain(|&i| i != id);
        }
    }
}

/// The loader's copy of the sets the proxy pushes.
#[derive(Default)]
pub struct Sets {
    sets: [IdSet; Kind::ALL.len()],
}

impl Sets {
    fn at(kind: Kind) -> usize {
        kind as usize - 1
    }

    /// Takes one `menu.gate.push` line. A line of a kind this build does not know is ignored.
    pub fn apply(&mut self, kind: u8, reset: bool, add: &[u64], remove: &[u64]) {
        let Some(kind) = Kind::from_u8(kind) else {
            return;
        };
        let set = &mut self.sets[Sets::at(kind)];
        if reset {
            *set = IdSet {
                known: true,
                ..IdSet::default()
            };
        }
        for &id in add {
            set.add(id, kind.cap());
        }
        for &id in remove {
            set.remove(id);
        }
    }

    /// Whether the proxy has said the whole set of `kind`.
    pub fn known(&self, kind: Kind) -> bool {
        self.sets[Sets::at(kind)].known
    }

    pub fn contains(&self, kind: Kind, id: u64) -> bool {
        self.sets[Sets::at(kind)].set.contains(&id)
    }

    /// Forgets everything (the push connection broke): the entries are asked again.
    fn clear(&mut self) {
        *self = Sets::default();
    }
}

fn pushed() -> &'static Mutex<Sets> {
    static SETS: OnceLock<Mutex<Sets>> = OnceLock::new();
    SETS.get_or_init(|| Mutex::new(Sets::default()))
}

/// Reads `menu.gate.push` lines from `r` into `sets` until the connection ends. Returns why.
pub fn read_pushes<R: BufRead>(r: &mut R, sets: &Mutex<Sets>) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::MenuGatePush {
                    kind,
                    reset,
                    add,
                    remove,
                }) => sets
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .apply(kind, reset, &add, &remove),
                Ok(_) => {}
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// Keeps the push connection to the proxy: subscribes, reads until it breaks, tries again with a
/// growing pause (an older proxy drops the subscription at once and is asked per target).
fn subscribe_forever() {
    use std::io::{BufReader, Write};
    let mut pause = RECONNECT;
    let mut id = 0;
    loop {
        let began = Instant::now();
        let Ok(name) = crate::pipe::current_pipe_name() else {
            return;
        };
        if crate::worker::in_process().is_some() {
            return;
        }
        if let Ok(mut f) = crate::pipe::connect_waiting(&name) {
            id += 1;
            let sub = ipc::encode_line(&Msg::MenuGateSub { id });
            if let Ok(line) = sub
                && f.write_all(&line).and_then(|()| f.flush()).is_ok()
            {
                let why = read_pushes(&mut BufReader::new(f), pushed());
                crate::log::Logger::from_env().log(&format!("menu gate: push ended ({why})"));
            }
            pushed()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
        // A connection that lived a while was a working one: start the pauses again.
        pause = if began.elapsed() > RECONNECT_MAX {
            RECONNECT
        } else {
            (pause * 2).min(RECONNECT_MAX)
        };
        std::thread::sleep(pause);
    }
}

/// Starts the push connection (once). Called when the menus are set up, and again by the first
/// decision, as a menu may be drawn first.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("phoecord-menu-gate-push".into())
            .spawn(subscribe_forever);
        if let Err(e) = spawned {
            crate::log::Logger::from_env().log(&format!("menu gate: no push thread ({e})"));
        }
    });
}

/// How long an answer is kept before it is asked again (an edit or a deletion changes it).
const STALE: Duration = Duration::from_secs(2);
/// How soon an entry with no answer is asked about again.
const RETRY: Duration = Duration::from_secs(2);
/// How long the first frame of a menu waits for the proxy.
const WAIT: Duration = Duration::from_millis(40);

type Remote = Arc<Asked<(u8, u64), bool>>;

fn remote() -> Option<&'static Remote> {
    static REMOTE: OnceLock<Option<Remote>> = OnceLock::new();
    REMOTE
        .get_or_init(|| {
            let fetch = |(code, target): (u8, u64)| {
                let name = crate::pipe::current_pipe_name().ok()?;
                match crate::pipe::request(
                    &name,
                    &Msg::MenuShowGet {
                        id: 1,
                        code,
                        target,
                    },
                )
                .ok()?
                {
                    Msg::MenuShowValue { shown, .. } => Some(Some(shown)),
                    _ => None,
                }
            };
            ask::spawn("phoecord-menu-gate", STALE, RETRY, fetch).ok()
        })
        .as_ref()
}

/// Whether `plugin`'s `entry`, drawn under the condition `when` ([`MenuWhen`]), is drawn for the
/// message or channel `target`.
pub fn applies(plugin: &str, entry: &str, when: MenuWhen, target: u64) -> bool {
    let Some(code) = menu_gate::code_for(plugin, entry, when) else {
        return true;
    };
    let in_process = crate::worker::in_process().is_some();
    if !in_process {
        start();
    }
    decide(
        code,
        target,
        in_process,
        &|kind, id| {
            let sets = pushed().lock().unwrap_or_else(PoisonError::into_inner);
            sets.known(kind).then(|| sets.contains(kind, id))
        },
        &|key| remote().and_then(|r| r.get_waiting(key, Instant::now(), WAIT)),
    )
}

/// The decision: the plugins' own answer in an in-process launch; else the pushed sets when the
/// proxy has said the one that decides (`pushed(kind, id)`: `None` before that); else what `ask`
/// says. An answer that is not there leaves the entry out.
fn decide(
    code: u8,
    target: u64,
    in_process: bool,
    pushed: &dyn Fn(Kind, u64) -> Option<bool>,
    ask: &dyn Fn((u8, u64)) -> Option<bool>,
) -> bool {
    if in_process {
        return menu_gate::answer(code, target);
    }
    let Some(kind) = Kind::of_code(code) else {
        // Nothing gates this entry.
        return true;
    };
    if pushed(kind, target).is_some() {
        return menu_gate::answer_from(code, target, |k, id| pushed(k, id).unwrap_or(false));
    }
    ask((code, target)).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_push(_: Kind, _: u64) -> Option<bool> {
        None
    }

    #[test]
    fn in_process_the_plugins_answer_and_on_the_proxy_the_answer_asked() {
        // Message 1 was never seen by MessageLogger.
        let code = menu_gate::code("message_logger", "clear_message_logs").unwrap();
        assert!(!decide(code, 1, true, &no_push, &|_| Some(true)));
        assert!(decide(code, 1, false, &no_push, &|_| Some(true)));
        assert!(!decide(code, 1, false, &no_push, &|_| Some(false)));
    }

    #[test]
    fn no_answer_leaves_a_gated_entry_out() {
        assert!(!decide(1, 5, false, &no_push, &|_| None));
        assert!(!decide(2, 5, false, &no_push, &|_| None));
    }

    #[test]
    fn the_pushed_sets_decide_at_once_and_the_proxy_is_not_asked() {
        let mut sets = Sets::default();
        sets.apply(Kind::VoiceMessages as u8, true, &[10], &[]);
        sets.apply(Kind::LoggedMessages as u8, true, &[20, 22], &[]);
        sets.apply(Kind::DeletedMessages as u8, true, &[22], &[]);
        sets.apply(Kind::NonVoiceChannels as u8, true, &[30], &[]);
        let pushed = |k: Kind, id: u64| sets.known(k).then(|| sets.contains(k, id));
        let never = |_: (u8, u64)| -> Option<bool> { panic!("asked the proxy") };
        // Download voice message: voice messages only.
        assert!(decide(1, 10, false, &pushed, &never));
        assert!(!decide(1, 11, false, &pushed, &never));
        // MessageLogger: "Remove Deleted Message" on deleted messages only, "Clear Message Logs"
        // on any message it kept something of.
        assert!(!decide(2, 20, false, &pushed, &never));
        assert!(decide(2, 22, false, &pushed, &never));
        assert!(decide(3, 20, false, &pushed, &never));
        assert!(decide(3, 22, false, &pushed, &never));
        assert!(!decide(3, 21, false, &pushed, &never));
        // Voice Tools: not on a known text channel, on any other.
        assert!(!decide(4, 30, false, &pushed, &never));
        assert!(decide(4, 31, false, &pushed, &never));
        // An entry nothing gates is drawn.
        assert!(decide(99, 1, false, &pushed, &never));
    }

    #[test]
    fn a_set_the_proxy_has_not_said_yet_is_asked_per_target() {
        let mut sets = Sets::default();
        // Only the voice messages came so far.
        sets.apply(Kind::VoiceMessages as u8, true, &[10], &[]);
        let pushed = |k: Kind, id: u64| sets.known(k).then(|| sets.contains(k, id));
        assert!(decide(1, 10, false, &pushed, &|_| panic!("asked")));
        assert!(decide(2, 20, false, &pushed, &|_| Some(true)));
        assert!(!decide(2, 20, false, &pushed, &|_| None));
    }

    #[test]
    fn deltas_add_and_remove_and_a_reset_replaces() {
        let mut sets = Sets::default();
        sets.apply(1, true, &[1, 2, 3], &[]);
        sets.apply(1, false, &[4], &[2]);
        let held: Vec<u64> = (1..=4)
            .filter(|i| sets.contains(Kind::VoiceMessages, *i))
            .collect();
        assert_eq!(held, [1, 3, 4]);
        sets.apply(1, true, &[9], &[]);
        assert!(!sets.contains(Kind::VoiceMessages, 1));
        assert!(sets.contains(Kind::VoiceMessages, 9));
        // A kind this build does not know changes nothing.
        sets.apply(77, true, &[1], &[]);
        assert!(sets.known(Kind::VoiceMessages));
        sets.clear();
        assert!(!sets.known(Kind::VoiceMessages));
    }

    #[test]
    fn a_set_keeps_to_its_cap_dropping_the_oldest() {
        let mut sets = Sets::default();
        let cap = Kind::VoiceMessages.cap() as u64;
        let ids: Vec<u64> = (1..=cap + 5).collect();
        sets.apply(1, true, &ids, &[]);
        assert!(!sets.contains(Kind::VoiceMessages, 1));
        assert!(!sets.contains(Kind::VoiceMessages, 5));
        assert!(sets.contains(Kind::VoiceMessages, 6));
        assert!(sets.contains(Kind::VoiceMessages, cap + 5));
    }

    #[test]
    fn the_stream_from_the_proxy_fills_the_sets_and_a_bad_line_ends_it() {
        let lines: Vec<u8> = ipc::gate_lines(1, true, &[5, 6], &[])
            .into_iter()
            .chain(ipc::gate_lines(1, false, &[7], &[5]))
            .chain(std::iter::once(Msg::MenuGatePush {
                kind: 1,
                reset: false,
                add: vec![],
                remove: vec![],
            }))
            .flat_map(|m| ipc::encode_line(&m).unwrap())
            .collect();
        let sets = Mutex::new(Sets::default());
        let why = read_pushes(&mut std::io::Cursor::new(lines), &sets);
        assert_eq!(why, "closed");
        let sets = sets.lock().unwrap();
        assert!(sets.contains(Kind::VoiceMessages, 6) && sets.contains(Kind::VoiceMessages, 7));
        assert!(!sets.contains(Kind::VoiceMessages, 5));
        drop(sets);
        let bad = Mutex::new(Sets::default());
        let why = read_pushes(&mut std::io::Cursor::new(b"not json\n".to_vec()), &bad);
        assert!(why.starts_with("bad line"), "{why}");
    }

    #[test]
    fn a_condition_is_decided_from_the_pushed_flag_sets() {
        let mut sets = Sets::default();
        let own = Kind::OwnMessages;
        let code =
            menu_gate::code_for("silent_delete", "silent_delete", MenuWhen::OwnMessage).unwrap();
        assert_eq!(Kind::of_code(code), Some(own));
        let never = |_: (u8, u64)| -> Option<bool> { panic!("asked the proxy") };
        sets.apply(own as u8, true, &[10], &[]);
        let pushed = |k: Kind, id: u64| sets.known(k).then(|| sets.contains(k, id));
        // Yours: drawn. Another's, and one never seen: left out, with no round trip.
        assert!(decide(code, 10, false, &pushed, &never));
        assert!(!decide(code, 11, false, &pushed, &never));
        // Before the proxy said the set, it is asked per target (an older proxy says yes to a
        // code it does not know).
        assert!(decide(code, 11, false, &no_push, &|_| Some(true)));
        assert!(!decide(code, 11, false, &no_push, &|_| None));
        // In-process the facts are this process's own.
        assert!(!decide(code, 8_400_001, true, &no_push, &never));
    }

    #[test]
    fn other_entries_are_always_drawn() {
        assert!(applies("view_raw", "view_raw", MenuWhen::Always, 1));
        assert!(applies("translate", "translate", MenuWhen::Always, 1));
    }
}
