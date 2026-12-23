//! Whether the proxy process grows: a stand-in Discord on loopback (gateway, REST, CDN) behind an
//! `upstream` CONNECT proxy, a client that speaks to PhoeCord's real listener as Phoenix does, and
//! this process's private memory after each round. No network, no Discord.
//!
//! Ignored in CI (a minute of load, and the reading is the whole process's). Run it with
//! `cargo test --release -p phoecord-proxy --test memory_load -- --ignored --nocapture`;
//! `PHOECORD_LOAD_PLUGINS` is `reporter` (the default: MessageLogger and ShowHiddenThings), `none`
//! or `all`, `PHOECORD_LOAD_ROUNDS` how many rounds.

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use phoecord_core::Val;
use phoecord_plugin_runtime::Chain;
use phoecord_proxy::codec::{Codec, Deflater, Inflater};
use phoecord_proxy::config::{Config, Paths};
use phoecord_proxy::{Proxy, server};
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::Message;

const ME: u64 = 1_999_999_999_999_999_999;
/// `ME` as the first segment of a user token.
const TOKEN: &str = "MTk5OTk5OTk5OTk5OTk5OTk5OQ.not.real";
const QUERY: &str = "/?v=9&encoding=etf&compress=zstd-stream";
/// Gateway messages of one connection, connections and downloads of one round.
const MESSAGES: usize = 4_000;
const RECONNECTS: usize = 2;
const DOWNLOADS: usize = 8;
const DOWNLOAD: usize = 8 * 1024 * 1024;

/// Ids never used before: every message, author and thread of the load is a new one.
fn id() -> u64 {
    static N: AtomicU64 = AtomicU64::new(0);
    1_580_000_000_000_000_000 + (N.fetch_add(1, Ordering::Relaxed) << 12)
}

fn user(id: u64) -> Value {
    json!({"id": id.to_string(), "username": format!("user{id}"), "global_name": format!("User {id}"),
           "discriminator": "0", "avatar": "a1b2c3d4e5f60718293a4b5c6d7e8f90", "bot": false})
}

fn message(channel: u64, guild: u64) -> Value {
    let (id, file) = (id(), self::id());
    json!({"id": id.to_string(), "channel_id": channel.to_string(), "guild_id": guild.to_string(),
           "author": user(self::id()), "member": {"roles": [], "nick": "nick", "flags": 0},
           "content": format!("a message of ordinary length with a link https://example.com/{id}"),
           "timestamp": "2026-12-22T03:04:05.678000+00:00", "edited_timestamp": null, "tts": false,
           "mention_everyone": false, "mentions": [user(self::id())], "mention_roles": [],
           "attachments": [{"id": file.to_string(), "filename": "image.png", "size": 1234,
               "content_type": "image/png", "width": 64, "height": 64,
               "url": format!("https://cdn.discordapp.com/attachments/1/{file}/image.png")}],
           "embeds": [], "pinned": false, "type": 0, "flags": 0})
}

fn guild_id(n: u64) -> u64 {
    1_000_000_000_000_000_000 + n * 1_000_000
}

/// A `READY` of a few MB: 80 servers of 60 channels and 100 members.
fn ready() -> Value {
    let guilds: Vec<Value> = (0..80)
        .map(|n| {
            let g = guild_id(n);
            let channels: Vec<Value> = (1..=60)
                .map(|c| {
                    json!({"id": (g + c).to_string(), "type": 0, "name": format!("channel-{c}"),
                           "position": c, "topic": "a topic", "permission_overwrites":
                               [{"id": g.to_string(), "type": 0, "allow": "0", "deny": "1024"}]})
                })
                .collect();
            let members: Vec<Value> = (0..100)
                .map(|m| json!({"user": user(g + 1000 + m), "roles": [], "nick": null}))
                .collect();
            json!({"id": g.to_string(), "name": format!("Server {n}"), "owner_id": ME.to_string(),
                   "member_count": 1000, "channels": channels, "members": members, "threads": [],
                   "roles": [{"id": g.to_string(), "name": "@everyone", "permissions": "0", "position": 0}],
                   "emojis": [], "features": []})
        })
        .collect();
    json!({"v": 9, "user": user(ME), "session_id": "s", "guilds": guilds, "private_channels": [],
           "relationships": [], "users": [], "read_state": {"entries": []}})
}

/// The stand-in's gateway: `READY`, then messages, edits, deletions, presences and threads.
async fn gateway(tls: tokio_rustls::server::TlsStream<TcpStream>) {
    let mut ws = tokio_tungstenite::accept_async(tls).await.unwrap();
    let codec = Codec::from_query(&QUERY[2..]).unwrap();
    let mut deflater = Deflater::new(codec.compression).unwrap();
    // IDENTIFY first, as Discord waits for it.
    ws.next().await;
    let mut frame = |t: &str, d: Value| {
        let v = Val::from_json(json!({"op": 0, "s": 1, "t": t, "d": d}));
        Message::Binary(Bytes::from(deflater.push(&codec.encode(&v)).unwrap()))
    };
    let mut frames = vec![frame("READY", ready())];
    for n in 0..MESSAGES as u64 {
        let g = guild_id(n % 80);
        let m = message(g + 1 + n % 60, g);
        frames.push(frame("MESSAGE_CREATE", m.clone()));
        if n.is_multiple_of(5) {
            let mut edit = m.clone();
            edit["content"] = json!("edited");
            edit["edited_timestamp"] = json!("2026-12-22T03:05:05.678000+00:00");
            frames.push(frame("MESSAGE_UPDATE", edit));
        }
        if n.is_multiple_of(4) {
            let gone =
                json!({"id": m["id"], "channel_id": m["channel_id"], "guild_id": m["guild_id"]});
            frames.push(frame("MESSAGE_DELETE", gone));
        }
        frames.push(frame(
            "PRESENCE_UPDATE",
            json!({"user": user(id()), "guild_id": g.to_string(), "status": "online",
                   "client_status": {"desktop": "online"}, "activities": []}),
        ));
        if n.is_multiple_of(10) {
            let thread = json!({"id": id().to_string(), "guild_id": g.to_string(), "type": 11,
                                "parent_id": (g + 1).to_string(), "name": "thread"});
            frames.push(frame("THREAD_CREATE", thread.clone()));
            frames.push(frame("THREAD_DELETE", thread));
        }
        for f in frames.drain(..) {
            if ws.feed(f).await.is_err() {
                return;
            }
        }
    }
    let _ = ws.close(None).await;
    while let Some(Ok(_)) = ws.next().await {}
}

/// The stand-in's REST: a page of 50 messages for every `GET`.
async fn rest(tls: tokio_rustls::server::TlsStream<TcpStream>) {
    let svc = service_fn(|req: Request<Incoming>| async move {
        let _ = req.into_body().collect().await;
        let page: Vec<Value> = (0..50)
            .map(|_| message(guild_id(1) + 1, guild_id(1)))
            .collect();
        let mut r = Response::new(Full::new(Bytes::from(serde_json::to_vec(&page).unwrap())));
        r.headers_mut()
            .insert("content-type", "application/json".parse().unwrap());
        Ok::<_, Infallible>(r)
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(tls), svc)
        .await;
}

/// Reads `CONNECT host:443 …` up to the blank line; the host.
async fn connect_head(s: &mut TcpStream) -> Option<String> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(s.read_u8().await.ok()?);
    }
    let head = String::from_utf8(head).ok()?;
    Some(
        head.split_whitespace()
            .nth(1)?
            .split(':')
            .next()?
            .to_string(),
    )
}

/// The stand-in Discord, behind the CONNECT proxy PhoeCord's `upstream` names.
async fn discord(l: TcpListener, tls: Arc<rustls::ServerConfig>) {
    while let Ok((mut s, _)) = l.accept().await {
        let tls = tokio_rustls::TlsAcceptor::from(tls.clone());
        tokio::spawn(async move {
            let Some(host) = connect_head(&mut s).await else {
                return;
            };
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            if host.starts_with("cdn.") {
                // Tunnelled bytes: PhoeCord never looks inside.
                let part = vec![7u8; 64 * 1024];
                for _ in 0..DOWNLOAD / part.len() {
                    if s.write_all(&part).await.is_err() {
                        return;
                    }
                }
                return;
            }
            // A connection warmed up and dropped before its handshake is no failure.
            let Ok(s) = tls.accept(s).await else { return };
            if host.starts_with("gateway") {
                gateway(s).await;
            } else {
                rest(s).await;
            }
        });
    }
}

/// A client connection to `host` through PhoeCord's listener.
async fn connect(proxy: SocketAddr, host: &str) -> TcpStream {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(s.read_u8().await.unwrap());
    }
    assert!(head.starts_with(b"HTTP/1.1 200"));
    s
}

/// One session of the client on the gateway, read to its end; the dispatches it got.
async fn session(app: &Proxy, proxy: SocketAddr) -> usize {
    let s = connect(proxy, "gateway.discord.gg").await;
    let tls = tokio_rustls::TlsConnector::from(app.upstream_tls.clone())
        .connect(ServerName::try_from("gateway.discord.gg").unwrap(), s)
        .await
        .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::client_async(format!("wss://gateway.discord.gg{QUERY}"), tls)
            .await
            .unwrap();
    let codec = Codec::from_query(&QUERY[2..]).unwrap();
    let mut inflater = Inflater::new(codec.compression).unwrap();
    let identify = Val::from_json(json!({"op": 2, "d": {"token": TOKEN, "properties": {},
        "presence": {"status": "online", "activities": []}}}));
    ws.send(Message::Binary(Bytes::from(codec.encode(&identify))))
        .await
        .unwrap();
    let mut got = 0;
    while let Some(Ok(m)) = ws.next().await {
        if let Message::Binary(b) = m {
            let plain = inflater.push(&b).unwrap().unwrap();
            got += usize::from(codec.decode(&plain).is_ok());
        }
    }
    got
}

/// History pages over one client connection, each of another channel.
async fn history(app: &Proxy, proxy: SocketAddr, pages: usize) {
    let s = connect(proxy, "discord.com").await;
    let tls = tokio_rustls::TlsConnector::from(app.upstream_tls.clone())
        .connect(ServerName::try_from("discord.com").unwrap(), s)
        .await
        .unwrap();
    let (mut c, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .unwrap();
    tokio::spawn(conn);
    for _ in 0..pages {
        let req = Request::get(format!("/api/v9/channels/{}/messages?limit=50", id()))
            .header("host", "discord.com")
            .header("authorization", TOKEN)
            .body(Full::new(Bytes::new()))
            .unwrap();
        c.ready().await.unwrap();
        let r = c.send_request(req).await.unwrap();
        assert_eq!(r.status(), 200);
        r.into_body().collect().await.unwrap();
    }
}

async fn download(proxy: SocketAddr) {
    let mut s = connect(proxy, "cdn.discordapp.com").await;
    let (mut buf, mut got) = (vec![0u8; 64 * 1024], 0);
    loop {
        match s.read(&mut buf).await.unwrap() {
            0 => break,
            n => got += n,
        }
    }
    assert_eq!(got, DOWNLOAD);
}

/// This process's private memory in KiB, as the system counts it.
fn private_kib() -> u64 {
    let pid = std::process::id();
    let out = if cfg!(windows) {
        let ask = format!("(Get-Process -Id {pid}).PrivateMemorySize64 / 1KB");
        phoecord_proxy::process::command("powershell")
            .args(["-NoProfile", "-Command", &ask])
            .output()
    } else {
        phoecord_proxy::process::command("ps")
            .args(["-o", "rss=", "-p", &pid.to_string()])
            .output()
    };
    String::from_utf8_lossy(&out.unwrap().stdout)
        .trim()
        .parse()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a minute of load; the numbers are read by a person"]
async fn private_memory_levels_off_under_load() {
    let dir = std::env::temp_dir().join(format!("phoecord-memory-load-{}", std::process::id()));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chain = Chain::new(phoecord_plugins::builtin());
    let mut cfg = Config {
        upstream: Some(format!("http://{}", l.local_addr().unwrap())),
        ..Config::default()
    };
    let which = std::env::var("PHOECORD_LOAD_PLUGINS").unwrap_or_else(|_| "reporter".into());
    let on: Vec<String> = match which.as_str() {
        "reporter" => vec!["message_logger".into(), "show_hidden_things".into()],
        "all" => chain.ids(),
        _ => Vec::new(),
    };
    for id in &on {
        cfg.set_enabled(id, true).unwrap();
    }
    let paths = Paths {
        config: dir.join("config.toml"),
        data: dir.join("data"),
    };
    let mut app = Proxy::new(paths, cfg, chain, true).unwrap();
    let ca = app.ca.ca_der.clone();
    Arc::get_mut(&mut app).unwrap().upstream_tls = phoecord_proxy::upstream_tls(Some(ca));
    tokio::spawn(discord(l, app.server_tls.clone()));
    let listener = server::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server::serve(app.clone(), listener));

    let rounds: usize = std::env::var("PHOECORD_LOAD_ROUNDS")
        .ok()
        .and_then(|r| r.parse().ok())
        .unwrap_or(8);
    println!("plugins: {which}; start {} KiB", private_kib());
    let mut readings = Vec::new();
    for round in 1..=rounds {
        let mut dispatches = 0;
        for _ in 0..RECONNECTS {
            dispatches += session(&app, addr).await;
        }
        history(&app, addr, 40).await;
        for _ in 0..DOWNLOADS {
            download(addr).await;
        }
        assert!(
            app.live.is_empty(),
            "a closed gateway connection stays registered"
        );
        readings.push(private_kib());
        println!(
            "round {round}: {dispatches} dispatches, {} KiB",
            readings[round - 1]
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}
