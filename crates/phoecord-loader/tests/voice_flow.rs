//! The bypass's voice hook (`hooks::voice_flow`) on this test's own sockets, over loopback: the
//! import table of this test program stands in for the voice engine's. One test: the hook goes in
//! once per process.
#![cfg(all(windows, target_arch = "x86_64"))]

use phoecord_bypass::VOICE_RECIPES;
use phoecord_loader::hooks::voice_flow::{Follow, install, set_recipe, uninstall};
use phoecord_loader::log::Logger;
use phoecord_loader::voice_flow::{Files, RECIPES};
use phoecord_transport::config::Paths;
use std::net::UdpSocket;
use std::os::windows::io::AsRawSocket;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, IN_ADDR, IN_ADDR_0, SOCKADDR_IN, WSABUF, WSAMSG, WSASendMsg,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;

fn discovery(kind: u8, ssrc: u32) -> Vec<u8> {
    let mut p = vec![0; 74];
    p[1] = kind;
    p[3] = 70;
    p[4..8].copy_from_slice(&ssrc.to_be_bytes());
    p
}

fn socket() -> UdpSocket {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    s
}

/// Every packet that waits at `server`, with who sent it.
fn received(server: &UdpSocket) -> Vec<(Vec<u8>, u16)> {
    let mut buf = [0; 2048];
    std::iter::from_fn(|| {
        let (n, from) = server.recv_from(&mut buf).ok()?;
        Some((buf[..n].to_vec(), from.port()))
    })
    .collect()
}

/// `WSASendMsg` as the engine calls it.
fn send_msg(from: &UdpSocket, packet: &[u8], to: u16) -> (i32, u32) {
    let mut name = SOCKADDR_IN {
        sin_family: AF_INET,
        sin_port: to.to_be(),
        sin_addr: IN_ADDR {
            S_un: IN_ADDR_0 {
                S_addr: u32::from_ne_bytes([127, 0, 0, 1]),
            },
        },
        sin_zero: [0; 8],
    };
    let mut buffer = WSABUF {
        len: packet.len() as u32,
        buf: packet.as_ptr().cast_mut(),
    };
    let msg = WSAMSG {
        name: (&raw mut name).cast(),
        namelen: size_of::<SOCKADDR_IN>() as i32,
        lpBuffers: &mut buffer,
        dwBufferCount: 1,
        Control: WSABUF {
            len: 0,
            buf: std::ptr::null_mut(),
        },
        dwFlags: 0,
    };
    let mut sent = 0;
    // SAFETY: a live socket, and a message whose name and buffer outlive the call.
    let r = unsafe {
        WSASendMsg(
            from.as_raw_socket() as _,
            &msg,
            0,
            &mut sent,
            std::ptr::null_mut(),
            None,
        )
    };
    (r, sent)
}

/// The packets a recipe puts before `real`, and `real`.
fn with_fakes(recipe: usize, real: &[u8]) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    for (fake, times) in RECIPES[recipe].fakes {
        all.extend(std::iter::repeat_n(fake.to_vec(), usize::from(*times)));
    }
    all.push(real.to_vec());
    all
}

#[test]
fn fakes_leave_before_discovery_only_and_the_answer_is_seen() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        config: dir.path().join("config.toml"),
        data: dir.path().to_owned(),
    };
    let log = Logger::new(Some(dir.path().join("loader.log")));
    std::fs::write(&paths.config, "[bypass]\nmode = \"light\"\n").unwrap();
    let status = |step: &str| {
        let json =
            format!(r#"{{"phase":"working","voice_step":{{"step":"light","name":"{step}"}}}}"#);
        std::fs::write(dir.path().join(phoecord_bypass::STATUS_FILE), json).unwrap();
    };

    let (client, server) = (socket(), socket());
    let (from, to) = (
        client.local_addr().unwrap().port(),
        server.local_addr().unwrap(),
    );
    // SAFETY: a null name is this program, loaded for the life of the process.
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    // SAFETY: as above.
    unsafe { install(base) }.unwrap();
    // SAFETY: as above.
    assert!(unsafe { install(base) }.is_err(), "once per process");

    // No recipe: the packet alone.
    let request = discovery(1, 5145);
    assert_eq!(client.send_to(&request, to).unwrap(), 74);
    assert_eq!(received(&server), [(request.clone(), from)]);

    // Each recipe, through both of the engine's calls: fakes first, from the same socket, then the
    // real packet unchanged.
    for (i, _) in VOICE_RECIPES.iter().enumerate() {
        set_recipe(Some(i));
        assert_eq!(client.send_to(&request, to).unwrap(), 74);
        assert_eq!(send_msg(&client, &request, to.port()), (0, 74));
        let got = received(&server);
        assert!(got.iter().all(|(_, port)| *port == from));
        let got: Vec<Vec<u8>> = got.into_iter().map(|(p, _)| p).collect();
        let mut want = with_fakes(i, &request);
        want.extend(with_fakes(i, &request));
        assert_eq!(got, want, "{}", VOICE_RECIPES[i]);
    }

    // Voice of any length, the engine's pings and an answer sent back: never a fake.
    let mut voice: Vec<Vec<u8>> = [12, 73, 74, 75, 200, 1200]
        .iter()
        .map(|n| {
            let mut p = vec![7; *n];
            p[0] = 0x90;
            p
        })
        .collect();
    voice.push(vec![0x13, 0x37, 0xca, 0xfe, 0, 0, 0, 1]);
    voice.push(discovery(2, 1));
    for p in &voice {
        client.send_to(p, to).unwrap();
        assert_eq!(send_msg(&client, p, to.port()), (0, p.len() as u32));
    }
    let got: Vec<Vec<u8>> = received(&server).into_iter().map(|(p, _)| p).collect();
    let want: Vec<Vec<u8>> = voice.iter().flat_map(|p| [p.clone(), p.clone()]).collect();
    assert_eq!(got, want);

    // The TTL is not touched, and neither is the thread's last error on a good send.
    let ttl = client.ttl().unwrap();
    // SAFETY: no preconditions.
    unsafe { SetLastError(1234) };
    client.send_to(&request, to).unwrap();
    // SAFETY: no preconditions.
    let after = unsafe { GetLastError() };
    assert!(after == 1234 || after == 0, "{after}");
    assert_eq!(client.ttl().unwrap(), ttl);
    received(&server);

    // The ladder's step comes from its file, and the server's answer goes back to it, once.
    let mut follow = Follow::new(Files::new(&paths));
    // The answer among the packets above came in through this program's own `recvfrom`.
    follow.step(&log);
    assert_eq!(follow.outcome(), Some(true));
    // A new step starts afresh.
    status("google");
    follow.step(&log);
    client.send_to(&request, to).unwrap();
    let got: Vec<Vec<u8>> = received(&server).into_iter().map(|(p, _)| p).collect();
    assert_eq!(got, with_fakes(2, &request));
    follow.step(&log);
    assert_eq!(follow.outcome(), None);
    server
        .send_to(&discovery(2, 5145), client.local_addr().unwrap())
        .unwrap();
    assert_eq!(received(&client), [(discovery(2, 5145), to.port())]);
    follow.step(&log);
    assert_eq!(follow.outcome(), Some(true));
    // An answer that came before the next step was known is not that step's.
    server
        .send_to(&discovery(2, 5146), client.local_addr().unwrap())
        .unwrap();
    assert_eq!(received(&client).len(), 1);
    status("steam");
    follow.step(&log);
    assert_eq!(follow.outcome(), None);
    // Switched off while running: no fakes from the next look on.
    std::fs::write(&paths.config, "[bypass]\nmode = \"off\"\n").unwrap();
    follow.step(&log);
    assert_eq!(follow.outcome(), None);
    client.send_to(&request, to).unwrap();
    assert_eq!(received(&server), [(request.clone(), from)]);
    let said = std::fs::read_to_string(dir.path().join("loader.log")).unwrap();
    assert!(said.contains("fakes \"google\"") && !said.contains("127.0.0.1"));

    // A send that fails says so as without the hook: IPv6's address on an IPv4 socket.
    let wrong = client.send_to(&request, "[::1]:9").unwrap_err();
    uninstall();
    let plain = client.send_to(&request, "[::1]:9").unwrap_err();
    assert_eq!(wrong.raw_os_error(), plain.raw_os_error());
    assert_eq!(client.send_to(&request, to).unwrap(), 74);
    assert_eq!(received(&server), [(request.clone(), from)], "taken out");
}

/// The hook's own cost: a voice packet through it against the same without. Printed, not asserted:
/// `cargo test -p phoecord-loader --release --test voice_flow -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement; alone in its process"]
fn cost_of_a_voice_packet() {
    let (client, server) = (socket(), socket());
    let to = server.local_addr().unwrap();
    let mut packet = [7; 160];
    packet[0] = 0x90;
    let round = || {
        let t = Instant::now();
        for _ in 0..200_000 {
            let _ = client.send_to(&packet, to);
        }
        t.elapsed().as_nanos() / 200_000
    };
    round();
    let before = [round(), round(), round()];
    // SAFETY: a null name is this program, loaded for the life of the process.
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    // SAFETY: as above.
    unsafe { install(base) }.unwrap();
    set_recipe(Some(0));
    let after = [round(), round(), round()];
    println!("ns per send, without: {before:?}, with: {after:?}");
}
