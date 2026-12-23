//! The loader ↔ proxy pipe on Windows: the proxy-side server and a fake loader client.
#![cfg(windows)]

use phoecord_loader::{
    ipc::{self, Msg},
    pipe,
};
use phoecord_proxy::ipc::{Sink, spawn_on};
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, mpsc};
use std::time::Duration;

fn pipe_name(tag: &str) -> String {
    format!(r"\\.\pipe\phoecord-test-{tag}-{}", std::process::id())
}

fn config(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("phoecord-test-pipe-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("config.toml")
}

fn start(tag: &str) -> (String, mpsc::Receiver<String>, std::path::PathBuf) {
    let name = pipe_name(tag);
    let (tx, rx) = mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    let sink: Sink = Arc::new(move |l| {
        let _ = tx.lock().unwrap().send(l);
    });
    let cfg = config(tag);
    spawn_on(&name, cfg.clone(), sink);
    (name, rx, cfg)
}

#[test]
fn a_fake_loader_says_hello_and_the_proxy_logs_it() {
    let (name, rx, _) = start("hello");
    pipe::send_all(
        &name,
        &[
            Msg::Hello {
                loader_version: "0.5.0".into(),
                client_version: Some("1.0.1355".into()),
                text_hash: "deadbeef".into(),
                pid: std::process::id(),
                detect_ms: 3,
            },
            Msg::Status {
                ui: false,
                reason: Some("no signatures".into()),
            },
        ],
    )
    .expect("the pipe is there");
    let line = rx.recv_timeout(Duration::from_secs(5)).expect("a log line");
    assert!(
        line.starts_with(
            "loader connected: build 1.0.1355, hash deadbeef, UI layer off (no signatures)"
        ),
        "{line}"
    );
}

#[test]
fn settings_travel_over_the_pipe_and_land_in_config_toml() {
    let (name, _rx, cfg) = start("settings");
    let f = pipe::connect(&name).unwrap();
    let mut w = &f;
    let mut r = BufReader::new(&f);
    w.write_all(
        &ipc::encode_line(&Msg::SettingsSet {
            id: 1,
            key: "ui".into(),
            value: serde_json::json!(true),
        })
        .unwrap(),
    )
    .unwrap();
    let mut line = String::new();
    r.read_line(&mut line).unwrap();
    assert!(
        matches!(
            ipc::decode_line(line.as_bytes()),
            Ok(Msg::SettingsValue {
                id: 1,
                error: None,
                ..
            })
        ),
        "{line}"
    );
    assert!(std::fs::read_to_string(&cfg).unwrap().contains("ui = true"));
    // Garbage drops the connection: the next read is the end of the stream.
    w.write_all(b"garbage\n").unwrap();
    line.clear();
    assert_eq!(r.read_line(&mut line).unwrap_or(0), 0);
}

#[test]
fn only_one_server_owns_the_pipe_and_many_clients_can_come_one_after_another() {
    let (name, rx, _) = start("twice");
    assert!(pipe::PipeServer::bind(&name).is_err(), "the name is taken");
    for i in 0..3 {
        pipe::send_all(
            &name,
            &[Msg::Hello {
                loader_version: "0".into(),
                client_version: None,
                text_hash: format!("h{i}"),
                pid: i,
                detect_ms: 0,
            }],
        )
        .unwrap();
        let line = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(line.contains(&format!("hash h{i}")), "{line}");
    }
}

/// A restart: the new proxy starts while the old one, on its way out, still has the pipe.
#[test]
fn a_proxy_started_beside_an_old_one_gets_the_pipe_once_that_is_gone() {
    let name = pipe_name("handover");
    let old = pipe::PipeServer::bind(&name).unwrap();
    let (same, rx, _) = start("handover");
    assert_eq!(same, name);
    std::thread::sleep(Duration::from_millis(400));
    drop(old);
    let hello = [
        Msg::Hello {
            loader_version: "1.5.0".into(),
            client_version: None,
            text_hash: "deadbeef".into(),
            pid: std::process::id(),
            detect_ms: 3,
        },
        Msg::Status {
            ui: true,
            reason: None,
        },
    ];
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while pipe::send_all(&name, &hello).is_err() {
        assert!(std::time::Instant::now() < until, "nobody took the pipe");
        std::thread::sleep(Duration::from_millis(50));
    }
    let line = rx.recv_timeout(Duration::from_secs(5)).expect("a log line");
    assert!(line.starts_with("loader connected"), "{line}");
}

#[test]
fn no_server_is_a_plain_error_for_the_client() {
    let e = pipe::connect(&pipe_name("nobody")).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn the_pipe_is_named_after_the_user() {
    let sid = pipe::current_user_sid().unwrap();
    assert!(sid.starts_with("S-1-5-"), "{sid}");
    assert_eq!(pipe::current_pipe_name().unwrap(), ipc::pipe_name(&sid));
}

/// SoundboardToVoice on a proxy launch (P.72): the plugin's end over a real pipe. As the loader
/// does it, the subscription waits in a read while the answers go out on connections of their own.
#[test]
fn a_soundboard_sound_goes_to_the_loader_and_its_answer_comes_back() {
    use phoecord_loader::ipc::WireMic;
    use phoecord_plugins::soundboard_to_voice::{MAX_FRAMES, Mic, Refused, VoiceMixer, unpack};
    let (name, _rx, _) = start("mic");
    let relay = phoecord_proxy::mic_relay::shared();
    assert_eq!(relay.microphone(), Mic::OutOfReach, "no loader yet");
    let (tx, sounds) = mpsc::channel();
    std::thread::spawn(move || {
        let mut f = pipe::connect_waiting(&name).unwrap();
        f.write_all(
            &ipc::encode_line(&Msg::MicSub {
                pid: Some(std::process::id()),
            })
            .unwrap(),
        )
        .unwrap();
        let mut r = BufReader::new(f);
        let (mut frames, mut played) = (0, 0);
        while let Ok(Ok(ipc::Read1::Line(line))) = ipc::read_line(&mut r) {
            let Ok(Msg::MicPush {
                id,
                gain,
                samples,
                more,
                ..
            }) = ipc::decode_line(&line)
            else {
                panic!("not a mic.push");
            };
            frames += unpack(&samples).unwrap().len();
            if id == 0 || more {
                continue;
            }
            let mut mic = WireMic::Live;
            if gain.is_some() {
                tx.send(std::mem::take(&mut frames)).unwrap();
                played += 1;
                if played > 1 {
                    mic = WireMic::Muted;
                }
            }
            let done = Msg::MicDone {
                id,
                mic,
                full: false,
            };
            pipe::send_all(&name, &[done]).unwrap();
        }
    });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while relay.microphone() != Mic::Live {
        assert!(std::time::Instant::now() < until, "the loader never came");
        std::thread::sleep(Duration::from_millis(10));
    }
    let sound = vec![[0.5, 0.5]; MAX_FRAMES];
    let started = std::time::Instant::now();
    assert_eq!(relay.play(&sound, 1.0), Ok(()));
    eprintln!("6 s of sound over the pipe: {:?}", started.elapsed());
    assert_eq!(sounds.recv().unwrap(), MAX_FRAMES);
    assert_eq!(
        relay.play(&sound[..10], 1.0),
        Err(Refused::Microphone(Mic::Muted))
    );
    assert_eq!(sounds.recv().unwrap(), 10);
}

#[test]
fn a_loader_that_missed_the_logins_reads_the_proxys_names_in_pieces() {
    use phoecord_plugins::names::{Fact, Names, shared_names};
    let (name, _rx, _) = start("names");
    // Two accounts, 40 servers each, 100 roles and 50 members a server: far over one line.
    let ready = |user: u64, first: u64| {
        let servers: Vec<_> = (0..40)
            .map(|s| {
                let id = first + s * 1_000;
                let roles: Vec<_> = (1..=100)
                    .map(|r| {
                        serde_json::json!({
                            "id": (id + r).to_string(), "color": r, "position": r
                        })
                    })
                    .collect();
                let members: Vec<_> = (0..50)
                    .map(|m| {
                        serde_json::json!({
                            "user": { "id": (user + m).to_string(), "username": format!("u{m}") },
                            "nick": format!("nick {s} {m}"),
                            "roles": [(id + 1 + m).to_string()],
                        })
                    })
                    .collect();
                serde_json::json!({
                    "id": id.to_string(), "owner_id": user.to_string(),
                    "roles": roles, "members": members,
                })
            })
            .collect();
        phoecord_core::Val::from_json(serde_json::json!({
            "user": { "id": user.to_string(), "username": "me" }, "guilds": servers,
        }))
    };
    shared_names().observe("READY", &ready(1_000, 1_000_000));
    shared_names().observe("READY", &ready(2_000, 9_000_000));
    let began = std::time::Instant::now();
    let lines = pipe::request_until(&name, &Msg::NamesGet { id: 1 }, |m| {
        !matches!(m, Msg::NamesValue { more: true, .. })
    })
    .unwrap();
    let late = Names::default();
    for line in &lines {
        let Msg::NamesValue { facts, .. } = line else {
            panic!("not a names.value");
        };
        let facts: Vec<Fact> = facts
            .iter()
            .map(|f| serde_json::from_value(f.clone()).unwrap())
            .collect();
        late.learn(&facts);
    }
    eprintln!("{} lines in {:?}", lines.len(), began.elapsed());
    assert!(lines.len() > 1);
    for (user, first) in [(1_000, 1_000_000), (2_000, 9_000_000)] {
        for s in 0..40 {
            let server = first + s * 1_000;
            assert_eq!(late.owner(server), Some(user));
            assert_eq!(late.role_color_of(server, server + 100), Some(100));
            assert_eq!(late.role_color(server, user + 49), Some(50));
            let who = late.who(Some(server), user + 49).unwrap();
            assert_eq!(who.shown(), format!("nick {s} 49"));
        }
    }
}
