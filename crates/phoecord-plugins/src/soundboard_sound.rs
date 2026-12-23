//! SoundboardToVoice's decoder (P.72): a soundboard file as Discord's CDN gives it, MP3 or Ogg
//! (Vorbis or Opus), to stereo samples at 48 kHz, the voice engine's rate. CustomSounds reads the
//! user's own files with it, WAV too, within [`Limits`] of its own.
//!
//! It runs where the click is handled, never on the audio thread. The file is not trusted: its
//! size and length are bounded ([`MAX_BYTES`], [`MAX_FRAMES`]), and what cannot be read is an
//! error text.

use opus_pure::{MAX_PACKET_SAMPLES, OggOpusReader, Trim};
use std::io::Cursor;
use symphonia::core::{
    audio::{AudioBufferRef, SampleBuffer},
    codecs::{CODEC_TYPE_NULL, DecoderOptions},
    errors::Error,
    formats::FormatOptions,
    io::MediaSourceStream,
    meta::MetadataOptions,
    probe::Hint,
};

/// The rate of the samples.
pub const RATE: u32 = 48_000;
/// The largest file read. Discord takes sounds up to 512 KB.
pub const MAX_BYTES: usize = 2 << 20;
/// The longest sound, in samples of each side: 6 seconds. Discord takes up to 5.2.
pub const MAX_FRAMES: usize = 6 * RATE as usize;

/// Rates a file may have.
const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;

/// What a file may have at most.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub bytes: usize,
    /// Samples of each side at [`RATE`].
    pub frames: usize,
}

/// A soundboard sound's.
const SOUNDBOARD: Limits = Limits {
    bytes: MAX_BYTES,
    frames: MAX_FRAMES,
};

/// Decodes the soundboard file `file`: left and right, from -1 to 1, at [`RATE`].
pub fn decode(file: &[u8]) -> Result<Vec<[f32; 2]>, String> {
    decode_within(file, SOUNDBOARD)
}

/// [`decode`] for a file within `limits`.
pub fn decode_within(file: &[u8], limits: Limits) -> Result<Vec<[f32; 2]>, String> {
    let max = limits.frames;
    if file.len() > limits.bytes {
        return Err(format!("the file has {} bytes", file.len()));
    }
    // An Ogg file's first page holds the codec's name.
    let opus = file.starts_with(b"OggS")
        && file[..file.len().min(64)]
            .windows(8)
            .any(|w| w == b"OpusHead");
    let (samples, rate) = if opus {
        (decode_opus(file, max)?, RATE)
    } else {
        decode_other(file, max)?
    };
    if samples.is_empty() {
        return Err("the file has no sound".into());
    }
    let samples = resample(&samples, rate)?;
    if samples.len() > max {
        return Err(too_long(max));
    }
    Ok(samples
        .into_iter()
        .map(|frame| {
            frame.map(|s| {
                if s.is_finite() {
                    s.clamp(-1.0, 1.0)
                } else {
                    0.0
                }
            })
        })
        .collect())
}

fn too_long(max: usize) -> String {
    format!("the sound is over {} seconds", max / RATE as usize)
}

/// Left and right of interleaved `samples`: one channel is both, of more than two the first two.
fn stereo(samples: &[f32], channels: usize, out: &mut Vec<[f32; 2]>) {
    out.extend(
        samples
            .chunks_exact(channels.max(1))
            .map(|frame| [frame[0], *frame.get(1).unwrap_or(&frame[0])]),
    );
}

fn decode_opus(file: &[u8], max: usize) -> Result<Vec<[f32; 2]>, String> {
    let text = |e: opus_pure::Error| e.to_string();
    let mut reader = OggOpusReader::new(Cursor::new(file)).map_err(text)?;
    let head = reader.head().clone();
    let channels = usize::from(head.channel_count);
    let mut decoder = head.decoder(RATE as i32).map_err(text)?;
    let mut trim = Trim::new(&head, RATE as i32, channels).map_err(text)?;
    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut out = Vec::new();
    while let Some(packet) = reader.read_packet().map_err(text)? {
        let n = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut block)
            .map_err(text)?;
        stereo(
            trim.keep(&packet, &block[..n * channels]),
            channels,
            &mut out,
        );
        if out.len() > max {
            return Err(too_long(max));
        }
    }
    Ok(out)
}

/// MP3, WAV and Ogg Vorbis: the samples and their rate.
fn decode_other(file: &[u8], max: usize) -> Result<(Vec<[f32; 2]>, u32), String> {
    let source = MediaSourceStream::new(Box::new(Cursor::new(file.to_vec())), Default::default());
    let mut format = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            source,
            &FormatOptions {
                enable_gapless: true,
                ..Default::default()
            },
            &MetadataOptions::default(),
        )
        .map_err(|e| e.to_string())?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("the file has no sound")?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let mut rate = None;
    let mut last_error = None;
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            // The end of the file is an I/O error here.
            Err(Error::IoError(_) | Error::ResetRequired) => break,
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded: AudioBufferRef<'_> = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // One broken packet is skipped, as players do.
            Err(e @ (Error::DecodeError(_) | Error::IoError(_))) => {
                last_error = Some(e.to_string());
                continue;
            }
            Err(e) => return Err(e.to_string()),
        };
        let spec = *decoded.spec();
        if !RATES.contains(&spec.rate) || *rate.get_or_insert(spec.rate) != spec.rate {
            return Err(format!("the sound has a rate of {} Hz", spec.rate));
        }
        let mut samples = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        samples.copy_interleaved_ref(decoded);
        stereo(samples.samples(), spec.channels.count(), &mut out);
        if out.len() as u64 * u64::from(RATE) > (max as u64 + 1) * u64::from(spec.rate) {
            return Err(too_long(max));
        }
    }
    match (rate, last_error) {
        (Some(rate), _) => Ok((out, rate)),
        (None, Some(e)) => Err(e),
        (None, None) => Err("the file has no sound".into()),
    }
}

/// `samples` at [`RATE`] instead of `rate`: a windowed sinc, so the tones above what the lower of
/// the two rates holds are left out instead of folding back.
fn resample(samples: &[[f32; 2]], rate: u32) -> Result<Vec<[f32; 2]>, String> {
    if rate == RATE {
        return Ok(samples.to_vec());
    }
    if !RATES.contains(&rate) {
        return Err(format!("the sound has a rate of {rate} Hz"));
    }
    let common = gcd(rate, RATE);
    // One step of the output is `step / phases` samples of the input.
    let (phases, step) = ((RATE / common) as usize, (rate / common) as usize);
    let cutoff = (f64::from(RATE) / f64::from(rate)).min(1.0);
    let half = (16.0 / cutoff).ceil() as isize;
    let taps = 2 * half as usize;
    let mut weights = vec![0.0f32; phases * taps];
    for (phase, row) in weights.chunks_exact_mut(taps).enumerate() {
        let fraction = phase as f64 / phases as f64;
        let mut sum = 0.0;
        let exact: Vec<f64> = (0..taps)
            .map(|k| {
                let x = (k as isize - half + 1) as f64 - fraction;
                let window = (std::f64::consts::FRAC_PI_2 * x / half as f64)
                    .cos()
                    .powi(2);
                let w = sinc(x * cutoff) * window;
                sum += w;
                w
            })
            .collect();
        for (w, exact) in row.iter_mut().zip(exact) {
            *w = (exact / sum) as f32;
        }
    }
    let len = (samples.len() as u64 * phases as u64).div_ceil(step as u64) as usize;
    Ok((0..len)
        .map(|n| {
            let at = n * step;
            let first = (at / phases) as isize - half + 1;
            let row = &weights[(at % phases) * taps..][..taps];
            let mut sum = [0.0f32; 2];
            for (k, w) in row.iter().enumerate() {
                if let Some(frame) = usize::try_from(first + k as isize)
                    .ok()
                    .and_then(|i| samples.get(i))
                {
                    sum[0] += w * frame[0];
                    sum[1] += w * frame[1];
                }
            }
            sum
        })
        .collect())
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let x = x * std::f64::consts::PI;
        x.sin() / x
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quarter second each, made with ffmpeg: 440 Hz at half volume on the left, 880 Hz at a
    /// quarter on the right (the mono one: 440 Hz at half volume).
    const MP3_44: &[u8] = include_bytes!("../tests/data/soundboard-44100-stereo.mp3");
    const MP3_MONO: &[u8] = include_bytes!("../tests/data/soundboard-22050-mono.mp3");
    const VORBIS: &[u8] = include_bytes!("../tests/data/soundboard-44100-stereo-vorbis.ogg");
    const OPUS: &[u8] = include_bytes!("../tests/data/soundboard-48000-stereo-opus.ogg");

    /// How much of `hz` is in the middle of a side, as an amplitude.
    fn tone(samples: &[[f32; 2]], side: usize, hz: f64) -> f64 {
        // 4800 samples hold whole periods of the tones.
        let from = samples.len() / 2 - 2400;
        let (mut re, mut im) = (0.0, 0.0);
        for (i, frame) in samples[from..from + 4800].iter().enumerate() {
            let a = std::f64::consts::TAU * hz * i as f64 / f64::from(RATE);
            re += f64::from(frame[side]) * a.cos();
            im += f64::from(frame[side]) * a.sin();
        }
        (re * re + im * im).sqrt() / 2400.0
    }

    fn check(name: &str, file: &[u8], right: (f64, f64)) {
        let samples = decode(file).unwrap_or_else(|e| panic!("{name}: {e}"));
        let ms = samples.len() * 1000 / RATE as usize;
        assert!((240..=330).contains(&ms), "{name}: {ms} ms");
        let left = tone(&samples, 0, 440.0);
        assert!((left - 0.5).abs() < 0.05, "{name}: left {left}");
        let r = tone(&samples, 1, right.0);
        assert!((r - right.1).abs() < 0.05, "{name}: right {r}");
    }

    #[test]
    fn mp3_vorbis_and_opus_become_stereo_at_48_khz() {
        check("mp3", MP3_44, (880.0, 0.25));
        check("mono mp3", MP3_MONO, (440.0, 0.5));
        check("vorbis", VORBIS, (880.0, 0.25));
        check("opus", OPUS, (880.0, 0.25));
        // The channels are not mixed.
        assert!(tone(&decode(VORBIS).unwrap(), 0, 880.0) < 0.02);
    }

    /// A 16-bit stereo WAV of `ms` milliseconds.
    fn wav(ms: u32) -> Vec<u8> {
        let data = 48 * ms * 4;
        let mut file = b"RIFF".to_vec();
        file.extend((36 + data).to_le_bytes());
        file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
        file.extend(RATE.to_le_bytes());
        file.extend((RATE * 4).to_le_bytes());
        file.extend(b"\x04\0\x10\0data");
        file.extend(data.to_le_bytes());
        for _ in 0..48 * ms {
            file.extend(16384i16.to_le_bytes());
            file.extend((-8192i16).to_le_bytes());
        }
        file
    }

    #[test]
    fn a_wav_is_read_and_each_reader_has_its_own_limit() {
        let samples = decode(&wav(100)).unwrap();
        assert_eq!(samples.len(), 4800);
        assert_eq!(samples[2000], [0.5, -0.25]);
        let short = Limits {
            bytes: MAX_BYTES,
            frames: 4000,
        };
        assert_eq!(decode_within(&wav(100), short).err(), Some(too_long(4000)));
        let small = Limits {
            bytes: 1000,
            frames: MAX_FRAMES,
        };
        assert!(decode_within(&wav(100), small).is_err());
    }

    #[test]
    fn what_is_no_sound_is_an_error() {
        for file in [
            &b""[..],
            b"OggS",
            b"not a sound at all, but a page of text",
            br#"{"message": "404: Not Found"}"#,
            &[0xFF; 4096],
            &OPUS[..40],
            &VORBIS[..100],
        ] {
            assert!(decode(file).is_err());
        }
        assert!(
            decode(&vec![0; MAX_BYTES + 1])
                .unwrap_err()
                .contains("bytes")
        );
    }

    #[test]
    fn damaged_files_are_an_error_or_a_sound_within_bounds() {
        for file in [MP3_44, MP3_MONO, VORBIS, OPUS] {
            for i in 0..60 {
                let mut broken = file.to_vec();
                let at = (i * 7919 + 13) % broken.len();
                broken[at] ^= 0x55;
                let cut = if i % 3 == 0 { at.max(1) } else { broken.len() };
                if let Ok(samples) = decode(&broken[..cut]) {
                    assert!(samples.len() <= MAX_FRAMES);
                    assert!(samples.iter().flatten().all(|s| (-1.0..=1.0).contains(s)));
                }
            }
        }
    }

    #[test]
    fn a_long_sound_is_refused() {
        // MP3 frames stand alone, so the file again and again is one long sound, once the first
        // frame no longer says how many there are.
        let mut once = MP3_44.to_vec();
        for tag in [&b"Info"[..], b"Xing"] {
            if let Some(at) = once.windows(4).position(|w| w == tag) {
                once[at..at + 4].fill(0);
            }
        }
        let long = once.repeat(40);
        assert_eq!(decode(&long).err(), Some(too_long(MAX_FRAMES)));
    }

    #[test]
    fn the_resampler_keeps_level_and_length() {
        for rate in [
            8_000, 11_025, 22_050, 32_000, 44_100, 48_000, 96_000, 44_101,
        ] {
            let flat = vec![[0.5, -0.25]; rate as usize / 4];
            let out = resample(&flat, rate).unwrap();
            assert!(out.len().abs_diff(RATE as usize / 4) <= 6, "{rate}");
            let middle = out[out.len() / 2];
            assert!((middle[0] - 0.5).abs() < 1e-3 && (middle[1] + 0.25).abs() < 1e-3);
        }
        // 30 kHz does not fit in 48 kHz: it must be gone, not folded to 18 kHz.
        let high: Vec<[f32; 2]> = (0..24_000)
            .map(|i| [(std::f32::consts::TAU * 30_000.0 * i as f32 / 96_000.0).sin(); 2])
            .collect();
        let out = resample(&high, 96_000).unwrap();
        assert!(tone(&out, 0, 18_000.0) < 0.01);
        assert!(resample(&high, 1).is_err());
    }
}
