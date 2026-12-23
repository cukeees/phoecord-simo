//! VoiceMessages: send an audio file as a voice message (Vencord: VoiceMessages), data part.
//!
//! Ported from Vencord `src/plugins/voiceMessages/index.tsx` (GPL-3.0-or-later, Copyright (c)
//! 2023 Vendicated and contributors; authors Ven, Vap, Nickyux). Vencord records (or takes) an
//! Ogg Opus file, works out its duration and a waveform (at most 256 bins, base64), uploads it as
//! `voice-message.ogg` and posts a message with flag `1 << 13` (`IS_VOICE_MESSAGE`) and the
//! attachment's `waveform` and `duration_secs`.
//!
//! **Recording (P.14).** `/phoecord voicemessage` with no link opens a PhoeCord window for the
//! channel it was typed in: Record, then Stop (the time recorded is shown while it records), then
//! Send, Record again or Cancel. The microphone is the loader's ([`set_microphone`]: the default
//! input device, mono at [`RATE`]); the plugin encodes the take as Ogg Opus with `opus-pure`
//! (pure Rust, BSD-3-Clause; speech settings, [`BITRATE`]) and, like Vencord, works out the
//! waveform from the recorded samples: the root mean square of each bin. A take stops by itself
//! at [`MAX_MS`]. Escape, a click outside the window or signing out of the account it was opened
//! as throws the take away; switched off, the loader's microphone stops by itself. Without the loader
//! (the proxy) there is no microphone, and the command says so. Vencord's button in the chat
//! input is not here: the chat input is not hooked on Phoenix.
//!
//! **A file.** `/phoecord voicemessage url:<link to an .ogg>` loads an Ogg Opus file from Discord's own hosts
//! (`cdn.discordapp.com`, `media.discordapp.net`, the only ones `Host::fetch` may reach, for
//! example a file you uploaded before), and sends it with `Host::rest_files` as a voice message
//! to the channel the command was typed in.
//!
//! The duration comes from the Ogg pages (last granule position minus the Opus pre-skip, at
//! 48 kHz). Vencord's waveform needs the decoded audio; here each bin is the Opus bytes per
//! millisecond of its packets (louder parts take more bytes at a variable bitrate), with
//! Vencord's bin count and normalization. That is an approximation of the shape, not the RMS.

use crate::commands::{Kept, Subcommand, invocation, is_interaction, kept_answer};
use phoecord_core::plugin::{FilePart, HostResponse, TIMER_EVENT};
use phoecord_core::{
    ButtonTone, CloseReason, Event, EventKind, Host, Manifest, Modal, ModalButton, Plugin, UiEvent,
    Val, Verdict,
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

pub const PLUGIN_ID: &str = "voice_messages";
const SUB: &str = "voicemessage";
const CDN: &str = "cdn.discordapp.com";
const MEDIA: &str = "media.discordapp.net";
/// Message flag `IS_VOICE_MESSAGE`.
const VOICE_MESSAGE: i64 = 1 << 13;
const FILENAME: &str = "voice-message.ogg";
/// The rate the microphone records at and the take is encoded at (Opus' super-wideband).
pub const RATE: u32 = 24_000;
/// The encoder's bitrate, in bits per second.
pub const BITRATE: i32 = 32_000;
/// The longest take, in milliseconds (Vencord has no limit; this one bounds the memory).
pub const MAX_MS: u64 = 10 * 60 * 1000;
/// The recording window's id.
const WINDOW: &str = "record";
/// The timer that shows the time recorded.
const TICK: &str = "tick";
const TICK_MS: u64 = 1000;

/// The microphone the loader lends the plugin (an in-process launch on Windows). It stops by
/// itself when the plugin no longer runs (which hears nothing then, not even its timer) and a
/// little after [`MAX_MS`], whatever the plugin does.
pub trait Microphone: Send + Sync {
    /// Start recording from the default input device, mono at [`RATE`]; `Err` says why not.
    fn start(&self) -> Result<(), String>;
    /// How much has been recorded since [`Microphone::start`], in milliseconds.
    fn recorded_ms(&self) -> u64;
    /// Stop, and give what was recorded: samples from -1 to 1 at [`RATE`]. Nothing recording:
    /// nothing.
    fn stop(&self) -> Vec<f32>;
}

static MICROPHONE: OnceLock<Arc<dyn Microphone>> = OnceLock::new();

/// The loader lends its microphone once, before the plugin runs.
pub fn set_microphone(microphone: Arc<dyn Microphone>) {
    let _ = MICROPHONE.set(microphone);
}

/// Where a take is.
enum Take {
    /// The window is open, nothing recorded yet.
    Ready,
    Recording,
    Recorded {
        ogg: Vec<u8>,
        duration_secs: f64,
        waveform: String,
    },
}

/// The open recording window: the channel it sends to, the account it was opened as and the take.
struct Session {
    channel: u64,
    account: Option<u64>,
    take: Take,
}

pub struct VoiceMessages {
    manifest: Manifest,
    kept: Kept,
    /// The microphone, when not the loader's ([`set_microphone`]); for tests.
    microphone: Option<Arc<dyn Microphone>>,
    session: Mutex<Option<Session>>,
}

impl VoiceMessages {
    pub fn new() -> VoiceMessages {
        VoiceMessages {
            manifest: {
                let mut m = Manifest::new(
                    PLUGIN_ID,
                    "VoiceMessages",
                    env!("CARGO_PKG_VERSION"),
                    "Record a voice message, or send an .ogg file as one, with /phoecord voicemessage",
                );
                m.layers = vec![phoecord_core::Layer::Network, phoecord_core::Layer::Ui];
                m.authors = vec!["Cheterin Group".into()];
                m.vencord = Some("VoiceMessages".into());
                m.fetch = vec![CDN.into(), MEDIA.into()];
                m
            },
            kept: Kept::default(),
            microphone: None,
            session: Mutex::new(None),
        }
    }

    /// With its own microphone instead of the loader's.
    pub fn with_microphone(microphone: Arc<dyn Microphone>) -> VoiceMessages {
        VoiceMessages {
            microphone: Some(microphone),
            ..VoiceMessages::new()
        }
    }

    fn microphone(&self) -> Option<Arc<dyn Microphone>> {
        self.microphone
            .clone()
            .or_else(|| MICROPHONE.get().cloned())
    }

    fn session(&self) -> MutexGuard<'_, Option<Session>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `/phoecord voicemessage` with no link: open the window for `channel`.
    fn open(&self, host: &mut dyn Host, channel: u64) -> String {
        let Some(microphone) = self.microphone() else {
            return host.t("voice_messages-no-microphone", &[]);
        };
        // A take still recording for another window is thrown away.
        if let Some(Session {
            take: Take::Recording,
            ..
        }) = self.session().take()
        {
            microphone.stop();
        }
        *self.session() = Some(Session {
            channel,
            account: host.self_id(),
            take: Take::Ready,
        });
        match self.show(host) {
            Ok(()) => host.t("voice_messages-opened", &[]),
            Err(e) => {
                *self.session() = None;
                host.t("voice_messages-failed", &[("error", &e)])
            }
        }
    }

    /// Draw the window for where the take is (opening it again replaces it).
    fn show(&self, host: &mut dyn Host) -> Result<(), String> {
        let recorded = self.microphone().map_or(0, |m| m.recorded_ms());
        let (text, buttons) = match self.session().as_ref().map(|s| &s.take) {
            None => return Ok(()),
            Some(Take::Ready) => (
                host.t("voice_messages-ready", &[]),
                vec![
                    button(host, "record", ButtonTone::Primary).keep_open(),
                    button(host, "cancel", ButtonTone::Plain),
                ],
            ),
            Some(Take::Recording) => (
                host.t("voice_messages-recording", &[("time", &clock(recorded))]),
                vec![
                    button(host, "stop", ButtonTone::Primary).keep_open(),
                    button(host, "cancel", ButtonTone::Danger),
                ],
            ),
            Some(Take::Recorded { duration_secs, .. }) => (
                host.t(
                    "voice_messages-recorded",
                    &[("time", &clock((duration_secs * 1000.0) as u64))],
                ),
                vec![
                    button(host, "send", ButtonTone::Primary),
                    button(host, "again", ButtonTone::Plain).keep_open(),
                    button(host, "cancel", ButtonTone::Danger),
                ],
            ),
        };
        let mut window = Modal::new(WINDOW, host.t("voice_messages-window", &[])).text(text);
        for b in buttons {
            window = window.button(b);
        }
        host.open_modal(window)
    }

    /// Start a take; if the microphone will not, the window says why.
    fn record(&self, host: &mut dyn Host) {
        let Some(microphone) = self.microphone() else {
            return;
        };
        if let Err(e) = microphone.start() {
            self.fail(host, &e);
            return;
        }
        if let Some(s) = self.session().as_mut() {
            s.take = Take::Recording;
        }
        let _ = self.show(host);
        let _ = host.schedule(TICK_MS, TICK);
    }

    /// Stop the take and encode it.
    fn stop(&self, host: &mut dyn Host) {
        let Some(microphone) = self.microphone() else {
            return;
        };
        let samples = microphone.stop();
        if samples.is_empty() {
            let empty = host.t("voice_messages-empty", &[]);
            self.fail(host, &empty);
            return;
        }
        let ogg = match encode(&samples) {
            Ok(ogg) => ogg,
            Err(e) => return self.fail(host, &e),
        };
        let take = Take::Recorded {
            duration_secs: samples.len() as f64 / f64::from(RATE),
            waveform: waveform_of(&samples),
            ogg,
        };
        if let Some(s) = self.session().as_mut() {
            s.take = take;
        }
        let _ = self.show(host);
    }

    /// Say what went wrong and go back to the start.
    fn fail(&self, host: &mut dyn Host, error: &str) {
        if let Some(s) = self.session().as_mut() {
            s.take = Take::Ready;
        }
        let title = host.t("voice_messages-window", &[]);
        host.notify(
            &title,
            &host.t("voice_messages-record-failed", &[("error", error)]),
        );
        let _ = self.show(host);
    }

    fn action(&self, host: &mut dyn Host, action: &str) {
        // A click from a window drawn for an earlier step (or one already gone) does nothing.
        let recording = match self.session().as_ref().map(|s| &s.take) {
            None => return,
            Some(take) => matches!(take, Take::Recording),
        };
        match action {
            "record" | "again" if !recording => self.record(host),
            "stop" if recording => self.stop(host),
            "send" => {
                // Only a finished take leaves: a late click must not drop one still recording,
                // with nothing left that would stop the microphone.
                let recorded = |s: &mut Session| matches!(s.take, Take::Recorded { .. });
                let Some(Session {
                    channel,
                    take:
                        Take::Recorded {
                            ogg,
                            duration_secs,
                            waveform,
                        },
                    ..
                }) = self.session().take_if(recorded)
                else {
                    return;
                };
                let error = upload(host, channel, ogg, duration_secs, waveform);
                if !error.is_empty() {
                    let title = host.t("voice_messages-window", &[]);
                    host.notify(&title, &error);
                }
            }
            "cancel" => self.cancel(),
            _ => {}
        }
    }

    /// The window is gone: throw the take away.
    fn cancel(&self) {
        if let Some(Session {
            take: Take::Recording,
            ..
        }) = self.session().take()
            && let Some(microphone) = self.microphone()
        {
            microphone.stop();
        }
    }

    /// `account` signs out: its window goes, and what it records.
    fn signed_out(&self, host: &mut dyn Host, account: Option<u64>) {
        let theirs = self
            .session()
            .as_ref()
            .is_some_and(|s| s.account.is_none() || account.is_none() || s.account == account);
        if theirs {
            self.cancel();
            host.close_modal(WINDOW);
        }
    }

    /// The timer: the time recorded, and the stop at [`MAX_MS`].
    fn tick(&self, host: &mut dyn Host) {
        if !matches!(
            self.session().as_ref().map(|s| &s.take),
            Some(Take::Recording)
        ) {
            return;
        }
        if self.microphone().is_some_and(|m| m.recorded_ms() >= MAX_MS) {
            self.stop(host);
            return;
        }
        let _ = self.show(host);
        let _ = host.schedule(TICK_MS, TICK);
    }

    /// `/phoecord voicemessage`.
    pub fn command(&self) -> Box<dyn Subcommand> {
        kept_answer(
            PLUGIN_ID,
            SUB,
            "Send an .ogg file as a voice message",
            &self.kept,
        )
        .option(
            "url",
            "Link to an Ogg Opus file on cdn.discordapp.com or media.discordapp.net (none: record one)",
            false,
        )
        .boxed()
    }
}

impl Default for VoiceMessages {
    fn default() -> Self {
        Self::new()
    }
}

/// What an Ogg Opus file says about itself.
#[derive(Debug, PartialEq)]
pub struct Audio {
    pub duration_secs: f64,
    /// `(duration in ms, bytes)` of every audio packet, in order.
    pub packets: Vec<(f64, usize)>,
}

/// Milliseconds of audio in one Opus packet (RFC 6716 §3.1: the TOC byte).
fn packet_ms(packet: &[u8]) -> f64 {
    let Some(&toc) = packet.first() else {
        return 0.0;
    };
    let config = toc >> 3;
    let frame = match config {
        0..=11 => [10.0, 20.0, 40.0, 60.0][usize::from(config % 4)],
        12..=15 => [10.0, 20.0][usize::from(config % 2)],
        _ => [2.5, 5.0, 10.0, 20.0][usize::from(config % 4)],
    };
    let frames = match toc & 0b11 {
        0 => 1.0,
        1 | 2 => 2.0,
        _ => packet.get(1).map_or(0.0, |b| f64::from(b & 0x3f)),
    };
    frame * frames
}

/// Read an Ogg Opus file: duration and packets; `Err` for anything else.
pub fn parse_ogg_opus(data: &[u8]) -> Result<Audio, &'static str> {
    let mut pos = 0;
    let mut packet = Vec::new();
    let mut packets = Vec::new();
    let mut index = 0usize;
    let mut pre_skip = 0u64;
    let mut last_granule = 0u64;
    while pos < data.len() {
        let header = data.get(pos..pos + 27).ok_or("cut Ogg page")?;
        if &header[..4] != b"OggS" {
            return Err("not an Ogg file");
        }
        let granule = u64::from_le_bytes(header[6..14].try_into().expect("8 bytes"));
        let segments = usize::from(header[26]);
        let table = data
            .get(pos + 27..pos + 27 + segments)
            .ok_or("cut Ogg page")?;
        let mut body = pos + 27 + segments;
        for &lace in table {
            let len = usize::from(lace);
            packet.extend_from_slice(data.get(body..body + len).ok_or("cut Ogg page")?);
            body += len;
            if lace < 255 {
                match index {
                    0 if packet.starts_with(b"OpusHead") && packet.len() >= 12 => {
                        pre_skip = u64::from(u16::from_le_bytes([packet[10], packet[11]]));
                    }
                    0 => return Err("not an Opus file"),
                    1 => {}
                    _ => packets.push((packet_ms(&packet), packet.len())),
                }
                index += 1;
                packet.clear();
            }
        }
        if granule != u64::MAX {
            last_granule = last_granule.max(granule);
        }
        pos = body;
    }
    if packets.is_empty() {
        return Err("no audio in the file");
    }
    Ok(Audio {
        duration_secs: last_granule.saturating_sub(pre_skip) as f64 / 48_000.0,
        packets,
    })
}

/// Vencord's bins: `clamp(floor(duration * 10), min(32, samples), 256)` bins, each the average of
/// its share, then the same easing normalization; base64.
pub fn waveform(audio: &Audio) -> String {
    let total_ms: f64 = audio.packets.iter().map(|(ms, _)| ms).sum();
    let n = ((audio.duration_secs * 10.0).floor() as usize).clamp(audio.packets.len().min(32), 256);
    let mut sums = vec![(0.0f64, 0.0f64); n.max(1)];
    let mut at = 0.0;
    for &(ms, bytes) in &audio.packets {
        let bin = if total_ms > 0.0 {
            ((at / total_ms) * sums.len() as f64) as usize
        } else {
            0
        };
        let last = sums.len() - 1;
        let slot = &mut sums[bin.min(last)];
        slot.0 += bytes as f64;
        slot.1 += ms.max(1.0);
        at += ms;
    }
    let rate: Vec<f64> = sums
        .iter()
        .map(|(b, ms)| if *ms > 0.0 { b / ms } else { 0.0 })
        .collect();
    let peak = rate.iter().cloned().fold(0.0, f64::max);
    let mut bins: Vec<u8> = rate
        .iter()
        .map(|r| {
            if peak > 0.0 {
                (r / peak * 255.0) as u8
            } else {
                0
            }
        })
        .collect();
    let max = f64::from(bins.iter().copied().max().unwrap_or(0));
    if max > 0.0 {
        let ratio = 1.0 + (255.0 / max - 1.0) * (100.0 * (max / 255.0).powi(3)).min(1.0);
        for b in &mut bins {
            *b = (f64::from(*b) * ratio).min(255.0) as u8;
        }
    }
    base64(&bins)
}

/// Vencord's waveform from the samples themselves: the same bin count, each bin the root mean
/// square of its samples, then the same easing normalization; base64.
pub fn waveform_of(samples: &[f32]) -> String {
    let secs = samples.len() as f64 / f64::from(RATE);
    let n = ((secs * 10.0).floor() as usize)
        .clamp(samples.len().min(32), 256)
        .max(1);
    let per_bin = (samples.len() / n).max(1);
    let mut bins: Vec<u8> = (0..n)
        .map(|i| {
            let part = samples.get(i * per_bin..(i + 1) * per_bin).unwrap_or(&[]);
            let squares: f64 = part.iter().map(|s| f64::from(*s).powi(2)).sum();
            ((squares / per_bin as f64).sqrt() * 255.0).min(255.0) as u8
        })
        .collect();
    let max = f64::from(bins.iter().copied().max().unwrap_or(0));
    if max > 0.0 {
        let ratio = 1.0 + (255.0 / max - 1.0) * (100.0 * (max / 255.0).powi(3)).min(1.0);
        for b in &mut bins {
            *b = (f64::from(*b) * ratio).min(255.0) as u8;
        }
    }
    base64(&bins)
}

/// The take as an Ogg Opus file that plays back exactly these samples (the encoder's delay
/// flushed with silence and trimmed by the last page's granule position).
pub fn encode(samples: &[f32]) -> Result<Vec<u8>, String> {
    use opus_pure::{Application, MAX_PACKET_BYTES, OggOpusWriter, OpusEncoder, OpusHead};
    let fail = |e: opus_pure::Error| e.to_string();
    let rate = RATE as i32;
    let frame = (RATE / 50) as usize;
    let mut encoder = OpusEncoder::new(rate, 1, Application::Voip).map_err(fail)?;
    encoder.bitrate_bps = BITRATE;
    let head = OpusHead::for_encoder(&encoder, RATE);
    let ticks = (48_000 / RATE) as usize;
    let frames = (samples.len() + usize::from(head.pre_skip).div_ceil(ticks)).div_ceil(frame);
    let end = u64::from(head.pre_skip) + (samples.len() * ticks) as u64;
    let mut writer = OggOpusWriter::new(Vec::new(), head).map_err(fail)?;
    let mut packet = vec![0u8; MAX_PACKET_BYTES];
    let mut block = vec![0.0f32; frame];
    for i in 0..frames {
        let from = (i * frame).min(samples.len());
        let to = (from + frame).min(samples.len());
        block[..to - from].copy_from_slice(&samples[from..to]);
        block[to - from..].fill(0.0);
        let n = encoder.encode(&block, frame, &mut packet).map_err(fail)?;
        if i + 1 == frames {
            let left = end.saturating_sub(writer.granule().max(0) as u64);
            writer
                .write_packet_with_duration(&packet[..n], left as u32)
                .map_err(fail)?;
        } else {
            writer.write_packet(&packet[..n]).map_err(fail)?;
        }
    }
    writer.finish().map_err(fail)
}

/// `m:ss`.
fn clock(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn button(host: &dyn Host, id: &str, tone: ButtonTone) -> ModalButton {
    ModalButton::new(id, host.t(&format!("voice_messages-{id}"), &[])).tone(tone)
}

pub(crate) fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn send(host: &mut dyn Host, channel: u64, url: &str) -> String {
    let name = url
        .strip_prefix("https://")
        .and_then(|r| r.split(['/', '?']).next())
        .unwrap_or("");
    if name != CDN && name != MEDIA {
        return host.t("voice_messages-bad-url", &[]);
    }
    let data = match host.fetch("GET", url, None) {
        Ok(HostResponse {
            status: 200..=299,
            bytes: Some(b),
            ..
        }) => b,
        Ok(HostResponse { status, .. }) => {
            return host.t(
                "voice_messages-failed",
                &[("error", &format!("HTTP {status}"))],
            );
        }
        Err(e) => return host.t("voice_messages-failed", &[("error", &e)]),
    };
    let audio = match parse_ogg_opus(&data) {
        Ok(a) => a,
        Err(e) => return host.t("voice_messages-not-opus", &[("error", e)]),
    };
    let waveform = waveform(&audio);
    upload(host, channel, data, audio.duration_secs, waveform)
}

/// Post `data` (Ogg Opus) to `channel` as a voice message. Empty on success, else what failed.
fn upload(
    host: &mut dyn Host,
    channel: u64,
    data: Vec<u8>,
    duration_secs: f64,
    waveform: String,
) -> String {
    let mut attachment = Val::map();
    attachment.set("id", Val::Str("0".into()));
    attachment.set("filename", Val::Str(FILENAME.into()));
    attachment.set("waveform", Val::Str(waveform));
    attachment.set("duration_secs", Val::Float(duration_secs.max(0.1)));
    let mut payload = Val::map();
    payload.set("flags", Val::Int(VOICE_MESSAGE));
    payload.set("content", Val::Str(String::new()));
    payload.set("attachments", Val::List(vec![attachment]));
    let file = FilePart {
        filename: FILENAME.into(),
        content_type: "audio/ogg".into(),
        data,
    };
    match host.rest_files(
        "POST",
        &format!("/channels/{channel}/messages"),
        Some(&payload),
        &[file],
    ) {
        Ok(HostResponse {
            status: 200..=299, ..
        }) => String::new(),
        Ok(HostResponse { status, .. }) => host.t(
            "voice_messages-failed",
            &[("error", &format!("HTTP {status}"))],
        ),
        Err(e) => host.t("voice_messages-failed", &[("error", &e)]),
    }
}

fn is_logout(method: &str, route: &str) -> bool {
    method == "POST" && route.trim_matches('/') == "auth/logout"
}

impl Plugin for VoiceMessages {
    fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    fn wants(&self, event: &EventKind) -> bool {
        match event {
            EventKind::RestRequest { method, route } => {
                is_interaction(method, route) || is_logout(method, route)
            }
            EventKind::Dispatch { name } => *name == TIMER_EVENT,
            EventKind::Ui { name } => matches!(*name, "modal_action" | "modal_closed"),
            _ => false,
        }
    }

    fn on_event(&self, host: &mut dyn Host, event: Event<'_>) -> Verdict {
        match event {
            Event::RestRequest {
                method,
                route,
                body: Some(body),
            } if is_interaction(method, route) => {
                if let Some(inv) = invocation(body)
                    && inv.sub == SUB
                {
                    let answer = match (inv.channel_id, inv.get("url")) {
                        (Some(channel), Some(url)) => send(host, channel, url),
                        (Some(channel), None) => self.open(host, channel),
                        _ => host.t("voice_messages-bad-url", &[]),
                    };
                    *self.kept.lock() = Some(answer);
                }
            }
            Event::RestRequest { method, route, .. } if is_logout(method, route) => {
                let account = host.self_id();
                self.signed_out(host, account);
            }
            Event::Dispatch { name, payload, .. } if name == TIMER_EVENT => {
                if payload.str_at(&["d", "tag"]) == Some(TICK) {
                    self.tick(host);
                }
            }
            Event::Ui(UiEvent::ModalAction {
                modal: WINDOW,
                action,
            }) => self.action(host, action),
            // A window drawn again, or closed by its own button, is not the user leaving it.
            Event::Ui(UiEvent::ModalClosed {
                modal: WINDOW,
                reason,
            }) if !matches!(reason, CloseReason::Replaced | CloseReason::Button) => self.cancel(),
            _ => {}
        }
        Verdict::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Args;
    use crate::testutil::j;
    use std::collections::HashMap;

    /// One Ogg page holding `packets` (each under 255 bytes) with this granule position.
    fn page(granule: u64, packets: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"OggS".to_vec();
        out.extend([0, 0]);
        out.extend(granule.to_le_bytes());
        out.extend([0; 12]);
        out.push(packets.len() as u8);
        out.extend(packets.iter().map(|p| p.len() as u8));
        for p in packets {
            out.extend(p);
        }
        out
    }

    /// A 2-second Ogg Opus file: 100 packets of 20 ms, loud in the middle.
    fn ogg() -> Vec<u8> {
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 1, 0x38, 0x01, 0x80, 0xbb, 0, 0, 0, 0, 0]); // pre-skip 312
        let mut file = page(0, &[head]);
        file.extend(page(0, &[b"OpusTags........".to_vec()]));
        let audio: Vec<Vec<u8>> = (0..100)
            .map(|i| {
                // TOC 0xf8: config 31 (CELT, 20 ms), one frame.
                let size = if (40..60).contains(&i) { 120 } else { 20 };
                let mut p = vec![0xf8];
                p.resize(size, 0);
                p
            })
            .collect();
        for (n, chunk) in audio.chunks(50).enumerate() {
            file.extend(page(312 + (n as u64 + 1) * 48_000, chunk));
        }
        file
    }

    #[test]
    fn reads_duration_and_packets_of_ogg_opus() {
        let a = parse_ogg_opus(&ogg()).unwrap();
        assert_eq!(a.duration_secs, 2.0);
        assert_eq!(a.packets.len(), 100);
        assert_eq!(a.packets[0], (20.0, 20));
        assert_eq!(parse_ogg_opus(b"RIFF....").unwrap_err(), "cut Ogg page");
        assert_eq!(
            parse_ogg_opus(&page(0, &[b"Vorbis....".to_vec()])),
            Err("not an Opus file")
        );
        assert_eq!(packet_ms(&[0x18]), 60.0, "SILK 60 ms");
        assert_eq!(packet_ms(&[0xfb, 0x03]), 60.0, "CELT 20 ms x 3 frames");
    }

    #[test]
    fn waveform_has_vencords_bin_count_and_a_loud_middle() {
        let w = waveform(&parse_ogg_opus(&ogg()).unwrap());
        // 2 s gives 20, but Vencord takes at least 32 bins → 44 base64 characters.
        assert_eq!(w.len(), 44);
        let bins = decode64(&w);
        assert_eq!(bins.len(), 32);
        assert_eq!(bins[16], 255);
        assert!(bins[0] < bins[16] / 3, "{bins:?}");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }

    fn decode64(s: &str) -> Vec<u8> {
        const ABC: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let vals: Vec<u32> = s
            .bytes()
            .filter(|b| *b != b'=')
            .map(|b| ABC.find(b as char).unwrap() as u32)
            .collect();
        let mut out = Vec::new();
        for c in vals.chunks(4) {
            let n = c
                .iter()
                .enumerate()
                .fold(0, |n, (i, v)| n | v << (18 - 6 * i));
            for i in 0..c.len() - 1 {
                out.push((n >> (16 - 8 * i)) as u8);
            }
        }
        out
    }

    #[derive(Default)]
    struct Files {
        files: HashMap<String, Vec<u8>>,
        uploads: Vec<(String, Option<Val>, Vec<FilePart>)>,
        windows: Vec<Modal>,
        timers: usize,
        notes: Vec<String>,
        me: Option<u64>,
        closed: usize,
    }

    impl Host for Files {
        fn setting(&self, _: &str) -> Option<Val> {
            None
        }
        fn kv_get(&self, _: &str) -> Option<Val> {
            None
        }
        fn kv_set(&mut self, _: &str, _: Val) {}
        fn self_id(&self) -> Option<u64> {
            self.me
        }
        fn close_modal(&mut self, id: &str) {
            assert_eq!(id, WINDOW);
            self.closed += 1;
        }
        fn notify(&mut self, _: &str, body: &str) {
            self.notes.push(body.into());
        }
        fn log(&mut self, _: &str) {}
        fn t(&self, key: &str, args: &[(&str, &str)]) -> String {
            crate::testutil::tr("", key, args)
        }
        fn open_modal(&mut self, modal: Modal) -> Result<(), String> {
            self.windows.push(modal);
            Ok(())
        }
        fn schedule(&mut self, _: u64, tag: &str) -> Result<(), String> {
            assert_eq!(tag, TICK);
            self.timers += 1;
            Ok(())
        }
        fn emit_send(&mut self, _: i64, _: Val) {}
        fn guild_emojis(&self, _: u64) -> Vec<u64> {
            Vec::new()
        }
        fn channel_guild(&self, _: u64) -> Option<u64> {
            None
        }
        fn fetch(&mut self, _: &str, url: &str, _: Option<&Val>) -> Result<HostResponse, String> {
            let bytes = self.files.get(url).cloned();
            Ok({
                let mut r = HostResponse::new(if bytes.is_some() { 200 } else { 404 });
                r.bytes = bytes;
                r
            })
        }
        fn rest_files(
            &mut self,
            _: &str,
            route: &str,
            payload: Option<&Val>,
            files: &[FilePart],
        ) -> Result<HostResponse, String> {
            self.uploads
                .push((route.into(), payload.cloned(), files.to_vec()));
            Ok({
                let mut r = HostResponse::new(200);
                r.body = Some(Val::map());
                r
            })
        }
    }

    impl phoecord_core::ChainHost for Files {}

    /// The command; an empty `url` leaves the option out.
    fn run(p: &VoiceMessages, h: &mut Files, url: &str) -> String {
        let options = if url.is_empty() {
            String::new()
        } else {
            format!(r#"{{"type":3,"name":"url","value":"{url}"}}"#)
        };
        let mut body = j(&format!(
            r#"{{"type":2,"channel_id":"9","data":{{"name":"phoecord","options":[{{"type":1,"name":"voicemessage","options":[{options}]}}]}}}}"#
        ));
        p.on_event(
            h,
            Event::RestRequest {
                method: "POST",
                route: "/interactions",
                body: Some(&mut body),
            },
        );
        p.command().run(h, &Args { options: vec![] })
    }

    #[test]
    fn sends_a_voice_message_like_vencord() {
        let p = VoiceMessages::new();
        let url = "https://cdn.discordapp.com/attachments/1/2/hi.ogg";
        let mut h = Files::default();
        h.files.insert(url.into(), ogg());
        assert_eq!(run(&p, &mut h, url), "");
        let (route, payload, files) = &h.uploads[0];
        assert_eq!(route, "/channels/9/messages");
        let payload = payload.as_ref().unwrap();
        assert_eq!(payload.get("flags"), Some(&Val::Int(8192)));
        let a = &payload.get("attachments").unwrap().as_list()[0];
        assert_eq!(a.str_at(&["filename"]), Some("voice-message.ogg"));
        assert_eq!(a.get("duration_secs"), Some(&Val::Float(2.0)));
        assert_eq!(a.str_at(&["waveform"]).unwrap().len(), 44);
        assert_eq!(files[0].filename, "voice-message.ogg");
        assert_eq!(files[0].content_type, "audio/ogg");
    }

    #[test]
    fn refuses_other_hosts_and_other_files() {
        let p = VoiceMessages::new();
        let mut h = Files::default();
        assert!(run(&p, &mut h, "https://evil.example/a.ogg").contains("cdn.discordapp.com"));
        let url = "https://media.discordapp.net/a.mp3";
        h.files.insert(url.into(), b"ID3...".to_vec());
        assert!(run(&p, &mut h, url).contains("Ogg Opus"));
        assert!(run(&p, &mut h, "https://cdn.discordapp.com/none.ogg").contains("HTTP 404"));
        assert!(h.uploads.is_empty());
    }

    /// `secs` of a 440 Hz tone, loud in the middle third.
    fn tone(secs: f64) -> Vec<f32> {
        let n = (secs * f64::from(RATE)) as usize;
        (0..n)
            .map(|i| {
                let loud = if (n / 3..2 * n / 3).contains(&i) {
                    0.8
                } else {
                    0.05
                };
                let t = i as f32 / RATE as f32;
                loud * (t * 440.0 * std::f32::consts::TAU).sin()
            })
            .collect()
    }

    #[test]
    fn a_take_is_encoded_to_ogg_opus_of_its_own_length() {
        let ogg = encode(&tone(1.5)).unwrap();
        let audio = parse_ogg_opus(&ogg).unwrap();
        assert_eq!(audio.duration_secs, 1.5);
        assert!(audio.packets.iter().all(|(ms, _)| *ms == 20.0));
        // Speech settings: about BITRATE, far below the raw samples.
        assert!(
            ogg.len() < (1.5 * f64::from(BITRATE) / 8.0 * 2.0) as usize,
            "{}",
            ogg.len()
        );
        // Read back by the codec itself.
        let mut reader = opus_pure::OggOpusReader::new(std::io::Cursor::new(ogg)).unwrap();
        assert_eq!(reader.head().channel_count, 1);
        let mut read = 0;
        while reader.read_packet().unwrap().is_some() {
            read += 1;
        }
        assert_eq!(read, audio.packets.len());
    }

    #[test]
    fn the_waveform_of_a_take_is_vencords_rms() {
        let w = decode64(&waveform_of(&tone(4.0)));
        assert_eq!(w.len(), 40, "4 s: 40 bins");
        assert_eq!(w.iter().copied().max(), Some(255));
        assert!(w[20] > 200 && w[0] < w[20] / 4, "{w:?}");
        assert_eq!(decode64(&waveform_of(&[0.0; 100])), vec![0; 32]);
        assert_eq!(clock(61_999), "1:01");
    }

    #[derive(Default)]
    struct Mic {
        on: std::sync::atomic::AtomicBool,
        starts: std::sync::atomic::AtomicUsize,
        stops: std::sync::atomic::AtomicUsize,
        ms: std::sync::atomic::AtomicU64,
        /// The device gave nothing.
        silent: std::sync::atomic::AtomicBool,
    }

    impl Microphone for Mic {
        fn start(&self) -> Result<(), String> {
            use std::sync::atomic::Ordering::SeqCst;
            self.on.store(true, SeqCst);
            self.starts.fetch_add(1, SeqCst);
            Ok(())
        }
        fn recorded_ms(&self) -> u64 {
            self.ms.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn stop(&self) -> Vec<f32> {
            use std::sync::atomic::Ordering::SeqCst;
            self.stops.fetch_add(1, SeqCst);
            if self.on.swap(false, SeqCst) && !self.silent.load(SeqCst) {
                tone(1.0)
            } else {
                Vec::new()
            }
        }
    }

    fn ui(p: &VoiceMessages, h: &mut Files, event: UiEvent<'_>) {
        assert!(p.wants(&EventKind::Ui { name: event.name() }));
        p.on_event(h, Event::Ui(event));
    }

    fn click(p: &VoiceMessages, h: &mut Files, action: &str) {
        ui(
            p,
            h,
            UiEvent::ModalAction {
                modal: WINDOW,
                action,
            },
        );
    }

    fn last(h: &Files) -> (String, Vec<String>) {
        let w = h.windows.last().unwrap();
        let text = match &w.body[0] {
            phoecord_core::ModalItem::Text(t) => t.clone(),
            other => panic!("{other:?}"),
        };
        (text, w.buttons.iter().map(|b| b.id.clone()).collect())
    }

    #[test]
    fn the_window_records_and_sends_a_voice_message() {
        use std::sync::atomic::Ordering::SeqCst;
        let mic = Arc::new(Mic::default());
        let p = VoiceMessages::with_microphone(mic.clone());
        let mut h = Files::default();
        assert!(run(&p, &mut h, "").contains("recording window"));
        assert_eq!(last(&h).1, ["record", "cancel"]);
        click(&p, &mut h, "record");
        assert!(mic.on.load(SeqCst));
        assert_eq!(
            last(&h),
            (
                "Recording… 0:00".into(),
                vec!["stop".into(), "cancel".into()]
            )
        );
        // The timer shows the time; Opening the window again replaces it, which is not a cancel.
        mic.ms.store(2_500, SeqCst);
        let mut timer = j(r#"{"op":0,"t":"PHOECORD_TIMER","d":{"tag":"tick"}}"#);
        assert!(p.wants(&EventKind::Dispatch { name: TIMER_EVENT }));
        p.on_event(
            &mut h,
            Event::Dispatch {
                name: TIMER_EVENT,
                payload: &mut timer,
                extra: &mut Vec::new(),
            },
        );
        assert_eq!(last(&h).0, "Recording… 0:02");
        assert_eq!(h.timers, 2);
        ui(
            &p,
            &mut h,
            UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Replaced,
            },
        );
        click(&p, &mut h, "stop");
        assert_eq!(
            last(&h),
            (
                "Recorded 0:01. Send it to this channel?".into(),
                vec!["send".into(), "again".into(), "cancel".into()]
            )
        );
        click(&p, &mut h, "send");
        ui(
            &p,
            &mut h,
            UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Button,
            },
        );
        let (route, payload, files) = &h.uploads[0];
        assert_eq!(route, "/channels/9/messages");
        let payload = payload.as_ref().unwrap();
        assert_eq!(payload.get("flags"), Some(&Val::Int(8192)));
        let a = &payload.get("attachments").unwrap().as_list()[0];
        assert_eq!(a.get("duration_secs"), Some(&Val::Float(1.0)));
        assert_eq!(a.str_at(&["waveform"]).unwrap().len(), 44, "1 s: 32 bins");
        assert_eq!(parse_ogg_opus(&files[0].data).unwrap().duration_secs, 1.0);
        assert!(h.notes.is_empty(), "{:?}", h.notes);
        // Sent once: the window is gone.
        click(&p, &mut h, "send");
        assert_eq!(h.uploads.len(), 1);
    }

    #[test]
    fn escape_throws_the_take_away_and_no_microphone_is_said() {
        use std::sync::atomic::Ordering::SeqCst;
        let mic = Arc::new(Mic::default());
        let p = VoiceMessages::with_microphone(mic.clone());
        let mut h = Files::default();
        run(&p, &mut h, "");
        click(&p, &mut h, "record");
        ui(
            &p,
            &mut h,
            UiEvent::ModalClosed {
                modal: WINDOW,
                reason: CloseReason::Escape,
            },
        );
        assert!(!mic.on.load(SeqCst));
        assert_eq!(mic.stops.load(SeqCst), 1);
        click(&p, &mut h, "stop");
        assert!(h.uploads.is_empty());
        // A click from an earlier step does nothing.
        run(&p, &mut h, "");
        click(&p, &mut h, "stop");
        assert!(h.notes.is_empty());
        // Nothing recorded: said, and back to the start.
        mic.silent.store(true, SeqCst);
        click(&p, &mut h, "record");
        click(&p, &mut h, "stop");
        assert_eq!(h.notes, ["Could not record: nothing was recorded"]);
        assert_eq!(last(&h).1, ["record", "cancel"]);
        // The proxy lends no microphone.
        let p = VoiceMessages::new();
        assert!(run(&p, &mut Files::default(), "").contains("inside Phoenix"));
    }

    #[test]
    fn a_late_click_on_send_does_not_leave_the_microphone_on() {
        use std::sync::atomic::Ordering::SeqCst;
        let mic = Arc::new(Mic::default());
        let p = VoiceMessages::with_microphone(mic.clone());
        let mut h = Files::default();
        run(&p, &mut h, "");
        for action in ["record", "stop", "again", "send"] {
            click(&p, &mut h, action);
        }
        assert!(h.uploads.is_empty() && mic.on.load(SeqCst));
        click(&p, &mut h, "cancel");
        assert!(!mic.on.load(SeqCst));
    }

    #[test]
    fn signing_out_of_the_recording_account_stops_the_microphone() {
        use std::sync::atomic::Ordering::SeqCst;
        let mic = Arc::new(Mic::default());
        let p = VoiceMessages::with_microphone(mic.clone());
        let mut h = Files {
            me: Some(7),
            ..Files::default()
        };
        run(&p, &mut h, "");
        click(&p, &mut h, "record");
        let sign_out = |h: &mut Files, account| {
            let (method, route) = ("POST", "/auth/logout");
            assert!(p.wants(&EventKind::RestRequest { method, route }));
            h.me = Some(account);
            let body = None;
            p.on_event(
                h,
                Event::RestRequest {
                    method,
                    route,
                    body,
                },
            );
        };
        sign_out(&mut h, 8);
        assert!(mic.on.load(SeqCst), "the other account's");
        sign_out(&mut h, 7);
        assert!(!mic.on.load(SeqCst));
        assert_eq!((h.closed, h.uploads.len()), (1, 0));
    }
}
