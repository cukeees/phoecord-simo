//! What Windows' media controls say of Spotify's app: that it was paused, plays on or changed its
//! track, at the moment it does. While you are Invisible SpotifyControls asks Spotify every few
//! seconds only; with this its card follows at once ([`Player::heard`]) and the next question comes
//! sooner. Of the other apps' sessions only the name of the app is read.
//!
//! [`Player::heard`]: phoecord_plugins::spotify_controls::Player::heard

use phoecord_plugins::spotify_controls::{ASK_TAG, PLUGIN_ID, shared_player, unix_ms};
use phoecord_transport::timers::Timers;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Once, OnceLock};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Sessions,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::core::Result;

/// One change comes as several events, between which the title and the state may not fit.
const SETTLE: Duration = Duration::from_millis(80);
/// When Spotify is asked after a change here: soon, and once more if its servers were not told yet.
const ASK_SOON: Duration = Duration::from_millis(300);
const ASK_AGAIN: Duration = Duration::from_millis(1_200);

static TIMERS: OnceLock<Arc<Timers>> = OnceLock::new();

/// The timers whose questions a change here brings forward.
pub(crate) fn offer(timers: Arc<Timers>) {
    let _ = TIMERS.set(timers);
}

/// Listens from now on, once per process: a loader draws the card.
pub(crate) fn watch() {
    static STARTED: Once = Once::new();
    let Some(timers) = TIMERS.get() else {
        return;
    };
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("phoecord-media".into())
            .spawn(move || {
                if let Err(e) = listen(timers) {
                    tracing::info!("spotify player: Windows' media controls not heard: {e}");
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("spotify player: Windows' media controls not heard: {e}");
        }
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum News {
    /// An app came or went.
    Sessions,
    /// Spotify's state or track changed.
    Track,
}

/// Whether the app of this id is Spotify: `Spotify.exe`, or from the Store
/// `SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify`.
fn is_spotify(app: &str) -> bool {
    app.eq_ignore_ascii_case("spotify.exe") || app.starts_with("SpotifyAB.")
}

/// Spotify's session and the two handlers on it, taken off when it is dropped.
struct Spotify {
    session: Session,
    playback: i64,
    track: i64,
}

impl Spotify {
    fn find(sessions: &Sessions, news: &Sender<News>) -> Result<Option<Spotify>> {
        for session in sessions.GetSessions()? {
            let app = session.SourceAppUserModelId()?.to_string_lossy();
            if !is_spotify(&app) {
                continue;
            }
            let of = news.clone();
            let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                let _ = of.send(News::Track);
                Ok(())
            }))?;
            let of = news.clone();
            let track = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                let _ = of.send(News::Track);
                Ok(())
            }))?;
            return Ok(Some(Spotify {
                session,
                playback,
                track,
            }));
        }
        Ok(None)
    }

    /// The title, and whether it plays; `None` in between.
    fn state(&self) -> Result<Option<(String, bool)>> {
        let plays = match self.session.GetPlaybackInfo()?.PlaybackStatus()? {
            Status::Playing => true,
            Status::Paused => false,
            _ => return Ok(None),
        };
        let track = self.session.TryGetMediaPropertiesAsync()?.get()?;
        Ok(Some((track.Title()?.to_string_lossy(), plays)))
    }
}

impl Drop for Spotify {
    fn drop(&mut self) {
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
        let _ = self.session.RemoveMediaPropertiesChanged(self.track);
    }
}

fn listen(timers: &Timers) -> Result<()> {
    let player = shared_player();
    let (news, heard) = channel();
    let sessions = Sessions::RequestAsync()?.get()?;
    let of = news.clone();
    sessions.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        let _ = of.send(News::Sessions);
        Ok(())
    }))?;
    let find = || Spotify::find(&sessions, &news).ok().flatten();
    let mut spotify = find();
    tracing::info!("spotify player: listening to Windows' media controls");
    let ask = |after: Duration| {
        if player.may_hasten() {
            timers.hasten(PLUGIN_ID, ASK_TAG, Instant::now() + after);
        }
    };
    let mut again: Option<Instant> = None;
    loop {
        let first = match again {
            // `news` lives as long as this loop, so an error is the time that is over.
            Some(at) => heard
                .recv_timeout(at.saturating_duration_since(Instant::now()))
                .ok(),
            None => heard.recv().ok(),
        };
        let Some(first) = first else {
            again = None;
            ask(Duration::ZERO);
            continue;
        };
        std::thread::sleep(SETTLE);
        // All of them are read, so that none is left for the next round.
        let rest: Vec<News> = heard.try_iter().collect();
        if first == News::Sessions || rest.contains(&News::Sessions) {
            // The old one's handlers go first.
            drop(spotify.take());
            spotify = find();
        }
        let state = spotify.as_ref().and_then(|s| s.state().ok().flatten());
        if let Some((title, plays)) = state {
            player.heard(&title, plays, unix_ms());
        }
        ask(ASK_SOON);
        again = Some(Instant::now() + ASK_AGAIN);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_spotifys_own_app_is_listened_to() {
        assert!(is_spotify("Spotify.exe"));
        assert!(is_spotify("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"));
        assert!(!is_spotify("Chrome"));
        assert!(!is_spotify("NotSpotify.exe"));
    }
}
