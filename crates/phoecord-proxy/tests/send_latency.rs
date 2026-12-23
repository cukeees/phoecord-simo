//! What the proxy adds to a message send (`POST /channels/{id}/messages`): a real listener on
//! loopback, a client that CONNECTs and speaks TLS to it like Phoenix does, and a plain HTTP stand-in
//! for Discord on loopback. No network, no Discord.
//!
//! The stand-in can hold every new connection for a while before answering its first request,
//! which stands in for the TCP + TLS handshake to the real Discord.

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use phoecord_plugin_runtime::Chain;
use phoecord_proxy::config::{Config, Paths};
use phoecord_proxy::{Proxy, server};
use rustls::pki_types::ServerName;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The plugins on the owner's proxy when the bug was reported (2026-12-11).
const OWNER_PLUGINS: &[&str] = &[
    "fix_images_quality",
    "fix_embeds",
    "relationship_notifier",
    "message_logger",
    "i_love_spam",
    "silent_message_toggle",
    "valid_user",
    "valid_reply",
    "new_guild_settings",
    "one_ping_per_dm",
    "sort_friend_requests",
    "permissions_viewer",
    "better_sessions",
    "mutual_group_dms",
    "show_hidden_things",
    "experiments",
    "fake_deafen",
    "follow_user",
    "anti_rickroll",
    "global_badges",
    "voice_chat_utilities",
    "rmcord",
    "silent_delete",
    "better_activities",
    "no_f1",
    "disable_call_idle",
    "fix_spotify_embeds",
    "voice_messages",
    "volume_booster",
    "voice_download",
    "show_connections",
    "pin_dms",
    "favorite_emoji_first",
    "force_owner_crown",
    "call_timer",
];

const SENT: &str = r#"{"id":"1300000000000000009","channel_id":"1100000000000000002","content":"hi","nonce":"1300000000000000008","type":0}"#;

/// A plain HTTP/1.1 stand-in for Discord: answers every request with a message object; counts
/// connections; holds each new connection `handshake` before its first answer.
async fn discord(handshake: Duration) -> (SocketAddr, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let conns = Arc::new(AtomicUsize::new(0));
    let count = conns.clone();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = l.accept().await else { return };
            s.set_nodelay(true).ok();
            count.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let first = Arc::new(std::sync::atomic::AtomicBool::new(true));
                let svc = service_fn(move |req: Request<Incoming>| {
                    let first = first.clone();
                    async move {
                        let _ = req.into_body().collect().await;
                        if first.swap(false, Ordering::SeqCst) {
                            tokio::time::sleep(handshake).await;
                        }
                        let mut r = Response::new(Full::new(Bytes::from_static(SENT.as_bytes())));
                        r.headers_mut().insert(
                            hyper::header::CONTENT_TYPE,
                            "application/json".parse().unwrap(),
                        );
                        Ok::<_, Infallible>(r)
                    }
                });
                let _ = http1::Builder::new()
                    .serve_connection(TokioIo::new(s), svc)
                    .await;
            });
        }
    });
    (addr, conns)
}

async fn proxy(name: &str, upstream: SocketAddr) -> (Arc<Proxy>, SocketAddr) {
    let dir = std::env::temp_dir().join(format!("phoecord-send-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = Paths {
        config: dir.join("config.toml"),
        data: dir.join("data"),
    };
    let mut cfg = Config::default();
    for id in OWNER_PLUGINS {
        cfg.set_enabled(id, true).unwrap();
    }
    let app = Proxy::new(paths, cfg, Chain::new(phoecord_plugins::builtin()), false).unwrap();
    app.pool.set_test_target(Some(upstream));
    let listener = server::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server::serve(app.clone(), listener));
    (app, addr)
}

type Client = hyper::client::conn::http1::SendRequest<Full<Bytes>>;

/// A new client connection: CONNECT, TLS with the proxy's CA, HTTP/1.1.
async fn connect(app: &Proxy, proxy: SocketAddr) -> Client {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.set_nodelay(true).ok();
    s.write_all(b"CONNECT discord.com:443 HTTP/1.1\r\nHost: discord.com:443\r\n\r\n")
        .await
        .unwrap();
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        assert_eq!(s.read(&mut b).await.unwrap(), 1, "proxy closed early");
        head.push(b[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 200"));
    let tls = phoecord_proxy::upstream_tls(Some(app.ca.ca_der.clone()));
    let tls = tokio_rustls::TlsConnector::from(tls)
        .connect(ServerName::try_from("discord.com").unwrap(), s)
        .await
        .unwrap();
    let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(conn);
    sender
}

/// One message send; returns the time from the request to the whole answer.
async fn send(c: &mut Client) -> Duration {
    let started = Instant::now();
    let req = Request::post("/api/v9/channels/1100000000000000002/messages")
        .header("host", "discord.com")
        .header("content-type", "application/json")
        .header("authorization", "test-token-not-real")
        .body(Full::new(Bytes::from_static(
            br#"{"content":"hi","nonce":"1300000000000000008","tts":false,"flags":0}"#,
        )))
        .unwrap();
    c.ready().await.unwrap();
    let r = c.send_request(req).await.unwrap();
    assert_eq!(r.status(), 200);
    let body = r.into_body().collect().await.unwrap().to_bytes();
    assert!(body.starts_with(b"{\"id\""), "{body:?}");
    started.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_connections_share_one_upstream_connection() {
    let (up, conns) = discord(Duration::ZERO).await;
    let (app, addr) = proxy("share", up).await;
    for _ in 0..3 {
        let mut c = connect(&app, addr).await;
        send(&mut c).await;
        send(&mut c).await;
    }
    assert_eq!(
        conns.load(Ordering::SeqCst),
        1,
        "every client connection opened its own upstream connection"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_client_connection_does_not_wait_for_an_upstream_handshake() {
    // Each new upstream connection costs 300 ms here.
    let handshake = Duration::from_millis(300);
    let (up, conns) = discord(handshake).await;
    let (app, addr) = proxy("warm", up).await;
    // The first ever connection pays it once (it is warmed while the client does its TLS).
    let mut c = connect(&app, addr).await;
    send(&mut c).await;
    // A later new client connection (Phoenix opens them as it likes) finds a warm one.
    let mut c = connect(&app, addr).await;
    let t = send(&mut c).await;
    assert!(
        t < handshake / 2,
        "a send on a new client connection took {t:?}"
    );
    assert_eq!(conns.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_sends_each_get_a_connection() {
    let (up, _) = discord(Duration::from_millis(20)).await;
    let (app, addr) = proxy("concurrent", up).await;
    let mut jobs = Vec::new();
    for _ in 0..4 {
        let app = app.clone();
        jobs.push(tokio::spawn(async move {
            let mut c = connect(&app, addr).await;
            send(&mut c).await;
            send(&mut c).await
        }));
    }
    for j in jobs {
        j.await.unwrap();
    }
}

/// The numbers for the PR: what the proxy adds per send over a direct keep-alive connection to the
/// same stand-in. `cargo test -p phoecord-proxy --release --test send_latency -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn measure_send_overhead() {
    let (up, upconns) = discord(Duration::ZERO).await;
    let (app, addr) = proxy("measure", up).await;
    let n = 500;
    // Direct: a client on a kept-alive plain connection to the stand-in.
    let tcp = TcpStream::connect(up).await.unwrap();
    tcp.set_nodelay(true).ok();
    let (mut direct, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
        .await
        .unwrap();
    tokio::spawn(conn);
    let mut c = connect(&app, addr).await;
    for _ in 0..50 {
        send(&mut direct).await;
        send(&mut c).await;
    }
    let pct = |mut v: Vec<Duration>| {
        v.sort();
        let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e3;
        format!("p50 {:.3} ms, p99 {:.3} ms", at(0.5), at(0.99))
    };
    let (mut d, mut p) = (Vec::new(), Vec::new());
    for _ in 0..n {
        d.push(send(&mut direct).await);
        p.push(send(&mut c).await);
    }
    println!("direct to the stand-in:          {}", pct(d));
    println!("through the proxy (kept alive):  {}", pct(p));
    let mut fresh = Vec::new();
    for _ in 0..50 {
        let started = Instant::now();
        let mut c = connect(&app, addr).await;
        send(&mut c).await;
        fresh.push(started.elapsed());
    }
    println!("new client connection + send:    {}", pct(fresh));
    // One for the direct client, one for everything through the proxy.
    println!(
        "upstream connections opened:     {}",
        upconns.load(Ordering::SeqCst)
    );
}

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/phoenix")
        .join(format!("{name}.json"));
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    serde_json::to_vec(&v).unwrap()
}

/// What the bridge adds per `MESSAGE_CREATE` on Phoenix's wire format (`json`, `zstd-stream`):
/// a stand-in Discord sends frames into the bridge over in-memory sockets, a client reads them
/// and inflates. Compared with the same client reading the stand-in directly.
/// `cargo test -p phoecord-proxy --release --test send_latency -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore]
async fn measure_dispatch_overhead() {
    use futures_util::{SinkExt, StreamExt};
    use phoecord_proxy::codec::{Codec, Compression, Deflater, Inflater};
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::{Bytes as WsBytes, Message, protocol::Role};

    let codec = Codec::from_query("encoding=json&v=9&compress=zstd-stream").unwrap();
    let ready = fixture("READY");
    let message = fixture("MESSAGE_CREATE");
    let rounds = 500;

    async fn ws_pair() -> (
        WebSocketStream<tokio::io::DuplexStream>,
        WebSocketStream<tokio::io::DuplexStream>,
    ) {
        let (a, b) = tokio::io::duplex(1 << 20);
        (
            WebSocketStream::from_raw_socket(a, Role::Server, None).await,
            WebSocketStream::from_raw_socket(b, Role::Client, None).await,
        )
    }

    /// Sends READY and then `rounds` messages, one at a time; returns each message's time from
    /// the stand-in's send to the client's inflated payload.
    async fn run(
        mut server: WebSocketStream<tokio::io::DuplexStream>,
        mut client: WebSocketStream<tokio::io::DuplexStream>,
        ready: &[u8],
        message: &[u8],
        rounds: usize,
    ) -> Vec<Duration> {
        let mut deflater = Deflater::new(Compression::Zstd).unwrap();
        let mut inflater = Inflater::new(Compression::Zstd).unwrap();
        let mut times = Vec::new();
        for (i, payload) in std::iter::once(ready)
            .chain(std::iter::repeat_n(message, rounds))
            .enumerate()
        {
            let started = Instant::now();
            let frame = deflater.push(payload).unwrap();
            server
                .send(Message::Binary(WsBytes::from(frame)))
                .await
                .unwrap();
            let Some(Ok(Message::Binary(got))) = client.next().await else {
                panic!("the client got no frame")
            };
            let plain = inflater.push(&got).unwrap().unwrap();
            assert_eq!(plain.len(), payload.len());
            if i > 0 {
                times.push(started.elapsed());
            }
        }
        times
    }

    let pct = |mut v: Vec<Duration>| {
        v.sort();
        let at = |q: f64| v[((v.len() - 1) as f64 * q) as usize].as_secs_f64() * 1e3;
        format!("p50 {:.3} ms, p99 {:.3} ms", at(0.5), at(0.99))
    };

    // Direct.
    let (server, client) = ws_pair().await;
    let direct = run(server, client, &ready, &message, rounds).await;

    // Through the bridge with the owner's plugins.
    let (up, _) = discord(Duration::ZERO).await;
    let (app, _) = proxy("gateway", up).await;
    let (server, proxy_up) = ws_pair().await;
    let (proxy_client, client) = ws_pair().await;
    let bridge = tokio::spawn(phoecord_proxy::gateway::bridge(
        app.clone(),
        proxy_client,
        proxy_up,
        codec,
    ));
    let through = run(server, client, &ready, &message, rounds).await;
    bridge.abort();
    println!("MESSAGE_CREATE direct:          {}", pct(direct));
    println!("MESSAGE_CREATE through bridge:  {}", pct(through));
}
