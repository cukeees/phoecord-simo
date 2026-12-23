//! SpotifyControls: the Spotify track you are listening to, as a player above the account panel
//! (Vencord: SpotifyControls).
//!
//! Vencord draws a player with the cover, the title, the artists, a progress bar and
//! shuffle / previous / pause / next / repeat buttons. This plugin only knows *what is playing*: it reads your own
//! Spotify activity from the gateway: the presence the client sends (`op 3`, where the client
//! puts the Spotify activity it builds itself), `PRESENCE_UPDATE` of your user, and the
//! sessions of `SESSIONS_REPLACE`. The gateway does not echo your own presence back as a
//! `PRESENCE_UPDATE`, so without `op 3` the card waited for a `SESSIONS_REPLACE` (#544) and keeps the track in a note ([`shared_player`]) that a UI hook in the
//! same process draws (Phoenix, [`phoecord_loader`'s `hooks::spotify_player`]). The progress is
//! computed from the activity's timestamps, so nothing is polled while you are visible.
//!
//! **While your status is Invisible** no gateway event names the track: the client then sends no
//! activities and your sessions have none. So the plugin asks Spotify's player API itself (with
//! the token the buttons use) until you are visible again: every [`ASK_PLAYING_MS`] while a track
//! plays, else every [`ASK_IDLE_MS`]. Only the card is told; nothing is sent to Discord. A host
//! that schedules nothing (the loader's observer) does not ask: through the proxy the proxy's copy
//! does, and pushes its answer to the loader (`spotify.sub`).
//!
//! **Paused**, the card stays for [`PAUSED_MS`], as Vencord's does, so that you can play on. Discord
//! drops the activity then, as if Spotify were closed: Spotify is asked once which it is
//! ([`ONCE_TAG`]), while you are visible too. Until the answer the last track is shown as paused,
//! for [`FADE_MS`] at most.
//!
//! **Shuffle and repeat** ([`Modes`]) are lit while they are on. Discord does not say, so they come
//! with the answers above, and while you are visible with one more at the start of each track.
//!
//! **On this computer** Windows says at once when Spotify's app is paused, plays on or changes its
//! track (the proxy listens, [`Player::heard`]): the card follows without waiting for the next
//! question, and that one comes sooner ([`ASK_TAG`]).
//!
//! **The buttons** (shuffle, previous, play or pause, next, repeat) reach the plugin as a
//! [`UiEvent::PlayerAction`]. As in Vencord, the plugin takes the Spotify token Discord holds
//! for the user (`GET /users/@me/connections/spotify/{id}/access-token`, through the client's
//! session) and calls Spotify's player API with it. [`Host::fetch_with`] carries that
//! `Authorization: Bearer` for this plugin and `api.spotify.com` only (`phoecord_transport`'s
//! `BEARER_GRANT`); every other plugin and host is still refused it. A click on the
//! progress bar is the action `seek:` and the milliseconds to go to.
//!
//! Only this client's user counts: an activity in someone else's `PRESENCE_UPDATE` is ignored.
//! Through the proxy (#544) the loader's observer runs its own copy of this plugin, which keeps
//! the note from `SESSIONS_REPLACE` (it sees no sent presence), and a button click goes to the
//! proxy's copy over the loader pipe; that copy calls Spotify.

use crate::presence;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, TIMER_EVENT, UiEvent, Val, Verdict};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const PLUGIN_ID: &str = "spotify_controls";
/// Setting: which card the loader draws, [`LOOK_VENCORD`] (the default) or [`LOOK_PHOECORD`].
pub const LOOK: &str = "look";
pub const LOOK_VENCORD: &str = "vencord";
pub const LOOK_PHOECORD: &str = "phoecord";
/// How long after a track's end its card stays while no new activity came, in milliseconds
/// (the next track's presence arrives a moment late).
const GRACE_MS: u64 = 5_000;
/// How long a Spotify token is kept before Discord is asked for a new one (they last an hour).
const TOKEN_LIFE: Duration = Duration::from_secs(30 * 60);
const API: &str = "https://api.spotify.com/v1/me/player";
/// How often Spotify is asked what plays while you are Invisible: during a track (sooner when it
/// ends sooner), and while none plays.
const ASK_PLAYING_MS: u64 = 3_000;
const ASK_IDLE_MS: u64 = 10_000;
/// The first wait after an answer that said nothing; it doubles up to the longest.
const ASK_FAILED_MS: u64 = 10_000;
const ASK_FAILED_MAX_MS: u64 = 5 * 60_000;
/// How long after a button's click Spotify is asked what it changed.
const ASK_CLICKED_MS: u64 = 700;
/// How much later than set a timer may come before it counts as lost (the plugin was off).
const ASK_LATE: Duration = Duration::from_secs(2);
/// The tag of an account's timer: `ask:<account>`.
pub const ASK_TAG: &str = "ask";
/// How long the card of a paused track stays.
const PAUSED_MS: u64 = 5 * 60_000;
/// How long a track that Discord names no more is shown as paused before Spotify confirms it.
const FADE_MS: u64 = 4_000;
/// How long the card shows what a click should do before Spotify or Discord confirms it.
pub const CLICKED_MS: u64 = 4_000;
/// The tag of the one question when a visible account's track is new or gone: `once:<account>`.
const ONCE_TAG: &str = "once";
/// Two answers whose track began this close together are the same play: Spotify's progress and the
/// way here are not exact, and the bar must not jump for it.
const SAME_PLAY_MS: u64 = 1_500;
/// The same for a click and the answer that confirms it: Spotify does it a moment after the click,
/// and the bar must not jump back by that.
const CONFIRMED_MS: u64 = 3_000;

/// How long after [`Player::heard`] an answer that says the opposite is taken for one from before.
const HEARD_MS: u64 = 1_500;

/// Spotify's IDs of what the names say, for a link on each; `None` where it gives none (a file of
/// your own).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Links {
    pub track: Option<String>,
    pub album: Option<String>,
    /// Each artist's name and ID, in the order of [`Track::artists`].
    pub artists: Vec<(String, Option<String>)>,
}

impl Links {
    /// Of anything that is not an ID nothing is kept: a link is made of it.
    pub fn new(
        track: Option<&str>,
        album: Option<&str>,
        artists: impl IntoIterator<Item = (String, Option<String>)>,
    ) -> Links {
        let id = |id: &str| {
            let fits =
                (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric());
            fits.then(|| id.to_string())
        };
        Links {
            track: track.and_then(id),
            album: album.and_then(id),
            artists: artists
                .into_iter()
                .map(|(name, of)| (name, of.as_deref().and_then(id)))
                .collect(),
        }
    }
}

/// What is playing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub title: String,
    /// The artists, `Artist A, Artist B`.
    pub artists: String,
    /// The album's name, when the activity names it.
    pub album: Option<String>,
    /// The cover, an `https` link on Spotify's image host; `None` without one.
    pub cover: Option<String>,
    pub links: Links,
    /// Unix milliseconds.
    pub start_ms: u64,
    pub end_ms: u64,
    /// When it was found paused, in unix milliseconds: where it is in the track stays what it was
    /// then. `None` while it plays.
    pub paused_ms: Option<u64>,
}

impl Track {
    /// The track's length in whole seconds.
    pub fn length_secs(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms) / 1000
    }

    /// How far into the track it is at `now_ms` (unix milliseconds), in whole seconds, never past
    /// its length.
    pub fn position_secs(&self, now_ms: u64) -> u64 {
        let at = self.paused_ms.unwrap_or(now_ms);
        (at.saturating_sub(self.start_ms) / 1000).min(self.length_secs())
    }

    /// Whether the card shows it at `now_ms`: until a few seconds after its end, or for
    /// [`PAUSED_MS`] while it is paused.
    fn shown(&self, now_ms: u64) -> bool {
        now_ms
            <= match self.paused_ms {
                Some(paused) => paused.saturating_add(PAUSED_MS),
                None => self.end_ms.saturating_add(GRACE_MS),
            }
    }
}

impl Track {
    /// Whether `other` is this track in the same play of it.
    fn same_play(&self, other: &Track) -> bool {
        self.within(other, SAME_PLAY_MS)
            && (&self.album, &self.cover) == (&other.album, &other.cover)
    }

    /// Whether `other` is of the same name and artists.
    fn same_song(&self, other: &Track) -> bool {
        (&self.title, &self.artists) == (&other.title, &other.artists)
    }

    /// Whether `other` is the same song, playing or paused as this one, at most `apart` from it.
    fn within(&self, other: &Track, apart: u64) -> bool {
        // Paused, the start moves on with the time and the place in the track stays.
        let times = |t: &Track| match t.paused_ms {
            Some(paused) => (
                paused.saturating_sub(t.start_ms),
                t.end_ms.saturating_sub(t.start_ms),
            ),
            None => (t.start_ms, t.end_ms),
        };
        let (mine, its) = (times(self), times(other));
        self.paused_ms.is_some() == other.paused_ms.is_some()
            && mine.0.abs_diff(its.0) < apart
            && mine.1.abs_diff(its.1) < apart
            && self.same_song(other)
    }

    /// The cover's hash on Spotify's image host, for [`cover_of_hash`].
    pub fn cover_hash(&self) -> Option<&str> {
        self.cover.as_deref()?.strip_prefix(COVERS)
    }
}

/// What the repeat button stands at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    /// The album or playlist.
    All,
    /// The one track.
    One,
}

impl Repeat {
    /// From Spotify's word for it; off for any other.
    pub fn of(word: &str) -> Repeat {
        match word {
            "context" => Repeat::All,
            "track" => Repeat::One,
            _ => Repeat::Off,
        }
    }

    /// Spotify's word for it.
    pub fn word(self) -> &'static str {
        match self {
            Repeat::Off => "off",
            Repeat::All => "context",
            Repeat::One => "track",
        }
    }

    /// What a click sets, as in Spotify's own button: off, then the context, then the track.
    fn next(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

/// Whether shuffle and repeat are on. No activity says so: Spotify is asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub shuffle: bool,
    pub repeat: Repeat,
}

impl Modes {
    /// From an answer of Spotify's `GET /me/player`.
    fn of_answer(body: &Val) -> Modes {
        Modes {
            shuffle: body.at(&["shuffle_state"]).and_then(Val::as_bool) == Some(true),
            repeat: Repeat::of(body.str_at(&["repeat_state"]).unwrap_or_default()),
        }
    }
}

/// What Spotify itself said plays, while you are Invisible, or is paused.
#[derive(Default)]
struct Asked {
    track: Option<(Option<u64>, Track)>,
    modes: Modes,
    /// How many times either changed.
    generation: u64,
    /// Whether it plays as this computer's Spotify said, and until when that is believed.
    heard: Option<(bool, u64)>,
    /// The last question had no answer.
    unanswered: bool,
}

/// The track you are playing now.
#[derive(Default)]
pub struct Player {
    /// With the account whose presence or sessions named it.
    track: Mutex<Option<(Option<u64>, Track)>>,
    /// Kept apart from `track`: an Invisible account's empty sessions do not end it.
    asked: Mutex<Asked>,
    asked_changed: Condvar,
    /// The track Discord named until a moment ago, as paused then.
    gone: Mutex<Option<Track>>,
    /// The track as the last click should leave it, and until when that is believed.
    clicked: Mutex<Option<(Track, u64)>>,
    /// The same for shuffle and repeat.
    clicked_modes: Mutex<Option<(Modes, u64)>>,
}

impl Player {
    fn lock(&self) -> MutexGuard<'_, Option<(Option<u64>, Track)>> {
        self.track.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_asked(&self) -> MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_gone(&self) -> MutexGuard<'_, Option<Track>> {
        self.gone.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_clicked(&self) -> MutexGuard<'_, Option<(Track, u64)>> {
        self.clicked.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_clicked_modes(&self) -> MutexGuard<'_, Option<(Modes, u64)>> {
        self.clicked_modes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether shuffle and repeat are on, as Spotify said last. Just after a click, as the click
    /// should leave them.
    pub fn modes(&self, now_ms: u64) -> Modes {
        let clicked = *self.lock_clicked_modes();
        match clicked {
            Some((modes, until)) if now_ms <= until => modes,
            _ => self.asked_modes(),
        }
    }

    /// Whether shuffle and repeat are on, as Spotify said last.
    pub fn asked_modes(&self) -> Modes {
        self.lock_asked().modes
    }

    /// Spotify said that shuffle and repeat are at `modes`; whether that changed anything.
    pub fn set_modes(&self, modes: Modes) -> bool {
        let mut asked = self.lock_asked();
        if asked.modes == modes {
            return false;
        }
        asked.modes = modes;
        asked.generation += 1;
        self.asked_changed.notify_all();
        true
    }

    /// The card shows at once what a click on `action` at `now_ms` should do, for [`CLICKED_MS`]
    /// at most: Spotify's answer takes a second. Whether that changes the card; which track the
    /// other buttons lead to is not known here.
    pub fn click(&self, action: &str, now_ms: u64) -> bool {
        if matches!(action, "shuffle" | "repeat") {
            let mut modes = self.modes(now_ms);
            if action == "shuffle" {
                modes.shuffle = !modes.shuffle;
            } else {
                modes.repeat = modes.repeat.next();
            }
            *self.lock_clicked_modes() = Some((modes, now_ms.saturating_add(CLICKED_MS)));
            return true;
        }
        let Some(mut track) = self.now_playing(now_ms) else {
            return false;
        };
        let length = track.end_ms.saturating_sub(track.start_ms);
        let at = track.paused_ms.unwrap_or(now_ms);
        let mut place = at.saturating_sub(track.start_ms).min(length);
        if action == "toggle" {
            track.paused_ms = match track.paused_ms {
                Some(_) => None,
                None => Some(now_ms),
            };
        } else if let Some(to) = action.strip_prefix("seek:").and_then(|ms| ms.parse().ok()) {
            place = length.min(to);
            track.paused_ms = track.paused_ms.map(|_| now_ms);
        } else {
            // The next answer is of another track, or of this one from its start.
            *self.lock_clicked() = None;
            return false;
        }
        track.start_ms = now_ms.saturating_sub(place);
        track.end_ms = track.start_ms.saturating_add(length);
        *self.lock_clicked() = Some((track, now_ms.saturating_add(CLICKED_MS)));
        true
    }

    /// What the plugin is told for a click on `action` at `now_ms`: for the toggle, what its icon
    /// says it does.
    pub fn command<'a>(&self, action: &'a str, now_ms: u64) -> &'a str {
        match self.now_playing(now_ms) {
            Some(track) if action == "toggle" && track.paused_ms.is_some() => "play",
            Some(_) if action == "toggle" => "pause",
            _ => action,
        }
    }

    /// The click did not reach Spotify.
    pub fn click_failed(&self) {
        *self.lock_clicked() = None;
        *self.lock_clicked_modes() = None;
    }

    /// The track, unless it ended more than a few seconds before `now_ms` or is paused for long.
    /// Just after a click, as the click should leave it.
    pub fn now_playing(&self, now_ms: u64) -> Option<Track> {
        let told = self.told(now_ms);
        let clicked = self.lock_clicked().clone();
        match (clicked, told) {
            // Confirmed, it stays as the click left it: the answer is a moment behind.
            (Some((track, _)), Some(told)) if told.within(&track, CONFIRMED_MS) => Some(track),
            (Some((track, until)), told)
                if now_ms <= until && told.as_ref().is_none_or(|t| t.same_song(&track)) =>
            {
                Some(track)
            }
            (_, told) => told,
        }
    }

    /// The track as Discord or Spotify told it.
    fn told(&self, now_ms: u64) -> Option<Track> {
        let playing = |slot: &Option<(Option<u64>, Track)>| {
            slot.as_ref()
                .map(|(_, t)| t.clone())
                .filter(|t| t.shown(now_ms))
        };
        let named = playing(&self.lock());
        named
            .or_else(|| playing(&self.lock_asked().track))
            .or_else(|| {
                let gone = self.lock_gone();
                gone.clone().filter(|t| {
                    t.paused_ms
                        .is_some_and(|paused| now_ms <= paused.saturating_add(FADE_MS))
                })
            })
    }

    /// What Spotify said `account` plays; whether that changed anything.
    pub fn set_asked(&self, account: Option<u64>, track: Option<Track>) -> bool {
        let mut asked = self.lock_asked();
        if let (Some((plays, until)), Some((_, old)), Some(new)) =
            (asked.heard, &asked.track, &track)
            && unix_ms() <= until
            && old.same_song(new)
            && new.paused_ms.is_none() != plays
        {
            return false;
        }
        if let (Some((of, old)), Some(new)) = (&asked.track, &track)
            && *of == account
            && old.same_play(new)
        {
            return false;
        }
        let before = asked.track.is_some();
        let put = track.is_some();
        update(&mut asked.track, account, track);
        let changed = put || before != asked.track.is_some();
        if changed {
            asked.generation += 1;
            self.asked_changed.notify_all();
        }
        changed
    }

    /// Spotify's app on this computer has `title` and `plays` it, or is paused, at `now_ms`. Counts
    /// for the track Spotify was asked for only: with another title the music is on another device.
    /// Whether that changed anything.
    pub fn heard(&self, title: &str, plays: bool, now_ms: u64) -> bool {
        let mut asked = self.lock_asked();
        let Some((_, track)) = asked.track.as_mut().filter(|(_, t)| t.title == title) else {
            return false;
        };
        let changed = track.paused_ms.is_none() != plays;
        if changed {
            match track.paused_ms.take() {
                // From where it was paused.
                Some(paused) => {
                    let since = now_ms.saturating_sub(paused);
                    track.start_ms = track.start_ms.saturating_add(since);
                    track.end_ms = track.end_ms.saturating_add(since);
                }
                None => track.paused_ms = Some(now_ms),
            }
            asked.generation += 1;
            self.asked_changed.notify_all();
        }
        asked.heard = Some((plays, now_ms.saturating_add(HEARD_MS)));
        changed
    }

    /// Whether Spotify may be asked sooner than planned: not while it does not answer.
    pub fn may_hasten(&self) -> bool {
        !self.lock_asked().unanswered
    }

    /// What Spotify said plays, and how many times that changed so far.
    pub fn asked(&self) -> (Option<Track>, u64) {
        let asked = self.lock_asked();
        (
            asked.track.as_ref().map(|(_, t)| t.clone()),
            asked.generation,
        )
    }

    /// Waits up to `limit` for what [`Player::asked`] returns to change after generation `seen`.
    pub fn wait_asked(&self, seen: u64, limit: Duration) {
        drop(
            self.asked_changed
                .wait_timeout_while(self.lock_asked(), limit, |a| a.generation == seen),
        );
    }

    /// [`Player::now_playing`] at this moment.
    pub fn current(&self) -> Option<Track> {
        self.now_playing(unix_ms())
    }

    /// Forgets the track: nothing plays, or the plugin was switched off.
    pub fn stop(&self) {
        *self.lock() = None;
        *self.lock_gone() = None;
        *self.lock_clicked() = None;
        *self.lock_clicked_modes() = None;
        self.set_asked(None, None);
        self.set_modes(Modes::default());
    }

    /// What `account` plays now. That it plays nothing says nothing of the client's other
    /// account, whose Spotify the track may be from. Whether Spotify
    /// has something to add: another track began (shuffle and repeat), or one that still played is
    /// gone (over, or paused).
    fn set(&self, account: Option<u64>, track: Option<Track>) -> bool {
        let mut slot = self.lock();
        let before = slot.as_ref().map(|(_, t)| t.clone());
        let began = track
            .as_ref()
            .map(|new| before.as_ref().is_none_or(|old| !old.same_play(new)));
        update(&mut slot, account, track);
        let gone = before.filter(|_| slot.is_none());
        drop(slot);
        if let Some(began) = began {
            *self.lock_gone() = None;
            return began;
        }
        let now = unix_ms();
        let Some(mut track) = gone.filter(|t| now < t.end_ms) else {
            return false;
        };
        track.paused_ms = Some(now);
        *self.lock_gone() = Some(track);
        true
    }
}

/// Puts what `account` plays into `slot`, where one account's silence does not end another's track.
pub(crate) fn update<T>(
    slot: &mut Option<(Option<u64>, T)>,
    account: Option<u64>,
    track: Option<T>,
) {
    match track {
        Some(track) => *slot = Some((account, track)),
        None => {
            slot.take_if(|(of, _)| *of == account || of.is_none() || account.is_none());
        }
    }
}

/// The gateway session of each account, from its `READY`. A `SESSIONS_REPLACE` does not say whose
/// it is, and the loader's observer does not know the connection it came on; the list has the
/// account's own session in it.
#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<u64, String>>);

impl Sessions {
    fn lock(&self) -> MutexGuard<'_, HashMap<u64, String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the session of a `READY`.
    pub(crate) fn ready(&self, d: &Val) {
        if let (Some(id), Some(session)) = (d.id_at(&["user", "id"]), d.str_at(&["session_id"])) {
            self.lock().insert(id, session.to_string());
        }
    }

    /// Whose sessions `list` holds; the event's account where no `READY` tells.
    pub(crate) fn account(&self, host: &dyn Host, list: &Val) -> Option<u64> {
        let known = self.lock();
        let ours = |session: &Val| {
            let id = session.str_at(&["session_id"])?;
            known.iter().find(|(_, s)| *s == id).map(|(id, _)| *id)
        };
        list.as_list().iter().find_map(ours).or(host.self_id())
    }

    /// The status of `account`'s own session in `list`.
    fn status<'a>(&self, account: Option<u64>, list: &'a Val) -> Option<&'a str> {
        let known = self.lock();
        let own = known.get(&account?)?;
        list.as_list()
            .iter()
            .find(|s| s.str_at(&["session_id"]) == Some(own.as_str()))?
            .str_at(&["status"])
    }
}

/// Now, in unix milliseconds.
pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The note of the built-in plugin, which a UI hook in the same process reads.
pub fn shared_player() -> Arc<Player> {
    static SHARED: OnceLock<Arc<Player>> = OnceLock::new();
    SHARED.get_or_init(Arc::default).clone()
}

/// Where Spotify's covers are.
const COVERS: &str = "https://i.scdn.co/image/";

/// The cover's link from its hash; `None` for anything that is not one.
pub fn cover_of_hash(hash: &str) -> Option<String> {
    (!hash.is_empty() && hash.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| format!("{COVERS}{hash}"))
}

/// The cover's link: Spotify's activities name it `spotify:<hash>`.
fn cover_url(large_image: &str) -> Option<String> {
    cover_of_hash(large_image.strip_prefix("spotify:")?)
}

/// A number the gateway sends as an integer or a string.
fn number(v: &Val) -> Option<u64> {
    v.as_i64()
        .and_then(|n| u64::try_from(n).ok())
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
}

/// The track of a Spotify activity; `None` for any other activity or one without a title or
/// timestamps.
fn track_of(activity: &Val) -> Option<Track> {
    let spotify = activity.at(&["type"]).and_then(Val::as_i64) == Some(2)
        && activity.at(&["name"]).and_then(Val::as_str) == Some("Spotify");
    if !spotify {
        return None;
    }
    let text = |key: &str| {
        activity
            .at(&[key])
            .and_then(Val::as_str)
            .filter(|s| !s.is_empty())
    };
    let ids = activity
        .at(&["metadata", "artist_ids"])
        .map(Val::as_list)
        .unwrap_or_default();
    let names: Vec<&str> = text("state").unwrap_or_default().split("; ").collect();
    // Which is whose is known only when there are as many.
    let artists = names
        .iter()
        .zip(ids)
        .filter(|_| names.len() == ids.len())
        .map(|(name, id)| (name.to_string(), id.as_str().map(str::to_string)));
    let links = Links::new(
        text("sync_id"),
        activity.str_at(&["metadata", "album_id"]),
        artists,
    );
    let start_ms = number(activity.at(&["timestamps", "start"])?)?;
    let end_ms = number(activity.at(&["timestamps", "end"])?)?;
    (end_ms > start_ms).then_some(())?;
    Some(Track {
        title: text("details")?.to_string(),
        artists: text("state").unwrap_or_default().replace("; ", ", "),
        album: activity
            .at(&["assets", "large_text"])
            .and_then(Val::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        cover: activity
            .at(&["assets", "large_image"])
            .and_then(Val::as_str)
            .and_then(cover_url),
        links,
        start_ms,
        end_ms,
        paused_ms: None,
    })
}

/// The track in an answer of Spotify's `GET /me/player` that came at `now_ms`, playing or paused;
/// `None` for something that is no track (an advert).
fn track_of_answer(body: &Val, now_ms: u64) -> Option<Track> {
    let plays = body.at(&["is_playing"]).and_then(Val::as_bool)?;
    let item = body.at(&["item"])?;
    let length = number(item.at(&["duration_ms"])?).filter(|&ms| ms > 0)?;
    let start_ms = now_ms.saturating_sub(number(body.at(&["progress_ms"])?)?);
    let text = |path: &[&str]| item.str_at(path).filter(|s| !s.is_empty());
    let artists: Vec<(&str, Option<&str>)> = item
        .at(&["artists"])
        .map(Val::as_list)
        .unwrap_or_default()
        .iter()
        .filter_map(|a| Some((a.str_at(&["name"])?, a.str_at(&["id"]))))
        .collect();
    let names: Vec<&str> = artists.iter().map(|(name, _)| *name).collect();
    // Largest first, 640, 300 and 64 pixels wide: the largest, as Discord names it too, since a
    // click enlarges the cover to the card's width.
    let images = item
        .at(&["album", "images"])
        .map(Val::as_list)
        .unwrap_or_default();
    Some(Track {
        title: text(&["name"])?.to_string(),
        artists: names.join(", "),
        album: text(&["album", "name"]).map(str::to_string),
        cover: images
            .first()
            .and_then(|i| i.str_at(&["url"]))
            .and_then(|url| cover_of_hash(url.strip_prefix(COVERS)?)),
        links: Links::new(
            text(&["id"]),
            text(&["album", "id"]),
            artists
                .into_iter()
                .map(|(name, id)| (name.to_string(), id.map(str::to_string))),
        ),
        start_ms,
        end_ms: start_ms.saturating_add(length),
        paused_ms: (!plays).then_some(now_ms),
    })
}

/// The first Spotify track among `activities`.
fn track_in(activities: Option<&Val>) -> Option<Track> {
    activities?.as_list().iter().find_map(track_of)
}

/// An Invisible account, whose track Spotify is asked for.
#[derive(Default)]
struct Asking {
    /// When its timer comes; `None` when none could be set.
    due: Option<Instant>,
    /// A question is on its way.
    now: bool,
    /// Questions without an answer since the last one with.
    failed: u32,
}

/// Why Spotify did not say what plays, and how long it wants to be left alone.
struct Unanswered {
    why: String,
    wait_ms: u64,
}

fn ask_tag(account: Option<u64>) -> String {
    format!("{ASK_TAG}:{}", account.unwrap_or_default())
}

pub struct SpotifyControls {
    manifest: Manifest,
    player: Arc<Player>,
    sessions: Sessions,
    /// The Spotify token of each account of the client.
    tokens: Mutex<HashMap<Option<u64>, (String, Instant)>>,
    /// The accounts that are Invisible.
    asking: Mutex<HashMap<Option<u64>, Asking>>,
    /// The status in the last identify, which does not say whose it is: its `READY` does.
    signing_in: Mutex<Option<String>>,
}

impl SpotifyControls {
    pub fn new() -> SpotifyControls {
        SpotifyControls::with_player(Arc::default())
    }

    /// A plugin that writes its note to `player`.
    pub fn with_player(player: Arc<Player>) -> SpotifyControls {
        let mut manifest = Manifest::new(
            PLUGIN_ID,
            "SpotifyControls",
            env!("CARGO_PKG_VERSION"),
            "Show the Spotify track you are playing above the account panel",
        );
        manifest.layers = vec![phoecord_core::Layer::Ui];
        manifest.authors = vec!["Ven".into(), "adryd".into()];
        manifest.vencord = Some("SpotifyControls".into());
        manifest.fetch = vec!["api.spotify.com".into()];
        SpotifyControls {
            manifest,
            player,
            sessions: Sessions::default(),
            tokens: Mutex::default(),
            asking: Mutex::default(),
            signing_in: Mutex::default(),
        }
    }

    fn lock_asking(&self) -> MutexGuard<'_, HashMap<Option<u64>, Asking>> {
        self.asking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account's status is now `status`: Spotify is asked while it is Invisible.
    fn status(&self, host: &mut dyn Host, account: Option<u64>, status: Option<&str>) {
        match status {
            Some("invisible" | "offline") => {
                let mut all = self.lock_asking();
                let mine = all.entry(account).or_default();
                if !mine.now && mine.due.is_none_or(|due| due + ASK_LATE < Instant::now()) {
                    Self::ask_in(host, mine, account, 0);
                }
            }
            // Before the client knows its own status it says `unknown`.
            None | Some("unknown" | "") => {}
            Some(_) => {
                if self.lock_asking().remove(&account).is_some() {
                    host.cancel_schedule(&ask_tag(account));
                    self.player.set_asked(account, None);
                }
            }
        }
    }

    /// `account` plays `track` now, says Discord, which `status` has been told of. Of a visible
    /// account's track that is new or gone Spotify is asked the rest.
    fn named(&self, host: &mut dyn Host, account: Option<u64>, track: Option<Track>) {
        let plays = track.is_some();
        let more = self.player.set(account, track);
        if self.lock_asking().contains_key(&account) {
            return;
        }
        if plays {
            // What was paused plays on, or something else does.
            self.player.set_asked(account, None);
        }
        if more {
            Self::ask_once_in(host, account);
        }
    }

    fn ask_once_in(host: &mut dyn Host, account: Option<u64>) {
        let tag = format!("{ONCE_TAG}:{}", account.unwrap_or_default());
        host.cancel_schedule(&tag);
        // The loader's observer has no timers: the proxy's copy asks and tells it.
        let _ = host.schedule_as_event(ASK_CLICKED_MS, &tag);
    }

    /// Asks Spotify once for what Discord does not say of the visible account: whether its track is
    /// paused, and whether shuffle and repeat are on.
    fn ask_once(&self, host: &mut dyn Host) {
        let account = host.self_id();
        if self.lock_asking().contains_key(&account) {
            return;
        }
        let paused = match self.playing(host) {
            Ok(track) => track.filter(|t| t.paused_ms.is_some()),
            Err(no) => {
                host.log(&format!("spotify_controls: the player's state: {}", no.why));
                None
            }
        };
        // Invisible meanwhile: the other questions tell.
        if !self.lock_asking().contains_key(&account) {
            self.player.set_asked(account, paused);
        }
    }

    /// Sets the account's next question.
    fn ask_in(host: &mut dyn Host, mine: &mut Asking, account: Option<u64>, ms: u64) {
        let tag = ask_tag(account);
        host.cancel_schedule(&tag);
        mine.due = host
            .schedule_as_event(ms, &tag)
            .is_ok()
            .then(|| Instant::now() + Duration::from_millis(ms));
    }

    /// Asks Spotify what plays, keeps the answer and sets the next question. No lock is held
    /// meanwhile: the client's own presence would wait for the answer.
    fn ask(&self, host: &mut dyn Host) {
        let account = host.self_id();
        match self.lock_asking().get_mut(&account) {
            Some(mine) if !mine.now => mine.now = true,
            _ => return,
        }
        let answer = self.playing(host);
        let mut all = self.lock_asking();
        // Visible again meanwhile: the gateway names the track.
        let Some(mine) = all.get_mut(&account) else {
            return;
        };
        mine.now = false;
        self.player.lock_asked().unanswered = answer.is_err();
        let wait = match &answer {
            Ok(track) => {
                mine.failed = 0;
                self.player.set_asked(account, track.clone());
                // As it is kept: paused since the first answer that said so.
                let now = unix_ms();
                let kept = self.player.asked().0.filter(|t| t.shown(now));
                kept.map_or(ASK_IDLE_MS, |t| match t.paused_ms {
                    Some(_) => ASK_PLAYING_MS,
                    None => {
                        let left = t.end_ms.saturating_sub(now);
                        left.saturating_add(ASK_CLICKED_MS).min(ASK_PLAYING_MS)
                    }
                })
            }
            Err(no) => {
                if mine.failed == 0 {
                    host.log(&format!("spotify_controls: what plays: {}", no.why));
                }
                let wait = ASK_FAILED_MS << mine.failed.min(5);
                mine.failed = mine.failed.saturating_add(1);
                wait.min(ASK_FAILED_MAX_MS).max(no.wait_ms)
            }
        };
        // Without an answer the last track stays until it ends.
        Self::ask_in(host, mine, account, wait);
    }

    /// What Spotify says plays now.
    fn playing(&self, host: &mut dyn Host) -> Result<Option<Track>, Unanswered> {
        let answer = self
            .api(host, "GET", "")
            .map_err(|why| Unanswered { why, wait_ms: 0 })?;
        match answer.status {
            200 => Ok(answer.body.as_ref().and_then(|b| {
                self.player.set_modes(Modes::of_answer(b));
                track_of_answer(b, unix_ms())
            })),
            // No device plays.
            204 => Ok(None),
            status => Err(Unanswered {
                why: format!("Spotify answered {status}"),
                wait_ms: answer
                    .headers
                    .iter()
                    .find(|(name, _)| name == "retry-after")
                    .and_then(|(_, secs)| secs.parse::<u64>().ok())
                    .map_or(0, |secs| secs.min(3_600) * 1_000),
            }),
        }
    }

    /// The Spotify token of the account that clicks: kept for [`TOKEN_LIFE`], else asked of Discord.
    fn token(&self, host: &mut dyn Host, fresh: bool) -> Result<String, String> {
        let account = host.self_id();
        let mut kept = self.tokens.lock().unwrap_or_else(PoisonError::into_inner);
        if !fresh
            && let Some((token, since)) = kept.get(&account)
            && since.elapsed() < TOKEN_LIFE
        {
            return Ok(token.clone());
        }
        let connections = host.rest("GET", "/users/@me/connections", None)?;
        if connections.status != 200 {
            return Err(format!(
                "Discord did not say what is linked (status {})",
                connections.status
            ));
        }
        let linked = connections
            .body
            .as_ref()
            .map(|b| b.as_list())
            .unwrap_or_default();
        let id = linked
            .iter()
            .find(|c| c.str_at(&["type"]) == Some("spotify"))
            .ok_or_else(|| format!("no Spotify account is linked ({} others)", linked.len()))?
            .str_at(&["id"])
            // One path segment: escaped, and never one that means a folder.
            .filter(|id| !matches!(*id, "" | "." | ".."))
            .map(crate::outside::encode_uri_component)
            .ok_or("the linked Spotify account has no usable id")?;
        let answer = host.rest(
            "GET",
            &format!("/users/@me/connections/spotify/{id}/access-token"),
            None,
        )?;
        let token = answer
            .body
            .as_ref()
            .and_then(|b| b.str_at(&["access_token"]))
            .ok_or_else(|| format!("no Spotify token (status {})", answer.status))?
            .to_string();
        kept.insert(account, (token.clone(), Instant::now()));
        Ok(token)
    }

    /// One call to Spotify's player API, with a new token once if the first was refused.
    fn api(
        &self,
        host: &mut dyn Host,
        method: &str,
        path: &str,
    ) -> Result<phoecord_core::plugin::HostResponse, String> {
        for fresh in [false, true] {
            let token = self.token(host, fresh)?;
            let auth = format!("Bearer {token}");
            let answer = host.fetch_with(
                method,
                &format!("{API}{path}"),
                &[("Authorization", &auth)],
                None,
            )?;
            if answer.status != 401 {
                return Ok(answer);
            }
        }
        Err("Spotify refused the token".into())
    }

    /// A click on a player button.
    fn control(&self, host: &mut dyn Host, action: &str) -> Result<(), String> {
        let answer = match action {
            "previous" => self.api(host, "POST", "/previous")?,
            "next" => self.api(host, "POST", "/next")?,
            // From the card, which knows whether the track plays: no question first.
            "pause" => self.api(host, "PUT", "/pause")?,
            "play" => self.api(host, "PUT", "/play")?,
            "toggle" => {
                let state = self.api(host, "GET", "")?;
                let playing = state
                    .body
                    .as_ref()
                    .and_then(|b| b.at(&["is_playing"]))
                    .and_then(Val::as_bool)
                    == Some(true);
                let command = if playing { "/pause" } else { "/play" };
                host.log(&format!(
                    "spotify_controls: toggle: player state {} (playing: {playing}), sending {command}",
                    state.status
                ));
                self.api(host, "PUT", command)?
            }
            "shuffle" => {
                let state = self.api(host, "GET", "")?;
                let on = state
                    .body
                    .as_ref()
                    .and_then(|b| b.at(&["shuffle_state"]))
                    .and_then(Val::as_bool)
                    == Some(true);
                self.api(host, "PUT", &format!("/shuffle?state={}", !on))?
            }
            "repeat" => {
                let state = self.api(host, "GET", "")?;
                let now = state
                    .body
                    .as_ref()
                    .and_then(|b| b.str_at(&["repeat_state"]))
                    .unwrap_or("off");
                let next = Repeat::of(now).next().word();
                self.api(host, "PUT", &format!("/repeat?state={next}"))?
            }
            other => {
                let to = other
                    .strip_prefix("seek:")
                    .and_then(|ms| ms.parse::<u64>().ok())
                    .ok_or_else(|| format!("unknown player action {other:?}"))?;
                self.api(host, "PUT", &format!("/seek?position_ms={to}"))?
            }
        };
        if answer.status / 100 == 2 {
            Ok(())
        } else {
            Err(format!("Spotify answered {}", answer.status))
        }
    }
}

impl Default for SpotifyControls {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SpotifyControls {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        matches!(
            event,
            EventKind::Dispatch {
                name: "READY" | "PRESENCE_UPDATE" | "SESSIONS_REPLACE" | TIMER_EVENT
            } | EventKind::Ui {
                name: "player_action"
            } | EventKind::Send {
                op: presence::IDENTIFY | presence::PRESENCE
            }
        )
    }

    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        if let Event::Ui(UiEvent::PlayerAction { action }) = event {
            if let Err(why) = self.control(host, action) {
                host.log(&format!("spotify_controls: {action}: {why}"));
            }
            // Invisible or paused, the click's effect comes with the next answer only.
            let account = host.self_id();
            match self.lock_asking().get_mut(&account) {
                Some(mine) if !mine.now => Self::ask_in(host, mine, account, ASK_CLICKED_MS),
                Some(_) => {}
                None if matches!(action, "shuffle" | "repeat")
                    || self.player.asked().0.is_some() =>
                {
                    Self::ask_once_in(host, account);
                }
                None => {}
            }
            return Verdict::Pass;
        }
        // The presence this client sends: an update without `activities` changes nothing.
        if let Event::Send { op, payload } = event {
            let sent = presence::presence(payload);
            let status = sent.and_then(|p| p.str_at(&["status"]));
            if op == presence::IDENTIFY {
                *self
                    .signing_in
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = status.map(str::to_string);
            } else {
                let account = host.self_id();
                self.status(host, account, status);
                if let Some(activities) = sent.and_then(|p| p.at(&["activities"])) {
                    self.named(host, account, track_in(Some(activities)));
                }
            }
            return Verdict::Pass;
        }
        if let Event::Dispatch { name, payload, .. } = event
            && let Some(d) = payload.get("d")
        {
            match name {
                TIMER_EVENT => {
                    let tag = d.str_at(&["tag"]);
                    match tag.and_then(|t| t.split(':').next()) {
                        Some(ASK_TAG) => self.ask(host),
                        Some(ONCE_TAG) => self.ask_once(host),
                        _ => {}
                    }
                }
                "READY" => {
                    self.sessions.ready(d);
                    let identify = self
                        .signing_in
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take();
                    let account = d.id_at(&["user", "id"]);
                    let session = d
                        .at(&["sessions"])
                        .and_then(|list| self.sessions.status(account, list));
                    self.status(host, account, session.or(identify.as_deref()));
                }
                "PRESENCE_UPDATE" => {
                    if host.self_id().is_some() && d.id_at(&["user", "id"]) == host.self_id() {
                        let account = host.self_id();
                        self.named(host, account, track_in(d.at(&["activities"])));
                    }
                }
                // Your own sessions: the Spotify one is where the activity is.
                "SESSIONS_REPLACE" => {
                    let track = d
                        .as_list()
                        .iter()
                        .find_map(|session| track_in(session.at(&["activities"])));
                    let account = self.sessions.account(host, d);
                    self.status(host, account, self.sessions.status(account, d));
                    self.named(host, account, track);
                }
                _ => {}
            }
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};

    const SPOTIFY: &str = r#"{"type":2,"name":"Spotify","details":"Song","state":"A; B",
        "timestamps":{"start":1000000,"end":1200000},
        "assets":{"large_image":"spotify:ab67616d","large_text":"Album"}}"#;

    fn dispatch(p: &SpotifyControls, h: &mut Rec, name: &str, d: &str) {
        let mut payload = j(&format!(r#"{{"op":0,"t":"{name}","d":{d}}}"#));
        assert!(p.wants(&EventKind::Dispatch { name }));
        p.on_event(
            h,
            Event::Dispatch {
                name,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    fn plugin() -> (SpotifyControls, Arc<Player>, Rec) {
        let player = Arc::new(Player::default());
        let host = Rec {
            self_id: Some(7),
            ..Rec::default()
        };
        (SpotifyControls::with_player(player.clone()), player, host)
    }

    #[test]
    fn your_presence_sets_the_track() {
        let (p, player, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            &format!(r#"{{"user":{{"id":"7"}},"activities":[{SPOTIFY}]}}"#),
        );
        let t = player.now_playing(1_050_000).unwrap();
        assert_eq!(t.title, "Song");
        assert_eq!(t.artists, "A, B");
        assert_eq!(t.album.as_deref(), Some("Album"));
        assert_eq!(t.cover.as_deref(), Some("https://i.scdn.co/image/ab67616d"));
        assert_eq!((t.length_secs(), t.position_secs(1_050_000)), (200, 50));
    }

    fn send(p: &SpotifyControls, h: &mut Rec, d: &str) {
        let mut payload = j(&format!(r#"{{"op":3,"d":{d}}}"#));
        assert!(p.wants(&EventKind::Send { op: 3 }));
        p.on_event(
            h,
            Event::Send {
                op: 3,
                payload: &mut payload,
            },
        );
    }

    #[test]
    fn the_presence_the_client_sends_sets_and_clears_the_track() {
        let (p, player, mut h) = plugin();
        send(
            &p,
            &mut h,
            &format!(r#"{{"status":"online","activities":[{SPOTIFY}]}}"#),
        );
        assert_eq!(player.now_playing(1_050_000).unwrap().title, "Song");
        send(&p, &mut h, r#"{"status":"idle"}"#);
        assert!(player.now_playing(1_050_000).is_some());
        send(&p, &mut h, r#"{"status":"online","activities":[]}"#);
        assert!(player.now_playing(1_050_000).is_none());
        assert!(!p.wants(&EventKind::Send { op: 4 }));
    }

    const PLAYER: &str = "GET https://api.spotify.com/v1/me/player";

    /// Spotify's answer 50 s into a track of 200 s.
    const PLAYS: &str = r#"{"is_playing":true,"progress_ms":50000,"item":{"name":"Hidden",
        "duration_ms":200000,"artists":[{"name":"A"},{"name":"B"}],
        "album":{"name":"Album","images":[{"url":"https://i.scdn.co/image/big1"},
            {"url":"https://i.scdn.co/image/mid2"},{"url":"https://i.scdn.co/image/low3"}]}}}"#;

    /// The account's timer comes.
    fn timer(p: &SpotifyControls, h: &mut Rec) {
        let mut payload = Rec::timer_frame("ask:7");
        assert!(p.wants(&EventKind::Dispatch { name: TIMER_EVENT }));
        p.on_event(
            h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    #[test]
    fn invisible_the_track_is_asked_of_spotify_until_you_are_visible() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(PLAYER.into(), answer(200, PLAYS));
        send(&p, &mut h, r#"{"status":"invisible","activities":[]}"#);
        assert_eq!(h.scheduled, [(0, "ask:7".to_string())]);
        // The same status again sets no second timer.
        send(&p, &mut h, r#"{"status":"invisible","activities":[]}"#);
        assert_eq!(h.scheduled.len(), 1);
        timer(&p, &mut h);
        let t = p.player.current().unwrap();
        assert_eq!((t.title.as_str(), t.artists.as_str()), ("Hidden", "A, B"));
        assert_eq!(t.album.as_deref(), Some("Album"));
        assert_eq!(t.cover.as_deref(), Some("https://i.scdn.co/image/big1"));
        assert_eq!(t.length_secs(), 200);
        assert!((50..=52).contains(&t.position_secs(unix_ms())));
        assert_eq!(h.scheduled[1].0, ASK_PLAYING_MS);
        // The empty sessions of an Invisible account do not end it.
        dispatch(&p, &mut h, "SESSIONS_REPLACE", r#"[{"activities":[]}]"#);
        assert!(p.player.current().is_some());
        // Nothing of it went to Discord.
        assert!(h.sent.is_empty() && h.dispatched.is_empty());
        // Visible: no more questions, and the gateway names the track again.
        send(&p, &mut h, r#"{"status":"online","activities":[]}"#);
        assert!(p.player.current().is_none());
        assert_eq!(h.cancelled.last().map(String::as_str), Some("ask:7"));
        let asked = h.fetch_calls.len();
        timer(&p, &mut h);
        assert_eq!((h.fetch_calls.len(), h.scheduled.len()), (asked, 2));
    }

    #[test]
    fn a_visible_account_asks_spotify_once_for_each_track() {
        let (p, mut h) = linked();
        for status in ["online", "idle", "dnd", "unknown"] {
            send(
                &p,
                &mut h,
                &format!(r#"{{"status":"{status}","activities":[{SPOTIFY}]}}"#),
            );
        }
        // Its other timer is for an Invisible account only.
        timer(&p, &mut h);
        assert!(h.fetch_calls.is_empty());
        assert_eq!(h.scheduled, [(ASK_CLICKED_MS, "once:7".to_string())]);
        let on = r#""shuffle_state":true,"repeat_state":"track","is_playing""#;
        let body = PLAYS.replace("\"is_playing\"", on);
        h.fetch_answers.insert(PLAYER.into(), answer(200, &body));
        once_timer(&p, &mut h);
        let on = Modes {
            shuffle: true,
            repeat: Repeat::One,
        };
        assert_eq!(p.player.asked_modes(), on);
        // The track itself stays Discord's to name.
        assert!(p.player.asked().0.is_none());
        assert_eq!((h.fetch_calls.len(), h.scheduled.len()), (1, 1));
    }

    #[test]
    fn a_client_that_starts_invisible_asks_too() {
        let ready = |sessions: &str| {
            format!(r#"{{"user":{{"id":"7"}},"session_id":"s7","sessions":[{sessions}]}}"#)
        };
        let own = |status: &str| format!(r#"{{"session_id":"s7","status":"{status}"}}"#);
        // Another device of yours says nothing about this one.
        let other = r#"{"session_id":"x","status":"invisible"}"#;
        // Its session in READY tells.
        let (p, _, mut h) = plugin();
        dispatch(&p, &mut h, "READY", &ready(&own("invisible")));
        assert_eq!(h.scheduled.len(), 1);
        // The sessions after it do.
        let (p, _, mut h) = plugin();
        dispatch(&p, &mut h, "READY", &ready(other));
        assert!(h.scheduled.is_empty());
        let list = format!("[{other},{}]", own("invisible"));
        dispatch(&p, &mut h, "SESSIONS_REPLACE", &list);
        assert_eq!(h.scheduled.len(), 1);
        // The identify does, once, where the sessions do not.
        let (p, _, mut h) = plugin();
        let mut identify = j(r#"{"op":2,"d":{"presence":{"status":"invisible"}}}"#);
        p.on_event(
            &mut h,
            Event::Send {
                op: 2,
                payload: &mut identify,
            },
        );
        assert!(h.scheduled.is_empty());
        dispatch(&p, &mut h, "READY", &ready(""));
        assert_eq!(h.scheduled.len(), 1);
    }

    #[test]
    fn adverts_and_silence_show_no_card() {
        let now = 1_000_000;
        assert!(track_of_answer(&j(PLAYS), now).is_some());
        let advert = r#"{"is_playing":true,"progress_ms":5,"item":null}"#;
        assert!(track_of_answer(&j(advert), now).is_none());
        // A file of your own has no cover on Spotify's host.
        let own_file = PLAYS.replace("https://i.scdn.co/image/", "https://example.com/");
        assert_eq!(track_of_answer(&j(&own_file), now).unwrap().cover, None);
        let (p, mut h) = linked();
        h.fetch_answers.insert(PLAYER.into(), answer(204, ""));
        send(&p, &mut h, r#"{"status":"invisible"}"#);
        timer(&p, &mut h);
        assert!(p.player.current().is_none() && h.logs.is_empty());
        assert_eq!(h.scheduled[1].0, ASK_IDLE_MS);
    }

    /// Spotify's answer with the track paused.
    fn paused() -> phoecord_core::plugin::HostResponse {
        answer(200, &PLAYS.replace("true", "false"))
    }

    #[test]
    fn a_paused_track_stays_where_it_is_for_five_minutes() {
        let player = Player::default();
        let at = |now: u64| track_of_answer(&j(&PLAYS.replace("true", "false")), now);
        assert!(player.set_asked(Some(7), at(1_000_000)));
        // The answers after it are the same pause, however late.
        assert!(!player.set_asked(Some(7), at(1_250_000)));
        let last = 1_000_000 + PAUSED_MS;
        let t = player.now_playing(last).unwrap();
        assert_eq!((t.position_secs(last), t.length_secs()), (50, 200));
        assert!(player.now_playing(last + 1).is_none());
        // Playing on is a change.
        assert!(player.set_asked(Some(7), track_of_answer(&j(PLAYS), 1_260_000)));
        assert_eq!(player.now_playing(1_270_000).unwrap().paused_ms, None);
    }

    #[test]
    fn a_click_shows_at_once_until_it_is_confirmed_or_too_old() {
        let player = Player::default();
        let plays = |now: u64| track_of_answer(&j(PLAYS), now);
        assert!(!player.click("toggle", 1_000_000), "nothing plays");
        player.set_asked(Some(7), plays(1_000_000));
        // 60 s in, paused: it stays there, though the last answer says it plays.
        assert!(player.click("toggle", 1_010_000));
        let t = player.now_playing(1_012_000).unwrap();
        assert_eq!(
            (t.paused_ms, t.position_secs(1_012_000)),
            (Some(1_010_000), 60)
        );
        // Played on, from there.
        assert!(player.click("toggle", 1_013_000));
        let t = player.now_playing(1_014_000).unwrap();
        assert_eq!((t.paused_ms, t.position_secs(1_014_000)), (None, 61));
        // Moved, never past the end.
        assert!(player.click("seek:100000", 1_014_000));
        let t = player.now_playing(1_015_000).unwrap();
        assert_eq!((t.position_secs(1_015_000), t.length_secs()), (101, 200));
        assert!(player.click("seek:900000", 1_015_000));
        let t = player.now_playing(1_015_000).unwrap();
        assert_eq!(t.position_secs(1_015_000), 200);
        // Never confirmed: the last answer counts again. So it does when the click failed.
        let late = 1_015_000 + CLICKED_MS + 1;
        assert_eq!(player.now_playing(late), plays(1_000_000));
        assert!(player.click("toggle", 1_020_000));
        player.click_failed();
        assert_eq!(player.now_playing(1_020_000), plays(1_000_000));
        // Another track that is told of wins at once, and is not guessed for a click on next.
        assert!(player.click("toggle", 1_020_000));
        let other = track_of_answer(&j(&PLAYS.replace("Hidden", "Other")), 1_020_500);
        player.set_asked(Some(7), other);
        assert_eq!(player.now_playing(1_021_000).unwrap().title, "Other");
        assert!(!player.click("next", 1_021_000));
        // Switched off, nothing is left of it.
        assert!(player.click("toggle", 1_021_000));
        player.stop();
        assert!(player.now_playing(1_021_000).is_none());
    }

    #[test]
    fn this_computers_spotify_pauses_and_plays_the_card_at_once() {
        let player = Player::default();
        let now = unix_ms();
        assert!(!player.heard("Hidden", false, now), "nothing plays");
        let plays = track_of_answer(&j(PLAYS), now).unwrap();
        player.set_asked(Some(7), Some(plays.clone()));
        let (title, seen) = (plays.title.clone(), player.asked().1);
        assert!(!player.heard("Another device's", false, now));
        assert!(!player.heard(&title, true, now), "it does already");
        assert!(player.heard(&title, false, now));
        assert!(player.asked().1 > seen, "pushed to the loader");
        assert_eq!(player.asked().0.unwrap().paused_ms, Some(now));
        // An answer from before does not start it again.
        assert!(!player.set_asked(Some(7), Some(plays.clone())));
        assert_eq!(player.asked().0.unwrap().paused_ms, Some(now));
        // It plays on from where it was.
        assert!(player.heard(&title, true, now + 5_000));
        let on = player.asked().0.unwrap();
        assert_eq!(
            (on.paused_ms, on.position_secs(now + 5_000)),
            (None, plays.position_secs(now))
        );
        // Another track is believed at once.
        let other = track_of_answer(&j(&PLAYS.replace("Hidden", "Other")), now);
        assert!(player.set_asked(Some(7), other));
    }

    #[test]
    fn the_names_link_to_what_spotify_and_discord_say_they_are() {
        let some = |s: &str| Some(s.to_string());
        let want = Links {
            track: some("T1"),
            album: some("A1"),
            artists: vec![("A".into(), some("R1")), ("B".into(), some("R2"))],
        };
        let answer = r#"{"is_playing":true,"progress_ms":1,"item":{"name":"Song","id":"T1",
            "duration_ms":9000,"album":{"name":"Album","id":"A1"},
            "artists":[{"name":"A","id":"R1"},{"name":"B","id":"R2"}]}}"#;
        assert_eq!(track_of_answer(&j(answer), 5_000).unwrap().links, want);
        let activity = SPOTIFY.replacen(
            '{',
            r#"{"sync_id":"T1","metadata":{"album_id":"A1","artist_ids":["R1","R2"]},"#,
            1,
        );
        assert_eq!(track_of(&j(&activity)).unwrap().links, want);
        // One ID for two names: not known whose. No IDs, no links.
        let one = activity.replace(r#","R2""#, "");
        assert!(track_of(&j(&one)).unwrap().links.artists.is_empty());
        assert_eq!(track_of(&j(SPOTIFY)).unwrap().links, Links::default());
        // Nothing but an ID gets into a link.
        let odd = Links::new(Some("T1/x?y"), Some(""), [("A".into(), some("R 1"))]);
        assert_eq!((odd.track, odd.album), (None, None));
        assert_eq!(odd.artists, [("A".to_string(), None)]);
    }

    #[test]
    fn shuffle_and_repeat_show_a_click_at_once() {
        let player = Player::default();
        let at = |shuffle, repeat| Modes { shuffle, repeat };
        assert!(player.set_modes(at(true, Repeat::Off)));
        assert!(!player.set_modes(at(true, Repeat::Off)));
        assert!(player.click("shuffle", 1_000));
        assert_eq!(player.modes(1_000), at(false, Repeat::Off));
        for repeat in [Repeat::All, Repeat::One, Repeat::Off, Repeat::All] {
            assert!(player.click("repeat", 2_000));
            assert_eq!(player.modes(2_000), at(false, repeat));
        }
        // Spotify's word counts once the click is old, or did not reach it.
        assert_eq!(player.modes(2_001 + CLICKED_MS), at(true, Repeat::Off));
        player.click_failed();
        assert_eq!(player.modes(2_000), at(true, Repeat::Off));
        player.stop();
        assert_eq!(player.modes(2_000), Modes::default());
    }

    #[test]
    fn the_answer_to_a_click_does_not_move_the_bar_back() {
        let player = Player::default();
        // Spotify's answer at `now`, `progress` milliseconds into the track.
        let told = |now: u64, progress: u64, plays: &str| {
            let body = PLAYS.replace("50000", &progress.to_string());
            track_of_answer(&j(&body.replace("true", plays)), now)
        };
        let place = |now: u64| {
            let t = player.now_playing(now).unwrap();
            (
                t.paused_ms.unwrap_or(now) - t.start_ms,
                t.paused_ms.is_some(),
            )
        };
        player.set_asked(Some(7), told(1_000_000, 50_000, "true"));
        // Paused at 60 s, though Spotify says a little less.
        player.click("toggle", 1_010_000);
        player.set_asked(Some(7), told(1_011_500, 59_200, "false"));
        assert_eq!(place(1_012_000), (60_000, true));
        assert_eq!(
            place(1_100_000),
            (60_000, true),
            "also once the click is old"
        );
        // Played on from there: Spotify began two seconds after the click.
        player.click("toggle", 1_100_000);
        player.set_asked(Some(7), told(1_103_000, 61_000, "true"));
        assert_eq!(place(1_103_000), (63_000, false));
        assert_eq!(place(1_110_000), (70_000, false));
        // Moved in Spotify itself, it goes there.
        player.set_asked(Some(7), told(1_111_000, 20_000, "true"));
        assert_eq!(place(1_111_000), (20_000, false));
    }

    #[test]
    fn invisible_a_pause_keeps_the_card() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(PLAYER.into(), paused());
        send(&p, &mut h, r#"{"status":"invisible","activities":[]}"#);
        timer(&p, &mut h);
        assert!(p.player.current().unwrap().paused_ms.is_some());
        assert_eq!(h.scheduled.last().unwrap().0, ASK_PLAYING_MS);
    }

    /// The activity of a track that plays now.
    fn plays_now() -> String {
        let now = unix_ms();
        SPOTIFY
            .replace("1000000", &(now - 50_000).to_string())
            .replace("1200000", &(now + 150_000).to_string())
    }

    fn once_timer(p: &SpotifyControls, h: &mut Rec) {
        let mut payload = Rec::timer_frame("once:7");
        p.on_event(
            h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut payload,
                extra: &mut Vec::new(),
            },
        );
    }

    #[test]
    fn visible_spotify_is_asked_once_whether_a_track_that_is_gone_is_paused() {
        let (p, mut h) = linked();
        let online = |activity: &str| format!(r#"{{"status":"online","activities":[{activity}]}}"#);
        send(&p, &mut h, &online(&plays_now()));
        h.scheduled.clear();
        send(&p, &mut h, &online(""));
        assert_eq!(h.scheduled, [(ASK_CLICKED_MS, "once:7".to_string())]);
        // The card does not blink out meanwhile, and the same news again asks nothing more.
        assert!(p.player.current().unwrap().paused_ms.is_some());
        dispatch(&p, &mut h, "SESSIONS_REPLACE", r#"[{"activities":[]}]"#);
        assert_eq!(h.scheduled.len(), 1);
        h.fetch_answers.insert(PLAYER.into(), paused());
        once_timer(&p, &mut h);
        assert_eq!(p.player.asked().0.unwrap().title, "Hidden");
        assert_eq!(h.scheduled.len(), 1, "asked once");
        // A click's effect is asked for, and Discord's word ends the pause.
        click(&p, &mut h, "seek:1");
        assert_eq!(h.scheduled.len(), 2);
        send(&p, &mut h, &online(&plays_now()));
        assert!(p.player.asked().0.is_none());
        assert_eq!(p.player.current().unwrap().paused_ms, None);
    }

    #[test]
    fn a_track_that_is_over_or_a_closed_spotify_is_not_paused() {
        let (p, mut h) = linked();
        // Its time is up.
        send(&p, &mut h, &format!(r#"{{"activities":[{SPOTIFY}]}}"#));
        h.scheduled.clear();
        send(&p, &mut h, r#"{"activities":[]}"#);
        assert!(h.scheduled.is_empty());
        h.fetch_answers.insert(PLAYER.into(), answer(204, ""));
        send(
            &p,
            &mut h,
            &format!(r#"{{"activities":[{}]}}"#, plays_now()),
        );
        send(&p, &mut h, r#"{"activities":[]}"#);
        once_timer(&p, &mut h);
        assert!(p.player.asked().0.is_none());
        assert!(p.player.now_playing(unix_ms() + FADE_MS + 1).is_none());
    }

    #[test]
    fn a_failing_spotify_is_asked_less_and_less_and_logged_once() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(PLAYER.into(), answer(200, PLAYS));
        send(&p, &mut h, r#"{"status":"invisible"}"#);
        timer(&p, &mut h);
        h.fetch_answers.insert(PLAYER.into(), answer(503, ""));
        for _ in 0..7 {
            timer(&p, &mut h);
        }
        let waits: Vec<u64> = h.scheduled[2..].iter().map(|s| s.0 / 1000).collect();
        assert_eq!(waits, [10, 20, 40, 80, 160, 300, 300]);
        assert_eq!(h.logs.len(), 1, "{:?}", h.logs);
        assert!(p.player.current().is_some(), "the last track stays");
        // Told to wait longer, it does.
        let mut busy = answer(429, "");
        busy.headers = vec![("retry-after".into(), "900".into())];
        h.fetch_answers.insert(PLAYER.into(), busy);
        timer(&p, &mut h);
        assert_eq!(h.scheduled.last().unwrap().0, 900_000);
    }

    #[test]
    fn a_click_while_invisible_asks_again_soon() {
        let (p, mut h) = linked();
        click(&p, &mut h, "next");
        assert!(h.scheduled.is_empty(), "visible: the gateway tells");
        send(&p, &mut h, r#"{"status":"invisible"}"#);
        click(&p, &mut h, "next");
        assert_eq!(h.scheduled.last().unwrap().0, ASK_CLICKED_MS);
    }

    #[test]
    fn a_host_without_timers_asks_nothing() {
        // The loader's observer: `schedule` is refused there.
        struct Observer;
        impl Host for Observer {
            fn setting(&self, _: &str) -> Option<Val> {
                None
            }
            fn log(&mut self, message: &str) {
                panic!("{message}");
            }
            fn kv_get(&self, _: &str) -> Option<Val> {
                None
            }
            fn kv_set(&mut self, _: &str, _: Val) {}
            fn self_id(&self) -> Option<u64> {
                Some(7)
            }
            fn notify(&mut self, _: &str, _: &str) {}
            fn emit_send(&mut self, _: i64, _: Val) {}
            fn guild_emojis(&self, _: u64) -> Vec<u64> {
                Vec::new()
            }
            fn channel_guild(&self, _: u64) -> Option<u64> {
                None
            }
        }
        let p = SpotifyControls::new();
        let mut asking = Asking::default();
        SpotifyControls::ask_in(&mut Observer, &mut asking, None, 0);
        assert!(asking.due.is_none());
        p.status(&mut Observer, Some(7), Some("invisible"));
        assert!(p.player.current().is_none());
    }

    #[test]
    fn answers_a_moment_apart_are_the_same_play() {
        let player = Player::default();
        let at = |now: u64| track_of_answer(&j(PLAYS), now);
        assert!(player.set_asked(Some(7), at(1_000_000)));
        let (first, seen) = player.asked();
        assert!(!player.set_asked(Some(7), at(1_000_900)));
        assert_eq!(player.asked(), (first, seen));
        // The same song from the start again is another play.
        assert!(player.set_asked(Some(7), at(1_200_000)));
        // Another account's silence does not end it.
        assert!(!player.set_asked(Some(8), None));
        assert!(player.set_asked(Some(7), None));
        assert!(!player.set_asked(Some(7), None));
        assert_eq!(player.asked().1, seen + 2);
    }

    #[test]
    fn someone_elses_presence_does_nothing() {
        let (p, player, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            &format!(r#"{{"user":{{"id":"8"}},"activities":[{SPOTIFY}]}}"#),
        );
        assert!(player.now_playing(1_050_000).is_none());
    }

    #[test]
    fn no_activity_clears_the_track() {
        let (p, player, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "SESSIONS_REPLACE",
            &format!(r#"[{{"activities":[{SPOTIFY}]}}]"#),
        );
        assert!(player.now_playing(1_050_000).is_some());
        dispatch(
            &p,
            &mut h,
            "PRESENCE_UPDATE",
            r#"{"user":{"id":"7"},"activities":[]}"#,
        );
        assert!(player.now_playing(1_050_000).is_none());
    }

    #[test]
    fn a_track_that_ended_long_ago_is_not_shown() {
        let (p, player, mut h) = plugin();
        dispatch(
            &p,
            &mut h,
            "SESSIONS_REPLACE",
            &format!(r#"[{{"activities":[{SPOTIFY}]}}]"#),
        );
        assert!(player.now_playing(1_200_000 + GRACE_MS).is_some());
        assert!(player.now_playing(1_200_000 + GRACE_MS + 1).is_none());
    }

    #[test]
    fn other_activities_and_broken_ones_are_not_tracks() {
        assert!(track_of(&j(r#"{"type":0,"name":"Game"}"#)).is_none());
        let no_times = r#"{"type":2,"name":"Spotify","details":"S"}"#;
        assert!(track_of(&j(no_times)).is_none());
        let backwards = r#"{"type":2,"name":"Spotify","details":"S",
            "timestamps":{"start":5,"end":5}}"#;
        assert!(track_of(&j(backwards)).is_none());
    }

    fn answer(status: u16, body: &str) -> phoecord_core::plugin::HostResponse {
        let mut r = phoecord_core::plugin::HostResponse::new(status);
        if !body.is_empty() {
            r.body = Some(j(body));
        }
        r
    }

    fn linked() -> (SpotifyControls, Rec) {
        let (p, _, mut h) = plugin();
        h.rest_answers.insert(
            "GET /users/@me/connections".into(),
            answer(
                200,
                r#"[{"type":"github","id":"1"},{"type":"spotify","id":"sp9"}]"#,
            ),
        );
        h.rest_answers.insert(
            "GET /users/@me/connections/spotify/sp9/access-token".into(),
            answer(200, r#"{"access_token":"tok-1"}"#),
        );
        (p, h)
    }

    fn click(p: &SpotifyControls, h: &mut Rec, action: &str) {
        assert!(p.wants(&EventKind::Ui {
            name: "player_action"
        }));
        p.on_event(h, Event::Ui(UiEvent::PlayerAction { action }));
    }

    #[test]
    fn next_calls_spotify_with_discords_token_for_the_linked_account() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(
            "POST https://api.spotify.com/v1/me/player/next".into(),
            answer(204, ""),
        );
        click(&p, &mut h, "next");
        assert_eq!(h.fetch_calls.len(), 1);
        let (call, headers, _) = &h.fetch_calls[0];
        assert_eq!(call, "POST https://api.spotify.com/v1/me/player/next");
        assert_eq!(
            headers,
            &[("Authorization".to_string(), "Bearer tok-1".to_string())]
        );
        assert!(h.logs.is_empty(), "{:?}", h.logs);
        // The token is kept: a second click does not ask Discord again.
        click(&p, &mut h, "next");
        assert_eq!(h.rest_calls.len(), 2);
    }

    #[test]
    fn an_account_id_of_any_form_is_one_escaped_path_segment() {
        for (id, segment) in [
            ("first.last-1", Some("first.last-1")),
            ("a b/../c?d#e", Some("a%20b%2F..%2Fc%3Fd%23e")),
            ("j\u{f6}rg", Some("j%C3%B6rg")),
            ("..", None),
            ("", None),
        ] {
            let (p, _, mut h) = plugin();
            h.rest_answers.insert(
                "GET /users/@me/connections".into(),
                answer(200, &format!(r#"[{{"type":"spotify","id":"{id}"}}]"#)),
            );
            if let Some(segment) = segment {
                h.rest_answers.insert(
                    format!("GET /users/@me/connections/spotify/{segment}/access-token"),
                    answer(200, r#"{"access_token":"tok-1"}"#),
                );
            }
            let token = p.token(&mut h, false);
            assert_eq!(token.ok().as_deref(), segment.map(|_| "tok-1"), "{id}");
            assert_eq!(h.rest_calls.len(), 1 + usize::from(segment.is_some()));
        }
    }

    #[test]
    fn toggle_pauses_what_plays_and_plays_what_does_not() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(
            "GET https://api.spotify.com/v1/me/player".into(),
            answer(200, r#"{"is_playing":true}"#),
        );
        for path in ["pause", "play"] {
            h.fetch_answers.insert(
                format!("PUT https://api.spotify.com/v1/me/player/{path}"),
                answer(204, ""),
            );
        }
        click(&p, &mut h, "toggle");
        assert_eq!(
            h.fetch_calls[1].0,
            "PUT https://api.spotify.com/v1/me/player/pause"
        );
        h.fetch_answers.insert(
            "GET https://api.spotify.com/v1/me/player".into(),
            answer(204, ""),
        );
        click(&p, &mut h, "toggle");
        assert_eq!(
            h.fetch_calls[3].0,
            "PUT https://api.spotify.com/v1/me/player/play"
        );
    }

    #[test]
    fn the_cards_toggle_is_sent_as_what_its_icon_says_without_a_question() {
        let (p, mut h) = linked();
        for path in ["pause", "play"] {
            h.fetch_answers.insert(
                format!("PUT https://api.spotify.com/v1/me/player/{path}"),
                answer(204, ""),
            );
        }
        assert_eq!(p.player.command("toggle", 1_000_000), "toggle");
        p.player
            .set_asked(Some(7), track_of_answer(&j(PLAYS), 1_000_000));
        for (now, says) in [(1_001_000, "pause"), (1_002_000, "play")] {
            assert_eq!(p.player.command("toggle", now), says);
            assert_eq!(p.player.command("next", now), "next");
            click(&p, &mut h, says);
            p.player.click("toggle", now);
        }
        let calls: Vec<&str> = h.fetch_calls.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(
            calls,
            [
                "PUT https://api.spotify.com/v1/me/player/pause",
                "PUT https://api.spotify.com/v1/me/player/play"
            ]
        );
    }

    #[test]
    fn shuffle_flips_the_state_and_repeat_cycles_it() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(
            "GET https://api.spotify.com/v1/me/player".into(),
            answer(200, r#"{"shuffle_state":false,"repeat_state":"context"}"#),
        );
        h.fetch_answers.insert(
            "PUT https://api.spotify.com/v1/me/player/shuffle?state=true".into(),
            answer(204, ""),
        );
        h.fetch_answers.insert(
            "PUT https://api.spotify.com/v1/me/player/repeat?state=track".into(),
            answer(204, ""),
        );
        click(&p, &mut h, "shuffle");
        click(&p, &mut h, "repeat");
        assert_eq!(
            h.fetch_calls[1].0,
            "PUT https://api.spotify.com/v1/me/player/shuffle?state=true"
        );
        assert_eq!(
            h.fetch_calls[3].0,
            "PUT https://api.spotify.com/v1/me/player/repeat?state=track"
        );
        assert!(h.logs.is_empty(), "{:?}", h.logs);
        assert_eq!(
            ["off", "context", "track"].map(|word| Repeat::of(word).next().word()),
            ["context", "track", "off"]
        );
    }

    #[test]
    fn a_click_on_the_bar_seeks() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(
            "PUT https://api.spotify.com/v1/me/player/seek?position_ms=61000".into(),
            answer(204, ""),
        );
        click(&p, &mut h, "seek:61000");
        assert_eq!(h.fetch_calls.len(), 1);
        assert!(h.logs.is_empty(), "{:?}", h.logs);
        for bad in ["seek:", "seek:-1", "seek:1&x=2", "seek"] {
            click(&p, &mut h, bad);
        }
        assert_eq!(h.fetch_calls.len(), 1);
        assert_eq!(h.logs.len(), 4, "{:?}", h.logs);
    }

    #[test]
    fn a_refused_token_is_asked_for_again_once_and_a_miss_is_logged() {
        let (p, mut h) = linked();
        h.fetch_answers.insert(
            "POST https://api.spotify.com/v1/me/player/previous".into(),
            answer(401, ""),
        );
        click(&p, &mut h, "previous");
        assert_eq!(h.fetch_calls.len(), 2);
        assert!(h.logs[0].contains("refused the token"), "{:?}", h.logs);
        for (status, body, said) in [
            (200, "[]", "no Spotify account"),
            (500, "", "did not say what is linked (status 500)"),
        ] {
            let (p, _, mut bare) = plugin();
            bare.rest_answers
                .insert("GET /users/@me/connections".into(), answer(status, body));
            click(&p, &mut bare, "next");
            assert!(bare.logs[0].contains(said), "{:?}", bare.logs);
            assert!(bare.fetch_calls.is_empty());
        }
    }

    #[test]
    fn it_declares_only_spotifys_api_to_fetch() {
        assert_eq!(SpotifyControls::new().manifest().fetch, ["api.spotify.com"]);
    }

    #[test]
    fn a_cover_is_only_ever_spotifys_own_image_host() {
        assert!(cover_url("spotify:ab12").is_some());
        assert!(cover_url("spotify:../x").is_none());
        assert!(cover_url("mp:external/abc").is_none());
    }

    #[test]
    fn each_account_plays_with_its_own_spotify_token() {
        let (p, mut h) = linked();
        let next = "POST https://api.spotify.com/v1/me/player/next";
        h.fetch_answers.insert(next.into(), answer(204, ""));
        h.self_id = Some(101);
        click(&p, &mut h, "next");
        h.self_id = Some(202);
        h.rest_answers.insert(
            "GET /users/@me/connections/spotify/sp9/access-token".into(),
            answer(200, r#"{"access_token":"tok-2"}"#),
        );
        click(&p, &mut h, "next");
        h.self_id = Some(101);
        click(&p, &mut h, "next");
        let sent: Vec<&str> = h.fetch_calls.iter().map(|c| c.1[0].1.as_str()).collect();
        assert_eq!(sent, ["Bearer tok-1", "Bearer tok-2", "Bearer tok-1"]);
        assert_eq!(h.rest_calls.len(), 4, "asked once for each account");
    }

    #[test]
    fn an_account_without_spotify_does_not_end_the_other_ones_track() {
        let (p, player, mut h) = plugin();
        let ready = |id: u64, session: &str| {
            format!(r#"{{"user":{{"id":"{id}"}},"session_id":"{session}"}}"#)
        };
        dispatch(&p, &mut h, "READY", &ready(7, "s7"));
        let playing = format!(r#"[{{"session_id":"s7","activities":[{SPOTIFY}]}}]"#);
        dispatch(&p, &mut h, "SESSIONS_REPLACE", &playing);
        // The second account connects: no Spotify there.
        h.self_id = Some(8);
        dispatch(&p, &mut h, "READY", &ready(8, "s8"));
        let idle = r#"[{"session_id":"s8","activities":[]}]"#;
        dispatch(&p, &mut h, "SESSIONS_REPLACE", idle);
        send(&p, &mut h, r#"{"status":"idle","activities":[]}"#);
        assert!(player.now_playing(1_050_000).is_some());
        // The first one stops, on a host that takes every event for the newest account's.
        let stopped = r#"[{"session_id":"s7","activities":[]}]"#;
        dispatch(&p, &mut h, "SESSIONS_REPLACE", stopped);
        assert!(player.now_playing(1_050_000).is_none());
    }
}
