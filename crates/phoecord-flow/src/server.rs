//! One connection of the service's pipe: JSON lines in, JSON lines out. It runs over any stream, so
//! tests need no service and no driver.

use crate::table::Table;
use phoecord_bypass::{FlowReply, FlowRequest};
use std::io::{Read, Write};

/// The longest request; a longer one ends the connection.
pub const MAX_LINE: usize = 512;

/// What runs winws2.
pub trait Runner {
    /// Starts the strategy, which is in the table; whatever ran before is stopped first. The error
    /// is shown to the user and may start with a word of [`phoecord_bypass`]'s (`other-tool`).
    fn start(&mut self, name: &str) -> Result<(), String>;
    /// Stops winws2 and unloads the driver. Nothing running is fine.
    fn stop(&mut self);
    /// The strategy that runs right now; `None` also when winws2 has ended by itself.
    fn running(&mut self) -> Option<String>;
}

/// Serves until the other end closes, sends too long a line, or reading fails (the service is
/// stopping). Nothing runs afterwards.
pub fn serve(stream: &mut (impl Read + Write), runner: &mut dyn Runner, table: &Table) {
    let mut lines = Lines::default();
    while let Some(line) = lines.next(stream) {
        let (reply, more) = match line {
            Ok(line) => (answer(&line, runner, table), true),
            Err(()) => (failed(runner, table, "bad-request: too long".into()), false),
        };
        let mut text = serde_json::to_vec(&reply).expect("a reply is JSON");
        text.push(b'\n');
        if stream.write_all(&text).is_err() || !more {
            break;
        }
    }
    runner.stop();
}

fn answer(line: &[u8], runner: &mut dyn Runner, table: &Table) -> FlowReply {
    let done = match serde_json::from_slice(line) {
        Ok(FlowRequest::Start { strategy }) => {
            if table.args(&strategy).is_none() {
                // The name is not repeated: it is whatever the other end sent.
                Err("unknown-strategy".to_string())
            } else {
                runner.start(&strategy)
            }
        }
        Ok(FlowRequest::Stop) => {
            runner.stop();
            Ok(())
        }
        Ok(FlowRequest::Status) => Ok(()),
        Err(_) => Err("bad-request".to_string()),
    };
    match done {
        Ok(()) => FlowReply {
            ok: true,
            running: runner.running(),
            strategies: table.names(),
            error: None,
        },
        Err(e) => failed(runner, table, e),
    }
}

fn failed(runner: &mut dyn Runner, table: &Table, error: String) -> FlowReply {
    FlowReply {
        ok: false,
        running: runner.running(),
        strategies: table.names(),
        error: Some(error),
    }
}

/// Splits a stream into lines without ever holding more than [`MAX_LINE`] of one.
#[derive(Default)]
struct Lines {
    held: Vec<u8>,
}

impl Lines {
    /// The next line that is not empty; `Err` when it is too long, `None` at the end.
    fn next(&mut self, stream: &mut impl Read) -> Option<Result<Vec<u8>, ()>> {
        loop {
            if let Some(at) = self.held.iter().position(|b| *b == b'\n') {
                let mut line: Vec<u8> = self.held.drain(..=at).collect();
                line.pop();
                if line.len() > MAX_LINE {
                    return Some(Err(()));
                }
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return Some(Ok(line));
            }
            if self.held.len() > MAX_LINE {
                return Some(Err(()));
            }
            let mut buf = [0; MAX_LINE];
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => return None,
                Ok(n) => self.held.extend_from_slice(&buf[..n]),
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::table::table;

    /// Records what it is told.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub now: Option<String>,
        pub log: Vec<String>,
        pub fail: Option<String>,
    }

    impl Runner for Fake {
        fn start(&mut self, name: &str) -> Result<(), String> {
            self.log.push(format!("start {name}"));
            if let Some(e) = &self.fail {
                self.now = None;
                return Err(e.clone());
            }
            self.now = Some(name.into());
            Ok(())
        }
        fn stop(&mut self) {
            self.log.push("stop".into());
            self.now = None;
        }
        fn running(&mut self) -> Option<String> {
            self.now.clone()
        }
    }

    /// Gives its input in pieces of `step` bytes.
    struct Stream<'a> {
        input: &'a [u8],
        step: usize,
        out: Vec<u8>,
    }

    impl Read for Stream<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.step.min(buf.len()).min(self.input.len());
            buf[..n].copy_from_slice(&self.input[..n]);
            self.input = &self.input[n..];
            Ok(n)
        }
    }

    impl Write for Stream<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.out.extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn talk(input: &[u8], step: usize, fake: &mut Fake) -> Vec<FlowReply> {
        let mut s = Stream {
            input,
            step,
            out: vec![],
        };
        serve(&mut s, fake, table());
        s.out
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty())
            .map(|l| serde_json::from_slice(l).unwrap())
            .collect()
    }

    #[test]
    fn a_session_starts_asks_and_stops() {
        for step in [1, 7, 4096] {
            let mut f = Fake::default();
            let r = talk(
                b"{\"do\":\"status\"}\n\r\n{\"do\":\"start\",\"strategy\":\"ALT11\"}\r\n{\"do\":\"status\"}\n{\"do\":\"stop\"}\n",
                step,
                &mut f,
            );
            assert_eq!(r.len(), 4);
            assert!(r.iter().all(|r| r.ok && r.error.is_none()));
            assert_eq!(r[0].strategies, table().names());
            assert_eq!(r[0].running, None);
            assert_eq!(r[1].running.as_deref(), Some("ALT11"));
            assert_eq!(r[2].running.as_deref(), Some("ALT11"));
            assert_eq!(r[3].running, None);
            assert_eq!(f.log, ["start ALT11", "stop", "stop"]);
        }
    }

    #[test]
    fn a_closed_connection_stops_winws() {
        let mut f = Fake::default();
        talk(
            b"{\"do\":\"start\",\"strategy\":\"ALT\"}\n{\"do\":\"sta",
            64,
            &mut f,
        );
        assert_eq!(f.log, ["start ALT", "stop"]);
        assert_eq!(f.now, None);
    }

    #[test]
    fn nothing_but_a_known_name_reaches_the_runner() {
        for bad in [
            r#"{"do":"start","strategy":"nope"}"#,
            r#"{"do":"start","strategy":"ALT\" --wf-raw=true"}"#,
            r#"{"do":"start","strategy":"..\\..\\evil"}"#,
            r#"{"do":"start"}"#,
            r#"{"do":"start","strategy":["ALT"]}"#,
            r#"{"do":"run","path":"c:\\evil.exe"}"#,
            "nonsense",
            "\u{0}\u{1}",
        ] {
            let mut f = Fake::default();
            let r = talk(format!("{bad}\n").as_bytes(), 64, &mut f);
            assert_eq!(r.len(), 1, "{bad}");
            assert!(!r[0].ok && r[0].error.is_some());
            assert!(!r[0].error.as_ref().unwrap().contains("evil"));
            assert_eq!(f.log, ["stop"], "{bad}");
        }
    }

    #[test]
    fn an_endless_line_ends_the_connection() {
        let mut f = Fake::default();
        let mut input = b"{\"do\":\"start\",\"strategy\":\"ALT\"}\n".to_vec();
        input.extend(vec![b'a'; 1 << 20]);
        input.extend(b"\n{\"do\":\"status\"}\n");
        let r = talk(&input, 4096, &mut f);
        assert_eq!(r.len(), 2);
        assert!(!r[1].ok);
        assert_eq!(f.log, ["start ALT", "stop"]);
    }

    #[test]
    fn a_failed_start_says_why() {
        let mut f = Fake {
            fail: Some("other-tool: winws.exe".into()),
            ..Fake::default()
        };
        let r = talk(b"{\"do\":\"start\",\"strategy\":\"ALT\"}\n", 64, &mut f);
        assert!(!r[0].ok);
        assert_eq!(r[0].error.as_deref(), Some("other-tool: winws.exe"));
        assert_eq!(r[0].running, None);
    }
}
