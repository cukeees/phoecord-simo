//! Kept-alive HTTPS connections to the real hosts, shared by every client connection.
//!
//! The client (Phoenix speaks HTTP/1.1 to the proxy) opens and drops connections to the proxy as
//! it likes; before this pool every one of them got its own connection to Discord, so the first
//! request on a new client connection (often a message send after a quiet minute) waited for a
//! TCP and a TLS handshake to Discord. Now:
//!
//! * connections to one host (and one `upstream` route) are kept here and reused by any client
//!   connection, a busy one (its answer still streaming) is skipped;
//! * a new client connection warms one up in the background ([`HostPool::warm`]) while the client
//!   is still in its TLS handshake with the proxy, so the request usually finds it ready;
//! * when Discord closes an idle connection and the host was used in the last
//!   [`KEEP_WARM_FOR`], a new one is opened at once, so the next send does not pay for it;
//! * a request that never left (the connection closed under it) is sent again on a fresh
//!   connection instead of failing with 502; a GET that left and got no answer from a kept
//!   connection is too, once, since asking twice changes nothing;
//! * a connection idle for [`MAX_AGE`] is not used any more: after sleep or a network change it
//!   still looks open here though the far side is long gone.

use crate::egress;
use crate::rest::{Body, empty};
use anyhow::{Context, Result};
use hyper::body::{Body as _, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::Notify;

/// Connections kept per host; more are closed after their request.
const MAX_IDLE: usize = 8;
/// After a request, keep one connection open (re-opening it when Discord closes it) this long.
pub const KEEP_WARM_FOR: Duration = Duration::from_secs(10 * 60);
/// A connection idle this long is closed instead of used. Discord closes idle ones itself after a
/// few minutes, which a computer that slept meanwhile never hears.
const MAX_AGE: Duration = Duration::from_secs(2 * 60);
/// A connection that lived less than this is not replaced when it closes (no reconnect loop when
/// the far side closes every connection at once).
const MIN_LIFE_FOR_REWARM: Duration = Duration::from_secs(5);

/// The longest opening one connection may take: over what a slow network, or an `upstream` proxy
/// at both its limits, needs, so only an attempt nobody answers ends here.
pub const CONNECT_LIMIT: Duration = Duration::from_secs(45);
/// How long a request waits for a connection being opened in the background before it opens its
/// own beside it; whichever is ready first carries it.
const WARM_WAIT: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 2 });

/// `connecting`, given up after [`CONNECT_LIMIT`].
pub async fn limited<T>(connecting: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(CONNECT_LIMIT, connecting)
        .await
        .map_err(|_| anyhow::anyhow!("no answer in {} s", CONNECT_LIMIT.as_secs()))?
}

/// How the connection of one request was found, for the timing log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conn {
    /// An open, idle connection.
    Reused,
    /// One opened in the background for this client connection (or kept warm).
    Warmed,
    /// Opened for this request: a TCP and a TLS handshake to the host.
    New,
}

impl Conn {
    pub fn as_str(self) -> &'static str {
        match self {
            Conn::Reused => "reused",
            Conn::Warmed => "warmed",
            Conn::New => "new",
        }
    }
}

/// What [`HostPool::send`] says about its request besides the answer.
#[derive(Clone, Copy, Debug)]
pub struct Sent {
    pub conn: Conn,
    /// Time spent getting the connection (waiting for a warm-up or a fresh handshake).
    pub connect: Duration,
    /// From handing the request over to the answer's head: the network and the host.
    pub wait: Duration,
    /// The request was sent again on a fresh connection.
    pub retried: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    host: String,
    route: Option<egress::Upstream>,
}

/// Every [`HostPool`] of the proxy.
#[derive(Default)]
pub struct Pool {
    hosts: Mutex<HashMap<Key, Arc<HostPool>>>,
    /// Tests only: plain TCP to this address instead of TLS to the host.
    test: Mutex<Option<SocketAddr>>,
}

impl Pool {
    /// The pool of `host` through `route` (`None`: direct), made on first use.
    pub fn host(
        &self,
        host: &str,
        tls: &Arc<rustls::ClientConfig>,
        route: Option<egress::Upstream>,
    ) -> Arc<HostPool> {
        let key = Key {
            host: host.to_string(),
            route,
        };
        let test = *self.test.lock().unwrap();
        self.hosts
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_insert_with(|| {
                Arc::new(HostPool {
                    host: key.host,
                    route: key.route,
                    tls: tls.clone(),
                    test,
                    idle: Mutex::new(Vec::new()),
                    warming: AtomicBool::new(false),
                    warmed: Notify::new(),
                    last_used: Mutex::new(None),
                })
            })
            .clone()
    }

    /// Closes the kept connections (an answer still coming is read to its end): the way out
    /// changed (`bypass`), and one opened the old way may be frozen.
    pub fn forget_kept(&self) {
        for pool in self.hosts.lock().unwrap().values() {
            pool.idle.lock().unwrap().clear();
        }
    }

    /// Connect to a plain HTTP server on loopback instead of the real hosts. **Tests only.**
    pub fn set_test_target(&self, addr: Option<SocketAddr>) {
        *self.test.lock().unwrap() = addr;
        self.hosts.lock().unwrap().clear();
    }
}

/// A kept connection and since when, by both clocks: `Instant` stands still while a Mac or a
/// Linux computer sleeps, and the wall clock can be set back.
struct Kept {
    sender: SendRequest<Body>,
    since: Instant,
    wall: SystemTime,
}

impl Kept {
    fn new(sender: SendRequest<Body>) -> Kept {
        Kept {
            sender,
            since: Instant::now(),
            wall: SystemTime::now(),
        }
    }

    fn usable(&self, now: Instant, wall: SystemTime) -> bool {
        !self.sender.is_closed()
            && now.saturating_duration_since(self.since) < MAX_AGE
            && wall.duration_since(self.wall).unwrap_or_default() < MAX_AGE
    }
}

/// The kept connections to one host.
pub struct HostPool {
    host: String,
    route: Option<egress::Upstream>,
    tls: Arc<rustls::ClientConfig>,
    test: Option<SocketAddr>,
    /// Open connections, the most recently used last. Some may be busy (an answer streaming).
    idle: Mutex<Vec<Kept>>,
    /// A connection is being opened in the background ([`HostPool::warm`]); it goes to `idle`.
    warming: AtomicBool,
    /// Woken when a background connect ends (well or not).
    warmed: Notify,
    last_used: Mutex<Option<Instant>>,
}

impl HostPool {
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Whether an open connection is ready for a request right now.
    fn has_ready(&self) -> bool {
        let mut idle = self.idle.lock().unwrap();
        let (now, wall) = (Instant::now(), SystemTime::now());
        idle.retain(|k| k.usable(now, wall));
        idle.iter().any(|k| k.sender.is_ready())
    }

    /// The most recently used open connection that is ready for a request.
    fn take_ready(&self) -> Option<SendRequest<Body>> {
        let mut idle = self.idle.lock().unwrap();
        let (now, wall) = (Instant::now(), SystemTime::now());
        idle.retain(|k| k.usable(now, wall));
        let i = idle.iter().rposition(|k| k.sender.is_ready())?;
        Some(idle.remove(i).sender)
    }

    /// Start opening a connection in the background unless one is ready or already opening.
    pub fn warm(self: &Arc<Self>) {
        if self.has_ready() || self.warming.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        tokio::spawn(async move {
            match me.connect().await {
                Ok(mut s) => {
                    if s.ready().await.is_ok() {
                        me.checkin(s);
                    }
                }
                Err(e) => tracing::debug!("{}: warming a connection failed: {e:#}", me.host),
            }
            me.warming.store(false, Ordering::SeqCst);
            me.warmed.notify_waiters();
        });
    }

    /// Open a new connection. Its driver task re-warms the pool when the host closes it while
    /// the pool is in use.
    async fn connect(self: &Arc<Self>) -> Result<SendRequest<Body>> {
        limited(self.open()).await
    }

    async fn open(self: &Arc<Self>) -> Result<SendRequest<Body>> {
        let weak = Arc::downgrade(self);
        if let Some(addr) = self.test {
            let tcp = tokio::net::TcpStream::connect(addr).await?;
            tcp.set_nodelay(true).ok();
            return handshake(TokioIo::new(tcp), weak).await;
        }
        let tcp = egress::connect(self.route.as_ref(), &self.host, 443)
            .await
            .with_context(|| format!("connecting to {}", self.host))?;
        tcp.set_nodelay(true).ok();
        let name = ServerName::try_from(self.host.clone())?;
        let tls = tokio_rustls::TlsConnector::from(self.tls.clone())
            .connect(name, tcp)
            .await?;
        handshake(TokioIo::new(tls), weak).await
    }

    /// A connection for one request, and how it was found.
    async fn checkout(self: &Arc<Self>) -> Result<(SendRequest<Body>, Conn)> {
        // Registered before looking, so a warm-up that ends in between is not missed.
        let warmed = self.warmed.notified();
        tokio::pin!(warmed);
        warmed.as_mut().enable();
        if let Some(s) = self.take_ready() {
            return Ok((s, Conn::Reused));
        }
        if self.warming.load(Ordering::SeqCst) {
            // That attempt may hang (begun on a network that is gone), so it is not waited for alone.
            let own = async {
                tokio::time::sleep(WARM_WAIT).await;
                self.connect().await
            };
            tokio::select! {
                biased;
                () = &mut warmed => {
                    if let Some(s) = self.take_ready() {
                        return Ok((s, Conn::Warmed));
                    }
                }
                own = own => {
                    let mut s = own?;
                    s.ready().await?;
                    return Ok((s, Conn::New));
                }
            }
        }
        let mut s = self.connect().await?;
        s.ready().await?;
        Ok((s, Conn::New))
    }

    /// Give a connection back after its request; it is reused once its answer has been read.
    fn checkin(&self, s: SendRequest<Body>) {
        if s.is_closed() {
            return;
        }
        let mut idle = self.idle.lock().unwrap();
        idle.push(Kept::new(s));
        if idle.len() > MAX_IDLE {
            // The oldest that is not busy goes; if all are busy, the oldest.
            let i = idle.iter().position(|k| k.sender.is_ready()).unwrap_or(0);
            idle.remove(i);
        }
    }

    /// Send one request (origin-form URI, `Host` header set) and return the answer's head.
    pub async fn send(self: &Arc<Self>, req: Request<Body>) -> Result<(Response<Incoming>, Sent)> {
        *self.last_used.lock().unwrap() = Some(Instant::now());
        let started = Instant::now();
        let (mut s, conn) = self.checkout().await?;
        let connect = started.elapsed();
        let sent_at = Instant::now();
        // Only a kept connection can have died unnoticed; a new one that fails says so.
        let again = (conn != Conn::New).then(|| copy_of_get(&req)).flatten();
        match s.try_send_request(req).await {
            Ok(r) => {
                let wait = sent_at.elapsed();
                self.checkin(s);
                Ok((
                    r,
                    Sent {
                        conn,
                        connect,
                        wait,
                        retried: false,
                    },
                ))
            }
            Err(mut e) => {
                // Never written: the connection closed under it (an idle one the host had just
                // dropped). Safe to send again, even a POST. One that was written may have reached
                // the host: only a GET without an answer goes again, never what could send a
                // message twice.
                let Some(req) = e.take_message().or(again) else {
                    return Err(e.into_error().into());
                };
                if e.error().is_parse() {
                    return Err(e.into_error().into());
                }
                tracing::debug!(
                    "{}: the kept connection was closed; sending the request again",
                    self.host
                );
                let again = Instant::now();
                let mut s = self.connect().await?;
                s.ready().await?;
                let connect = connect + again.elapsed();
                let sent_at = Instant::now();
                let r = s.send_request(req).await?;
                let wait = sent_at.elapsed();
                self.checkin(s);
                Ok((
                    r,
                    Sent {
                        conn: Conn::New,
                        connect,
                        wait,
                        retried: true,
                    },
                ))
            }
        }
    }

    /// Whether the pool was used recently enough to keep a connection warm.
    fn in_use(&self) -> bool {
        self.last_used
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() < KEEP_WARM_FOR)
    }

    /// One of this host's connections ended (closed by the host, mostly after idling).
    fn closed(self: &Arc<Self>, lived: Duration) {
        if lived >= MIN_LIFE_FOR_REWARM && self.in_use() {
            self.warm();
        }
    }
}

/// The same request once more, for a GET without a body; `None` for any other.
fn copy_of_get(req: &Request<Body>) -> Option<Request<Body>> {
    if req.method() != Method::GET || !req.body().is_end_stream() {
        return None;
    }
    let mut copy = Request::new(empty());
    *copy.method_mut() = Method::GET;
    *copy.uri_mut() = req.uri().clone();
    *copy.version_mut() = req.version();
    *copy.headers_mut() = req.headers().clone();
    Some(copy)
}

async fn handshake<T>(io: TokioIo<T>, pool: Weak<HostPool>) -> Result<SendRequest<Body>>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    let (sender, conn) = hyper::client::conn::http1::handshake(io).await?;
    let opened = Instant::now();
    tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::debug!("upstream connection closed: {e}");
        }
        if let Some(p) = pool.upgrade() {
            p.closed(opened.elapsed());
        }
    });
    Ok(sender)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest::full;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn pool(addr: SocketAddr) -> Arc<HostPool> {
        let pool = Pool::default();
        pool.set_test_target(Some(addr));
        pool.host("discord.com", &crate::upstream_tls(None), None)
    }

    fn request(method: Method, body: &'static str) -> Request<Body> {
        let body = if body.is_empty() { empty() } else { full(body) };
        let mut r = Request::new(body);
        *r.method_mut() = method;
        *r.uri_mut() = "/api/v9/x".parse().unwrap();
        r.headers_mut()
            .insert("host", "discord.com".parse().unwrap());
        r
    }

    /// Answers the first request of a connection and hangs up on the second one, once it has
    /// read it. Counts the requests it read.
    async fn hangs_up_on_the_second() -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let counter = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let counter = counter.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    for answer in [true, false] {
                        if s.read(&mut buf).await.unwrap_or(0) == 0 {
                            return;
                        }
                        counter.fetch_add(1, Ordering::SeqCst);
                        if answer {
                            let ok = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n";
                            s.write_all(ok).await.unwrap();
                        }
                    }
                });
            }
        });
        (addr, seen)
    }

    /// Sends the first request and waits until its connection is ready again.
    async fn used_once(p: &Arc<HostPool>) {
        let (_, sent) = p.send(request(Method::GET, "")).await.unwrap();
        assert_eq!(sent.conn, Conn::New);
        for _ in 0..200 {
            if p.has_ready() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the connection was not kept");
    }

    #[tokio::test]
    async fn a_get_a_dead_connection_swallowed_is_sent_again_once() {
        let (addr, seen) = hangs_up_on_the_second().await;
        let p = pool(addr);
        used_once(&p).await;
        let (answer, sent) = p.send(request(Method::GET, "")).await.unwrap();
        assert_eq!(answer.status(), 200);
        assert!(sent.retried);
        assert_eq!(seen.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_post_that_may_have_arrived_is_never_sent_again() {
        let (addr, seen) = hangs_up_on_the_second().await;
        let p = pool(addr);
        used_once(&p).await;
        assert!(p.send(request(Method::POST, "{}")).await.is_err());
        assert_eq!(seen.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_background_connect_that_hangs_holds_no_request() {
        let (addr, _) = hangs_up_on_the_second().await;
        let p = pool(addr);
        p.warming.store(true, Ordering::SeqCst); // one that never ends
        let sending = p.send(request(Method::POST, "{}"));
        let sent = tokio::time::timeout(Duration::from_secs(10), sending).await;
        assert_eq!(sent.expect("not held").unwrap().1.conn, Conn::New);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_connect_gets_through_and_a_dead_one_ends() {
        let slow = async {
            tokio::time::sleep(Duration::from_secs(40)).await;
            Ok(1)
        };
        assert_eq!(limited(slow).await.unwrap(), 1);
        assert!(limited(std::future::pending::<Result<()>>()).await.is_err());
    }

    #[tokio::test]
    async fn a_connection_idle_too_long_by_either_clock_is_not_used() {
        let (addr, _) = hangs_up_on_the_second().await;
        let p = pool(addr);
        used_once(&p).await;
        let kept = p.idle.lock().unwrap().pop().unwrap();
        let (now, wall) = (kept.since, kept.wall);
        assert!(kept.usable(now, wall));
        assert!(!kept.usable(now + MAX_AGE, wall));
        assert!(!kept.usable(now, wall + MAX_AGE), "asleep meanwhile");
        assert!(kept.usable(now, wall - MAX_AGE), "the clock was set back");
    }
}
