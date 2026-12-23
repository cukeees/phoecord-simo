//! How long PhoeCord holds traffic: one log line per REST call and per gateway dispatch.
//!
//! The lines are `debug` (turn them on with `PHOECORD_LOG=phoecord_proxy=debug,phoecord=info`, or
//! only these with `phoecord_proxy::timing=debug`); one where PhoeCord's own share reaches
//! [`SLOW`] is `info`, so it is in `phoecord.log` without any setting. Ids in routes are written
//! as `{id}`. Gateway dispatches other than messages are `trace` unless they took 1 ms or more
//! (presence updates come by the hundred).
//!
//! ```text
//! rest POST /channels/{id}/messages 200: phoecord 0.41 ms (body 0.05, chain 0.12, connection reused 0.01), discord 183.20 ms
//! gateway MESSAGE_CREATE 2.1 KB: phoecord 0.33 ms (inflate 0.03, decode 0.04, chain 0.15, encode 0.09, write 0.02)
//! ```

use crate::pool::Sent;
use std::time::Duration;

/// PhoeCord's own share at or above this is logged at `info`.
pub const SLOW: Duration = Duration::from_millis(50);
/// A gateway dispatch that is not a message is logged at `debug` from this much on.
const GATEWAY_NOTABLE: Duration = Duration::from_millis(1);

/// Milliseconds with two decimals.
pub fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1e3)
}

/// `route` with every all-digit segment written as `{id}`.
pub fn shape(route: &str) -> String {
    route
        .split('/')
        .map(|s| {
            if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
                "{id}"
            } else {
                s
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// One REST call, from the client's request to the answer handed back.
pub struct Rest<'a> {
    pub method: &'a str,
    pub route: &'a str,
    pub status: u16,
    /// From the request's head to the answer handed back (a streamed body not counted).
    pub total: Duration,
    /// Reading the request body for plugins (zero when it streams through).
    pub read: Duration,
    /// The request chain.
    pub chain: Duration,
    pub sent: Sent,
    /// Reading and running the answer through the response chain (`None`: it streamed through).
    pub answer: Option<Duration>,
}

impl Rest<'_> {
    /// PhoeCord's own share: everything but waiting for the host's answer.
    pub fn own(&self) -> Duration {
        self.total.saturating_sub(self.sent.wait)
    }

    pub fn line(&self) -> String {
        let mut s = format!(
            "rest {} {} {}: phoecord {} ms (body {}, chain {}, connection {} {}",
            self.method,
            shape(self.route),
            self.status,
            ms(self.own()),
            ms(self.read),
            ms(self.chain),
            self.sent.conn.as_str(),
            ms(self.sent.connect),
        );
        if self.sent.retried {
            s.push_str(", sent again");
        }
        if let Some(a) = self.answer {
            s.push_str(&format!(", answer {}", ms(a)));
        }
        s.push_str(&format!("), discord {} ms", ms(self.sent.wait)));
        s
    }
}

pub fn rest(r: &Rest<'_>) {
    if r.own() >= SLOW {
        tracing::info!("slow: {}", r.line());
    } else {
        tracing::debug!("{}", r.line());
    }
}

/// One gateway payload from Discord, from its frame's arrival to its write to the client.
#[derive(Default)]
pub struct Dispatch {
    pub inflate: Duration,
    pub decode: Duration,
    pub chain: Duration,
    pub encode: Duration,
    pub write: Duration,
}

impl Dispatch {
    pub fn total(&self) -> Duration {
        self.inflate + self.decode + self.chain + self.encode + self.write
    }

    pub fn line(&self, name: &str, bytes: usize) -> String {
        format!(
            "gateway {name} {:.1} KB: phoecord {} ms (inflate {}, decode {}, chain {}, encode {}, write {})",
            bytes as f64 / 1024.0,
            ms(self.total()),
            ms(self.inflate),
            ms(self.decode),
            ms(self.chain),
            ms(self.encode),
            ms(self.write),
        )
    }
}

pub fn dispatch(name: &str, bytes: usize, d: &Dispatch) {
    let total = d.total();
    if total >= SLOW {
        tracing::info!("slow: {}", d.line(name, bytes));
    } else if name.starts_with("MESSAGE_") || total >= GATEWAY_NOTABLE {
        tracing::debug!("{}", d.line(name, bytes));
    } else {
        tracing::trace!("{}", d.line(name, bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pool::Conn;

    #[test]
    fn routes_lose_their_ids() {
        assert_eq!(
            shape("/channels/1100000000000000002/messages"),
            "/channels/{id}/messages"
        );
        assert_eq!(shape("/users/@me"), "/users/@me");
        assert_eq!(shape("/"), "/");
    }

    #[test]
    fn a_rest_line_splits_the_time() {
        let r = Rest {
            method: "POST",
            route: "/channels/12/messages",
            status: 200,
            total: Duration::from_millis(185),
            read: Duration::from_micros(50),
            chain: Duration::from_micros(120),
            sent: Sent {
                conn: Conn::Reused,
                connect: Duration::from_micros(10),
                wait: Duration::from_millis(183),
                retried: false,
            },
            answer: None,
        };
        assert_eq!(r.own(), Duration::from_millis(2));
        assert_eq!(
            r.line(),
            "rest POST /channels/{id}/messages 200: phoecord 2.00 ms (body 0.05, chain 0.12, connection reused 0.01), discord 183.00 ms"
        );
    }

    #[test]
    fn a_gateway_line_adds_up() {
        let d = Dispatch {
            inflate: Duration::from_micros(30),
            decode: Duration::from_micros(40),
            chain: Duration::from_micros(150),
            encode: Duration::from_micros(90),
            write: Duration::from_micros(20),
        };
        assert_eq!(
            d.line("MESSAGE_CREATE", 2150),
            "gateway MESSAGE_CREATE 2.1 KB: phoecord 0.33 ms (inflate 0.03, decode 0.04, chain 0.15, encode 0.09, write 0.02)"
        );
    }
}
