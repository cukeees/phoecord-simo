//! SoundboardToVoice: a click on a soundboard sound plays it through your microphone (P.72).
//!
//! Ported from the Vencord userplugin SoundboardToVoice,
//! <https://github.com/Nanda070/SoundboardToVoice> (GPL-3.0-or-later, Copyright (c) 2026
//! Vendicated and contributors; author Nanda), on the web client a wrapper around the WebRTC
//! microphone. Phoenix' microphone is in its native voice engine, so only the plugin's rules are
//! the same: others hear the sound as part of your voice, and Discord is not asked to play it.
//!
//! The client asks for a sound with `POST /channels/{id}/send-soundboard-sound`. When the loader
//! can reach the microphone ([`set_mixer`]) and it is live, this plugin answers that request
//! itself: it loads the file from Discord's CDN (the last [`KEPT`] are kept), decodes it
//! ([`crate::soundboard_sound`]) and hands the samples to the loader, which adds them to the
//! microphone inside the voice engine (`phoecord_loader::mic_mixer`). On a proxy launch the
//! plugin runs in the proxy, and the samples go to the loader in the client over their pipe
//! (`phoecord_proxy::mic_relay`). When the microphone is out of reach (a voice engine in a process of its own, an unknown build, no voice
//! running) the request goes on to Discord as if the plugin was off.
//!
//! **Muted, nothing is sent**: the click is answered with a notification. Vencord's
//! `playWhileMuted` is not here: the engine zeroes a muted microphone's block after the place the
//! sound is added at. With push to talk no key has to be held, as in the userplugin: the sound
//! opens the transmission for its length, without your microphone unless you hold the key.
//!
//! Settings (`[plugins.soundboard_to_voice]`, off by default, needs a client restart):
//! `volume` (100; 0 to 200 percent of the sound's own volume, which the plugin learns from the
//! gateway's soundboard events) and `hearSounds` (true). To hear it yourself, the client gets the
//! event it would get from Discord (`VOICE_CHANNEL_EFFECT_SEND` with your id), and nobody else
//! does: the client plays it at its own soundboard volume, on your output device.
//!
//! Sounds the client shows as locked send no request, so they do nothing here yet
//! (`unlockAllSounds` in the userplugin).

use crate::soundboard_sound;
use phoecord_core::{Event, EventKind, Host, Manifest, Plugin, Val, Verdict};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

pub use crate::soundboard_sound::MAX_FRAMES;

pub const PLUGIN_ID: &str = "soundboard_to_voice";
const CDN: &str = "cdn.discordapp.com";
/// The sounds' files kept, so another click does not load them again.
pub const KEPT: usize = 16;
/// The volumes kept, by sound.
const MAX_VOLUMES: usize = 20_000;
const DEFAULT_SOUNDS: &str = "/soundboard-default-sounds";
const EVENTS: [&str; 4] = [
    "SOUNDBOARD_SOUNDS",
    "GUILD_SOUNDBOARD_SOUNDS_UPDATE",
    "GUILD_SOUNDBOARD_SOUND_CREATE",
    "GUILD_SOUNDBOARD_SOUND_UPDATE",
];

/// What the microphone is doing, as far as the loader sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mic {
    /// The loader is not in the voice engine.
    OutOfReach,
    /// No sound is being captured: not in a call.
    Silent,
    Muted,
    Live,
}

/// Why a sound does not play.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Microphone(Mic),
    /// Too many sounds play already.
    Full,
}

/// The way into the microphone the loader lends the plugin.
pub trait VoiceMixer: Send + Sync {
    fn microphone(&self) -> Mic;
    /// Adds `sound` (left and right at 48 kHz, at most [`MAX_FRAMES`]) to the microphone,
    /// `gain` times as loud, from now on.
    fn play(&self, sound: &[[f32; 2]], gain: f32) -> Result<(), Refused>;
    /// Stops every sound.
    fn stop(&self);
}

static MIXER: OnceLock<Arc<dyn VoiceMixer>> = OnceLock::new();

/// The loader lends its mixer once, before the plugin runs.
pub fn set_mixer(mixer: Arc<dyn VoiceMixer>) {
    let _ = MIXER.set(mixer);
}

/// `sound` as text, for the way from the proxy to the loader: base64 of 16-bit samples, left and
/// right, little-endian.
pub fn pack(sound: &[[f32; 2]]) -> String {
    let bytes: Vec<u8> = sound
        .iter()
        .flatten()
        .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
        .collect();
    crate::volume_booster::base64::encode(&bytes)
}

/// What [`pack`] wrote; `None` for anything else.
pub fn unpack(text: &str) -> Option<Vec<[f32; 2]>> {
    let bytes = crate::volume_booster::base64::decode(text)?;
    let (frames, rest) = bytes.as_chunks::<4>();
    let side = |l, h| f32::from(i16::from_le_bytes([l, h])).max(-32767.0) / 32767.0;
    rest.is_empty().then(|| {
        frames
            .iter()
            .map(|&[a, b, c, d]| [side(a, b), side(c, d)])
            .collect()
    })
}

/// Sound files by id, the last used one at the back.
type Files = VecDeque<(u64, Arc<Vec<u8>>)>;

pub struct SoundboardToVoice {
    manifest: Manifest,
    /// The mixer, when not the loader's ([`set_mixer`]); for tests.
    mixer: Option<Arc<dyn VoiceMixer>>,
    files: Mutex<Files>,
    /// The sounds' own volumes, 0 to 1.
    volumes: Mutex<HashMap<u64, f64>>,
    /// Whether "out of reach" was said in the log.
    said: AtomicBool,
}

impl SoundboardToVoice {
    pub fn new() -> SoundboardToVoice {
        let mut m = Manifest::new(
            PLUGIN_ID,
            "SoundboardToVoice",
            env!("CARGO_PKG_VERSION"),
            "Play soundboard sounds through your microphone",
        );
        m.layers = vec![phoecord_core::Layer::Ui];
        m.authors = vec!["Cheterin Group".into()];
        m.fetch = vec![CDN.into()];
        SoundboardToVoice {
            manifest: m,
            mixer: None,
            files: Mutex::default(),
            volumes: Mutex::default(),
            said: AtomicBool::new(false),
        }
    }

    /// With its own mixer instead of the loader's.
    pub fn with_mixer(mixer: Arc<dyn VoiceMixer>) -> SoundboardToVoice {
        SoundboardToVoice {
            mixer: Some(mixer),
            ..SoundboardToVoice::new()
        }
    }

    /// A click on a sound in the voice channel `channel`.
    fn click(&self, host: &mut dyn Host, channel: u64, body: &Val) -> Verdict {
        let Some(sound) = body.id_at(&["sound_id"]) else {
            return Verdict::Pass;
        };
        let mixer = self.mixer.as_ref().or_else(|| MIXER.get());
        let mic = mixer.map_or(Mic::OutOfReach, |m| m.microphone());
        let Some(mixer) = mixer.filter(|_| matches!(mic, Mic::Live | Mic::Muted)) else {
            if !self.said.swap(true, Ordering::Relaxed) {
                host.log(&format!(
                    "{PLUGIN_ID}: the microphone is {}; Discord plays the sound itself",
                    if mic == Mic::Silent {
                        "not running"
                    } else {
                        "out of reach"
                    }
                ));
            }
            return Verdict::Pass;
        };
        if mic == Mic::Muted {
            return refuse(host, "soundboard_to_voice-muted", &[]);
        }
        let own = self.own_volume(sound);
        let gain = own * percent(host.setting("volume")) / 100.0;
        let played = self
            .file(host, sound)
            .and_then(|file| soundboard_sound::decode(&file))
            .map(|samples| mixer.play(&samples, gain as f32));
        match played {
            Ok(Ok(())) => {}
            // Muted while the file was loading.
            Ok(Err(Refused::Microphone(Mic::Muted))) => {
                return refuse(host, "soundboard_to_voice-muted", &[]);
            }
            // The call ended, or many clicks at once: nothing to say, and nothing to send either.
            Ok(Err(why)) => {
                host.log(&format!("{PLUGIN_ID}: the sound does not play: {why:?}"));
                return done();
            }
            Err(e) => {
                host.log(&format!("{PLUGIN_ID}: sound {sound}: {e}"));
                return refuse(host, "soundboard_to_voice-failed", &[("error", &e)]);
            }
        }
        if host.setting("hearSounds").and_then(|v| v.as_bool()) != Some(false)
            && let Some(event) = effect(host, channel, body, own)
        {
            host.emit_dispatch(event);
        }
        done()
    }

    /// The sound's file: a kept one, else from the CDN.
    fn file(&self, host: &mut dyn Host, sound: u64) -> Result<Arc<Vec<u8>>, String> {
        {
            let mut files = lock(&self.files);
            if let Some(at) = files.iter().position(|(id, _)| *id == sound)
                && let Some(entry) = files.remove(at)
            {
                files.push_back(entry.clone());
                return Ok(entry.1);
            }
        }
        // Not under the lock: another click must not wait for this download.
        let url = format!("https://{CDN}/soundboard-sounds/{sound}");
        let answer = host.fetch_with("GET", &url, &[], None)?;
        if answer.status != 200 {
            return Err(format!("HTTP {}", answer.status));
        }
        let bytes = answer.bytes.ok_or("no file")?;
        if bytes.len() > soundboard_sound::MAX_BYTES {
            return Err(format!("the file has {} bytes", bytes.len()));
        }
        let file = Arc::new(bytes);
        let mut files = lock(&self.files);
        files.retain(|(id, _)| *id != sound);
        files.push_back((sound, file.clone()));
        if files.len() > KEPT {
            files.pop_front();
        }
        Ok(file)
    }

    /// The volume its uploader gave the sound; 1 when not seen.
    fn own_volume(&self, sound: u64) -> f64 {
        lock(&self.volumes).get(&sound).copied().unwrap_or(1.0)
    }

    fn learn(&self, sound: &Val) {
        let (Some(id), Some(volume)) = (
            sound.id_at(&["sound_id"]),
            sound.get("volume").and_then(number),
        ) else {
            return;
        };
        let mut volumes = lock(&self.volumes);
        if volumes.len() < MAX_VOLUMES || volumes.contains_key(&id) {
            volumes.insert(id, volume.clamp(0.0, 1.0));
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn number(value: &Val) -> Option<f64> {
    match value {
        Val::Int(n) => Some(*n as f64),
        Val::Float(f) if f.is_finite() => Some(*f),
        _ => None,
    }
}

/// The `volume` setting, 0 to 200.
fn percent(setting: Option<Val>) -> f64 {
    setting
        .as_ref()
        .and_then(number)
        .unwrap_or(100.0)
        .clamp(0.0, 200.0)
}

/// Discord's own answer to the request.
fn done() -> Verdict {
    Verdict::Reply {
        status: 204,
        body: None,
    }
}

/// Says why the sound does not play, and answers the request: Discord does not play it either.
fn refuse(host: &mut dyn Host, key: &str, args: &[(&str, &str)]) -> Verdict {
    let title = host.t("soundboard_to_voice-title", &[]);
    let text = host.t(key, args);
    host.notify(&title, &text);
    done()
}

/// The voice channel of `POST /channels/{id}/send-soundboard-sound`.
fn channel_of(route: &str) -> Option<u64> {
    let route = phoecord_core::route::split_query(route).0;
    route
        .strip_prefix("/channels/")?
        .strip_suffix("/send-soundboard-sound")?
        .parse()
        .ok()
}

/// The event Discord sends to everyone in the channel, you included, when you play a sound.
fn effect(host: &dyn Host, channel: u64, body: &Val, volume: f64) -> Option<Val> {
    let text = |id: u64| Val::Str(id.to_string());
    let mut d = Val::map();
    d.set("channel_id", text(channel));
    if let Some(guild) = host.channel_guild(channel) {
        d.set("guild_id", text(guild));
    }
    d.set("user_id", text(host.self_id()?));
    d.set("sound_id", body.get("sound_id")?.clone());
    d.set("sound_volume", Val::Float(volume));
    d.set("emoji", Val::Null);
    let mut event = Val::map();
    event.set("op", Val::Int(0));
    event.set("t", Val::Str("VOICE_CHANNEL_EFFECT_SEND".into()));
    event.set("d", d);
    Some(event)
}

impl Default for SoundboardToVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugin for SoundboardToVoice {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => {
                *method == "POST" && channel_of(route).is_some()
            }
            EventKind::RestResponse { method, route } => {
                *method == "GET" && phoecord_core::route::split_query(route).0 == DEFAULT_SOUNDS
            }
            EventKind::Dispatch { name } => EVENTS.contains(name),
            _ => false,
        }
    }

    /// The sounds' volumes come from the gateway: without this it is not decoded for them when no
    /// other plugin asks, and a sound its uploader made quiet plays at full volume.
    fn wants_gateway(&self) -> bool {
        true
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest {
                method: "POST",
                route,
                body: Some(body),
            } => {
                if let Some(channel) = channel_of(route) {
                    return self.click(host, channel, body);
                }
            }
            Event::RestResponse { body, .. } => body.as_list().iter().for_each(|s| self.learn(s)),
            Event::Dispatch { payload, .. } => {
                if let Some(d) = payload.get("d") {
                    // One sound, or a server's list of them.
                    self.learn(d);
                    if let Some(sounds) = d.get("soundboard_sounds") {
                        sounds.as_list().iter().for_each(|s| self.learn(s));
                    }
                }
            }
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{Rec, j};
    use phoecord_core::plugin::HostResponse;

    const ROUTE: &str = "/channels/50/send-soundboard-sound";
    const URL: &str = "GET https://cdn.discordapp.com/soundboard-sounds/7";

    struct Fake {
        mic: Mutex<Mic>,
        /// What `play` answers after the microphone was live.
        refused: Mutex<Option<Refused>>,
        played: Mutex<Vec<(usize, f32)>>,
    }

    impl Fake {
        fn new(mic: Mic) -> Arc<Fake> {
            Arc::new(Fake {
                mic: Mutex::new(mic),
                refused: Mutex::default(),
                played: Mutex::default(),
            })
        }
    }

    impl VoiceMixer for Fake {
        fn microphone(&self) -> Mic {
            *lock(&self.mic)
        }
        fn play(&self, sound: &[[f32; 2]], gain: f32) -> Result<(), Refused> {
            if let Some(why) = *lock(&self.refused) {
                return Err(why);
            }
            lock(&self.played).push((sound.len(), gain));
            Ok(())
        }
        fn stop(&self) {}
    }

    fn host() -> Rec {
        let mut file = HostResponse::new(200);
        file.bytes = Some(include_bytes!("../tests/data/soundboard-44100-stereo.mp3").to_vec());
        let mut host = Rec {
            self_id: Some(5),
            ..Rec::default()
        };
        host.fetch_answers.insert(URL.into(), file);
        host.channel_guilds.insert(50, 60);
        host
    }

    fn click(p: &SoundboardToVoice, host: &mut Rec) -> Verdict {
        assert!(p.wants(&EventKind::RestRequest {
            method: "POST",
            route: ROUTE
        }));
        let mut body = j(r#"{"sound_id":"7","source_guild_id":"60"}"#);
        p.on_event(
            host,
            Event::RestRequest {
                method: "POST",
                route: ROUTE,
                body: Some(&mut body),
            },
        )
    }

    fn dispatch(p: &SoundboardToVoice, name: &str, frame: &str) {
        assert!(p.wants(&EventKind::Dispatch { name }));
        let v = p.on_event(
            &mut Rec::default(),
            Event::Dispatch {
                name,
                payload: &mut j(frame),
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(v, Verdict::Pass);
    }

    #[test]
    fn a_click_plays_in_the_microphone_and_not_through_discord() {
        let mic = Fake::new(Mic::Live);
        let p = SoundboardToVoice::with_mixer(mic.clone());
        let mut host = host();
        assert_eq!(click(&p, &mut host), done());
        let played = lock(&mic.played).clone();
        assert_eq!(played.len(), 1);
        assert!(played[0].0 > 11_000 && played[0].1 == 1.0, "{played:?}");
        assert!(host.notes.is_empty());
        // You hear it as an event only this client gets.
        assert_eq!(
            host.dispatched,
            [j(
                r#"{"op":0,"t":"VOICE_CHANNEL_EFFECT_SEND","d":{"channel_id":"50","guild_id":"60","user_id":"5","sound_id":"7","sound_volume":1.0,"emoji":null}}"#
            )]
        );
        // The file is loaded once.
        assert_eq!(click(&p, &mut host), done());
        assert_eq!(host.fetch_calls.len(), 1);
        assert_eq!(lock(&mic.played).len(), 2);
    }

    #[test]
    fn samples_survive_the_way_to_the_loader() {
        let sound = [[0.0, 1.0], [-1.0, 0.5], [2.0, f32::NAN]];
        let back = unpack(&pack(&sound)).unwrap();
        for (a, b) in back.iter().flatten().zip([0.0, 1.0, -1.0, 0.5, 1.0, 0.0]) {
            assert!((a - b).abs() < 1e-4, "{back:?}");
        }
        assert_eq!(unpack("AAA="), None, "half a frame");
        assert_eq!(unpack("*"), None);
        assert_eq!(unpack(""), Some(Vec::new()));
    }

    #[test]
    fn hear_sounds_off_plays_nothing_to_you() {
        let mic = Fake::new(Mic::Live);
        let p = SoundboardToVoice::with_mixer(mic.clone());
        let mut host = host().with("hearSounds", Val::Bool(false));
        assert_eq!(click(&p, &mut host), done());
        assert_eq!(lock(&mic.played).len(), 1);
        assert!(host.dispatched.is_empty());
    }

    #[test]
    fn the_gain_is_the_sounds_volume_times_the_setting() {
        let mic = Fake::new(Mic::Live);
        let p = SoundboardToVoice::with_mixer(mic.clone());
        dispatch(
            &p,
            "SOUNDBOARD_SOUNDS",
            r#"{"op":0,"t":"SOUNDBOARD_SOUNDS","d":{"guild_id":"60","soundboard_sounds":[{"sound_id":"7","volume":0.5},{"sound_id":"8","volume":1}]}}"#,
        );
        let gain = |setting: Val| {
            assert_eq!(click(&p, &mut host().with("volume", setting)), done());
            lock(&mic.played).pop().unwrap().1
        };
        assert_eq!(gain(Val::Int(100)), 0.5);
        assert_eq!(gain(Val::Float(50.0)), 0.25);
        assert_eq!(gain(Val::Int(900)), 1.0);
        assert_eq!(gain(Val::Int(-1)), 0.0);
        assert_eq!(gain(Val::Str("loud".into())), 0.5);
        dispatch(
            &p,
            "GUILD_SOUNDBOARD_SOUND_UPDATE",
            r#"{"op":0,"t":"GUILD_SOUNDBOARD_SOUND_UPDATE","d":{"sound_id":"7","volume":0.25,"guild_id":"60"}}"#,
        );
        assert_eq!(gain(Val::Int(200)), 0.5);
        // Discord's own sounds come with a request.
        assert!(p.wants(&EventKind::RestResponse {
            method: "GET",
            route: DEFAULT_SOUNDS
        }));
        p.on_event(
            &mut Rec::default(),
            Event::RestResponse {
                method: "GET",
                route: DEFAULT_SOUNDS,
                status: 200,
                body: &mut j(r#"[{"sound_id":"7","volume":0.75}]"#),
            },
        );
        assert_eq!(gain(Val::Int(100)), 0.75);
    }

    #[test]
    fn muted_sends_nothing_at_all() {
        let mic = Fake::new(Mic::Muted);
        let p = SoundboardToVoice::with_mixer(mic.clone());
        let mut h = host();
        assert_eq!(click(&p, &mut h), done());
        assert!(h.fetch_calls.is_empty() && h.dispatched.is_empty());
        assert_eq!(h.notes.len(), 1);
        // Muted while the file was loading.
        *lock(&mic.mic) = Mic::Live;
        *lock(&mic.refused) = Some(Refused::Microphone(Mic::Muted));
        let mut h = host();
        assert_eq!(click(&p, &mut h), done());
        assert!(h.dispatched.is_empty());
        assert_eq!(h.notes.len(), 1);
        assert!(lock(&mic.played).is_empty());
    }

    #[test]
    fn with_no_microphone_discord_plays_the_sound() {
        for mic in [Mic::OutOfReach, Mic::Silent] {
            let p = SoundboardToVoice::with_mixer(Fake::new(mic));
            let mut h = host();
            assert_eq!(click(&p, &mut h), Verdict::Pass);
            assert_eq!(click(&p, &mut h), Verdict::Pass);
            assert_eq!(h.logs.len(), 1, "said once");
            assert!(h.fetch_calls.is_empty() && h.notes.is_empty());
        }
        // No loader at all (the proxy).
        assert_eq!(click(&SoundboardToVoice::new(), &mut host()), Verdict::Pass);
    }

    #[test]
    fn a_file_that_does_not_load_or_decode_is_said() {
        let mic = Fake::new(Mic::Live);
        let p = SoundboardToVoice::with_mixer(mic.clone());
        let mut h = host();
        h.fetch_answers.clear();
        assert_eq!(click(&p, &mut h), done());
        assert!(h.notes[0].1.contains("404"), "{:?}", h.notes);

        let mut h = host();
        h.fetch_answers.get_mut(URL).unwrap().bytes = Some(vec![1; 500]);
        assert_eq!(click(&p, &mut h), done());
        assert_eq!(h.notes.len(), 1);
        assert!(lock(&mic.played).is_empty() && h.dispatched.is_empty());
    }

    #[test]
    fn too_many_sounds_are_dropped_quietly() {
        let mic = Fake::new(Mic::Live);
        *lock(&mic.refused) = Some(Refused::Full);
        let p = SoundboardToVoice::with_mixer(mic);
        let mut h = host();
        assert_eq!(click(&p, &mut h), done());
        assert!(h.notes.is_empty() && h.dispatched.is_empty());
    }

    #[test]
    fn only_the_last_files_are_kept() {
        let p = SoundboardToVoice::with_mixer(Fake::new(Mic::Live));
        let mut h = Rec::default();
        for id in 0..=KEPT as u64 {
            let mut file = HostResponse::new(200);
            file.bytes = Some(vec![id as u8]);
            h.fetch_answers.insert(
                format!("GET https://cdn.discordapp.com/soundboard-sounds/{id}"),
                file,
            );
            p.file(&mut h, id).unwrap();
        }
        let loaded = h.fetch_calls.len();
        p.file(&mut h, 1).unwrap();
        assert_eq!(h.fetch_calls.len(), loaded);
        p.file(&mut h, 0).unwrap();
        assert_eq!(h.fetch_calls.len(), loaded + 1);
        assert_eq!(lock(&p.files).len(), KEPT);
    }

    #[test]
    fn other_requests_are_not_wanted() {
        let p = SoundboardToVoice::new();
        for (method, route) in [
            ("GET", ROUTE),
            ("POST", "/channels/50/messages"),
            ("POST", "/channels/x/send-soundboard-sound"),
            ("POST", "/channels/50/voice-channel-effects"),
        ] {
            assert!(
                !p.wants(&EventKind::RestRequest { method, route }),
                "{route}"
            );
        }
        assert!(!p.wants(&EventKind::Dispatch {
            name: "VOICE_CHANNEL_EFFECT_SEND"
        }));
        let specs = crate::settings::specs(PLUGIN_ID);
        assert_eq!(
            specs.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(),
            ["volume", "hearSounds"]
        );
    }
}
