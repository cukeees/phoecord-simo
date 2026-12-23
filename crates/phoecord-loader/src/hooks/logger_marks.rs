//! MessageLogger's marks on the proxy transport: the proxy runs the plugin, so the loader's
//! message rows had nothing to draw. This keeps a `logger.sub` connection to the proxy, which
//! pushes every mark (`logger.push`), and puts them into the loader's own
//! `phoecord_plugins::message_logger::shared_marks`, which the row hooks read as in an
//! in-process launch. While the connection lives the proxy's plugin leaves the messages' text
//! alone and drops the deletions it keeps (the reference mod behaviour); when it ends the text carries
//! the marks again. Started only where the row hooks know which message a row draws
//! ([`super::message_row::rows_known`]), so a build without that keeps the text lines.
//!
//! The same shape as the menu gate's push (`super::menu_gate`).

use crate::ipc::{self, Msg, WireMark};
use phoecord_plugins::message_logger::{Change, Mark, Marks, Version, rfc3339};
use std::io::BufRead;
#[cfg(native_hooks)]
use std::sync::OnceLock;
#[cfg(native_hooks)]
use std::time::{Duration, Instant};

#[cfg(native_hooks)]
const RECONNECT: Duration = Duration::from_secs(2);
#[cfg(native_hooks)]
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// The mark a pushed one stands for.
pub fn mark_of(wire: &WireMark) -> Mark {
    let changes: Vec<Change> = wire
        .changes
        .iter()
        .map(|c| Change {
            text: c.text.clone(),
            removed: c.removed,
            at: c.at,
        })
        .collect();
    Mark {
        deleted: wire.deleted,
        deleted_at: wire.deleted_at,
        channel_id: wire.channel,
        posted_at: wire.posted_at.clone(),
        history: changes
            .iter()
            .filter(|c| !c.removed)
            .map(|c| Version {
                content: c.text.clone(),
                at: Some(rfc3339(c.at / 1000)),
            })
            .collect(),
        changes,
        current: Version {
            content: wire.current.clone().unwrap_or_default(),
            at: None,
        },
        names: wire.names.clone(),
        ..Mark::default()
    }
}

/// Messages whose mark a push just made deleted or edited (or edited again), or took away, waiting for the
/// UI thread to ask their rows to draw again ([`take_dirty`]).
static DIRTY: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
/// The oldest wait no longer when a reset pushes a whole history (rows on screen are few).
const DIRTY_MAX: usize = 256;

/// The ids [`apply`] marked since the last call, for the rows to be drawn again at once: the
/// push comes from a thread that cannot ask the client for a frame, so the UI thread's frame
/// callback does it ([`super::row_ui::repaint_marked`]).
pub fn take_dirty() -> Vec<u64> {
    take(&DIRTY)
}

fn take(queue: &std::sync::Mutex<Vec<u64>>) -> Vec<u64> {
    std::mem::take(&mut *queue.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Whether `new` is a mark the row must draw again against `old` (what it was drawn with).
fn needs_repaint(old: Option<&Mark>, new: &Mark) -> bool {
    match old {
        None => new.deleted || !new.changes.is_empty(),
        Some(old) => {
            (new.deleted && !old.deleted)
                || new.changes.len() != old.changes.len()
                || new.current.content != old.current.content
        }
    }
}

/// Empties `marks`; whether a row may show one of them (red text, "History").
fn clear(marks: &Marks) -> bool {
    let drawn = marks
        .all()
        .iter()
        .any(|(_, mark)| mark.deleted || !mark.changes.is_empty());
    marks.clear();
    drawn
}

/// Applies one `logger.push` to `marks`. A mark that is newly deleted or edited, or taken away, is queued for
/// [`take_dirty`], so its row is drawn again within a frame, not after a fixed delay.
pub fn apply(marks: &Marks, reset: bool, put: &[WireMark], remove: &[u64]) {
    apply_queueing(&DIRTY, marks, reset, put, remove);
}

/// [`apply`] with the queue to fill: the process has one, a test brings its own.
fn apply_queueing(
    to_draw: &std::sync::Mutex<Vec<u64>>,
    marks: &Marks,
    reset: bool,
    put: &[WireMark],
    remove: &[u64],
) {
    if reset && clear(marks) {
        crate::hooks::element_rules::refresh::want_frame();
    }
    let mut dirty = Vec::new();
    for wire in put {
        let mark = mark_of(wire);
        if needs_repaint(marks.get(wire.id).as_ref(), &mark) {
            dirty.push(wire.id);
        }
        marks.put(wire.id, mark);
    }
    for id in remove {
        // Its red text or "History" goes with it.
        if marks
            .get(*id)
            .is_some_and(|mark| mark.deleted || !mark.changes.is_empty())
        {
            dirty.push(*id);
        }
        marks.forget(*id);
    }
    if !dirty.is_empty() {
        let mut queue = to_draw.lock().unwrap_or_else(|e| e.into_inner());
        queue.extend(dirty);
        let over = queue.len().saturating_sub(DIRTY_MAX);
        queue.drain(..over);
    }
}

/// Says once per launch that a kept deletion reached the rows, so a report of messages that
/// "just vanish" shows whether the rows had it to draw.
#[cfg(not(test))]
fn say_first_deletion(put: &[WireMark]) {
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if let Some(first) = put.iter().find(|m| m.deleted)
        && !SAID.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        crate::log::Logger::from_env().log(&format!(
            "message logger: first kept deletion pushed to the rows (message {}, channel {}; said once)",
            first.id, first.channel
        ));
    }
}

/// Reads `logger.push` lines from `r` into `marks` until the connection ends. Returns why.
pub fn read_pushes<R: BufRead>(r: &mut R, marks: &Marks) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::LoggerPush {
                    reset,
                    marks: put,
                    remove,
                }) => {
                    #[cfg(not(test))]
                    say_first_deletion(&put);
                    apply(marks, reset, &put, &remove)
                }
                Ok(_) => {}
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// Keeps the push connection: subscribes, reads until it breaks, tries again with a growing
/// pause (an older proxy drops the subscription at once). The marks go when it breaks: the
/// proxy writes them into the text again meanwhile.
#[cfg(native_hooks)]
fn subscribe_forever() {
    use std::io::{BufReader, Write};
    let marks = phoecord_plugins::message_logger::shared_marks();
    let mut pause = RECONNECT;
    let mut id = 0;
    let mut said = false;
    loop {
        let began = Instant::now();
        let Ok(name) = crate::pipe::current_pipe_name() else {
            return;
        };
        // An in-process launch reads the marks itself (the worker exists only with native hooks).
        #[cfg(all(native_hooks, feature = "dll"))]
        if crate::worker::in_process().is_some() {
            return;
        }
        if let Ok(mut f) = crate::pipe::connect_waiting(&name) {
            id += 1;
            let keeps_own =
                super::pending_delete::KEEPS_OWN.load(std::sync::atomic::Ordering::Acquire);
            if let Ok(line) = ipc::encode_line(&Msg::LoggerSub {
                id,
                keeps_own,
                reports_kept: keeps_own,
            }) && f.write_all(&line).and_then(|()| f.flush()).is_ok()
            {
                let why = read_pushes(&mut BufReader::new(f), &marks);
                if !said || began.elapsed() > RECONNECT_MAX {
                    crate::log::Logger::from_env()
                        .log(&format!("message logger: marks push ended ({why})"));
                    said = true;
                }
            }
            if clear(&marks) {
                crate::hooks::element_rules::refresh::want_frame();
            }
        }
        pause = if began.elapsed() > RECONNECT_MAX {
            RECONNECT
        } else {
            (pause * 2).min(RECONNECT_MAX)
        };
        std::thread::sleep(pause);
    }
}

/// Starts the push connection (once), on the proxy transport.
#[cfg(native_hooks)]
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("phoecord-logger-marks".into())
            .spawn(subscribe_forever);
        match spawned {
            Ok(_) => crate::log::Logger::from_env()
                .log("message logger: the rows draw the proxy's marks (logger.sub)"),
            Err(e) => crate::log::Logger::from_env()
                .log(&format!("message logger: no marks push thread ({e})")),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::WireChange;
    use std::io::Cursor;

    fn wire(id: u64, deleted: bool) -> WireMark {
        WireMark {
            id,
            deleted,
            deleted_at: deleted.then_some(1_796_207_460_000),
            channel: 9,
            posted_at: None,
            changes: vec![WireChange {
                text: "helo".into(),
                removed: false,
                at: 1_796_205_600_000,
            }],
            current: Some("hello".into()),
            names: vec!["nanda".into()],
        }
    }

    #[test]
    fn pushed_marks_become_the_rows_marks() {
        let marks = Marks::default();
        let lines: Vec<u8> = ipc::logger_lines(true, vec![wire(1, true), wire(2, false)], &[])
            .into_iter()
            .chain(ipc::logger_lines(false, vec![], &[2]))
            .flat_map(|m| ipc::encode_line(&m).unwrap())
            .collect();
        let why = read_pushes(&mut Cursor::new(lines), &marks);
        assert_eq!(why, "closed");
        let one = marks.get(1).unwrap();
        assert!(one.deleted && marks.is_deleted(1));
        assert_eq!(one.deleted_at, Some(1_796_207_460_000));
        assert_eq!(one.changes[0].text, "helo");
        assert_eq!(
            one.current.content, "hello",
            "the row puts the history above it"
        );
        assert_eq!(one.history[0].at.as_deref(), Some("2026-12-02T10:00:00Z"));
        assert!(marks.get(2).is_none(), "removed by the second push");
        // A reset empties the copy first.
        apply(&marks, true, &[wire(3, false)], &[]);
        assert!(marks.get(1).is_none() && marks.get(3).is_some());
    }

    #[test]
    fn a_newly_deleted_or_edited_mark_asks_for_a_repaint() {
        let marks = Marks::default();
        // Its own queue: other tests push marks into the process's one while this runs.
        let queue = std::sync::Mutex::default();
        let apply = |marks: &Marks, reset, put: &[WireMark], remove: &[u64]| {
            apply_queueing(&queue, marks, reset, put, remove)
        };
        let take_dirty = || take(&queue);
        // Bare, then deleted: the row must draw again.
        let mut plain = wire(31, false);
        plain.changes.clear();
        apply(&marks, false, &[plain.clone()], &[]);
        assert!(!take_dirty().contains(&31), "a bare mark changes nothing");
        apply(&marks, false, &[wire(31, true)], &[]);
        assert_eq!(take_dirty(), [31]);
        // The same mark again: nothing new to draw.
        apply(&marks, false, &[wire(31, true)], &[]);
        assert!(take_dirty().is_empty());
        // A new edit.
        let mut more = wire(31, true);
        more.changes.push(WireChange {
            text: "hello".into(),
            removed: false,
            at: 1_796_205_700_000,
        });
        apply(&marks, false, &[more], &[]);
        assert_eq!(take_dirty(), [31]);
        // A reset (the first push after a connect) draws the marked rows too.
        apply(&marks, true, &[wire(32, true)], &[]);
        assert_eq!(take_dirty(), [32]);
    }

    #[test]
    fn a_removed_mark_asks_for_a_repaint() {
        let marks = Marks::default();
        let queue = std::sync::Mutex::new(Vec::new());
        let mut bare = wire(42, false);
        bare.changes.clear();
        apply_queueing(&queue, &marks, false, &[wire(41, true), bare], &[]);
        take(&queue);
        apply_queueing(&queue, &marks, false, &[], &[41, 42, 43]);
        assert_eq!(take(&queue), [41], "bare or unknown marks change nothing");
    }

    #[test]
    fn clearing_says_whether_a_row_showed_a_mark() {
        let marks = Marks::default();
        let mut bare = wire(42, false);
        bare.changes.clear();
        apply(&marks, false, &[bare], &[]);
        assert!(!clear(&marks));
        apply(&marks, false, &[wire(41, true)], &[]);
        assert!(clear(&marks));
        assert!(marks.get(41).is_none());
    }

    #[test]
    fn a_long_history_is_cut_to_fit_one_line_and_big_pushes_are_split() {
        let mut big = wire(5, true);
        big.changes = (0..50)
            .map(|i| WireChange {
                text: "я".repeat(2000),
                removed: false,
                at: i,
            })
            .collect();
        let many: Vec<WireMark> = (10..400).map(|id| wire(id, false)).collect();
        let mut all = vec![big];
        all.extend(many);
        let lines = ipc::logger_lines(true, all, &[]);
        assert!(lines.len() > 1);
        let mut total = 0;
        for (i, line) in lines.iter().enumerate() {
            let bytes = ipc::encode_line(line).unwrap();
            assert!(bytes.len() <= ipc::MAX_LINE);
            let Msg::LoggerPush { reset, marks, .. } = line else {
                panic!("{line:?}")
            };
            assert_eq!(*reset, i == 0);
            total += marks.len();
            if let Some(cut) = marks.iter().find(|m| m.id == 5) {
                assert!(cut.changes.len() < 50 && !cut.changes.is_empty());
                assert_eq!(cut.changes.last().unwrap().at, 49, "the newest stay");
            }
        }
        assert_eq!(total, 391);
    }
}
