//! Discord's addresses over DNS-over-HTTPS, for networks whose DNS lies about them (Turkey:
//! `discord.com` resolves to the block page's 195.175.254.2, says OONI). Only for Discord's hosts
//! and only inside PhoeCord: Windows' DNS and hosts file are not touched. The resolvers are
//! reached by address, so the lying DNS is not needed, and their certificates are checked for
//! that address.

use anyhow::{Context, Result, bail, ensure};
use futures_util::stream::{FuturesUnordered, StreamExt};
use http_body_util::{BodyExt, Empty};
use hyper::{Request, header};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;

/// Cloudflare, Google, both again, AdGuard: a network that blocks one may let another through.
const RESOLVERS: &[IpAddr] = &[
    IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
    IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
    IpAddr::V4(Ipv4Addr::new(1, 0, 0, 1)),
    IpAddr::V4(Ipv4Addr::new(8, 8, 4, 4)),
    IpAddr::V4(Ipv4Addr::new(94, 140, 14, 14)),
];
/// The next resolver is asked beside the ones before it after this long.
const STAGGER: Duration = Duration::from_millis(700);
const LIMIT: Duration = Duration::from_secs(4);
/// How long an answer is kept, whatever its TTL says.
const KEEP: std::ops::RangeInclusive<u64> = 60..=3600;
/// The block page's address of Turkish networks.
const BLOCK_PAGES: &[Ipv4Addr] = &[Ipv4Addr::new(195, 175, 254, 2)];

struct Kept {
    addresses: Vec<IpAddr>,
    until: Instant,
}

/// The resolver, with what it learnt.
pub struct Doh {
    tls: Arc<rustls::ClientConfig>,
    resolvers: Vec<SocketAddr>,
    /// The one that answered last goes first.
    good: AtomicUsize,
    kept: Mutex<HashMap<String, Kept>>,
}

impl Doh {
    pub fn new(tls: Arc<rustls::ClientConfig>) -> Doh {
        let at_443 = RESOLVERS.iter().map(|ip| SocketAddr::new(*ip, 443));
        Doh::with(tls, at_443.collect())
    }

    pub(super) fn with(tls: Arc<rustls::ClientConfig>, resolvers: Vec<SocketAddr>) -> Doh {
        Doh {
            tls,
            resolvers,
            good: AtomicUsize::new(0),
            kept: Mutex::default(),
        }
    }

    /// The IPv4 addresses of `host` (Discord's names have no others that matter).
    pub async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>> {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let old = {
            let kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
            match kept.get(&host) {
                Some(k) if Instant::now() < k.until => return Ok(k.addresses.clone()),
                k => k.map(|k| k.addresses.clone()),
            }
        };
        match self.ask_all(&host).await {
            Ok((addresses, ttl)) => {
                let ttl = u64::from(ttl).clamp(*KEEP.start(), *KEEP.end());
                let until = Instant::now() + Duration::from_secs(ttl);
                let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
                kept.insert(
                    host,
                    Kept {
                        addresses: addresses.clone(),
                        until,
                    },
                );
                Ok(addresses)
            }
            // An answer that is too old is better than none, and good for a while: every
            // connection would wait for all resolvers otherwise.
            Err(e) => {
                let old = old.ok_or(e)?;
                let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(k) = kept.get_mut(&host) {
                    k.until = k
                        .until
                        .max(Instant::now() + Duration::from_secs(*KEEP.start()));
                }
                Ok(old)
            }
        }
    }

    async fn ask_all(&self, host: &str) -> Result<(Vec<IpAddr>, u32)> {
        let n = self.resolvers.len();
        let first = self.good.load(Ordering::Relaxed);
        let mut asked: FuturesUnordered<_> = (0..n)
            .map(|i| async move {
                tokio::time::sleep(STAGGER * i as u32).await;
                let which = (first + i) % n;
                let answer = tokio::time::timeout(LIMIT, self.ask(self.resolvers[which], host));
                let answer = answer.await.context("no answer in time").and_then(|r| r);
                (which, answer)
            })
            .collect();
        let mut last = None;
        while let Some((which, answer)) = asked.next().await {
            match answer {
                Ok(found) => {
                    self.good.store(which, Ordering::Relaxed);
                    return Ok(found);
                }
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| anyhow::anyhow!("no resolver")))
    }

    async fn ask(&self, resolver: SocketAddr, host: &str) -> Result<(Vec<IpAddr>, u32)> {
        let tcp = TcpStream::connect(resolver).await?;
        tcp.set_nodelay(true).ok();
        // An address as the name: no name is sent, and the certificate must be for the address.
        let tls = tokio_rustls::TlsConnector::from(self.tls.clone())
            .connect(ServerName::from(resolver.ip()), tcp)
            .await?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake::<
            _,
            Empty<hyper::body::Bytes>,
        >(TokioIo::new(tls))
        .await?;
        let conn = tokio::spawn(conn);
        let _end = AbortOnDrop(conn.abort_handle());
        let request = Request::get(format!("/dns-query?dns={}", base64url(&question(host)?)))
            .header(header::HOST, resolver.ip().to_string())
            .header(header::ACCEPT, "application/dns-message")
            .body(Empty::new())?;
        let answer = sender.send_request(request).await?;
        ensure!(answer.status().is_success(), "{}", answer.status());
        let body = http_body_util::Limited::new(answer.into_body(), 16 * 1024)
            .collect()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        addresses(&body.to_bytes())
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The question "the IPv4 addresses of `host`" as a DNS message (RFC 1035).
fn question(host: &str) -> Result<Vec<u8>> {
    // Id 0 (RFC 8484 asks for it), recursion wanted, one question.
    let mut out = vec![0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in host.split('.') {
        ensure!(
            (1..64).contains(&label.len()) && label.is_ascii(),
            "not a host name"
        );
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    ensure!(out.len() < 12 + 254, "not a host name");
    out.extend_from_slice(&[0, 0, 1, 0, 1]);
    Ok(out)
}

/// The IPv4 addresses in a DNS answer and the shortest TTL among them.
fn addresses(message: &[u8]) -> Result<(Vec<IpAddr>, u32)> {
    let short = || anyhow::anyhow!("a broken DNS answer");
    let u16_at = |at: usize| -> Result<usize> {
        let b = message.get(at..at + 2).ok_or_else(short)?;
        Ok(usize::from(u16::from_be_bytes([b[0], b[1]])))
    };
    // A name ends with an empty label or with a pointer.
    let skip_name = |mut at: usize| -> Result<usize> {
        loop {
            match *message.get(at).ok_or_else(short)? {
                0 => return Ok(at + 1),
                n if n >= 0xc0 => return Ok(at + 2),
                n => at += 1 + usize::from(n),
            }
        }
    };
    let flags = u16_at(2)?;
    ensure!(flags & 0x8000 != 0, "not an answer");
    ensure!(flags & 0xf == 0, "the resolver answered {}", flags & 0xf);
    let (questions, answers) = (u16_at(4)?, u16_at(6)?);
    let mut at = 12;
    for _ in 0..questions {
        at = skip_name(at)? + 4;
    }
    let (mut found, mut ttl) = (Vec::new(), u32::MAX);
    for _ in 0..answers {
        at = skip_name(at)?;
        let (kind, len) = (u16_at(at)?, u16_at(at + 8)?);
        let seconds = message.get(at + 4..at + 8).ok_or_else(short)?;
        let data = message.get(at + 10..at + 10 + len).ok_or_else(short)?;
        // Only the addresses count, not the CNAMEs before them.
        if kind == 1
            && let Ok(ip) = <[u8; 4]>::try_from(data)
        {
            found.push(IpAddr::from(ip));
            ttl = ttl.min(u32::from_be_bytes(seconds.try_into()?));
        }
        at += 10 + len;
    }
    // A resolver may be told to lie too.
    found.retain(|ip| !never_discord(ip));
    if found.is_empty() {
        bail!("no address");
    }
    Ok((found, ttl))
}

fn base64url(bytes: &[u8]) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .chain([0, 0].iter())
            .take(3)
            .fold(0u32, |n, b| n << 8 | u32::from(*b));
        for i in 0..=chunk.len() {
            out.push(LETTERS[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// An address Discord can never have: a known block page, this computer, a home network.
pub fn never_discord(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            BLOCK_PAGES.contains(ip)
                || ip.is_loopback()
                || ip.is_private()
                || ip.is_unspecified()
                || ip.is_link_local()
                || ip.is_broadcast()
        }
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unspecified(),
    }
}

/// Whether the system's answer `system` is a lie, given `true_` from DNS-over-HTTPS (empty when
/// no resolver could be reached: then there is nothing better than the system's answer, and asking
/// again for each connection would only cost seconds). Discord's addresses differ from place to
/// place but stay in the same few networks, so one address near a true one is enough.
pub fn is_lie(system: &[IpAddr], true_: &[IpAddr]) -> bool {
    if true_.is_empty() || system.iter().any(stands_in) {
        return false;
    }
    if system.iter().all(never_discord) {
        return true; // also: no answer at all
    }
    !system.iter().any(|a| true_.iter().any(|b| near(a, b)))
}

/// An address of 198.18.0.0/15, which nobody has on the internet: VPN programs (Clash, sing-box)
/// answer with one for each name and send what goes there to the name's real server.
fn stands_in(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.octets()[0] == 198 && ip.octets()[1] & 0xfe == 18)
}

fn near(a: &IpAddr, b: &IpAddr) -> bool {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => a.octets()[..2] == b.octets()[..2],
        // Only IPv4 is asked for: an IPv6 answer proves nothing either way.
        (IpAddr::V6(_), _) | (_, IpAddr::V6(_)) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ips(list: &[&str]) -> Vec<IpAddr> {
        list.iter().map(|s| s.parse().unwrap()).collect()
    }

    #[test]
    fn asks_as_the_rfc_says() {
        // The example of RFC 8484, 4.1.1.
        assert_eq!(
            base64url(&question("www.example.com").unwrap()),
            "AAABAAABAAAAAAAAA3d3dwdleGFtcGxlA2NvbQAAAQAB"
        );
        assert!(question("a..b").is_err());
        assert!(question(&"a".repeat(64)).is_err());
    }

    fn answer(records: &[(u16, u32, &[u8])]) -> Vec<u8> {
        let mut m = question("discord.com").unwrap();
        (m[2], m[3], m[7]) = (0x81, 0x80, records.len() as u8);
        for (kind, ttl, data) in records {
            m.extend_from_slice(&[0xc0, 12]);
            m.extend_from_slice(&kind.to_be_bytes());
            m.extend_from_slice(&[0, 1]);
            m.extend_from_slice(&ttl.to_be_bytes());
            m.extend_from_slice(&(data.len() as u16).to_be_bytes());
            m.extend_from_slice(data);
        }
        m
    }

    #[test]
    fn reads_the_addresses() {
        let m = answer(&[
            (5, 5, &[0xc0, 12]),
            (1, 300, &[162, 159, 128, 233]),
            (1, 200, &[162, 159, 135, 232]),
        ]);
        let (found, ttl) = addresses(&m).unwrap();
        assert_eq!(found, ips(&["162.159.128.233", "162.159.135.232"]));
        assert_eq!(ttl, 200);
        for n in 0..m.len() {
            assert!(addresses(&m[..n]).is_err(), "{n}");
        }
        // The block page through DNS-over-HTTPS is no answer either.
        assert!(addresses(&answer(&[(1, 9, &[195, 175, 254, 2])])).is_err());
        let mut refused = m.clone();
        refused[3] |= 5;
        assert!(addresses(&refused).is_err());
    }

    #[tokio::test]
    async fn without_a_resolver_an_old_answer_is_not_asked_for_each_time() {
        let doh = Doh::with(crate::upstream_tls(None), Vec::new());
        let old = Kept {
            addresses: ips(&["162.159.128.233"]),
            until: Instant::now(),
        };
        let kept = |doh: &Doh| doh.kept.lock().unwrap()["discord.com"].until > Instant::now();
        doh.kept.lock().unwrap().insert("discord.com".into(), old);
        assert!(!kept(&doh));
        let found = doh.resolve("discord.com").await.unwrap();
        assert_eq!(found, ips(&["162.159.128.233"]));
        assert!(
            kept(&doh),
            "the next connection does not wait for the resolvers"
        );
    }

    #[test]
    fn tells_a_lie_from_another_true_address() {
        let truth = ips(&["162.159.128.233"]);
        assert!(is_lie(&[], &truth));
        // Without a true address there is nothing to use instead.
        assert!(!is_lie(&[], &[]));
        assert!(!is_lie(&ips(&["195.175.254.2"]), &[]));
        // A VPN's stand-in address: it knows the way to Discord by it.
        assert!(!is_lie(&ips(&["198.18.0.7"]), &truth));
        assert!(is_lie(&ips(&["0.0.0.0"]), &truth));
        assert!(is_lie(&ips(&["5.5.5.5"]), &truth));
        assert!(!is_lie(&ips(&["162.159.135.232"]), &truth));
        assert!(!is_lie(&ips(&["5.5.5.5"]), &[]), "nothing to compare with");
        assert!(!is_lie(&ips(&["2606:4700::1"]), &truth));
    }
}
