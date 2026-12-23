//! What the loader told the proxy about this client at start (`hello`, `status`, `phoenix.store`),
//! told again to a proxy that did not hear it.
//!
//! The entries send it once ([`keep`] remembers it) and give up when no proxy comes in the first
//! seconds. A proxy that starts later, or anew under a running client (an update, a restart of
//! the autostart service, a crash), would then not know where Phoenix keeps its message cache, so
//! MessageLogger could not show a message deleted before it was seen, nor which process is the
//! client. The window poll (`worker::relay_windows`) runs as long as the client does and is the
//! first to notice either: it asks through [`Told::request`].

use crate::ipc::Msg;
use crate::pipe;
use std::io;
use std::sync::OnceLock;

static REPORT: OnceLock<Vec<Msg>> = OnceLock::new();

/// Remembers what this client reports, before the first try to send it.
pub fn keep(msgs: &[Msg]) {
    let _ = REPORT.set(msgs.to_vec());
}

/// What [`keep`] was given; nothing before that (the entry sends it itself then).
pub fn kept() -> &'static [Msg] {
    REPORT.get().map_or(&[], Vec::as_slice)
}

/// Whether the proxy that answers now has to be told again.
#[derive(Debug, Default)]
pub struct Told {
    /// It answered since the last failure.
    answered: bool,
    again: bool,
}

impl Told {
    /// [`pipe::request`] of `msg`, with `report` sent first when the proxy went away since the
    /// last answer, or was not there.
    pub fn request(&mut self, name: &str, report: &[Msg], msg: &Msg) -> io::Result<Msg> {
        if self.again && pipe::send_all(name, report).is_ok() {
            self.again = false;
        }
        let answer = pipe::request(name, msg);
        match &answer {
            Ok(_) => self.answered = true,
            // A proxy that is there and never answers (an older one drops a message it does not
            // know) has heard the report: it is not told every time.
            Err(e) => {
                let absent = matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                );
                self.again |= self.answered || absent;
                self.answered = false;
            }
        }
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc;
    use std::io::{BufReader, Write};

    fn name(tag: &str) -> String {
        #[cfg(windows)]
        return format!(
            r"\\.\pipe\phoecord-test-report-{tag}-{}",
            std::process::id()
        );
        #[cfg(unix)]
        return std::env::temp_dir()
            .join(format!("phoecord-report-{tag}-{}", std::process::id()))
            .join("loader.sock")
            .display()
            .to_string();
    }

    fn hello() -> [Msg; 1] {
        [Msg::Hello {
            loader_version: "1".into(),
            client_version: None,
            text_hash: "ab".into(),
            pid: 7,
            detect_ms: 0,
        }]
    }

    /// A proxy that serves `connections` and goes: what it was sent. It answers polls when
    /// `answers`, else drops the connection.
    fn proxy(name: &str, connections: usize, answers: bool) -> std::thread::JoinHandle<Vec<Msg>> {
        let mut server = pipe::PipeServer::bind(name).unwrap();
        std::thread::spawn(move || {
            let mut heard = Vec::new();
            for _ in 0..connections {
                let conn = server.accept().unwrap();
                let mut reader = BufReader::new(&conn);
                while let Ok(Ok(ipc::Read1::Line(line))) = ipc::read_line(&mut reader) {
                    let msg = ipc::decode_line(&line).unwrap();
                    let poll = matches!(msg, Msg::ModalPoll { .. });
                    heard.push(msg);
                    if !poll {
                        continue;
                    }
                    if !answers {
                        break;
                    }
                    let none = ipc::encode_line(&Msg::ModalOp { id: 1, op: None }).unwrap();
                    (&conn).write_all(&none).unwrap();
                }
            }
            heard
        })
    }

    fn is_poll(msg: &Msg) -> bool {
        matches!(msg, Msg::ModalPoll { .. })
    }

    #[test]
    fn a_proxy_started_anew_is_told_who_the_client_is() {
        let (name, report, poll) = (name("anew"), hello(), Msg::ModalPoll { id: 1 });
        let mut told = Told::default();
        let first = proxy(&name, 2, true);
        told.request(&name, &report, &poll).unwrap();
        told.request(&name, &report, &poll).unwrap();
        assert!(first.join().unwrap().iter().all(is_poll), "told at start");
        assert!(told.request(&name, &report, &poll).is_err());
        let second = proxy(&name, 3, true);
        told.request(&name, &report, &poll).unwrap();
        told.request(&name, &report, &poll).unwrap();
        let heard = second.join().unwrap();
        assert_eq!(heard[0], report[0]);
        assert!(heard[1..].iter().all(is_poll), "once is enough");
    }

    #[test]
    fn an_older_proxy_that_drops_the_poll_is_not_told_every_time() {
        let (name, report, poll) = (name("older"), hello(), Msg::ModalPoll { id: 1 });
        let mut told = Told::default();
        let old = proxy(&name, 3, false);
        for _ in 0..3 {
            assert!(told.request(&name, &report, &poll).is_err());
        }
        assert!(old.join().unwrap().iter().all(is_poll));
    }
}
