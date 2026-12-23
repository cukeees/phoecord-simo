//! The gateway websocket: PhoeCord sits between client and Discord, decodes each payload, lets plugins
//! change it and re-encodes it with the client's own encoding and compression.

use crate::codec::{Codec, Compression, Deflater, Encoding, Inflater};
use crate::rest::{Body, empty};
use crate::timing;
use crate::{Local, Proxy};
use anyhow::{Context, Result};
use futures_util::{SinkExt, StreamExt};
use hyper::body::Incoming;
use hyper::header::{self, HeaderValue};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use phoecord_core::Val;
use rustls::pki_types::ServerName;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::{Bytes, Message};

pub fn is_upgrade(req: &Request<Incoming>) -> bool {
    req.headers()
        .get(header::UPGRADE)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
}

/// One gateway connection in [`Proxy::gateways`], until it is dropped.
struct Counted(Arc<AtomicUsize>);

impl Counted {
    fn new(count: &Arc<AtomicUsize>) -> Counted {
        count.fetch_add(1, Ordering::SeqCst);
        Counted(count.clone())
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Headers worth passing on to Discord when opening the real gateway connection.
const FORWARD: &[header::HeaderName] = &[
    header::USER_AGENT,
    header::ORIGIN,
    header::ACCEPT_LANGUAGE,
    header::COOKIE,
];

pub async fn upgrade(
    app: Arc<Proxy>,
    req: Request<Incoming>,
    host: String,
) -> Result<Response<Body>> {
    let key = req
        .headers()
        .get(header::SEC_WEBSOCKET_KEY)
        .context("websocket upgrade without a key")?;
    let accept = derive_accept_key(key.as_bytes());
    let pq = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".into());
    let codec = Codec::from_query(req.uri().query().unwrap_or(""));
    // Ends with the connection, however it ends: a client that is gone closes its end at once.
    let counted = Counted::new(&app.gateways);

    let mut up_req = format!("wss://{host}{pq}").into_client_request()?;
    for h in FORWARD {
        if let Some(v) = req.headers().get(h) {
            up_req.headers_mut().insert(h.clone(), v.clone());
        }
    }
    let route = app.upstream_route()?;
    let upstream = crate::pool::limited(async {
        let tcp = crate::egress::connect(route.as_ref(), &host, 443).await?;
        tcp.set_nodelay(true).ok();
        let tls = tokio_rustls::TlsConnector::from(app.upstream_tls.clone())
            .connect(ServerName::try_from(host.clone())?, tcp)
            .await?;
        let (upstream, _) = tokio_tungstenite::client_async(up_req, tls)
            .await
            .context("gateway handshake")?;
        Ok(upstream)
    })
    .await?;

    tokio::spawn(async move {
        let _counted = counted;
        let upgraded = match hyper::upgrade::on(req).await {
            Ok(u) => u,
            Err(e) => return tracing::warn!("client websocket upgrade failed: {e}"),
        };
        let client =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, None).await;
        let result = match codec {
            Ok(c) if app.gateway_active() => bridge(app, client, upstream, c).await,
            Ok(_) => passthrough(client, upstream).await,
            Err(e) => {
                tracing::warn!("{e:#}; passing the gateway through untouched");
                passthrough(client, upstream).await
            }
        };
        if let Err(e) = result {
            tracing::debug!("gateway connection ended: {e:#}");
        }
    });

    let mut r = Response::new(empty());
    *r.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let h = r.headers_mut();
    h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    h.insert(
        header::SEC_WEBSOCKET_ACCEPT,
        HeaderValue::from_str(&accept)?,
    );
    Ok(r)
}

async fn passthrough<C, U>(client: WebSocketStream<C>, upstream: WebSocketStream<U>) -> Result<()>
where
    C: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    U: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let (mut c_tx, mut c_rx) = client.split();
    let (mut u_tx, mut u_rx) = upstream.split();
    loop {
        tokio::select! {
            m = u_rx.next() => match m {
                Some(Ok(m @ (Message::Text(_) | Message::Binary(_) | Message::Close(_)))) => {
                    let close = m.is_close();
                    c_tx.send(m).await?;
                    if close { break }
                }
                Some(Ok(_)) => {}
                _ => break,
            },
            m = c_rx.next() => match m {
                Some(Ok(m @ (Message::Text(_) | Message::Binary(_) | Message::Close(_)))) => {
                    let close = m.is_close();
                    u_tx.send(m).await?;
                    if close { break }
                }
                Some(Ok(_)) => {}
                _ => break,
            },
        }
    }
    let _ = c_tx.close().await;
    let _ = u_tx.close().await;
    Ok(())
}

/// What goes to the client for one dispatch: `None` for the frame as it came, else the payloads
/// to encode. The plugins' local payloads (`Host::emit_dispatch`) follow the frame, and go even
/// when the chain dropped it: a plugin that swallows a frame it asked for (ServerInfo's member
/// chunks, for one) may answer with a local message from the same event.
fn to_client(drop: bool, reencode: bool, payload: Val, extra: Vec<Val>) -> Option<Vec<Val>> {
    if drop {
        Some(extra)
    } else if !reencode && extra.is_empty() {
        None
    } else {
        Some(std::iter::once(payload).chain(extra).collect())
    }
}

/// The next payload a plugin made for the client. A connection so far behind that some were
/// dropped says how many and goes on with the rest.
async fn next_local(locals: &mut broadcast::Receiver<Local>) -> Option<Local> {
    loop {
        match locals.recv().await {
            Ok(v) => return Some(v),
            Err(broadcast::error::RecvError::Lagged(n)) => {
                tracing::warn!("{n} plugin payload(s) for the client dropped: too many at once");
            }
            Err(broadcast::error::RecvError::Closed) => return None,
        }
    }
}

/// Time since `at`, and move `at` to now.
fn lap(at: &mut Instant) -> Duration {
    let now = Instant::now();
    let d = now - *at;
    *at = now;
    d
}

/// Turn a payload into a websocket message the way this connection expects it.
fn frame(codec: Codec, deflater: Option<&mut Deflater>, plain: Vec<u8>) -> Result<Message> {
    if let (Some(d), true) = (deflater, codec.compression != Compression::None) {
        return Ok(Message::Binary(Bytes::from(d.push(&plain)?)));
    }
    Ok(match codec.encoding {
        Encoding::Json => {
            Message::text(String::from_utf8(plain).context("gateway JSON is not UTF-8")?)
        }
        Encoding::Etf => Message::Binary(Bytes::from(plain)),
    })
}

/// The next local payload that is waiting already, past any that were skipped.
fn queued_local(locals: &mut broadcast::Receiver<Local>) -> Option<Local> {
    use broadcast::error::TryRecvError;
    loop {
        match locals.try_recv() {
            Ok(local) => return Some(local),
            Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return None,
        }
    }
}

/// A payload a plugin made for this client alone (e.g. a slash command answer), ready to send on
/// the connection of `session`; `None` when it is another account's or no longer holds.
fn local_frame(
    app: &Proxy,
    session: Option<u64>,
    local: Local,
    codec: Codec,
    deflater: &mut Deflater,
) -> Result<Option<Message>> {
    let Local {
        account,
        mut payload,
    } = local;
    let another = account.is_some() && session.is_some() && account != session;
    if another || !app.engine.local_goes_out(&mut payload) {
        return Ok(None);
    }
    frame(codec, Some(deflater), codec.encode(&payload)).map(Some)
}

pub async fn bridge<C, U>(
    app: Arc<Proxy>,
    client: WebSocketStream<C>,
    upstream: WebSocketStream<U>,
    codec: Codec,
) -> Result<()>
where
    C: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    U: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    tracing::info!(
        "gateway connected ({:?}, {:?})",
        codec.encoding,
        codec.compression
    );
    let (mut c_tx, mut c_rx) = client.split();
    let (mut u_tx, mut u_rx) = upstream.split();
    let mut inflater = Inflater::new(codec.compression)?;
    let mut deflater = Deflater::new(codec.compression)?;
    let mut reloads = app.reloads.subscribe();
    let mut locals = app.locals.subscribe();
    let send_codec = Codec {
        encoding: codec.encoding,
        compression: Compression::None,
    };
    // The newest presence update the client sent, and which plugins were on when it went out:
    // when the set changes (config reload) it is replayed through the chain, so a switch applies at once.
    let mut last_presence: Option<Val> = None;
    // The account of this connection (its IDENTIFY token, then its READY): the client may hold
    // several accounts, each with its own connection through this proxy.
    let mut session: Option<u64> = None;
    let mut active = app.chain.enabled_ids();
    // Payloads plugins queue outside a gateway frame (REST events, timers) arrive here while this
    // connection is their account's newest one (a voice state: see `LiveGateways::push`);
    // `live` unregisters it when the bridge ends.
    let (live, mut live_rx) = app.live.register();

    loop {
        tokio::select! {
            m = u_rx.next() => {
                let data = match m {
                    Some(Ok(Message::Binary(b))) => b,
                    Some(Ok(Message::Text(t))) => Bytes::from(t),
                    Some(Ok(Message::Close(f))) => { let _ = c_tx.send(Message::Close(f)).await; break }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.into()),
                    None => break,
                };
                let mut t = timing::Dispatch::default();
                let mut at = Instant::now();
                let Some(plain) = inflater.push(&data)? else { continue };
                t.inflate = lap(&mut at);
                // What was queued before this frame goes out before it: a message update made from
                // the older text must not land on top of the newer one.
                while let Some(local) = queued_local(&mut locals) {
                    if let Some(f) = local_frame(&app, session, local, codec, &mut deflater)? {
                        c_tx.send(f).await?;
                    }
                }
                let mut sends = Vec::new();
                let mut name = None;
                let size = plain.len();
                let out: Vec<Vec<u8>> = match codec.decode(&plain) {
                    Ok(v) => {
                        t.decode = lap(&mut at);
                        name = v.str_at(&["t"]).map(str::to_string);
                        app.stats.decoded.fetch_add(1, Ordering::Relaxed);
                        app.record(codec, &v);
                        if name.as_deref() == Some("READY") {
                            session = v.id_at(&["d", "user", "id"]).or(session);
                            live.belongs_to(session);
                        }
                        let d = app.on_dispatch_as(session, v);
                        if name.as_deref() == Some("READY") && !app.engine.missing_guilds(session).is_empty() {
                            app.complete_missing_guilds(session);
                        }
                        t.chain = lap(&mut at);
                        sends = d.sends;
                        let out = match to_client(d.drop, d.changed || app.force_decode, d.payload, d.extra) {
                            None => vec![plain],
                            Some(payloads) => payloads.iter().map(|p| codec.encode(p)).collect(),
                        };
                        t.encode = lap(&mut at);
                        out
                    }
                    Err(e) => {
                        app.stats.undecodable.fetch_add(1, Ordering::Relaxed);
                        tracing::debug!("undecodable gateway payload passed through: {e:#}");
                        vec![plain]
                    }
                };
                for p in out {
                    let f = frame(codec, Some(&mut deflater), p)?;
                    t.encode += lap(&mut at);
                    c_tx.send(f).await?;
                    t.write += lap(&mut at);
                }
                if let Some(name) = name {
                    timing::dispatch(&name, size, &t);
                }
                for v in app.chain_queued_as(session, sends) {
                    u_tx.send(frame(send_codec, None, send_codec.encode(&v))?).await?;
                }
            }
            m = c_rx.next() => {
                let (data, text) = match m {
                    Some(Ok(Message::Text(t))) => (Bytes::from(t), true),
                    Some(Ok(Message::Binary(b))) => (b, false),
                    Some(Ok(Message::Close(f))) => { let _ = u_tx.send(Message::Close(f)).await; break }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.into()),
                    None => break,
                };
                let mut sends = Vec::new();
                let msg = match send_codec.decode(&data) {
                    Ok(mut v) => {
                        match v.get("op").and_then(Val::as_i64) {
                            Some(2 | 3) => last_presence = replayable_presence(&v).or(last_presence),
                            Some(4) => live.mark_voice(v.id_at(&["d", "channel_id"])),
                            _ => {}
                        }
                        session = phoecord_transport::identify_account(&v).or(session);
                        live.belongs_to(session);
                        let r = app.on_send_as(session, &mut v);
                        sends = r.sends;
                        if r.drop {
                            None
                        } else if r.changed {
                            Some(frame(send_codec, None, send_codec.encode(&v))?)
                        } else if text {
                            Some(Message::text(String::from_utf8_lossy(&data).into_owned()))
                        } else {
                            Some(Message::Binary(data))
                        }
                    }
                    Err(_) if text => Some(Message::text(String::from_utf8_lossy(&data).into_owned())),
                    Err(_) => Some(Message::Binary(data)),
                };
                if let Some(msg) = msg {
                    u_tx.send(msg).await?;
                }
                for v in app.chain_queued_as(session, sends) {
                    u_tx.send(frame(send_codec, None, send_codec.encode(&v))?).await?;
                }
            }
            Some(v) = live_rx.recv() => {
                // A plugin send from outside a frame, already through the Send chain.
                u_tx.send(frame(send_codec, None, send_codec.encode(&v))?).await?;
            }
            Some(local) = next_local(&mut locals) => {
                if let Some(f) = local_frame(&app, session, local, codec, &mut deflater)? {
                    c_tx.send(f).await?;
                }
            }
            Ok(()) = reloads.changed() => {
                let now = app.chain.enabled_ids();
                if now != active {
                    active = now;
                    if let Some(mut p) = last_presence.clone() {
                        let r = app.on_send_as(session, &mut p);
                        if !r.drop {
                            u_tx.send(frame(send_codec, None, send_codec.encode(&p))?).await?;
                            tracing::info!("status re-sent (plugins changed)");
                        }
                        for v in app.chain_queued_as(session, r.sends) {
                            u_tx.send(frame(send_codec, None, send_codec.encode(&v))?).await?;
                        }
                    }
                }
            }
        }
    }
    let _ = c_tx.close().await;
    let _ = u_tx.close().await;
    Ok(())
}

/// The presence frame to replay when the set of plugins changes: a presence update as is, an
/// identify's `d.presence` as an update (it stands for the client's presence until the first
/// update, so a plugin switched on before that still applies). `None` for any other frame.
fn replayable_presence(frame: &Val) -> Option<Val> {
    match frame.get("op").and_then(Val::as_i64)? {
        3 => Some(frame.clone()),
        2 => {
            let mut update = Val::map();
            update.set("op", Val::Int(3));
            update.set("d", frame.get("d")?.get("presence")?.clone());
            Some(update)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{replayable_presence, to_client};
    use phoecord_core::Val;

    fn v(text: &str) -> Val {
        Val::Str(text.to_owned())
    }

    fn local(payload: Val) -> crate::Local {
        crate::Local {
            account: None,
            payload,
        }
    }

    type Socket = tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>;

    /// A proxy without plugins that decodes the gateway anyway.
    fn plain_proxy(name: &str) -> std::sync::Arc<crate::Proxy> {
        let dir =
            std::env::temp_dir().join(format!("phoecord-bridge-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = crate::config::Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        crate::Proxy::new(paths, Default::default(), Default::default(), true).unwrap()
    }

    /// A running [`super::bridge`] in plain JSON: Discord's end and the client's.
    async fn bridged(app: &std::sync::Arc<crate::Proxy>) -> (Socket, Socket) {
        use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};
        let (client_end, client) = tokio::io::duplex(1 << 16);
        let (server_end, upstream) = tokio::io::duplex(1 << 16);
        let codec = super::Codec {
            encoding: super::Encoding::Json,
            compression: super::Compression::None,
        };
        tokio::spawn(super::bridge(
            app.clone(),
            WebSocketStream::from_raw_socket(client, Role::Server, None).await,
            WebSocketStream::from_raw_socket(upstream, Role::Client, None).await,
            codec,
        ));
        (
            WebSocketStream::from_raw_socket(server_end, Role::Server, None).await,
            WebSocketStream::from_raw_socket(client_end, Role::Client, None).await,
        )
    }

    async fn sends(discord: &mut Socket, frame: serde_json::Value) {
        use futures_util::SinkExt;
        let frame = super::Message::text(frame.to_string());
        discord.send(frame).await.unwrap();
    }

    /// The next frame the client gets: its name and its data's `id`.
    async fn gets(client: &mut Socket) -> (String, String) {
        use futures_util::StreamExt;
        let wait = std::time::Duration::from_secs(5);
        let got = tokio::time::timeout(wait, client.next()).await;
        let text = got.unwrap().unwrap().unwrap().into_text().unwrap();
        let frame: serde_json::Value = serde_json::from_str(&text).unwrap();
        let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
        (text(&frame["t"]), text(&frame["d"]["id"]))
    }

    fn event(name: &str, id: &str) -> serde_json::Value {
        serde_json::json!({"op": 0, "t": name, "d": {"id": id, "user": {"id": id}}})
    }

    /// An update a plugin finished before Discord's next one is written before it, though both
    /// waited when the connection got to them.
    #[tokio::test]
    async fn a_queued_local_payload_goes_out_before_a_newer_frame() {
        let app = plain_proxy("order");
        let (mut discord, mut client) = bridged(&app).await;
        sends(&mut discord, event("READY", "1")).await;
        gets(&mut client).await;
        for _ in 0..30 {
            // One thread, and nothing here waits: the bridge runs when both are there.
            sends(&mut discord, event("MESSAGE_UPDATE", "new")).await;
            let old = Val::from_json(event("MESSAGE_UPDATE", "old"));
            app.locals.send(local(old)).unwrap();
            assert_eq!(gets(&mut client).await.1, "old");
            assert_eq!(gets(&mut client).await.1, "new");
        }
    }

    /// Two accounts of one client: what one's click made (a channel marked as read, a DM of its
    /// own) is not put into the other's; a changed message is, both may show it.
    #[tokio::test]
    async fn a_local_payload_stays_with_its_account() {
        let app = plain_proxy("accounts");
        let (mut discord_1, mut client_1) = bridged(&app).await;
        let (mut discord_2, mut client_2) = bridged(&app).await;
        for (discord, client, id) in [
            (&mut discord_1, &mut client_1, "1"),
            (&mut discord_2, &mut client_2, "2"),
        ] {
            sends(discord, event("READY", id)).await;
            assert_eq!(gets(client).await.0, "READY");
        }
        let made = ["MESSAGE_ACK", "CHANNEL_CREATE", "MESSAGE_UPDATE"];
        let effects = |account| crate::Effects {
            account,
            locals: made.map(|name| Val::from_json(event(name, "7"))).to_vec(),
            ..Default::default()
        };
        app.deliver(effects(Some(1)));
        for name in made {
            assert_eq!(gets(&mut client_1).await.0, name);
        }
        assert_eq!(gets(&mut client_2).await.0, "MESSAGE_UPDATE");
        // An account nobody is signed in as: as before accounts were told apart.
        app.deliver(effects(Some(3)));
        for name in made {
            assert_eq!(gets(&mut client_1).await.0, name);
            assert_eq!(gets(&mut client_2).await.0, name);
        }
    }

    #[test]
    fn a_dropped_frame_keeps_its_local_payloads() {
        assert_eq!(
            to_client(true, false, v("chunk"), vec![v("local")]),
            Some(vec![v("local")])
        );
        assert_eq!(
            to_client(true, true, v("chunk"), Vec::new()),
            Some(Vec::new())
        );
    }

    #[tokio::test]
    async fn a_full_batch_of_acks_reaches_the_client_and_a_lag_loses_only_the_oldest() {
        use super::next_local;
        let local = |n| local(Val::Int(n));
        let (tx, mut rx) = tokio::sync::broadcast::channel(crate::LOCALS);
        for n in 0..100 {
            tx.send(local(n)).unwrap();
        }
        for n in 0..100 {
            assert_eq!(next_local(&mut rx).await.unwrap().payload, Val::Int(n));
        }
        let (tx, mut rx) = tokio::sync::broadcast::channel(2);
        for n in 0..5 {
            tx.send(local(n)).unwrap();
        }
        assert_eq!(next_local(&mut rx).await.unwrap().payload, Val::Int(3));
        assert_eq!(next_local(&mut rx).await.unwrap().payload, Val::Int(4));
    }

    #[test]
    fn an_untouched_frame_goes_as_it_came_and_locals_follow_it() {
        assert_eq!(to_client(false, false, v("frame"), Vec::new()), None);
        assert_eq!(
            to_client(false, false, v("frame"), vec![v("local")]),
            Some(vec![v("frame"), v("local")])
        );
        assert_eq!(
            to_client(false, true, v("frame"), Vec::new()),
            Some(vec![v("frame")])
        );
    }

    /// Translate is asked about its update when this connection writes it, after the frames before.
    #[tokio::test]
    async fn a_translation_overtaken_by_an_edit_stays_out() {
        use super::{Codec, Compression, Encoding, Message, bridge};
        use futures_util::{SinkExt, StreamExt};
        use phoecord_plugins::translate::{LOCAL_MARK, Translate};
        use phoecord_transport::config::{Config, Paths};
        use tokio_tungstenite::{WebSocketStream, tungstenite::protocol::Role};

        let dir = std::env::temp_dir().join(format!("phoecord-bridge-tr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = Paths {
            config: dir.join("config.toml"),
            data: dir.join("data"),
        };
        let mut cfg = Config::default();
        cfg.set_enabled("translate", true).unwrap();
        let chain = phoecord_plugin_runtime::Chain::new(vec![Box::new(Translate::new())]);
        let app = crate::Proxy::new(paths, cfg, chain, false).unwrap();
        let (client_end, client) = tokio::io::duplex(1 << 16);
        let (server_end, upstream) = tokio::io::duplex(1 << 16);
        let mut client_end = WebSocketStream::from_raw_socket(client_end, Role::Client, None).await;
        let mut server_end = WebSocketStream::from_raw_socket(server_end, Role::Server, None).await;
        let codec = Codec {
            encoding: Encoding::Json,
            compression: Compression::None,
        };
        let running = tokio::spawn(bridge(
            app.clone(),
            WebSocketStream::from_raw_socket(client, Role::Server, None).await,
            WebSocketStream::from_raw_socket(upstream, Role::Client, None).await,
            codec,
        ));
        let message = |name: &str, content: &str| {
            serde_json::json!({"op": 0, "t": name,
                "d": {"id": "5", "channel_id": "8", "content": content}})
        };
        // What an undone translation queues.
        let restore = || {
            let mut frame = Val::from_json(message("MESSAGE_UPDATE", "Hello"));
            frame.set(LOCAL_MARK, Val::Bool(true));
            frame
        };
        let mut next = async |sent: Option<serde_json::Value>| {
            if let Some(sent) = sent {
                server_end
                    .send(Message::text(sent.to_string()))
                    .await
                    .unwrap();
            }
            let wait = std::time::Duration::from_secs(5);
            let got = tokio::time::timeout(wait, client_end.next()).await;
            let text = got.unwrap().unwrap().unwrap().into_text().unwrap();
            serde_json::from_str::<serde_json::Value>(&text).unwrap()
        };
        let created = message("MESSAGE_CREATE", "Hello");
        assert_eq!(next(Some(created.clone())).await, created);
        app.locals.send(local(restore())).unwrap();
        assert_eq!(next(None).await, message("MESSAGE_UPDATE", "Hello"));
        let edit = message("MESSAGE_UPDATE", "Goodbye");
        assert_eq!(next(Some(edit.clone())).await, edit);
        app.locals.send(local(restore())).unwrap();
        let after = message("MESSAGE_CREATE", "after");
        app.locals
            .send(local(Val::from_json(after.clone())))
            .unwrap();
        assert_eq!(next(None).await, after, "the way back came too late");
        running.abort();
    }

    #[test]
    fn the_replayed_presence_is_the_clients_own_as_an_update() {
        let j = |t: &str| Val::from_json(serde_json::from_str(t).unwrap());
        let update = j(r#"{"op":3,"d":{"status":"online","activities":[{"type":0,"name":"g"}]}}"#);
        assert_eq!(replayable_presence(&update), Some(update.clone()));
        let identify = j(
            r#"{"op":2,"d":{"token":"t","presence":{"status":"dnd","activities":[{"type":0,"name":"g"}]}}}"#,
        );
        assert_eq!(
            replayable_presence(&identify),
            Some(j(
                r#"{"op":3,"d":{"status":"dnd","activities":[{"type":0,"name":"g"}]}}"#
            ))
        );
        assert_eq!(
            replayable_presence(&j(r#"{"op":2,"d":{"token":"t"}}"#)),
            None
        );
        assert_eq!(replayable_presence(&j(r#"{"op":1,"d":5}"#)), None);
    }
}
