//! The checks, the recipes and the ladder against a stand-in for Discord behind a stand-in for a
//! filter, all on loopback. What a TTL of 1 does on the way cannot be seen here: loopback has no
//! router to lose the packet at.

use super::check::{Fake, How, Limits, Net};
use super::conn::Out;
use super::dns::Doh;
use super::ladder::{Ask, Found, Ladder};
use super::memory::Memory;
use super::shape::{self, RECIPES};
use crate::{Proxy, ca, upstream_tls};
use phoecord_bypass::{Mode, Part, Phase, STATUS_FILE, Settings, Status, Step};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const NAMES: [&str; 5] = [
    "discord.com",
    "gateway.discord.gg",
    "cdn.discordapp.com",
    "www.gstatic.com",
    "discordstatus.com",
];

/// A certificate for `names` that signs itself, and a server with it.
fn certificate(names: &[&str]) -> (rustls::pki_types::CertificateDer<'static>, Tls) {
    let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    let made = rcgen::generate_simple_self_signed(names).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::try_from(made.signing_key.serialize_der()).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(ca::crypto_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .unwrap();
    (made.cert.der().clone(), Arc::new(cfg).into())
}

type Tls = tokio_rustls::TlsAcceptor;

/// How the stand-in for Discord feels.
#[derive(Clone, Copy, PartialEq)]
enum Mood {
    Well,
    /// 503 to everything.
    Down,
}

/// Discord, Google and the status page in one.
async fn discord(tls: Tls, mood: Mood, status: &'static str) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            let tls = tls.clone();
            tokio::spawn(async move {
                let mut io = tls.accept(tcp).await.ok()?;
                let mut held = Vec::new();
                loop {
                    while let Some(end) = held.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head: Vec<u8> = held.drain(..end + 4).collect();
                        let head = String::from_utf8(head).unwrap();
                        io.write_all(&answer(&head, mood, status)).await.ok()?;
                        if head.contains("Connection: close") {
                            io.shutdown().await.ok()?;
                            return Some(());
                        }
                    }
                    let mut buf = [0; 4096];
                    match io.read(&mut buf).await.ok()? {
                        0 => return None,
                        n => held.extend_from_slice(&buf[..n]),
                    }
                }
            });
        }
    });
    at
}

fn answer(head: &str, mood: Mood, status: &str) -> Vec<u8> {
    let page = |code: &str, body: &str| {
        format!(
            "HTTP/1.1 {code}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    };
    let host = head.lines().find_map(|l| l.strip_prefix("Host: ")).unwrap();
    match host {
        "www.gstatic.com" => return page("204 No Content", ""),
        "discordstatus.com" => return page("200 OK", status),
        _ if mood == Mood::Down => return page("503 Service Unavailable", "sorry"),
        _ => {}
    }
    if head.contains("Upgrade: websocket") {
        return b"HTTP/1.1 101 Switching Protocols\r\n\r\n\x81\x2a{\"op\":10,\"d\":{\"heartbeat_interval\":41250}}".to_vec();
    }
    page(
        "200 OK",
        &"x".repeat(if head.contains("/login") {
            67_000
        } else {
            3_000
        }),
    )
}

/// What the filter does with a connection.
#[derive(Clone, Copy, PartialEq)]
enum Filter {
    /// Resets it when a packet has Discord's name in it, TLS records put together.
    Packet,
    /// Resets it when the bytes so far have the name in them, records not put together.
    Stream,
    /// Lets it begin and freezes it after 16 KB.
    Freeze,
}

fn has_name(bytes: &[u8]) -> bool {
    NAMES[..3]
        .iter()
        .any(|n| bytes.windows(n.len()).any(|w| w == n.as_bytes()))
}

/// The bytes without the headers of the TLS records they are in.
fn joined(mut bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while bytes.len() > 5 && bytes[0] == 0x16 {
        let len = usize::from(u16::from_be_bytes([bytes[3], bytes[4]]));
        let end = (5 + len).min(bytes.len());
        out.extend_from_slice(&bytes[5..end]);
        bytes = &bytes[end..];
    }
    out.extend_from_slice(bytes);
    out
}

/// A filter in front of `server`.
async fn filtered(server: SocketAddr, filter: Filter) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((client, _)) = l.accept().await {
            tokio::spawn(relay(client, server, filter));
        }
    });
    at
}

async fn relay(mut client: TcpStream, server: SocketAddr, filter: Filter) -> Option<()> {
    let mut server = TcpStream::connect(server).await.ok()?;
    let (mut seen, mut back) = (Vec::new(), 0);
    let (mut a, mut b) = ([0; 4096], [0; 4096]);
    loop {
        tokio::select! {
            n = client.read(&mut a) => {
                let n = n.ok().filter(|n| *n > 0)?;
                seen.extend_from_slice(&a[..n]);
                let caught = match filter {
                    Filter::Packet => has_name(&joined(&a[..n])),
                    Filter::Stream => has_name(&seen),
                    Filter::Freeze => false,
                };
                if caught {
                    let _ = socket2::SockRef::from(&client).set_linger(Some(Duration::ZERO));
                    return None;
                }
                server.write_all(&a[..n]).await.ok()?;
            }
            n = server.read(&mut b) => {
                let n = n.ok()?;
                back += n;
                if filter == Filter::Freeze && back > 16 * 1024 {
                    std::future::pending::<()>().await;
                }
                if n == 0 {
                    return client.shutdown().await.ok();
                }
                client.write_all(&b[..n]).await.ok()?;
            }
        }
    }
}

/// The checks' network: Discord's names at `discord`, everything else at `rest`.
fn net(
    root: rustls::pki_types::CertificateDer<'static>,
    discord: Option<SocketAddr>,
    rest: Option<SocketAddr>,
) -> Net {
    let tls = upstream_tls(Some(root));
    let mut net = Net::new(tls.clone(), Arc::new(Doh::with(tls, Vec::new())));
    net.limits = Limits {
        open: Duration::from_secs(4),
        silence: Duration::from_millis(1500),
        whole: Duration::from_secs(10),
    };
    let at = move |host: &str| {
        let ours = NAMES[..3].contains(&host);
        // Only the TLS one of the two neutral hosts has a stand-in.
        let at = if ours { discord } else { rest };
        at.filter(|_| NAMES.contains(&host)).into_iter().collect()
    };
    net.fake = Some(Fake {
        system: Box::new(at),
        real: Box::new(at),
        lies: false,
    });
    net
}

fn all(works: bool) -> Found {
    Found::Parts {
        works: [Part::Login, Part::Chat, Part::Media]
            .map(|p| (p, works))
            .into(),
        dns_lies: false,
    }
}

/// Climbs until the ladder rests; the step it rests on.
async fn climb(net: &Net) -> (Phase, Option<Step>) {
    let recipes = RECIPES.iter().map(|r| r.name.to_string()).collect();
    let mut ladder = Ladder::new(recipes, Memory::default());
    ladder.network(Some("here".into()), Duration::ZERO);
    let on = Settings {
        mode: Mode::Light,
        ..Settings::default()
    };
    ladder.settings(on, Duration::ZERO);
    while let Some(job) = ladder.want().job {
        let Ask::Check { light } = job.ask else {
            panic!("no Flow here")
        };
        let how = How {
            recipe: light.as_deref().and_then(shape::recipe),
            doh: ladder.want().doh,
            ..How::default()
        };
        let found = net.check(how, ladder.needs_to_be_sure()).await;
        ladder.checked(job.id, found, Duration::from_secs(1));
    }
    let status = ladder.status();
    (status.phase, status.step)
}

fn light(name: &str) -> Option<Step> {
    Some(Step::Light(name.into()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_recipe_carries_discord() {
    let (root, tls) = certificate(&NAMES);
    let server = discord(tls, Mood::Well, "").await;
    let net = net(root, Some(server), Some(server));
    assert_eq!(net.check(How::default(), false).await, all(true));
    for recipe in RECIPES {
        // Windows as the receiver does not always take the urgent byte out. Discord's servers do
        // (`live`), and so does Linux here.
        if recipe.name.ends_with("oob") && !cfg!(target_os = "linux") {
            continue;
        }
        let how = How {
            recipe: Some(recipe),
            doh: false,
            ..How::default()
        };
        assert_eq!(net.check(how, false).await, all(true), "{}", recipe.name);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_filter_of_the_stream_is_passed_by_records() {
    let (root, tls) = certificate(&NAMES);
    let server = discord(tls, Mood::Well, "").await;
    let net = net(
        root,
        Some(filtered(server, Filter::Stream).await),
        Some(server),
    );
    assert_eq!(net.check(How::default(), false).await, all(false));
    let split = How {
        recipe: shape::recipe("split"),
        doh: false,
        ..How::default()
    };
    assert_eq!(
        net.check(split, false).await,
        all(false),
        "packets do not help"
    );
    assert_eq!(climb(&net).await, (Phase::Working, light("record")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_filter_of_packets_is_passed_by_a_split() {
    let (root, tls) = certificate(&NAMES);
    let server = discord(tls, Mood::Well, "").await;
    let net = net(
        root,
        Some(filtered(server, Filter::Packet).await),
        Some(server),
    );
    assert_eq!(climb(&net).await, (Phase::Working, light("split")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_frozen_connection_does_not_pass_for_a_good_one() {
    let (root, tls) = certificate(&NAMES);
    let server = discord(tls, Mood::Well, "").await;
    let net = net(
        root,
        Some(filtered(server, Filter::Freeze).await),
        Some(server),
    );
    let (found, said) = net.look(How::default(), false).await;
    assert_eq!(found, all(false));
    // The report tells it from a reset at the hello, and says how much came through.
    let part = |name: &str| said.split(", ").find(|s| s.starts_with(name)).unwrap();
    assert!(part("login").starts_with("login fails after 1"), "{said}");
    assert!(part("login").contains(" KB (silence)"), "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_internet_and_a_sick_discord_are_not_a_block() {
    let (root, tls) = certificate(&NAMES);
    let net_ = |d, r| net(root.clone(), d, r);
    // A port nobody listens on, kept by a socket that never will.
    let closed = tokio::net::TcpSocket::new_v4().unwrap();
    closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let nobody = Some(closed.local_addr().unwrap());
    let well = discord(tls.clone(), Mood::Well, r#"{"indicator":"none"}"#).await;
    let offline = net_(None, None).check(How::default(), false).await;
    assert_eq!(offline, Found::Offline);
    assert_eq!(
        net_(nobody, nobody).check(How::default(), false).await,
        Found::Offline
    );
    assert_eq!(
        net_(None, Some(well)).check(How::default(), false).await,
        all(false)
    );
    let down = discord(tls.clone(), Mood::Down, "").await;
    let found = net_(Some(down), Some(well))
        .check(How::default(), false)
        .await;
    assert_eq!(found, Found::Offline);
    let critical = discord(tls, Mood::Well, r#"{"status":{"indicator":"critical"}}"#).await;
    let found = net_(None, Some(critical))
        .check(How::default(), false)
        .await;
    assert_eq!(found, Found::Offline);
}

/// A network that just came up, and a slow one: not blocked. The first answer of a climb decides
/// whether there is one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failure_is_looked_at_again_before_a_climb() {
    use std::sync::atomic::{AtomicI32, Ordering};
    let (root, tls) = certificate(&NAMES);
    let well = discord(tls, Mood::Well, "").await;
    let mut net = net(root, Some(well), Some(well));
    let up_after = Arc::new(AtomicI32::new(0));
    let left = up_after.clone();
    net.fake.as_mut().unwrap().system = Box::new(move |host| {
        let down = NAMES[..3].contains(&host) && left.fetch_sub(1, Ordering::SeqCst) > 0;
        if down { Vec::new() } else { vec![well] }
    });
    // Each check opens four connections to Discord.
    for (down, sure, works) in [(4, false, false), (4, true, true), (8, true, false)] {
        up_after.store(down, Ordering::SeqCst);
        assert_eq!(net.check(How::default(), sure).await, all(works));
        assert!(up_after.load(Ordering::SeqCst) <= 0);
    }
    // Slower than the first look waits for.
    let slow = slowed(well, Duration::from_millis(900)).await;
    net.fake.as_mut().unwrap().system = Box::new(move |host| {
        let ours = NAMES[..3].contains(&host);
        vec![if ours { slow } else { well }]
    });
    net.limits.silence = Duration::from_millis(700);
    assert_eq!(net.check(How::default(), false).await, all(false));
    assert_eq!(net.check(How::default(), true).await, all(true));
}

/// `server` behind a line on which everything it says arrives `delay` later.
async fn slowed(server: SocketAddr, delay: Duration) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut server = TcpStream::connect(server).await.ok()?;
                let (mut from_client, mut to_client) = client.split();
                let (mut from_server, mut to_server) = server.split();
                let (line, mut arrives) = tokio::sync::mpsc::unbounded_channel();
                let said = async move {
                    let mut buf = vec![0; 16 * 1024];
                    while let Ok(n @ 1..) = from_server.read(&mut buf).await {
                        let _ = line.send((tokio::time::Instant::now() + delay, buf[..n].to_vec()));
                    }
                };
                let heard = async {
                    while let Some((when, bytes)) = arrives.recv().await {
                        tokio::time::sleep_until(when).await;
                        to_client.write_all(&bytes).await.ok()?;
                    }
                    Some(())
                };
                let asked = tokio::io::copy(&mut from_client, &mut to_server);
                let _ = tokio::join!(said, heard, asked);
                Some(())
            });
        }
    });
    at
}

/// Each step of a climb asks this: a neutral host that is slow or blocked must not add to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_neutral_host_is_enough() {
    let (root, tls) = certificate(&NAMES);
    let well = discord(tls, Mood::Well, "").await;
    // It takes connections and never says a word.
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let silent_at = silent.local_addr().unwrap();
    let mut net = net(root, None, Some(well));
    net.limits.silence = Duration::from_secs(8);
    net.fake.as_mut().unwrap().system = Box::new(move |host| match host {
        "www.msftconnecttest.com" => vec![silent_at],
        _ if NAMES[..3].contains(&host) => Vec::new(),
        _ => vec![well],
    });
    let began = std::time::Instant::now();
    assert_eq!(net.check(How::default(), false).await, all(false));
    assert!(began.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_block_page_behind_lying_dns() {
    let (root, tls) = certificate(&NAMES);
    let server = discord(tls, Mood::Well, "").await;
    // The block page has Discord's name on a certificate of its own.
    let (_, page) = certificate(&NAMES);
    let page = discord(page, Mood::Well, "").await;
    let mut net = net(root, Some(server), Some(server));
    let fake = net.fake.as_mut().unwrap();
    fake.lies = true;
    fake.system = Box::new(move |host| {
        vec![if NAMES[..3].contains(&host) {
            page
        } else {
            server
        }]
    });
    let Found::Parts { works, dns_lies } = net.check(How::default(), false).await else {
        panic!("not offline")
    };
    assert!(dns_lies && works.values().all(|w| !w));
    assert_eq!(climb(&net).await, (Phase::Working, light("dns")));

    // And the true servers behind a filter: both at once, as in Turkey.
    let filter = filtered(server, Filter::Stream).await;
    net.fake.as_mut().unwrap().real = Box::new(move |_| vec![filter]);
    assert_eq!(climb(&net).await, (Phase::Working, light("dns+record")));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asks_a_resolver_by_its_address() {
    let (root, tls) = certificate(&["127.0.0.1"]);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let good = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            let Ok(mut io) = tls.accept(tcp).await else {
                continue;
            };
            // Nothing in the handshake says who is asked for.
            assert_eq!(io.get_ref().1.server_name(), None);
            let mut buf = [0; 4096];
            let n = io.read(&mut buf).await.unwrap();
            assert!(buf[..n].starts_with(b"GET /dns-query?dns=AAAB"));
            let mut m = b"\0\0\x81\x80\0\0\0\x01\0\0\0\0\0\0\x01\0\x01\0\0\0\x05\0\x04".to_vec();
            m.extend_from_slice(&[162, 159, 128, 233]);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", m.len());
            io.write_all(&[head.as_bytes(), &m].concat()).await.unwrap();
            io.flush().await.unwrap();
        }
    });
    // The first resolver is somebody else's server: its certificate is refused.
    let (_, other) = certificate(&["127.0.0.1"]);
    let impostor = discord(other, Mood::Well, "").await;
    let doh = Doh::with(upstream_tls(Some(root)), vec![impostor, good]);
    let found = doh.resolve("Discord.com.").await.unwrap();
    assert_eq!(
        found,
        ["162.159.128.233".parse::<std::net::IpAddr>().unwrap()]
    );
    // Only the impostor left: no answer rather than a wrong one.
    let (root, _) = certificate(&["127.0.0.1"]);
    let doh = Doh::with(upstream_tls(Some(root)), vec![impostor]);
    assert!(doh.resolve("discord.com").await.is_err());
}

/// A connected pair: ours, and the far end.
async fn pair() -> (TcpStream, TcpStream) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (ours, far) = tokio::join!(TcpStream::connect(l.local_addr().unwrap()), l.accept());
    (ours.unwrap(), far.unwrap().0)
}

#[tokio::test]
async fn what_is_not_tls_goes_as_it_is() {
    for recipe in RECIPES {
        let (ours, mut far) = pair().await;
        let mut out = Out::from(ours).shaped(recipe);
        out.write_all(b"GET / HTTP/1.1\r\n").await.unwrap();
        out.write_all(b"\r\n").await.unwrap();
        out.shutdown().await.unwrap();
        let mut got = Vec::new();
        far.read_to_end(&mut got).await.unwrap();
        assert_eq!(got, b"GET / HTTP/1.1\r\n\r\n", "{}", recipe.name);
    }
    // The start of something that never became TLS.
    let (ours, mut far) = pair().await;
    let mut out = Out::from(ours).shaped(&RECIPES[0]);
    out.write_all(&[0x16, 3]).await.unwrap();
    out.shutdown().await.unwrap();
    let mut got = Vec::new();
    far.read_to_end(&mut got).await.unwrap();
    assert_eq!(got, [0x16, 3]);
}

#[tokio::test]
async fn a_hello_in_pieces_is_put_together_first() {
    let hello = shape::tests::hello("discord.com");
    let (ours, mut far) = pair().await;
    let mut out = Out::from(ours).shaped(shape::recipe("record-disorder").unwrap());
    // As a tunnelled client may send it.
    for piece in hello.chunks(100) {
        out.write_all(piece).await.unwrap();
    }
    out.write_all(b"after").await.unwrap();
    out.shutdown().await.unwrap();
    let mut got = Vec::new();
    far.read_to_end(&mut got).await.unwrap();
    assert!(!has_name(&got));
    assert_eq!(got.len(), hello.len() + 5 + 5);
    assert!(got.ends_with(b"after"));
}

#[tokio::test]
async fn only_blocked_looking_ends_are_reported() {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let watched = |tcp| Out::from(tcp).watched(Part::Chat, tx.clone());
    // Asked and closed without a byte.
    let (ours, far) = pair().await;
    let mut out = watched(ours);
    out.write_all(b"hi").await.unwrap();
    drop(far);
    let _ = out.read(&mut [0; 8]).await;
    drop(out);
    assert_eq!(rx.try_recv(), Ok(Part::Chat));
    // Answered, then closed; and one nobody used.
    let (ours, mut far) = pair().await;
    let mut out = watched(ours);
    out.write_all(b"hi").await.unwrap();
    far.read_exact(&mut [0; 2]).await.unwrap();
    far.write_all(b"hello").await.unwrap();
    out.read_exact(&mut [0; 5]).await.unwrap();
    drop(far);
    assert_eq!(out.read(&mut [0; 8]).await.unwrap_or(0), 0);
    drop(out);
    let (ours, _far) = pair().await;
    drop(watched(ours));
    assert!(rx.try_recv().is_err());
}

/// Every recipe against the real Discord, from an ordinary network: whether its servers take it.
/// By hand: `cargo test -p phoecord-proxy --lib bypass::tests::live -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "asks the real Discord"]
async fn live() {
    let tls = upstream_tls(None);
    let doh = Arc::new(Doh::new(tls.clone()));
    let net = Net::new(tls, doh);
    let stamped = How {
        stamps: true,
        ..How::default()
    };
    assert_eq!(net.check(stamped, false).await, all(true));
    let mut hows = vec![(None, false), (None, true)];
    hows.extend(RECIPES.iter().map(|r| (Some(r), false)));
    let mut failed = 0;
    for (recipe, doh) in hows {
        let began = std::time::Instant::now();
        let found = net
            .check(
                How {
                    recipe,
                    doh,
                    ..How::default()
                },
                false,
            )
            .await;
        let name = recipe.map_or("direct", |r| r.name);
        println!("{name} dns={doh}: {found:?} in {:?}", began.elapsed());
        failed += usize::from(found != all(true));
    }
    assert_eq!(failed, 0);

    // The way the proxy's own connections go: `egress::connect` with a step in use.
    let (strikes, mut struck) = tokio::sync::mpsc::unbounded_channel();
    super::set_active(Some(super::Active {
        how: How {
            recipe: shape::recipe("letters"),
            doh: true,
            ..How::default()
        },
        doh: net.doh.clone(),
        strikes,
    }));
    for host in ["discord.com", "cdn.discordapp.com", "example.com"] {
        let tcp = crate::egress::connect(None, host, 443).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from(host).unwrap();
        let tls = tokio_rustls::TlsConnector::from(net.tls.clone());
        let mut io = tls.connect(name, tcp).await.unwrap();
        let ask = format!("GET / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        io.write_all(ask.as_bytes()).await.unwrap();
        let mut got = Vec::new();
        io.read_to_end(&mut got).await.unwrap();
        assert!(got.starts_with(b"HTTP/1.1 "), "{host}");
    }
    super::set_active(None);
    assert!(struck.try_recv().is_err());
}

fn read_status(path: &std::path::Path) -> Option<Status> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

async fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    for _ in 0..600 {
        if is_so() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never: {what}");
}

/// The only test that touches the process's one bypass.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn follows_the_config_while_it_runs() {
    use crate::config::{Config, Paths};
    let dir = std::env::temp_dir().join(format!("phoecord-bypass-drive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let paths = Paths {
        config: dir.join("config.toml"),
        data: dir.join("data"),
    };
    let status = paths.data.join(STATUS_FILE);
    let memory = paths.data.join(phoecord_bypass::MEMORY_FILE);
    let chain = phoecord_plugin_runtime::Chain::default();
    let proxy = Proxy::new(paths, Config::default(), chain, false).unwrap();
    let set = |mode, upstream: Option<&str>| {
        let mut cfg = Config::default();
        cfg.bypass.mode = mode;
        cfg.upstream = upstream.map(Into::into);
        proxy.apply(cfg);
        proxy.reloads.send_modify(|n| *n += 1);
    };
    let phase = || read_status(&status).map(|s| s.phase);

    let (root, tls) = certificate(&NAMES);
    let server = discord(tls, Mood::Well, "").await;
    let filter = filtered(server, Filter::Stream).await;
    let task = tokio::spawn(super::driver::follow(
        Arc::downgrade(&proxy),
        proxy.reloads.subscribe(),
        move || net(root.clone(), Some(filter), Some(server)),
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!status.exists() && !memory.exists(), "off means off");
    assert!(super::way("discord.com").is_none());

    set(Mode::Light, None);
    until("a step that works", || phase() == Some(Phase::Working)).await;
    let told = read_status(&status).unwrap();
    assert_eq!(told.step, light("record"));
    assert!(told.at > 1_700_000_000);
    assert!(super::way("discord.com").is_some());
    assert!(super::way("example.com").is_none());
    until("a memory", || memory.exists()).await;

    set(Mode::Light, Some("socks5://127.0.0.1:1"));
    until("off for an upstream proxy", || phase() == Some(Phase::Off)).await;
    assert!(super::way("discord.com").is_none());

    // On again: what worked is tried first.
    set(Mode::Light, None);
    until("on again", || phase() == Some(Phase::Working)).await;
    assert_eq!(read_status(&status).unwrap().step, light("record"));

    set(Mode::Off, None);
    until("off", || phase() == Some(Phase::Off)).await;
    assert!(super::way("discord.com").is_none());

    // What a tester sends in: every step with what each part did, also when it is off again.
    let report = read_status(&status).unwrap().report;
    let at = |what: &str| {
        report
            .iter()
            .position(|l| l.contains(what))
            .unwrap_or_else(|| panic!("no {what:?} in {report:#?}"))
    };
    assert!(at("settings: mode light, driver not allowed") < at("tried direct ("));
    assert!(at("): login fails at the TLS hello (") < at("tried record ("));
    assert!(at("; the internet works; the system's DNS is right") < at("tried record ("));
    assert!(at("login works, chat works, media works") < at("now Working, step record, voice"));
    assert!(
        !report.iter().any(|l| l.contains("127.0.0.1")),
        "{report:#?}"
    );

    // The proxy ends: so does the task.
    drop(proxy);
    tokio::time::timeout(Duration::from_secs(10), task)
        .await
        .expect("ended")
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
