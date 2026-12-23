//! WhoReacted on the proxy transport. Only a draw queues a message; the worker never walks
//! history or polls on its own. It shares a connection across a burst of rows, not across idle
//! periods (the proxy has a limited number of connections).

use crate::ipc::{self, Msg, Read1};
use phoecord_plugins::state::Bounded;
use phoecord_plugins::who_reacted::{
    Emoji, MAX_AVATARS, MAX_NAME, MAX_REACTIONS, Shown, TICK_MS, WAIT,
};
use std::io::{BufReader, Read, Write};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const ROWS: usize = 256;
const TIMEOUT: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(5);
pub const REFRESH: Duration = Duration::from_millis(TICK_MS);

type Snapshot = (Vec<Shown>, bool);
type Request = (u64, Instant);
/// Asks for a message's row to be drawn again at a time.
pub type Redraw = fn(u64, Instant);

#[derive(Default)]
struct Row {
    shown: Vec<Shown>,
    /// A series of partial answers has one deadline, not a new one on every draw.
    pending_until: Option<Instant>,
    asked: Option<Instant>,
    next: Option<Instant>,
}

pub struct Remote {
    rows: Mutex<Bounded<u64, Row>>,
    send: SyncSender<Request>,
    /// For a row that is drawn once and asks for no frames of its own.
    redraw: Option<Redraw>,
}

impl Remote {
    fn new(redraw: Option<Redraw>) -> (Self, Receiver<Request>) {
        let (send, requests) = sync_channel(ROWS);
        (
            Self {
                rows: Mutex::new(Bounded::new(ROWS)),
                send,
                redraw,
            },
            requests,
        )
    }

    /// No pipe calls, waiting or unbounded sends in the render hook. Return partial answers
    /// while the plugin's timer fetches other emoji. A stalled worker stops costing frames.
    pub fn show(&self, message: u64, now: Instant) -> Option<Snapshot> {
        let Ok(mut rows) = self.rows.try_lock() else {
            return Some((Vec::new(), true));
        };
        let row = rows.or_default(message);
        if row.pending_until.is_some_and(|until| now >= until) {
            row.pending_until = None;
            row.next = Some(now + RETRY);
        }
        if row.asked.is_none() {
            match (row.next.filter(|at| now < *at), self.redraw) {
                (None, _) => {
                    if self.send.try_send((message, now)).is_ok() {
                        row.asked = Some(now);
                    }
                }
                // Too soon to ask, but this draw may be for a reaction just added: look again.
                (Some(at), Some(redraw)) => redraw(message, at),
                (Some(_), None) => {}
            }
        }
        let waiting = row.asked.map_or(row.pending_until.is_some(), |at| {
            now.duration_since(at) < TIMEOUT
        });
        (waiting || !row.shown.is_empty()).then(|| (row.shown.clone(), waiting))
    }

    fn answer(&self, (message, at): Request, answer: Option<Snapshot>, now: Instant) {
        let mut rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        let Some(row) = rows.get_mut(&message).filter(|r| r.asked == Some(at)) else {
            return;
        };
        row.asked = None;
        let before = row.shown.clone();
        let delay = if let Some((shown, pending)) = answer {
            row.shown = shown;
            if pending {
                row.pending_until.get_or_insert(at + WAIT);
                REFRESH / 2
            } else {
                row.pending_until = None;
                REFRESH * 2
            }
        } else {
            row.pending_until = None;
            row.shown.clear();
            RETRY
        };
        let next = now + delay;
        row.next = Some(next);
        if let Some(redraw) = self.redraw {
            if row.shown != before {
                redraw(message, now);
            }
            if row.pending_until.is_some() {
                redraw(message, next);
            }
        }
    }

    pub fn start(redraw: Option<Redraw>) -> Option<Arc<Self>> {
        let (remote, requests) = Self::new(redraw);
        let remote = Arc::new(remote);
        let worker = Arc::downgrade(&remote);
        std::thread::Builder::new()
            .name("phoecord-reactions".into())
            .spawn(move || {
                let mut retry = None;
                while let Ok(first) = requests.recv() {
                    let Some(worker) = worker.upgrade() else {
                        return;
                    };
                    let mut reader = None;
                    for request in std::iter::once(first).chain(requests.try_iter()).take(ROWS) {
                        let (message, at) = request;
                        if retry.is_some_and(|until| at < until) || at.elapsed() >= TIMEOUT {
                            worker.answer(request, None, Instant::now());
                            continue;
                        }
                        if reader.is_none() {
                            reader = connect().ok().map(BufReader::new);
                        }
                        let answer = reader.as_mut().and_then(|r| ask(r, message));
                        if answer.is_none() {
                            reader = None;
                            retry = Some(Instant::now() + RETRY);
                        }
                        worker.answer(request, answer, Instant::now());
                    }
                }
            })
            .ok()?;
        Some(remote)
    }
}

fn connect() -> std::io::Result<impl Read + Write> {
    let name = crate::pipe::current_pipe_name()?;
    // A Windows pipe file has no timeouts: a stuck proxy holds this worker only, and the rows
    // stop waiting for it by themselves.
    #[cfg(windows)]
    return crate::pipe::connect_waiting(&name);
    #[cfg(not(windows))]
    {
        let stream = crate::pipe::connect(&name)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        Ok(stream)
    }
}

fn ask(stream: &mut BufReader<impl Read + Write>, message: u64) -> Option<Snapshot> {
    let request = ipc::encode_line(&Msg::ReactionsGet { message }).ok()?;
    stream.get_mut().write_all(&request).ok()?;
    stream.get_mut().flush().ok()?;
    let Read1::Line(line) = ipc::read_line(stream).ok()?.ok()? else {
        return None;
    };
    let Msg::ReactionsValue {
        message: id,
        shown,
        pending,
    } = ipc::decode_line(&line).ok()?
    else {
        return None;
    };
    if id != message
        || shown.len() > MAX_REACTIONS
        || shown
            .iter()
            .any(|r| r.avatars.len() > MAX_AVATARS || r.name.len() > MAX_NAME)
    {
        return None;
    }
    let shown = shown
        .into_iter()
        .map(|r| Shown {
            emoji: Emoji {
                name: r.name,
                id: r.id,
                animated: r.animated,
            },
            count: r.count,
            more: r.count.saturating_sub(r.avatars.len() as u32),
            avatars: r.avatars,
        })
        .collect();
    Some((shown, pending))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_reacted_coalesces_draws_keeps_partial_results_and_refreshes_removals() {
        let (remote, requests) = Remote::new(None);
        let start = Instant::now();
        let shown = vec![Shown {
            emoji: Emoji {
                name: "party".into(),
                id: Some(7),
                animated: false,
            },
            count: 1,
            avatars: vec![(1, None)],
            more: 0,
        }];
        for _ in 0..10 {
            assert_eq!(remote.show(2, start), Some((vec![], true)));
        }
        let first = requests.try_recv().unwrap();
        assert_eq!(first, (2, start));
        assert!(requests.try_recv().is_err());
        remote.answer(first, Some((shown.clone(), true)), start);
        let next = start + REFRESH;
        assert_eq!(remote.show(2, next), Some((shown.clone(), true)));
        remote.answer(
            requests.try_recv().unwrap(),
            Some((shown.clone(), false)),
            next,
        );
        assert_eq!(remote.show(2, next + REFRESH), Some((shown.clone(), false)));
        assert!(requests.try_recv().is_err());
        let later = next + 3 * REFRESH;
        assert_eq!(remote.show(2, later), Some((shown, true)));
        remote.answer(requests.try_recv().unwrap(), Some((vec![], false)), later);
        assert_eq!(remote.show(2, later + REFRESH), None);
    }

    #[test]
    fn who_reacted_caps_pending_draws_and_does_not_wait_on_a_full_or_closed_queue() {
        let (remote, requests) = Remote::new(None);
        let now = Instant::now();
        remote.show(1, now);
        remote.answer(requests.try_recv().unwrap(), Some((vec![], true)), now);
        assert_eq!(remote.show(1, now + WAIT), None);
        remote.show(2, now);
        assert_eq!(remote.show(2, now + TIMEOUT), None);
        remote.answer(requests.try_recv().unwrap(), None, now);
        assert_eq!(remote.show(2, now + REFRESH), None);
        assert!(requests.try_recv().is_err());
        for id in 3..(3 + 2 * ROWS as u64) {
            remote.show(id, now);
        }
        assert_eq!(remote.rows.lock().unwrap().len(), ROWS);
        assert_eq!(requests.try_iter().count(), ROWS);
        drop(requests);
        assert_eq!(remote.show(9, now + RETRY), None);
    }

    /// The row under a message asks for no frames: it is drawn again when the answer changes,
    /// while it is pending, and once more after a draw that came too soon to ask.
    #[test]
    fn who_reacted_redraws_a_row_only_when_there_is_something_new() {
        static ASKED: Mutex<Vec<(u64, Instant)>> = Mutex::new(Vec::new());
        fn redraw(message: u64, at: Instant) {
            ASKED.lock().unwrap().push((message, at));
        }
        let taken = || std::mem::take(&mut *ASKED.lock().unwrap());
        let (remote, requests) = Remote::new(Some(redraw));
        let start = Instant::now();
        let shown = vec![Shown {
            emoji: Emoji {
                name: "party".into(),
                id: Some(7),
                animated: false,
            },
            count: 1,
            avatars: vec![(1, None)],
            more: 0,
        }];
        remote.show(2, start);
        remote.answer(requests.try_recv().unwrap(), Some((vec![], true)), start);
        assert_eq!(taken(), [(2, start + REFRESH / 2)], "pending: look again");
        let next = start + REFRESH;
        remote.show(2, next);
        remote.answer(
            requests.try_recv().unwrap(),
            Some((shown.clone(), false)),
            next,
        );
        assert_eq!(taken(), [(2, next)], "the faces came");
        assert_eq!(remote.show(2, next), Some((shown.clone(), false)));
        assert_eq!(taken(), [(2, next + REFRESH * 2)], "too soon to ask");
        let later = next + REFRESH * 2;
        remote.show(2, later);
        remote.answer(requests.try_recv().unwrap(), Some((shown, false)), later);
        assert!(taken().is_empty(), "nothing new: it rests");
    }

    struct Pipe<'a> {
        reply: &'a [u8],
        sent: Vec<u8>,
    }

    impl Read for Pipe<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reply.read(buf)
        }
    }

    impl Write for Pipe<'_> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.sent.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn who_reacted_only_accepts_the_answer_for_the_requested_row() {
        let reply = Msg::ReactionsValue {
            message: 2,
            shown: vec![ipc::WireReaction {
                name: "party".into(),
                id: Some(7),
                animated: true,
                count: 3,
                avatars: vec![(1, None)],
            }],
            pending: false,
        };
        let bytes = ipc::encode_line(&reply).unwrap().repeat(2);
        let mut pipe = BufReader::new(Pipe {
            reply: &bytes,
            sent: vec![],
        });
        let (shown, pending) = ask(&mut pipe, 2).unwrap();
        assert!(!pending);
        assert_eq!(shown[0].more, 2);
        assert_eq!(
            ipc::decode_line(&pipe.get_ref().sent).unwrap(),
            Msg::ReactionsGet { message: 2 }
        );
        assert!(ask(&mut pipe, 3).is_none());
        assert!(ask(&mut pipe, 2).is_none(), "disconnected");
    }
}
