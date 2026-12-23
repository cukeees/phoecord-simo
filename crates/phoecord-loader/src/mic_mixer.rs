//! SoundboardToVoice's mixer (P.72): sounds added to the microphone's block on the engine's audio
//! thread ([`crate::hooks::mic_block`] calls it there).
//!
//! **What the audio thread may not do**, and does not here: wait, lock, allocate, free, panic,
//! log. The sounds sit in [`VOICES`] slots whose buffers are allocated once, when the plugin is
//! put in. A slot has one owner at a time, by its state, taken with one compare-exchange; whoever
//! does not get it goes on without it:
//!
//! ```text
//! FREE -> FILLING (a click writes the samples) -> READY <-> MIXING (one block) -> FREE
//! ```
//!
//! Between two blocks a playing sound is `READY`, so a click or a stop can take it back even when
//! the engine never asks for another block. The samples are atomics, 16-bit stereo in one word:
//! no `unsafe` here at all.
//!
//! **The rules.** They all lean to leaving the microphone alone:
//!
//! - A block that is not 1 to 8 channels of 480 frames is not touched.
//! - Muted: nothing is added, and every sound is dropped, so none goes on after unmuting.
//! - Gate open (you are speaking, or hold the push-to-talk key): your voice and the sound.
//! - Gate closed: only the sound, and the caller says the gate is open. Your microphone, which
//!   Discord was not sending, is still not sent.
//! - The sum is clamped to -1 to 1.
//! - A sound that waited over [`STALE_MS`] for a block (you left the call) is dropped, not played
//!   in the next one.

use phoecord_plugins::soundboard_to_voice::{MAX_FRAMES, Mic, Refused, VoiceMixer};
use phoecord_sigs::mic_block::{FRAMES, MAX_CHANNELS};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// Sounds that play at once.
pub const VOICES: usize = 4;
/// Longer than this without a block and a sound is dropped.
pub const STALE_MS: u64 = 500;
/// The loudest a sound is made.
const MAX_GAIN: f32 = 2.0;

const FREE: u8 = 0;
const FILLING: u8 = 1;
const READY: u8 = 2;
const MIXING: u8 = 3;

struct Slot {
    state: AtomicU8,
    /// Frames in `samples`, and the next one to play.
    len: AtomicUsize,
    at: AtomicUsize,
    /// `f32` bits.
    gain: AtomicU32,
    /// When it was put in or last played.
    seen_ms: AtomicU64,
    /// The microphone it plays into, once it started; 0 before.
    owner: AtomicUsize,
    /// Left in the low half, right in the high one.
    samples: Box<[AtomicU32]>,
}

impl Slot {
    fn new(frames: usize) -> Slot {
        Slot {
            state: AtomicU8::new(FREE),
            len: AtomicUsize::new(0),
            at: AtomicUsize::new(0),
            gain: AtomicU32::new(0),
            seen_ms: AtomicU64::new(0),
            owner: AtomicUsize::new(0),
            samples: (0..frames).map(|_| AtomicU32::new(0)).collect(),
        }
    }

    fn take(&self, from: u8, to: u8) -> bool {
        self.state
            .compare_exchange(from, to, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    fn give(&self, to: u8) {
        self.state.store(to, Ordering::Release);
    }
}

/// The part of a slot one block plays.
#[derive(Clone, Copy)]
struct Playing<'a> {
    slot: &'a Slot,
    at: usize,
    len: usize,
    gain: f32,
}

pub struct Mixer {
    slots: [Slot; VOICES],
    /// Whether the detour is in: without it nobody will ask for a block.
    installed: AtomicBool,
    /// The last block, and whether the microphone was muted then.
    block_ms: AtomicU64,
    muted: AtomicBool,
    now_ms: fn() -> u64,
}

impl Mixer {
    /// `now_ms` is a clock that only goes forward and may be read on the audio thread.
    pub fn new(now_ms: fn() -> u64) -> Mixer {
        Mixer::with_frames(now_ms, MAX_FRAMES)
    }

    fn with_frames(now_ms: fn() -> u64, frames: usize) -> Mixer {
        Mixer {
            slots: std::array::from_fn(|_| Slot::new(frames)),
            installed: AtomicBool::new(false),
            block_ms: AtomicU64::new(0),
            muted: AtomicBool::new(false),
            now_ms,
        }
    }

    /// The detour is in.
    pub fn installed(&self) {
        self.installed.store(true, Ordering::Release);
    }

    /// Adds the sounds to one block of the microphone `mic`, 480 frames of interleaved samples.
    /// `open` is whether the engine sends the block as it is. `true`: a sound is in the block and
    /// it must be sent; `false`: the block is as it was.
    ///
    /// Runs on the audio thread.
    pub fn mix(&self, mic: usize, muted: bool, open: bool, block: &mut [f32]) -> bool {
        let now = (self.now_ms)();
        self.muted.store(muted, Ordering::Relaxed);
        self.block_ms.store(now, Ordering::Relaxed);
        if muted {
            for slot in &self.slots {
                if slot.take(READY, FILLING) {
                    slot.give(FREE);
                }
            }
            return false;
        }
        let channels = block.len() / FRAMES;
        if !block.len().is_multiple_of(FRAMES) || !(1..=MAX_CHANNELS).contains(&channels) {
            return false;
        }
        let mut playing: [Option<Playing<'_>>; VOICES] = [None; VOICES];
        let mut any = false;
        for (slot, playing) in self.slots.iter().zip(&mut playing) {
            *playing = Self::start(slot, mic, now);
            any |= playing.is_some();
        }
        if !any {
            return false;
        }
        for (i, frame) in block.chunks_exact_mut(channels).enumerate() {
            let [mut left, mut right] = [0.0f32; 2];
            for p in playing.iter().flatten() {
                if p.at + i < p.len
                    && let Some(word) = p.slot.samples.get(p.at + i)
                {
                    let [l, r] = unpack(word.load(Ordering::Relaxed));
                    left += l * p.gain;
                    right += r * p.gain;
                }
            }
            let one = channels == 1;
            for (c, sample) in frame.iter_mut().enumerate() {
                let sound = match c {
                    0 if one => (left + right) / 2.0,
                    0 => left,
                    1 => right,
                    // A microphone of more than two channels gets the sound in the first two.
                    _ => 0.0,
                };
                let voice = if open { *sample } else { 0.0 };
                let sum = voice + sound;
                if sum.is_finite() {
                    *sample = sum.clamp(-1.0, 1.0);
                }
            }
        }
        for p in playing.iter().flatten() {
            let at = p.at + FRAMES;
            if at < p.len {
                p.slot.at.store(at, Ordering::Relaxed);
                p.slot.seen_ms.store(now, Ordering::Relaxed);
                p.slot.give(READY);
            } else {
                p.slot.give(FREE);
            }
        }
        true
    }

    /// Takes a waiting sound for one block of the microphone `mic`; it goes back in
    /// [`Mixer::mix`].
    fn start(slot: &Slot, mic: usize, now: u64) -> Option<Playing<'_>> {
        if !slot.take(READY, MIXING) {
            return None;
        }
        if now.saturating_sub(slot.seen_ms.load(Ordering::Relaxed)) > STALE_MS {
            slot.give(FREE);
            return None;
        }
        // One sound plays into one microphone: a second one the engine runs at the same time
        // would take every other piece of it.
        match slot.owner.load(Ordering::Relaxed) {
            0 => slot.owner.store(mic, Ordering::Relaxed),
            owner if owner != mic => {
                slot.give(READY);
                return None;
            }
            _ => {}
        }
        Some(Playing {
            slot,
            at: slot.at.load(Ordering::Relaxed),
            len: slot.len.load(Ordering::Relaxed),
            gain: f32::from_bits(slot.gain.load(Ordering::Relaxed)),
        })
    }

    /// A slot to write to: a free one, else one whose sound waited too long.
    fn room(&self, now: u64) -> Option<&Slot> {
        self.slots
            .iter()
            .find(|slot| slot.take(FREE, FILLING))
            .or_else(|| {
                self.slots.iter().find(|slot| {
                    if !slot.take(READY, FILLING) {
                        return false;
                    }
                    let stale = now.saturating_sub(slot.seen_ms.load(Ordering::Relaxed)) > STALE_MS;
                    if !stale {
                        slot.give(READY);
                    }
                    stale
                })
            })
    }
}

impl VoiceMixer for Mixer {
    fn microphone(&self) -> Mic {
        if !self.installed.load(Ordering::Acquire) {
            return Mic::OutOfReach;
        }
        let last = self.block_ms.load(Ordering::Relaxed);
        if last == 0 || (self.now_ms)().saturating_sub(last) > STALE_MS {
            Mic::Silent
        } else if self.muted.load(Ordering::Relaxed) {
            Mic::Muted
        } else {
            Mic::Live
        }
    }

    fn play(&self, sound: &[[f32; 2]], gain: f32) -> Result<(), Refused> {
        match self.microphone() {
            Mic::Live => {}
            mic => return Err(Refused::Microphone(mic)),
        }
        let gain = if gain.is_finite() {
            gain.clamp(0.0, MAX_GAIN)
        } else {
            1.0
        };
        let now = (self.now_ms)();
        let slot = self.room(now).ok_or(Refused::Full)?;
        // As much as fits; the plugin refuses longer files.
        for (word, frame) in slot.samples.iter().zip(sound) {
            word.store(pack(*frame), Ordering::Relaxed);
        }
        let len = sound.len().min(slot.samples.len());
        slot.len.store(len, Ordering::Relaxed);
        slot.at.store(0, Ordering::Relaxed);
        slot.gain.store(gain.to_bits(), Ordering::Relaxed);
        slot.seen_ms.store(now, Ordering::Relaxed);
        slot.owner.store(0, Ordering::Relaxed);
        slot.give(if len == 0 { FREE } else { READY });
        Ok(())
    }

    fn stop(&self) {
        for slot in &self.slots {
            // `MIXING` lasts microseconds; a block that takes longer keeps its sound.
            for _ in 0..1000 {
                if slot.take(READY, FILLING) {
                    slot.give(FREE);
                }
                if slot.state.load(Ordering::Relaxed) != MIXING {
                    break;
                }
                std::thread::yield_now();
            }
        }
    }
}

fn pack([left, right]: [f32; 2]) -> u32 {
    // `as` saturates, and makes 0 of what is no number.
    let word = |v: f32| u32::from((v * 32767.0).clamp(-32767.0, 32767.0) as i16 as u16);
    word(left) | word(right) << 16
}

fn unpack(word: u32) -> [f32; 2] {
    let half = |v: u32| f32::from(v as u16 as i16) / 32767.0;
    [half(word), half(word >> 16)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local!(static NOW: Cell<u64> = const { Cell::new(1000) });

    fn now() -> u64 {
        NOW.get()
    }

    fn tick() {
        NOW.set(NOW.get() + 10);
    }

    const MIC: usize = 0x1000;

    /// A mixer whose microphone runs, unmuted.
    fn live() -> Mixer {
        let mixer = Mixer::with_frames(now, 4 * FRAMES);
        mixer.installed();
        assert!(!mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
        mixer
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn with_no_sound_the_block_is_untouched_bit_for_bit() {
        let mixer = live();
        for channels in 1..=MAX_CHANNELS {
            for open in [false, true] {
                let mut block: Vec<f32> = (0..FRAMES * channels)
                    .map(|i| match i % 5 {
                        0 => f32::NAN,
                        1 => 7.5,
                        2 => -0.0,
                        _ => i as f32 / 9000.0,
                    })
                    .collect();
                let before: Vec<u32> = block.iter().map(|s| s.to_bits()).collect();
                assert!(!mixer.mix(MIC, false, open, &mut block));
                let after: Vec<u32> = block.iter().map(|s| s.to_bits()).collect();
                assert_eq!(before, after);
            }
        }
    }

    #[test]
    fn an_open_gate_sends_voice_and_sound() {
        let mixer = live();
        mixer.play(&vec![[0.25, -0.25]; FRAMES + 100], 1.0).unwrap();
        let mut block = vec![0.5; 2 * FRAMES];
        assert!(mixer.mix(MIC, false, true, &mut block));
        assert!(
            block
                .chunks(2)
                .all(|f| near(f[0], 0.75) && near(f[1], 0.25))
        );
        // The sound ends 100 frames into the next block; the voice goes on alone.
        tick();
        let mut block = vec![0.5; 2 * FRAMES];
        assert!(mixer.mix(MIC, false, true, &mut block));
        assert!(near(block[2 * 99], 0.75) && block[2 * 100] == 0.5);
        assert!(block[200..].iter().all(|&s| s == 0.5));
        tick();
        assert!(!mixer.mix(MIC, false, true, &mut block));
    }

    #[test]
    fn a_closed_gate_sends_the_sound_without_the_microphone() {
        let mixer = live();
        mixer.play(&vec![[0.5, 0.5]; 100], 1.0).unwrap();
        let mut block = vec![0.9; FRAMES];
        assert!(mixer.mix(MIC, false, false, &mut block));
        assert!(block[..100].iter().all(|&s| near(s, 0.5)));
        assert!(
            block[100..].iter().all(|&s| s == 0.0),
            "the microphone leaked"
        );
        // Nothing left to play: the engine's closed gate stands, the block is its own again.
        tick();
        let mut block = vec![0.9; FRAMES];
        assert!(!mixer.mix(MIC, false, false, &mut block));
        assert!(block.iter().all(|&s| s == 0.9));
    }

    #[test]
    fn muted_adds_nothing_and_drops_the_sounds() {
        let mixer = live();
        mixer.play(&vec![[0.5, 0.5]; 4 * FRAMES], 1.0).unwrap();
        let mut block = vec![0.3; FRAMES];
        assert!(mixer.mix(MIC, false, true, &mut block));
        tick();
        let mut block = vec![0.3; FRAMES];
        assert!(!mixer.mix(MIC, true, false, &mut block));
        assert!(block.iter().all(|&s| s == 0.3));
        assert_eq!(mixer.microphone(), Mic::Muted);
        assert_eq!(
            mixer.play(&[[0.5, 0.5]; 10], 1.0),
            Err(Refused::Microphone(Mic::Muted))
        );
        // Unmuted: what was playing does not go on.
        tick();
        assert!(!mixer.mix(MIC, false, true, &mut block));
        assert_eq!(mixer.microphone(), Mic::Live);
    }

    #[test]
    fn channels_are_converted() {
        let mixer = live();
        mixer.play(&vec![[0.4, 0.2]; FRAMES], 1.0).unwrap();
        let mut mono = vec![0.0; FRAMES];
        assert!(mixer.mix(MIC, false, true, &mut mono));
        assert!(mono.iter().all(|&s| near(s, 0.3)));

        mixer.play(&vec![[0.4, 0.2]; FRAMES], 1.0).unwrap();
        let mut four = vec![0.1; 4 * FRAMES];
        assert!(mixer.mix(MIC, false, true, &mut four));
        assert!(
            four.chunks(4)
                .all(|f| near(f[0], 0.5) && near(f[1], 0.3) && f[2] == 0.1 && f[3] == 0.1)
        );
    }

    #[test]
    fn blocks_of_another_shape_are_untouched() {
        let mixer = live();
        mixer.play(&vec![[0.5, 0.5]; 2 * FRAMES], 1.0).unwrap();
        for len in [0, 1, 441, FRAMES - 1, FRAMES + 1, 9 * FRAMES, 10 * FRAMES] {
            let mut block = vec![0.2; len];
            assert!(!mixer.mix(MIC, false, true, &mut block), "{len}");
            assert!(block.iter().all(|&s| s == 0.2), "{len}");
        }
        // The sound is still there for a block of the right shape.
        assert!(mixer.mix(MIC, false, true, &mut vec![0.2; FRAMES]));
    }

    #[test]
    fn the_sum_is_clamped_and_the_volume_applied() {
        let mixer = live();
        for _ in 0..3 {
            mixer.play(&vec![[1.0, -1.0]; FRAMES], 2.0).unwrap();
        }
        let mut block = vec![0.9; 2 * FRAMES];
        assert!(mixer.mix(MIC, false, true, &mut block));
        assert!(block.chunks(2).all(|f| f == [1.0, -1.0]));

        mixer.play(&vec![[0.5, 0.5]; FRAMES], 0.5).unwrap();
        let mut block = vec![0.0; FRAMES];
        assert!(mixer.mix(MIC, false, true, &mut block));
        assert!(block.iter().all(|&s| near(s, 0.25)));

        // Gains and samples that are no numbers.
        mixer
            .play(&vec![[f32::NAN, f32::INFINITY]; FRAMES], f32::NAN)
            .unwrap();
        let mut block = vec![f32::NAN, 0.5];
        block.resize(2 * FRAMES, 0.0);
        assert!(mixer.mix(MIC, false, true, &mut block));
        assert!(block[0].is_nan() && block[1..].iter().all(|s| (-1.0..=1.0).contains(s)));
    }

    #[test]
    fn a_sound_does_not_wait_for_the_next_call() {
        let mixer = live();
        mixer.play(&vec![[0.5, 0.5]; 4 * FRAMES], 1.0).unwrap();
        assert!(mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
        // The call ends; the next one starts later.
        NOW.set(NOW.get() + STALE_MS + 1);
        assert_eq!(mixer.microphone(), Mic::Silent);
        assert_eq!(
            mixer.play(&[[0.5, 0.5]; 10], 1.0),
            Err(Refused::Microphone(Mic::Silent))
        );
        let mut block = vec![0.2; FRAMES];
        assert!(!mixer.mix(MIC, false, true, &mut block));
        assert!(block.iter().all(|&s| s == 0.2));
    }

    #[test]
    fn full_slots_refuse_and_stale_ones_are_reused() {
        let mixer = live();
        for _ in 0..VOICES {
            mixer.play(&vec![[0.1, 0.1]; 4 * FRAMES], 1.0).unwrap();
        }
        assert_eq!(mixer.play(&[[0.1, 0.1]; 10], 1.0), Err(Refused::Full));
        mixer.stop();
        assert!(!mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
        for _ in 0..VOICES {
            mixer.play(&vec![[0.1, 0.1]; 4 * FRAMES], 1.0).unwrap();
        }
        // Another microphone's blocks keep coming, the sounds' own stopped.
        for _ in 0..VOICES {
            assert!(mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
        }
        NOW.set(NOW.get() + STALE_MS + 1);
        mixer.block_ms.store(now(), Ordering::Relaxed);
        mixer.play(&[[0.1, 0.1]; 10], 1.0).unwrap();
    }

    #[test]
    fn a_sound_plays_into_one_microphone_only() {
        let mixer = live();
        mixer.play(&vec![[0.5, 0.5]; 2 * FRAMES], 1.0).unwrap();
        assert!(mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
        let mut other = vec![0.2; FRAMES];
        assert!(!mixer.mix(MIC + 8, false, true, &mut other));
        assert!(other.iter().all(|&s| s == 0.2));
        assert!(mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
    }

    #[test]
    fn out_of_reach_until_the_detour_is_in() {
        let mixer = Mixer::with_frames(now, FRAMES);
        assert_eq!(mixer.microphone(), Mic::OutOfReach);
        assert_eq!(
            mixer.play(&[[0.1, 0.1]; 10], 1.0),
            Err(Refused::Microphone(Mic::OutOfReach))
        );
        mixer.installed();
        assert_eq!(mixer.microphone(), Mic::Silent);
    }

    #[test]
    fn a_longer_sound_than_a_slot_is_cut() {
        let mixer = live();
        mixer.play(&vec![[0.5, 0.5]; 100 * FRAMES], 1.0).unwrap();
        let mut blocks = 0;
        while mixer.mix(MIC, false, true, &mut [0.0; FRAMES]) {
            blocks += 1;
        }
        assert_eq!(blocks, 4);
        // An empty one plays nothing and keeps no slot.
        mixer.play(&[], 1.0).unwrap();
        assert!(!mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
    }

    /// Clicks, stops and blocks at once: every block is either untouched or holds sound within
    /// range, and nothing hangs.
    #[test]
    fn clicks_and_blocks_race() {
        fn still() -> u64 {
            1000
        }
        let mixer = Mixer::with_frames(still, 2 * FRAMES);
        mixer.installed();
        mixer.mix(MIC, false, true, &mut [0.0; FRAMES]);
        std::thread::scope(|s| {
            s.spawn(|| {
                for i in 0..4000 {
                    let _ = mixer.play(&[[0.25, 0.25]; 2 * FRAMES], 1.0);
                    if i % 7 == 0 {
                        mixer.stop();
                    }
                }
            });
            for _ in 0..4000 {
                let mut block = [0.0; FRAMES];
                if mixer.mix(MIC, false, true, &mut block) {
                    // Whole sounds only: 0 to 4 of them, each 0.25 and all as long as a block.
                    let sum = block[0];
                    assert!((1..=4).any(|n| near(sum, n as f32 * 0.25)), "{sum}");
                    assert!(block.iter().all(|&v| v == sum));
                } else {
                    assert!(block.iter().all(|&v| v == 0.0));
                }
            }
        });
        mixer.stop();
        assert!(!mixer.mix(MIC, false, true, &mut [0.0; FRAMES]));
    }
}
