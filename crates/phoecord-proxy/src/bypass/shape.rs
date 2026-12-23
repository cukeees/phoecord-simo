//! The light step's recipes: how the start of a TLS connection is cut up so that a filter that
//! looks for Discord's name in one packet does not find it. The methods are ByeDPI's
//! (<https://github.com/hufrea/byedpi>, MIT, `LICENSES/MIT-byedpi.txt`), written anew for the
//! proxy's own connections: ordinary socket calls, no driver and no administrator.
//!
//! What the server gets is always the same TLS stream; only packets and records differ.

/// Where the start is cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    /// After so many bytes of the connection: the first packet does not even look like TLS.
    Start(usize),
    /// In the middle of the server's name.
    Name,
    /// After so many letters of the server's name.
    Letter(usize),
}

/// How the piece before a cut goes out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// A packet of its own.
    Plain,
    /// With a TTL of 1: it is lost at the first router, the rest overtakes it, and the system
    /// sends it again by itself. The filter sees the end before the beginning.
    Late,
    /// With one urgent byte at its end, which the server's system takes out of the stream and a
    /// simple filter reads as part of the name.
    Urgent,
}

/// One way to start a connection. The name is stored per network: keep it.
#[derive(Debug, PartialEq, Eq)]
pub struct Recipe {
    pub name: &'static str,
    /// Make two TLS records out of the first one, cut here. A packet cut at the same place falls
    /// between the two records.
    record: Option<At>,
    cuts: &'static [(At, How)],
}

/// In the order to try them. Not one country's: first what costs no time and is reported to work
/// widely, then what waits for the system to send a piece again (some 300 ms for each new
/// connection), then the rarer ones.
///
/// `record` alone is what works on Türk Telekom, where cutting packets alone does not
/// (SplitWire-Turkey); the late second byte (`disorder`) is the Turkish presets for Türk Telekom,
/// Superonline and Türksat; `letters` is GoodbyeDPI-Turkey's own set for ByeDPI (`--split 1+s
/// --disorder 3+s --tlsrec 3+s`). Russian networks are reported to need the late or the urgent
/// ones more often.
pub static RECIPES: &[Recipe] = &[
    Recipe {
        name: "record",
        record: Some(At::Name),
        cuts: &[],
    },
    Recipe {
        name: "split",
        record: None,
        cuts: &[(At::Name, How::Plain)],
    },
    Recipe {
        name: "record-split",
        record: Some(At::Name),
        cuts: &[(At::Start(1), How::Plain), (At::Name, How::Plain)],
    },
    Recipe {
        name: "disorder",
        record: None,
        cuts: &[(At::Start(2), How::Late), (At::Name, How::Plain)],
    },
    Recipe {
        name: "record-disorder",
        record: Some(At::Name),
        cuts: &[(At::Name, How::Late)],
    },
    Recipe {
        name: "letters",
        record: Some(At::Letter(3)),
        cuts: &[(At::Letter(1), How::Plain), (At::Letter(3), How::Late)],
    },
    Recipe {
        name: "oob",
        record: None,
        cuts: &[(At::Name, How::Urgent)],
    },
    Recipe {
        name: "record-oob",
        record: Some(At::Name),
        cuts: &[(At::Start(1), How::Urgent), (At::Name, How::Plain)],
    },
];

/// The recipe called `name`.
pub fn recipe(name: &str) -> Option<&'static Recipe> {
    RECIPES.iter().find(|r| r.name == name)
}

/// One thing to do with the socket, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Send(Vec<u8>),
    /// Send with a TTL of 1, then put the TTL back.
    SendLate(Vec<u8>),
    /// Send with the last byte marked urgent; that byte is not part of the stream.
    SendUrgent(Vec<u8>),
}

const HEADER: usize = 5;
/// The longest TLS record: a "ClientHello" longer than this is something else.
const MAX_RECORD: usize = 16 * 1024 + 256;

/// What the first bytes of a connection are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// The beginning of a TLS connection, not complete yet.
    More,
    /// The first TLS record is there.
    Hello,
    /// Not TLS: it goes out as it is.
    Other,
}

pub fn look(bytes: &[u8]) -> Start {
    // A handshake record of TLS 1.x holding a ClientHello.
    let expected: [(usize, u8); 3] = [(0, 0x16), (1, 3), (5, 1)];
    for (i, want) in expected {
        match bytes.get(i) {
            None => return Start::More,
            Some(b) if *b != want => return Start::Other,
            Some(_) => {}
        }
    }
    let len = usize::from(u16::from_be_bytes([bytes[3], bytes[4]]));
    if !(4..=MAX_RECORD).contains(&len) {
        Start::Other
    } else if bytes.len() < HEADER + len {
        Start::More
    } else {
        Start::Hello
    }
}

/// A reader that never goes past its end.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn skip(&mut self, n: usize) -> Option<()> {
        self.at = self.at.checked_add(n)?;
        (self.at <= self.bytes.len()).then_some(())
    }

    fn number(&mut self, size: usize) -> Option<usize> {
        let from = self.at;
        self.skip(size)?;
        Some(
            self.bytes[from..self.at]
                .iter()
                .fold(0, |n, b| n << 8 | usize::from(*b)),
        )
    }
}

/// Where the server's name is in `hello` (a TLS record), as a range of its bytes.
pub fn name_in(hello: &[u8]) -> Option<std::ops::Range<usize>> {
    let mut r = Reader {
        bytes: hello,
        at: HEADER + 4 + 2 + 32,
    };
    let session = r.number(1)?;
    r.skip(session)?;
    let ciphers = r.number(2)?;
    r.skip(ciphers)?;
    let compression = r.number(1)?;
    r.skip(compression)?;
    r.number(2)?;
    loop {
        let kind = r.number(2)?;
        let len = r.number(2)?;
        if kind != 0 {
            r.skip(len)?;
            continue;
        }
        // The list's length, the entry's type (0: a host name), the name.
        r.number(2)?;
        if r.number(1)? != 0 {
            return None;
        }
        let len = r.number(2)?;
        let from = r.at;
        r.skip(len)?;
        return (len > 1).then_some(from..from + len);
    }
}

/// What to do to send `bytes` (everything held so far; [`look`] said [`Start::Hello`]).
pub fn plan(recipe: &Recipe, bytes: &[u8]) -> Vec<Op> {
    let len = usize::from(u16::from_be_bytes([bytes[3], bytes[4]]));
    // Without a name (it is encrypted, or in a later record) the middle is as good as any place.
    let name = name_in(&bytes[..HEADER + len]);
    let place = |at: At| match (at, &name) {
        (At::Start(n), _) => n,
        // Inside the name, however short it is.
        (At::Letter(n), Some(name)) => name.start + n.min(name.len() - 1),
        (At::Name, Some(name)) => name.start + name.len() / 2,
        (At::Letter(n), None) => HEADER + len / 2 - 1 + n.min(2),
        (At::Name, None) => HEADER + len / 2,
    };
    let mut out = Vec::with_capacity(bytes.len() + HEADER);
    if let Some(at) = recipe.record {
        let cut = place(at);
        let (one, two) = (cut - HEADER, HEADER + len - cut);
        out.extend_from_slice(&bytes[..3]);
        out.extend_from_slice(&(one as u16).to_be_bytes());
        out.extend_from_slice(&bytes[HEADER..cut]);
        out.extend_from_slice(&bytes[..3]);
        out.extend_from_slice(&(two as u16).to_be_bytes());
        out.extend_from_slice(&bytes[cut..]);
    } else {
        out.extend_from_slice(bytes);
    }
    let mut ops = Vec::new();
    let mut from = 0;
    for (at, how) in recipe.cuts {
        let to = place(*at);
        let mut piece = out[from..to].to_vec();
        ops.push(match how {
            How::Plain => Op::Send(piece),
            How::Late => Op::SendLate(piece),
            How::Urgent => {
                piece.push(b'a');
                Op::SendUrgent(piece)
            }
        });
        from = to;
    }
    ops.push(Op::Send(out[from..].to_vec()));
    ops
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A real ClientHello for `name`, as the proxy's own TLS sends it.
    pub fn hello(name: &str) -> Vec<u8> {
        let mut c = rustls::ClientConnection::new(
            crate::upstream_tls(None),
            name.to_string().try_into().unwrap(),
        )
        .unwrap();
        let mut out = Vec::new();
        while c.wants_write() {
            c.write_tls(&mut out).unwrap();
        }
        out
    }

    /// The stream a server reads: every op's bytes without the urgent one.
    fn stream(ops: &[Op]) -> Vec<u8> {
        ops.iter()
            .flat_map(|op| match op {
                Op::Send(b) | Op::SendLate(b) => b.clone(),
                Op::SendUrgent(b) => b[..b.len() - 1].to_vec(),
            })
            .collect()
    }

    /// The handshake message in a stream of TLS records.
    fn joined(mut records: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while !records.is_empty() {
            let len = usize::from(u16::from_be_bytes([records[3], records[4]]));
            assert!(len > 0 && records[0] == 0x16);
            out.extend_from_slice(&records[HEADER..HEADER + len]);
            records = &records[HEADER + len..];
        }
        out
    }

    fn holds(bytes: &[u8], what: &[u8]) -> bool {
        bytes.windows(what.len()).any(|w| w == what)
    }

    #[test]
    fn finds_the_name() {
        let h = hello("gateway.discord.gg");
        assert_eq!(look(&h), Start::Hello);
        assert_eq!(&h[name_in(&h).unwrap()], b"gateway.discord.gg");
    }

    #[test]
    fn a_broken_hello_is_no_panic() {
        let h = hello("discord.com");
        for n in 0..h.len() {
            assert_eq!(look(&h[..n]), Start::More, "{n}");
            name_in(&h[..n]);
        }
        for i in 5..h.len() {
            let mut bad = h.clone();
            bad[i] = 0xff;
            name_in(&bad);
            if look(&bad) == Start::Hello {
                for r in RECIPES {
                    assert_eq!(joined(&stream(&plan(r, &bad))), bad[HEADER..]);
                }
            }
        }
        assert_eq!(look(b"GET / HTTP/1.1"), Start::Other);
        assert_eq!(look(&[0x16, 3, 1, 0xff, 0xff, 1]), Start::Other);
        assert_eq!(look(&[0x16, 3, 1, 0, 0, 1]), Start::Other);
    }

    #[test]
    fn every_recipe_keeps_the_handshake_and_hides_the_name() {
        let mut h = hello("discord.com");
        let whole = h[HEADER..].to_vec();
        for r in RECIPES {
            let ops = plan(r, &h);
            let got = stream(&ops);
            assert_eq!(joined(&got), whole, "{}", r.name);
            if r.record.is_none() {
                assert_eq!(got, h, "{}", r.name);
            }
            for op in &ops {
                let (Op::Send(b) | Op::SendLate(b) | Op::SendUrgent(b)) = op;
                assert!(!b.is_empty());
                assert!(!holds(b, b"discord.com"), "{}: {op:?}", r.name);
            }
            // More than one urgent byte at a time would stay in the stream.
            assert!(
                ops.iter()
                    .filter(|o| matches!(o, Op::SendUrgent(_)))
                    .count()
                    <= 1
            );
        }
        // What follows the first record goes after it untouched.
        h.extend_from_slice(b"tail");
        for r in RECIPES {
            assert!(stream(&plan(r, &h)).ends_with(b"tail"));
        }
    }

    #[test]
    fn the_names_are_kept() {
        let names: Vec<_> = RECIPES.iter().map(|r| r.name).collect();
        assert_eq!(
            names,
            [
                "record",
                "split",
                "record-split",
                "disorder",
                "record-disorder",
                "letters",
                "oob",
                "record-oob"
            ]
        );
        assert_eq!(recipe("oob").unwrap().name, "oob");
        assert!(recipe("nope").is_none());
    }
}
