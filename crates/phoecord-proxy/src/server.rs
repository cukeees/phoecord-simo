//! The local HTTP proxy. Clients send `CONNECT host:443`; Discord's API and gateway hosts are opened up
//! with a certificate from the local CA, everything else (CDN, media, voice, other sites) is tunnelled
//! through byte for byte.

use crate::Proxy;
use crate::gateway;
use crate::rest::{self, Body, empty, full};
use anyhow::Result;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

pub async fn bind(addr: &str) -> Result<TcpListener> {
    Ok(TcpListener::bind(addr).await?)
}

/// `GET` this path on the listener to learn that a PhoeCord proxy (and which version) is there. Like
/// everything the listener serves, it answers loopback peers only.
pub const IDENTITY_PATH: &str = "/__phoecord";

/// What [`IDENTITY_PATH`] answers: `phoecord <version>`.
pub fn identity_body() -> String {
    format!("phoecord {}\n", env!("CARGO_PKG_VERSION"))
}

/// Only this computer may use the proxy.
fn allowed(peer: &SocketAddr) -> bool {
    peer.ip().is_loopback()
}

/// How many connections this process's proxy has accepted (a launch that hangs says whether its
/// client ever reached the proxy).
pub static ACCEPTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pause after a failed accept, so running out of sockets does not spin.
const ACCEPT_PAUSE: std::time::Duration = std::time::Duration::from_millis(100);

/// The next connection. A failed accept (no free file descriptor, a client that gave up while it
/// waited) is that attempt's problem alone: the proxy goes on.
async fn next_connection<T, F>(mut accept: impl FnMut() -> F) -> T
where
    F: Future<Output = std::io::Result<T>>,
{
    let mut failed = 0u64;
    loop {
        match accept().await {
            Ok(conn) => return conn,
            Err(e) => {
                if failed.is_multiple_of(100) {
                    tracing::warn!("a connection was not accepted, trying again: {e}");
                }
                failed += 1;
                tokio::time::sleep(ACCEPT_PAUSE).await;
            }
        }
    }
}

pub async fn serve(app: Arc<Proxy>, listener: TcpListener) -> Result<()> {
    app.spawn_timers();
    #[cfg(windows)]
    crate::media::offer(app.shared.timers.clone());
    loop {
        let (sock, peer) = next_connection(|| listener.accept()).await;
        if ACCEPTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
            tracing::info!("the first connection reached the proxy from {peer}");
        }
        if !allowed(&peer) {
            tracing::warn!("refused a connection from {peer}: PhoeCord only serves this computer");
            continue;
        }
        sock.set_nodelay(true).ok();
        let app = app.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| front(app.clone(), req, peer));
            if let Err(e) = http1::Builder::new()
                .serve_connection(TokioIo::new(sock), svc)
                .with_upgrades()
                .await
            {
                tracing::debug!("proxy connection: {e}");
            }
        });
    }
}

async fn front(
    app: Arc<Proxy>,
    req: Request<Incoming>,
    peer: SocketAddr,
) -> Result<Response<Body>, Infallible> {
    if req.uri().authority().is_none() && crate::dev::is_dev_path(req.uri().path()) {
        return Ok(crate::dev::handle(app, req, peer).await);
    }
    if req.method() == Method::GET
        && req.uri().authority().is_none()
        && req.uri().path() == IDENTITY_PATH
    {
        return Ok(Response::new(full(identity_body())));
    }
    if req.method() != Method::CONNECT {
        let mut r = Response::new(full(
            "PhoeCord is an HTTPS proxy: use it as the client's proxy (CONNECT).\n",
        ));
        *r.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
        return Ok(r);
    }
    let Some(auth) = req.uri().authority().cloned() else {
        let mut r = Response::new(empty());
        *r.status_mut() = StatusCode::BAD_REQUEST;
        return Ok(r);
    };
    let host = auth.host().to_string();
    let port = auth.port_u16().unwrap_or(443);
    let intercept = port == 443 && app.cfg().intercepts(&host);
    // The client behind `peer` is who plugins answer on this connection (SoundboardToVoice).
    tokio::spawn(crate::mic_relay::CLIENT.scope(peer, async move {
        let upgraded = match hyper::upgrade::on(req).await {
            Ok(u) => u,
            Err(e) => return tracing::debug!("CONNECT upgrade failed: {e}"),
        };
        let io = TokioIo::new(upgraded);
        let result = if intercept {
            mitm(app, io, host.clone()).await
        } else {
            match app.upstream_route() {
                Ok(route) => tunnel(io, &host, port, route).await,
                Err(e) => Err(e),
            }
        };
        if let Err(e) = result {
            tracing::debug!("{host}:{port}: {e:#}");
        }
    }));
    Ok(Response::new(empty()))
}

async fn tunnel(
    mut io: TokioIo<hyper::upgrade::Upgraded>,
    host: &str,
    port: u16,
    route: Option<crate::egress::Upstream>,
) -> Result<()> {
    let mut up = crate::egress::connect(route.as_ref(), host, port).await?;
    up.set_nodelay(true).ok();
    tokio::io::copy_bidirectional(&mut io, &mut up).await?;
    Ok(())
}

async fn mitm(app: Arc<Proxy>, io: TokioIo<hyper::upgrade::Upgraded>, host: String) -> Result<()> {
    let upstream = app.host_pool(&host)?;
    // Open a connection to the host while the client is still in its TLS handshake with us, so
    // its first request does not wait for one (the gateway host opens its own websocket).
    if !host.to_ascii_lowercase().contains("gateway") {
        upstream.warm();
    }
    let tls = tokio_rustls::TlsAcceptor::from(app.server_tls.clone())
        .accept(io)
        .await?;
    let svc = service_fn(move |req: Request<Incoming>| {
        let (app, upstream, host) = (app.clone(), upstream.clone(), host.clone());
        async move {
            if gateway::is_upgrade(&req) {
                Ok::<_, Infallible>(gateway::upgrade(app, req, host).await.unwrap_or_else(|e| {
                    tracing::warn!("gateway: {e:#}");
                    let mut r = Response::new(full("PhoeCord could not reach the gateway"));
                    *r.status_mut() = StatusCode::BAD_GATEWAY;
                    r
                }))
            } else {
                rest::handle(app, upstream, req).await
            }
        }
    });
    http1::Builder::new()
        .serve_connection(TokioIo::new(tls), svc)
        .with_upgrades()
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Paths};
    use phoecord_plugin_runtime::Chain;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    #[tokio::test(start_paused = true)]
    async fn a_failed_accept_does_not_end_the_proxy() {
        let mut tries = 0;
        let got = next_connection(|| {
            tries += 1;
            let answer = match tries {
                1 | 2 => Err(std::io::Error::from(std::io::ErrorKind::ConnectionAborted)),
                _ => Ok(7),
            };
            std::future::ready(answer)
        })
        .await;
        assert_eq!((got, tries), (7, 3));
    }

    #[test]
    fn only_loopback_peers_are_served() {
        assert!(allowed(&"127.0.0.1:5".parse().unwrap()));
        assert!(allowed(&"[::1]:5".parse().unwrap()));
        assert!(!allowed(&"192.168.1.20:5".parse().unwrap()));
        assert!(!allowed(&"8.8.8.8:443".parse().unwrap()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn non_discord_hosts_are_tunnelled_byte_for_byte() {
        // A local echo server stands in for "some other website".
        let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = echo.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            loop {
                match s.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => s.write_all(&buf[..n]).await.unwrap(),
                }
            }
        });

        let dir = std::env::temp_dir().join(format!("phoecord-test-server-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let proxy = Proxy::new(paths, Config::default(), Chain::default(), false).unwrap();
        let listener = bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(proxy, listener));

        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(
            format!(
                "CONNECT 127.0.0.1:{echo_port} HTTP/1.1\r\nHost: 127.0.0.1:{echo_port}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            let n = tokio::time::timeout(std::time::Duration::from_secs(5), c.read(&mut b))
                .await
                .expect("CONNECT answered")
                .unwrap();
            assert_eq!(n, 1, "proxy closed early");
            head.push(b[0]);
        }
        assert!(
            head.starts_with(b"HTTP/1.1 200"),
            "{}",
            String::from_utf8_lossy(&head)
        );

        let payload: Vec<u8> = (0..=255u8).cycle().take(10_000).collect();
        c.write_all(&payload).await.unwrap();
        let mut got = vec![0u8; payload.len()];
        tokio::time::timeout(std::time::Duration::from_secs(5), c.read_exact(&mut got))
            .await
            .expect("echo came back")
            .unwrap();
        assert_eq!(got, payload);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn plain_requests_are_refused() {
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-server2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let proxy = Proxy::new(paths, Config::default(), Chain::default(), false).unwrap();
        let listener = bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(proxy, listener));
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 256];
        let n = tokio::time::timeout(std::time::Duration::from_secs(5), c.read(&mut buf))
            .await
            .expect("proxy answered")
            .unwrap();
        let out = String::from_utf8_lossy(&buf[..n]).into_owned();
        assert!(out.starts_with("HTTP/1.1 405"), "{out}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_listener_says_who_it_is() {
        let dir =
            std::env::temp_dir().join(format!("phoecord-test-server3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let proxy = Proxy::new(paths, Config::default(), Chain::default(), false).unwrap();
        let listener = bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(serve(proxy, listener));
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(
            format!("GET {IDENTITY_PATH} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
        let mut out = String::new();
        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            c.read_to_string(&mut out),
        )
        .await
        .expect("proxy answered")
        .unwrap();
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");
        assert!(out.ends_with(&identity_body()), "{out}");
    }

    #[cfg(windows)]
    mod asking_client {
        use super::*;
        use crate::mic_relay::MicRelay;
        use phoecord_loader::ipc::{self, Msg};
        use phoecord_plugins::soundboard_to_voice::{Mic, VoiceMixer};

        /// Answers with what the microphone of the asking client does.
        struct AsksTheMic(phoecord_core::Manifest, Arc<MicRelay>);

        impl phoecord_core::Plugin for AsksTheMic {
            fn manifest(&self) -> &phoecord_core::Manifest {
                &self.0
            }
            fn wants(&self, event: &phoecord_core::EventKind) -> bool {
                matches!(event, phoecord_core::EventKind::RestRequest { .. })
            }
            fn on_event(
                &self,
                _: &mut dyn phoecord_core::Host,
                _: phoecord_core::Event<'_>,
            ) -> phoecord_core::Verdict {
                phoecord_core::Verdict::Reply {
                    status: if self.1.microphone() == Mic::Muted {
                        299
                    } else {
                        298
                    },
                    body: None,
                }
            }
        }

        /// A loader that answers every question with "muted", and says when it is within reach.
        struct Muted(Arc<MicRelay>, std::sync::mpsc::Sender<()>);

        impl std::io::Write for Muted {
            fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
                let _ = self.1.send(());
                if let Ok(Msg::MicPush { id, .. }) = ipc::decode_line(line.trim_ascii_end()) {
                    self.0.done(id, ipc::WireMic::Muted, false);
                }
                Ok(line.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        /// Through the whole proxy: the plugin that answers a request reaches the loader of the
        /// process that sent it, and no other (SoundboardToVoice with several clients).
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_plugin_reaches_the_microphone_of_the_client_that_asked() {
            let dir =
                std::env::temp_dir().join(format!("phoecord-test-server4-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let paths = Paths {
                config: dir.join("config.toml"),
                data: dir.join("data"),
            };
            // Long waits: a loaded PC takes over a second here.
            let relay = Arc::new(MicRelay::new(std::time::Duration::from_secs(20)));
            // This process's loader, and another client's.
            for pid in [std::process::id(), 1] {
                let relay = relay.clone();
                let (within_reach, wait) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let tick = std::time::Duration::from_millis(20);
                    relay.serve(&mut Muted(relay.clone(), within_reach), Some(pid), tick)
                });
                wait.recv_timeout(std::time::Duration::from_secs(30))
                    .unwrap();
            }
            let manifest = phoecord_core::Manifest::new("asks", "Asks", "1", "");
            let config: Config = toml::from_str("[plugins.asks]\nenabled = true").unwrap();
            let chain = Chain::new(vec![Box::new(AsksTheMic(manifest, relay.clone()))]);
            let proxy = Proxy::new(paths, config, chain, false).unwrap();
            let mut roots = rustls::RootCertStore::empty();
            roots.add(proxy.ca.ca_der.clone()).unwrap();
            let listener = bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(serve(proxy, listener));
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;

            let mut c = TcpStream::connect(addr).await.unwrap();
            c.write_all(b"CONNECT discord.com:443 HTTP/1.1\r\nHost: discord.com:443\r\n\r\n")
                .await
                .unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(c.read_u8().await.unwrap());
            }
            let tls =
                rustls::ClientConfig::builder_with_provider(Arc::new(crate::ca::crypto_provider()))
                    .with_safe_default_protocol_versions()
                    .unwrap()
                    .with_root_certificates(roots)
                    .with_no_client_auth();
            let mut tls = tokio_rustls::TlsConnector::from(Arc::new(tls))
                .connect("discord.com".try_into().unwrap(), c)
                .await
                .unwrap();
            tls.write_all(
            b"POST /api/v9/channels/1/send-soundboard-sound HTTP/1.1\r\nHost: discord.com\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
            let mut status = [0u8; 12];
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                tls.read_exact(&mut status),
            )
            .await
            .expect("proxy answered")
            .unwrap();
            assert_eq!(&status, b"HTTP/1.1 299");
        }
    }
}
