//! Big downloads that fail on silence, not on the clock.
//!
//! A whole-request timeout kills a healthy download on a slow line (a 49 MB zip on 1 Mbit/s needs
//! 6 minutes) and still lets a dead one hang until it ends. Here a transfer may take as long as
//! bytes keep arriving: [`download`] fails when nothing came for `stall`, tries again once
//! (continuing from the bytes it already has; a server that ignores the range costs a re-read), and says which of
//! the two things happened ([`Failure::Stalled`] vs [`Failure::Open`], whose text the caller
//! writes: "timed out", "refused", ...). The HTTP client stays the caller's; this module only
//! asks for a reader that starts at a byte offset.
//!
//! The stall is measured by a thread that does the blocking reads and sends each chunk over a
//! channel; a reader that stops answering is left behind (it ends with its socket) and the
//! caller moves on, so no client has to support per-read timeouts.

use std::io::{self, Read};
use std::sync::mpsc;
use std::time::Duration;

/// Bytes handed over at once.
const CHUNK: usize = 64 * 1024;

/// What `open` of [`download`] returns for one attempt.
pub struct Opened {
    /// The body, from the requested offset when `resumed`, else from byte 0.
    pub reader: Box<dyn Read + Send>,
    /// The server answered the range (HTTP 206): the body continues the earlier bytes.
    pub resumed: bool,
}

/// Why a download failed.
#[derive(Debug)]
pub enum Failure {
    /// No byte for `stall` (the connection hangs).
    Stalled(Duration),
    /// The request could not be made or was refused (connect, TLS, HTTP status): the caller's text.
    Open(String),
    /// The connection broke while reading.
    Read(String),
    /// The body is bigger than the limit.
    TooLarge(u64),
    /// The sink (a file, a hash) failed.
    Sink(io::Error),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Stalled(d) => write!(f, "stalled: no data for {} s", d.as_secs()),
            Failure::Open(t) | Failure::Read(t) => f.write_str(t),
            Failure::TooLarge(n) => write!(f, "larger than {n} bytes"),
            Failure::Sink(e) => write!(f, "writing: {e}"),
        }
    }
}

impl std::error::Error for Failure {}

enum Piece {
    Data(Vec<u8>),
    End,
    Broke(String),
}

/// Reads `reader` on a thread of its own, so the caller can wait for a piece with a time limit.
fn pump(mut reader: Box<dyn Read + Send>) -> mpsc::Receiver<Piece> {
    let (tx, rx) = mpsc::sync_channel(4);
    std::thread::spawn(move || {
        loop {
            let mut buf = vec![0u8; CHUNK];
            let piece = match reader.read(&mut buf) {
                Ok(0) => Piece::End,
                Ok(n) => {
                    buf.truncate(n);
                    Piece::Data(buf)
                }
                Err(e) => Piece::Broke(e.to_string()),
            };
            let last = !matches!(piece, Piece::Data(_));
            if tx.send(piece).is_err() || last {
                return;
            }
        }
    });
    rx
}

/// Downloads a body of at most `limit` bytes into `sink`, which sees every byte once, in order.
/// `open(from)` makes one request asking for the bytes from `from` on; at most `attempts`
/// requests are made (the second continues where the first broke). Returns the byte count.
/// `wait(n)` is called before each new attempt (for a pause; `n` counts from 1).
pub fn download(
    mut open: impl FnMut(u64) -> Result<Opened, String>,
    limit: u64,
    stall: Duration,
    attempts: u32,
    mut wait: impl FnMut(u32),
    mut sink: impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<u64, Failure> {
    let mut got = 0u64;
    let mut tried = 0;
    loop {
        tried += 1;
        let error = match attempt(&mut open, &mut got, limit, stall, &mut sink) {
            Ok(()) => return Ok(got),
            Err(e) => e,
        };
        // A full disk or a too big body will not get better.
        if tried >= attempts || matches!(error, Failure::Sink(_) | Failure::TooLarge(_)) {
            return Err(error);
        }
        wait(tried);
    }
}

fn attempt(
    open: &mut impl FnMut(u64) -> Result<Opened, String>,
    got: &mut u64,
    limit: u64,
    stall: Duration,
    sink: &mut impl FnMut(&[u8]) -> io::Result<()>,
) -> Result<(), Failure> {
    let opened = open(*got).map_err(Failure::Open)?;
    // A server that ignores the range sends the body again from 0: what the sink has is skipped.
    let mut skip = if opened.resumed { 0 } else { *got };
    let rx = pump(opened.reader);
    loop {
        match rx.recv_timeout(stall) {
            Ok(Piece::Data(chunk)) => {
                let mut chunk = &chunk[..];
                if skip > 0 {
                    let n = skip.min(chunk.len() as u64) as usize;
                    skip -= n as u64;
                    chunk = &chunk[n..];
                    if chunk.is_empty() {
                        continue;
                    }
                }
                *got += chunk.len() as u64;
                if *got > limit {
                    return Err(Failure::TooLarge(limit));
                }
                sink(chunk).map_err(Failure::Sink)?;
            }
            Ok(Piece::End) => return Ok(()),
            Ok(Piece::Broke(e)) => return Err(Failure::Read(e)),
            Err(mpsc::RecvTimeoutError::Timeout) => return Err(Failure::Stalled(stall)),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Failure::Read("the connection closed".into()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Gives `data` and then hangs (or breaks) like a dead connection.
    struct Cut {
        data: Cursor<Vec<u8>>,
        then: Then,
    }
    enum Then {
        Hang,
        Break,
    }
    impl Read for Cut {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = self.data.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            match self.then {
                Then::Hang => {
                    std::thread::sleep(Duration::from_secs(5));
                    Ok(0)
                }
                Then::Break => Err(io::Error::other("connection reset")),
            }
        }
    }

    fn body(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn a_whole_body_arrives_in_order() {
        let all = body(200_000);
        let mut out = Vec::new();
        let n = download(
            |from| {
                assert_eq!(from, 0);
                Ok(Opened {
                    reader: Box::new(Cursor::new(all.clone())),
                    resumed: false,
                })
            },
            1 << 20,
            Duration::from_secs(1),
            2,
            |_| {},
            |c| {
                out.extend_from_slice(c);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(n, 200_000);
        assert_eq!(out, all);
    }

    #[test]
    fn a_stall_is_retried_from_where_it_stopped_and_progress_is_kept() {
        let all = body(150_000);
        let mut out = Vec::new();
        let mut opens = Vec::new();
        let n = download(
            |from| {
                opens.push(from);
                if from == 0 {
                    Ok(Opened {
                        reader: Box::new(Cut {
                            data: Cursor::new(all[..100_000].to_vec()),
                            then: Then::Hang,
                        }),
                        resumed: false,
                    })
                } else {
                    Ok(Opened {
                        reader: Box::new(Cursor::new(all[from as usize..].to_vec())),
                        resumed: true,
                    })
                }
            },
            1 << 20,
            Duration::from_millis(200),
            2,
            |_| {},
            |c| {
                out.extend_from_slice(c);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(opens, vec![0, 100_000]);
        assert_eq!(n, 150_000);
        assert_eq!(out, all);
    }

    #[test]
    fn a_server_that_ignores_the_range_is_skipped_to_where_the_sink_was() {
        let all = body(150_000);
        let mut out = Vec::new();
        let n = download(
            |from| {
                Ok(if from == 0 {
                    Opened {
                        reader: Box::new(Cut {
                            data: Cursor::new(all[..100_000].to_vec()),
                            then: Then::Break,
                        }),
                        resumed: false,
                    }
                } else {
                    Opened {
                        reader: Box::new(Cursor::new(all.clone())),
                        resumed: false,
                    }
                })
            },
            1 << 20,
            Duration::from_secs(1),
            2,
            |_| {},
            |c| {
                out.extend_from_slice(c);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(n, 150_000);
        assert_eq!(out, all);
    }

    #[test]
    fn a_hang_twice_says_stalled_and_a_reset_says_what_broke() {
        let stalled = download(
            |_| {
                Ok(Opened {
                    reader: Box::new(Cut {
                        data: Cursor::new(Vec::new()),
                        then: Then::Hang,
                    }),
                    resumed: false,
                })
            },
            100,
            Duration::from_millis(100),
            2,
            |_| {},
            |_| Ok(()),
        );
        let text = stalled.unwrap_err().to_string();
        assert_eq!(text, "stalled: no data for 0 s");
        let broke = download(
            |_| {
                Ok(Opened {
                    reader: Box::new(Cut {
                        data: Cursor::new(Vec::new()),
                        then: Then::Break,
                    }),
                    resumed: false,
                })
            },
            100,
            Duration::from_secs(1),
            1,
            |_| {},
            |_| Ok(()),
        );
        assert_eq!(broke.unwrap_err().to_string(), "connection reset");
    }

    #[test]
    fn too_big_and_a_failing_sink_are_not_retried() {
        let mut opens = 0;
        let r = download(
            |_| {
                opens += 1;
                Ok(Opened {
                    reader: Box::new(Cursor::new(body(1000))),
                    resumed: false,
                })
            },
            10,
            Duration::from_secs(1),
            2,
            |_| {},
            |_| Ok(()),
        );
        assert!(matches!(r, Err(Failure::TooLarge(10))));
        assert_eq!(opens, 1);
        let r = download(
            |_| {
                Ok(Opened {
                    reader: Box::new(Cursor::new(body(10))),
                    resumed: false,
                })
            },
            100,
            Duration::from_secs(1),
            2,
            |_| {},
            |_| Err(io::Error::other("disk full")),
        );
        assert!(matches!(r, Err(Failure::Sink(_))));
    }
}
