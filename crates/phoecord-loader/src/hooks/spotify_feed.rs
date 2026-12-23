//! SpotifyControls' track on the proxy transport while your status is Invisible: no gateway event
//! names it then, so the proxy's plugin asks Spotify and this keeps a `spotify.sub` connection to
//! the proxy, which pushes the answer (`spotify.push`) into the note the card reads
//! ([`phoecord_plugins::spotify_controls::shared_player`]). While you are visible the pushes are
//! empty and the note is the observer's, as before.

use crate::ipc::{self, Msg, WireTrack};
use phoecord_plugins::spotify_controls::{Links, Modes, Player, Repeat, Track, cover_of_hash};
use std::io::BufRead;

#[cfg(native_hooks)]
const RECONNECT: std::time::Duration = std::time::Duration::from_secs(2);
#[cfg(native_hooks)]
const RECONNECT_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// The track the proxy sent, its cover's link built from the hash.
fn track_of(wire: WireTrack) -> Track {
    let links = wire.links;
    Track {
        links: Links::new(
            links.track.as_deref(),
            links.album.as_deref(),
            links.artists,
        ),
        title: wire.title,
        artists: wire.artists,
        album: wire.album,
        cover: wire.cover.as_deref().and_then(cover_of_hash),
        start_ms: wire.start_ms,
        end_ms: wire.end_ms,
        paused_ms: wire.paused_ms,
    }
}

/// Reads `spotify.push` lines from `r` into `player` until the connection ends, calling `redraw`
/// when another track plays or none does any more, or shuffle or repeat changed. Returns why it ended.
pub fn read_pushes<R: BufRead>(r: &mut R, player: &Player, redraw: impl Fn()) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::SpotifyPush {
                    track,
                    shuffle,
                    repeat,
                }) => {
                    let modes = player.set_modes(Modes {
                        shuffle,
                        repeat: Repeat::of(&repeat),
                    });
                    if player.set_asked(None, track.map(track_of)) || modes {
                        redraw();
                    }
                }
                Ok(_) => return "not a spotify.push".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

#[cfg(native_hooks)]
fn subscribe_forever() {
    use std::io::{BufReader, Write};
    let player = phoecord_plugins::spotify_controls::shared_player();
    let redraw = super::element_rules::refresh::want_frame;
    let mut pause = RECONNECT;
    let mut said = false;
    loop {
        let began = std::time::Instant::now();
        let Ok(name) = crate::pipe::current_pipe_name() else {
            return;
        };
        if crate::worker::in_process().is_some() {
            return;
        }
        if let Ok(mut f) = crate::pipe::connect_waiting(&name)
            && let Ok(line) = ipc::encode_line(&Msg::SpotifySub)
            && f.write_all(&line).and_then(|()| f.flush()).is_ok()
        {
            let why = read_pushes(&mut BufReader::new(f), &player, redraw);
            // Nobody says any more what plays.
            if player.set_asked(None, None) {
                redraw();
            }
            if !said || began.elapsed() > RECONNECT_MAX {
                crate::log::Logger::from_env()
                    .log(&format!("spotify player: proxy subscription ended ({why})"));
                said = true;
            }
            if began.elapsed() > RECONNECT_MAX {
                pause = RECONNECT;
            }
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(RECONNECT_MAX);
    }
}

/// The card is hooked: on the proxy transport the proxy's plugin is subscribed to, once per
/// process. In-process the plugin writes the note itself.
#[cfg(native_hooks)]
pub fn start() {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if crate::worker::in_process().is_some() {
        return;
    }
    STARTED.get_or_init(|| {
        if let Err(e) = std::thread::Builder::new()
            .name("phoecord-spotify-sub".into())
            .spawn(subscribe_forever)
        {
            crate::log::Logger::from_env().log(&format!(
                "spotify player: proxy subscription not started ({e})"
            ));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn push(track: Option<WireTrack>) -> Vec<u8> {
        ipc::encode_line(&Msg::SpotifyPush {
            track,
            shuffle: false,
            repeat: "off".into(),
        })
        .unwrap()
    }

    fn song(title: &str, start_ms: u64) -> Option<WireTrack> {
        Some(WireTrack {
            links: ipc::WireLinks::default(),
            title: title.into(),
            artists: "A, B".into(),
            album: None,
            cover: Some("ab67616d".into()),
            start_ms,
            end_ms: start_ms + 200_000,
            paused_ms: None,
        })
    }

    #[test]
    fn pushes_set_and_clear_the_track_and_redraw_only_on_a_change() {
        let player = Player::default();
        let redrawn = Cell::new(0);
        let read = |lines: Vec<Vec<u8>>| {
            let end = read_pushes(&mut std::io::Cursor::new(lines.concat()), &player, || {
                redrawn.set(redrawn.get() + 1)
            });
            (end, redrawn.take())
        };
        assert_eq!(read(vec![push(None)]), ("closed".into(), 0));
        // The same track again, a keep-alive, redraws nothing.
        let same = vec![push(song("One", 1_000_000)), push(song("One", 1_000_000))];
        assert_eq!(read(same), ("closed".into(), 1));
        let track = player.now_playing(1_050_000).unwrap();
        assert_eq!(
            (track.title.as_str(), track.position_secs(1_050_000)),
            ("One", 50)
        );
        assert_eq!(
            track.cover.as_deref(),
            Some("https://i.scdn.co/image/ab67616d")
        );
        assert_eq!(read(vec![push(song("Two", 1_200_000))]).1, 1);
        assert_eq!(player.now_playing(1_250_000).unwrap().title, "Two");
        assert_eq!(read(vec![push(None)]).1, 1);
        assert!(player.now_playing(1_250_000).is_none());
        // Shuffle and repeat come with it.
        let on = ipc::encode_line(&Msg::SpotifyPush {
            track: None,
            shuffle: true,
            repeat: "context".into(),
        })
        .unwrap();
        assert_eq!(read(vec![on.clone(), on]).1, 1);
        let all = Modes {
            shuffle: true,
            repeat: Repeat::All,
        };
        assert_eq!(player.asked_modes(), all);
    }

    #[test]
    fn a_pushed_cover_is_only_ever_spotifys_own_image() {
        let player = Player::default();
        let mut track = song("One", 1_000_000);
        track.as_mut().unwrap().cover = Some("../../evil".into());
        read_pushes(&mut std::io::Cursor::new(push(track)), &player, || {});
        assert_eq!(player.now_playing(1_050_000).unwrap().cover, None);
    }

    #[test]
    fn another_message_ends_the_connection() {
        let line = ipc::encode_line(&Msg::SpotifySub).unwrap();
        let end = read_pushes(&mut std::io::Cursor::new(line), &Player::default(), || {});
        assert_eq!(end, "not a spotify.push");
    }
}
