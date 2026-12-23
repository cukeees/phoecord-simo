//! Two clients on two accounts through the real listener, end to end: CONNECT, TLS, gateway and
//! REST, against a stand-in Discord on loopback. Each hears its own events and local answers, a
//! plugin's frames leave on the connection of the account they are for, and one that leaves takes
//! nothing of the other along. No network, no Discord.

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use phoecord_plugin_runtime::Chain;
use phoecord_proxy::config::{Config, Paths};
use phoecord_proxy::{Proxy, server};
use rustls::pki_types::ServerName;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// Two accounts and tokens that name them (the first part is the id in base64).
const ONE: (u64, &str) = (
    1_111_111_111_111_111_111,
    "MTExMTExMTExMTExMTExMTExMQ.not.real",
);
const TWO: (u64, &str) = (
    2_222_222_222_222_222_222,
    "MjIyMjIyMjIyMjIyMjIyMjIyMg.not.real",
);
const WAIT: Duration = Duration::from_secs(10);

/// Answers a page of history with a message only this client sees, and a frame to Discord.
struct Answers(Manifest);

impl Plugin for Answers {
    fn manifest(&self) -> &Manifest {
        &self.0
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(event, EventKind::RestResponse { .. })
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::RestResponse { .. } = event {
            let me = host.self_id().unwrap_or(0).to_string();
            host.emit_dispatch(val(json!({"op": 0, "t": "LOCAL", "d": {"for": me}})));
            host.emit_send(3, val(json!({"for": me})));
        }
        Verdict::Pass
    }
}

fn val(v: Value) -> Val {
    Val::from_json(v)
}

/// The stand-in Discord: what it sends to each account, and what it heard.
#[derive(Default)]
struct Discord {
    to: Mutex<HashMap<u64, mpsc::UnboundedSender<Value>>>,
    heard: Mutex<Vec<(u64, Value)>>,
    /// The token of each REST request.
    tokens: Mutex<Vec<String>>,
}

impl Discord {
    fn send(&self, account: u64, name: &str) {
        let frame = json!({"op": 0, "s": 2, "t": name, "d": {"for": account.to_string()}});
        self.to.lock().unwrap()[&account].send(frame).unwrap();
    }

    async fn gateway(&self, tls: tokio_rustls::server::TlsStream<TcpStream>) {
        let mut ws = tokio_tungstenite::accept_async(tls).await.unwrap();
        let identify = parse(ws.next().await.unwrap().unwrap());
        let token = identify["d"]["token"].as_str().unwrap();
        let (me, _) = [ONE, TWO].into_iter().find(|a| a.1 == token).unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let ready = json!({"op": 0, "s": 1, "t": "READY", "d": {"v": 9, "session_id": "s",
            "user": {"id": me.to_string(), "username": "u"}, "guilds": []}});
        tx.send(ready).unwrap();
        self.to.lock().unwrap().insert(me, tx);
        loop {
            tokio::select! {
                Some(frame) = rx.recv() => {
                    if ws.send(Message::text(frame.to_string())).await.is_err() { return }
                }
                m = ws.next() => match m {
                    Some(Ok(m @ Message::Text(_))) => self.heard.lock().unwrap().push((me, parse(m))),
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                    Some(Ok(_)) => {}
                },
            }
        }
    }

    async fn rest(self: Arc<Self>, tls: tokio_rustls::server::TlsStream<TcpStream>) {
        let svc = service_fn(move |req: Request<Incoming>| {
            let token = req.headers().get("authorization").cloned();
            let token = token.map(|t| t.to_str().unwrap().to_string());
            self.tokens.lock().unwrap().extend(token);
            async {
                let _ = req.into_body().collect().await;
                let mut r = Response::new(Full::new(Bytes::from_static(b"[]")));
                r.headers_mut()
                    .insert("content-type", "application/json".parse().unwrap());
                Ok::<_, Infallible>(r)
            }
        });
        let _ = hyper::server::conn::http1::Builder::new()
            .serve_connection(TokioIo::new(tls), svc)
            .await;
    }

    async fn serve(self: Arc<Self>, l: TcpListener, tls: Arc<rustls::ServerConfig>) {
        while let Ok((mut s, _)) = l.accept().await {
            let (tls, this) = (tokio_rustls::TlsAcceptor::from(tls.clone()), self.clone());
            tokio::spawn(async move {
                let head = head(&mut s).await;
                s.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
                // A connection warmed up and dropped before its handshake is no failure.
                let Ok(s) = tls.accept(s).await else { return };
                if head.starts_with("CONNECT gateway") {
                    this.gateway(s).await;
                } else {
                    this.rest(s).await;
                }
            });
        }
    }
}

fn parse(m: Message) -> Value {
    serde_json::from_str(m.to_text().unwrap()).unwrap()
}

async fn head(s: &mut TcpStream) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let Ok(byte) = s.read_u8().await else { break };
        head.push(byte);
    }
    String::from_utf8(head).unwrap()
}

type Tls = tokio_rustls::client::TlsStream<TcpStream>;

async fn connect(app: &Proxy, proxy: SocketAddr, host: &'static str) -> Tls {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n").as_bytes())
        .await
        .unwrap();
    assert!(head(&mut s).await.starts_with("HTTP/1.1 200"));
    tokio_rustls::TlsConnector::from(app.upstream_tls.clone())
        .connect(ServerName::try_from(host).unwrap(), s)
        .await
        .unwrap()
}

struct Client {
    ws: WebSocketStream<Tls>,
    account: (u64, &'static str),
}

impl Client {
    async fn login(app: &Proxy, proxy: SocketAddr, account: (u64, &'static str)) -> Client {
        let tls = connect(app, proxy, "gateway.discord.gg").await;
        let url = "wss://gateway.discord.gg/?v=9&encoding=json";
        let (mut ws, _) = tokio_tungstenite::client_async(url, tls).await.unwrap();
        let identify = json!({"op": 2, "d": {"token": account.1, "properties": {}}});
        ws.send(Message::text(identify.to_string())).await.unwrap();
        let mut client = Client { ws, account };
        let ready = client.next().await;
        assert_eq!(ready["t"], "READY");
        assert_eq!(ready["d"]["user"]["id"], account.0.to_string());
        client
    }

    async fn next(&mut self) -> Value {
        let m = tokio::time::timeout(WAIT, self.ws.next()).await;
        parse(m.expect("a frame in time").unwrap().unwrap())
    }

    /// The next frame is `name`, and it is for this account.
    async fn hears(&mut self, name: &str) {
        let frame = self.next().await;
        assert_eq!(
            (frame["t"].as_str(), frame["d"]["for"].as_str()),
            (Some(name), Some(self.account.0.to_string().as_str()))
        );
    }

    async fn reads_history(&self, app: &Proxy, proxy: SocketAddr) {
        let tls = connect(app, proxy, "discord.com").await;
        let (mut c, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .unwrap();
        tokio::spawn(conn);
        let req = Request::get("/api/v9/channels/5/messages?limit=50")
            .header("host", "discord.com")
            .header("authorization", self.account.1)
            .body(Full::new(Bytes::new()))
            .unwrap();
        let r = c.send_request(req).await.unwrap();
        assert_eq!(r.status(), 200);
        r.into_body().collect().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_clients_on_two_accounts_keep_apart() {
    let dir = std::env::temp_dir().join(format!("phoecord-two-clients-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cfg = Config {
        upstream: Some(format!("http://{}", l.local_addr().unwrap())),
        ..Config::default()
    };
    let chain = Chain::new(vec![Box::new(Answers(Manifest::new(
        "answers", "Answers", "1", "",
    )))]);
    cfg.set_enabled("answers", true).unwrap();
    let paths = Paths {
        config: dir.join("config.toml"),
        data: dir.join("data"),
    };
    let mut app = Proxy::new(paths, cfg, chain, true).unwrap();
    let ca = app.ca.ca_der.clone();
    Arc::get_mut(&mut app).unwrap().upstream_tls = phoecord_proxy::upstream_tls(Some(ca));
    let discord = Arc::new(Discord::default());
    tokio::spawn(discord.clone().serve(l, app.server_tls.clone()));
    let listener = server::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server::serve(app.clone(), listener));

    let mut one = Client::login(&app, addr, ONE).await;
    let mut two = Client::login(&app, addr, TWO).await;
    assert_eq!(app.gateways_open(), 2);
    for account in [ONE, TWO] {
        discord.send(account.0, "MINE");
    }
    one.hears("MINE").await;
    two.hears("MINE").await;

    // What a plugin answers one of them is for that one alone, on both sides.
    let (mut client, mut other) = (&mut one, &mut two);
    for _ in 0..2 {
        client.reads_history(&app, addr).await;
        client.hears("LOCAL").await;
        discord.send(other.account.0, "AFTER");
        other.hears("AFTER").await;
        std::mem::swap(&mut client, &mut other);
    }
    assert_eq!(*discord.tokens.lock().unwrap(), [ONE.1, TWO.1]);

    // One leaves; the other goes on.
    two.ws.close(None).await.unwrap();
    while let Some(Ok(_)) = two.ws.next().await {}
    one.reads_history(&app, addr).await;
    one.hears("LOCAL").await;
    discord.send(ONE.0, "STILL");
    one.hears("STILL").await;

    let sent = async || loop {
        let heard = discord.heard.lock().unwrap().clone();
        if heard.len() >= 3 {
            return heard;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    let sent = tokio::time::timeout(WAIT, sent()).await.unwrap();
    let on: Vec<u64> = sent.iter().map(|(on, _)| *on).collect();
    assert_eq!(on, [ONE.0, TWO.0, ONE.0]);
    for (on, frame) in &sent {
        assert_eq!(frame["d"]["for"], on.to_string(), "on another's connection");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
