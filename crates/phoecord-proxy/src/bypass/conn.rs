//! One outgoing connection of the proxy. With the bypass off (and for every host that is not
//! Discord's) it is the plain socket. With it on, the start of the connection goes out by the
//! recipe in use, and a connection that dies the way blocked ones do is reported to the ladder.

use super::shape::{self, Op, Recipe, Start};
use phoecord_bypass::Part;
use std::collections::VecDeque;
use std::future::Future;
use std::io::{self, IoSlice};
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, Interest, ReadBuf};
use tokio::net::{TcpSocket, TcpStream};
use tokio::sync::mpsc::UnboundedSender;
use tokio::time::Sleep;

/// Between two pieces, so that each is a packet of its own (and has left before the TTL is back).
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 60 } else { 10 });
/// Written that long ago without a byte back: the connection was frozen, not idle.
const SILENCE: Duration = Duration::from_secs(8);
/// A reset after this much is a connection's ordinary end; filters act in the first 16 KB or so.
const EARLY: u64 = 64 * 1024;

/// Connects with TCP timestamps, which Windows leaves out by default. Half of Flow's strategies
/// mark their fake packets by an old one: without them Discord takes the fake for real. An option
/// of this socket only, set before it connects; the PC's own setting is not touched.
pub(super) async fn connect_stamped(to: SocketAddr) -> io::Result<TcpStream> {
    let socket = match to {
        SocketAddr::V4(_) => TcpSocket::new_v4(),
        SocketAddr::V6(_) => TcpSocket::new_v6(),
    }?;
    #[cfg(windows)]
    if let Err(e) = super::win::stamp(&socket) {
        tracing::debug!("bypass: no TCP timestamps: {e}");
    }
    socket.connect(to).await
}

/// A connection to the internet, as [`crate::egress::connect`] makes it.
pub struct Out {
    tcp: TcpStream,
    shape: Option<Box<Shape>>,
    watch: Option<Watch>,
    received: u64,
}

impl std::fmt::Debug for Out {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.tcp.fmt(f)
    }
}

impl From<TcpStream> for Out {
    fn from(tcp: TcpStream) -> Out {
        Out {
            tcp,
            shape: None,
            watch: None,
            received: 0,
        }
    }
}

impl Out {
    pub fn set_nodelay(&self, on: bool) -> io::Result<()> {
        self.tcp.set_nodelay(on)
    }

    /// Bytes from the network so far, as a filter counts them: with TLS's own.
    pub(super) fn received(&self) -> u64 {
        self.received
    }

    /// Starts this connection by `recipe`.
    pub fn shaped(self, recipe: &'static Recipe) -> Out {
        self.shaped_with(recipe, PAUSE)
    }

    pub(super) fn shaped_with(mut self, recipe: &'static Recipe, pause: Duration) -> Out {
        // Without it the system may join two pieces into one packet.
        self.tcp.set_nodelay(true).ok();
        self.shape = Some(Box::new(Shape {
            recipe,
            pause,
            held: Vec::new(),
            ops: None,
            sent: 0,
            ttl: None,
            sleep: None,
        }));
        self
    }

    /// Reports to `to` when this connection to a host of `part` dies like a blocked one.
    pub fn watched(mut self, part: Part, to: UnboundedSender<Part>) -> Out {
        self.watch = Some(Watch {
            part,
            to,
            asked: None,
            read: 0,
            broke: false,
        });
        self
    }

    /// Sends what the recipe still has to send; `Ready` once nothing is left.
    fn poll_shape(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Some(shape) = &mut self.shape else {
            return Poll::Ready(Ok(()));
        };
        if shape.ops.is_none() {
            return Poll::Ready(Ok(()));
        }
        ready!(shape.poll_send(&self.tcp, cx))?;
        self.shape = None;
        Poll::Ready(Ok(()))
    }
}

struct Shape {
    recipe: &'static Recipe,
    pause: Duration,
    /// The start of the connection, until it is known what it is.
    held: Vec<u8>,
    /// What is left to send, once that is known.
    ops: Option<VecDeque<Op>>,
    /// Bytes of the first op already sent.
    sent: usize,
    /// The TTL to put back.
    ttl: Option<u32>,
    sleep: Option<Pin<Box<Sleep>>>,
}

impl Shape {
    /// Takes the next bytes of the start; plans the sending once it is complete.
    fn take(&mut self, bytes: &[u8]) {
        self.held.extend_from_slice(bytes);
        match shape::look(&self.held) {
            Start::More => {}
            Start::Hello => self.ops = Some(shape::plan(self.recipe, &self.held).into()),
            Start::Other => self.as_it_is(),
        }
    }

    fn as_it_is(&mut self) {
        self.ops = Some(VecDeque::from([Op::Send(std::mem::take(&mut self.held))]));
    }

    fn poll_send(&mut self, tcp: &TcpStream, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            if let Some(sleep) = &mut self.sleep {
                ready!(sleep.as_mut().poll(cx));
                self.sleep = None;
                if let Some(ttl) = self.ttl.take() {
                    set_ttl(tcp, ttl)?;
                }
            }
            let Some(op) = self.ops.as_ref().and_then(|ops| ops.front()) else {
                return Poll::Ready(Ok(()));
            };
            let (bytes, urgent) = match op {
                Op::Send(b) => (b, false),
                Op::SendUrgent(b) => (b, true),
                Op::SendLate(b) => {
                    if self.ttl.is_none() && self.sent == 0 {
                        // Where the TTL cannot be set this is a plain split.
                        self.ttl = ttl(tcp).ok().filter(|_| set_ttl(tcp, 1).is_ok());
                    }
                    (b, false)
                }
            };
            while self.sent < bytes.len() {
                ready!(tcp.poll_write_ready(cx))?;
                let left = &bytes[self.sent..];
                let sent = if urgent {
                    tcp.try_io(Interest::WRITABLE, || {
                        socket2::SockRef::from(tcp).send_out_of_band(left)
                    })
                } else {
                    tcp.try_write(left)
                };
                match sent {
                    // The last byte sent was the urgent one: half a piece cannot be repaired.
                    Ok(n) if urgent && n < left.len() => {
                        return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
                    }
                    Ok(0) => return Poll::Ready(Err(io::ErrorKind::WriteZero.into())),
                    Ok(n) => self.sent += n,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) => return Poll::Ready(Err(e)),
                }
            }
            self.sent = 0;
            let ops = self.ops.as_mut().expect("an op was sent");
            ops.pop_front();
            if !ops.is_empty() {
                self.sleep = Some(Box::pin(tokio::time::sleep(self.pause)));
            }
        }
    }
}

fn ttl(tcp: &TcpStream) -> io::Result<u32> {
    let s = socket2::SockRef::from(tcp);
    if tcp.peer_addr()?.is_ipv6() {
        s.unicast_hops_v6()
    } else {
        s.ttl_v4()
    }
}

fn set_ttl(tcp: &TcpStream, ttl: u32) -> io::Result<()> {
    let s = socket2::SockRef::from(tcp);
    if tcp.peer_addr()?.is_ipv6() {
        s.set_unicast_hops_v6(ttl)
    } else {
        s.set_ttl_v4(ttl)
    }
}

/// What a connection looked like, to tell a blocked one from one that simply ended.
struct Watch {
    part: Part,
    to: UnboundedSender<Part>,
    /// When something was written that no byte has answered yet.
    asked: Option<Instant>,
    read: u64,
    /// The network ended it with an error, or before a single byte came.
    broke: bool,
}

impl Watch {
    fn read(&mut self, result: &io::Result<()>, bytes: usize, wanted: bool) {
        match result {
            Ok(()) if bytes > 0 => {
                self.read += bytes as u64;
                self.asked = None;
            }
            Ok(()) => self.broke |= wanted && self.read == 0,
            Err(_) => self.broke |= self.read < EARLY,
        }
    }

    fn wrote(&mut self, result: &io::Result<usize>) {
        match result {
            Ok(_) => _ = self.asked.get_or_insert_with(Instant::now),
            Err(_) => self.broke |= self.read < EARLY,
        }
    }

    fn blocked(&self) -> bool {
        self.broke || self.asked.is_some_and(|at| at.elapsed() >= SILENCE)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if self.blocked() {
            let _ = self.to.send(self.part);
        }
    }
}

impl AsyncRead for Out {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let me = &mut *self;
        // Whoever waits for the answer also sends the rest of the start.
        if let Poll::Ready(Err(e)) = me.poll_shape(cx) {
            return Poll::Ready(Err(e));
        }
        let (before, wanted) = (buf.filled().len(), buf.remaining() > 0);
        let result = ready!(Pin::new(&mut me.tcp).poll_read(cx, buf));
        let bytes = buf.filled().len() - before;
        me.received += bytes as u64;
        if let Some(watch) = &mut me.watch {
            watch.read(&result, bytes, wanted);
        }
        Poll::Ready(result)
    }
}

impl AsyncWrite for Out {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let me = &mut *self;
        if let Some(shape) = &mut me.shape
            && shape.ops.is_none()
        {
            shape.take(buf);
            let result = match me.poll_shape(cx) {
                Poll::Ready(Err(e)) => Err(e),
                // The rest goes out with the next write, flush or read.
                _ => Ok(buf.len()),
            };
            if let Some(watch) = &mut me.watch {
                watch.wrote(&result);
            }
            return Poll::Ready(result);
        }
        ready!(me.poll_shape(cx))?;
        let result = ready!(Pin::new(&mut me.tcp).poll_write(cx, buf));
        if let Some(watch) = &mut me.watch {
            watch.wrote(&result);
        }
        Poll::Ready(result)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        if self.shape.is_some() {
            let first = bufs.iter().find(|b| !b.is_empty());
            return self.poll_write(cx, first.map_or(&[][..], |b| b));
        }
        let me = &mut *self;
        let result = ready!(Pin::new(&mut me.tcp).poll_write_vectored(cx, bufs));
        if let Some(watch) = &mut me.watch {
            watch.wrote(&result);
        }
        Poll::Ready(result)
    }

    fn is_write_vectored(&self) -> bool {
        self.tcp.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(self.poll_shape(cx))?;
        Pin::new(&mut self.tcp).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if let Some(shape) = &mut self.shape
            && shape.ops.is_none()
            && !shape.held.is_empty()
        {
            shape.as_it_is();
        }
        ready!(self.poll_shape(cx))?;
        Pin::new(&mut self.tcp).poll_shutdown(cx)
    }
}
