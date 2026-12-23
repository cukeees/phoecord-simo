//! SoundboardToVoice's detour in Phoenix's media engine, `discord_media_core.dll` (P.72): after
//! the engine has processed 10 ms of the microphone, the sounds of [`crate::mic_mixer`] are added
//! to that block, and while one plays the engine is told its voice gate is open.
//! [`phoecord_sigs::mic_block`] says where and what is read.
//!
//! The library is loaded later than the loader runs, when the client starts its voice engine, so
//! a thread looks for it once a second ([`watch`]; only with the plugin on). It is pinned, read
//! and detoured once. When the locator misses, or the engine runs in a process of its own
//! (`discord_media.exe`) and the library never comes, nothing is hooked and the plugin leaves the
//! sounds to Discord.
//!
//! The detour runs on the engine's audio thread. The engine's own function always runs first and
//! its answer is always returned. Everything that is not as expected (a failed or muted block, an
//! unknown gate value, a null, unaligned or oddly sized block) leaves the samples as they are.

use crate::hook::{self, HookError, HookSet};
use crate::log::Logger;
use crate::mic_mixer::Mixer;
use phoecord_plugins::soundboard_to_voice::{self, PLUGIN_ID};
use phoecord_sigs::{
    media_gain::{MODULE, Span},
    mic_block::{self, FRAMES, Library, MAX_CHANNELS, MicBlock},
};
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW, GetModuleHandleW,
};
use windows_sys::Win32::System::SystemInformation::GetTickCount64;

/// `fn(out, processor, block, samples, input) -> out`.
type ProcessFn =
    unsafe extern "C-unwind" fn(*mut u8, *mut u8, *mut f32, usize, *const u8) -> *mut u8;

struct State {
    at: MicBlock,
    mixer: Arc<Mixer>,
}

/// Set before the detour goes in.
static STATE: OnceLock<State> = OnceLock::new();
/// The engine's own function (the detour's trampoline), set before the detour goes in.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// A panic in the mixer switches it off for good.
static BROKEN: AtomicBool = AtomicBool::new(false);

const EVERY: Duration = Duration::from_secs(1);

fn now_ms() -> u64 {
    // SAFETY: no arguments; reads a counter the system keeps mapped, without a lock.
    unsafe { GetTickCount64() }
}

/// Where the plugin that plays the sounds runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plugins {
    /// In this process: it is lent the mixer.
    Here,
    /// In the proxy: the sounds come over the loader's pipe ([`super::mic_feed`]).
    InProxy,
}

/// Waits for the engine's library on a thread of its own, puts the detour in and gives the plugin
/// the mixer.
pub fn watch(log: &dyn Fn(&str), plugins: Plugins) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    let mixer = Arc::new(Mixer::new(now_ms));
    if plugins == Plugins::Here {
        soundboard_to_voice::set_mixer(mixer.clone());
    }
    let started = std::thread::Builder::new()
        .name("phoecord-mic-block".into())
        .spawn(move || {
            let log = Logger::from_env();
            let done = panic::catch_unwind(AssertUnwindSafe(|| {
                let base = wait_for_engine();
                let started = Instant::now();
                install(base, mixer.clone()).map(|()| started.elapsed().as_millis())
            }));
            match &done {
                Ok(Ok(ms)) => log.log(&format!(
                    "{PLUGIN_ID}: in the microphone of {MODULE} ({ms} ms)"
                )),
                Ok(Err(e)) => log.log(&format!("{PLUGIN_ID}: off ({e})")),
                Err(_) => log.log(&format!("{PLUGIN_ID}: off (the install panicked)")),
            }
            // Only with the detour in: without it the proxy leaves the sounds to Discord.
            if plugins == Plugins::InProxy && matches!(done, Ok(Ok(_))) {
                super::mic_feed::serve_forever(&*mixer, &log);
            }
        });
    match started {
        Ok(_) => log(&format!("{PLUGIN_ID}: waiting for {MODULE}")),
        Err(e) => log(&format!("{PLUGIN_ID}: off (no thread: {e})")),
    }
}

/// The engine library's base, once it is loaded; it then stays loaded.
fn wait_for_engine() -> usize {
    let name: Vec<u16> = MODULE.encode_utf16().chain(Some(0)).collect();
    loop {
        // SAFETY: a NUL-terminated module name; only asks whether it is loaded.
        let seen = unsafe { GetModuleHandleW(name.as_ptr()) };
        std::thread::sleep(EVERY);
        if seen.is_null() {
            continue;
        }
        // A second later its loading is over.
        let mut module = std::ptr::null_mut();
        // SAFETY: as above, and a place for the handle; pinning keeps the module mapped for the
        // life of the process, which the detour needs.
        let pinned = unsafe {
            GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_PIN, name.as_ptr(), &mut module)
        };
        if pinned != 0 && !module.is_null() {
            return module as usize;
        }
    }
}

/// Finds the place in the library mapped at `base` and puts the detour in.
fn install(base: usize, mixer: Arc<Mixer>) -> Result<(), String> {
    let at = locate(base)?;
    let mut set = hook::global()
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    // SAFETY: the function is the unique match of the locator, which checked its arguments at its
    // only caller and its entry's instructions; the module is pinned.
    set.install_new(|set| unsafe { prepare(set, at, mixer.clone()) })
        .map_err(|e| format!("not installed: {e}"))?;
    mixer.installed();
    Ok(())
}

fn locate(base: usize) -> Result<MicBlock, String> {
    // SAFETY: `base` is a module mapped in this process; its first page holds the headers, and
    // `SizeOfImage` bytes from the base are mapped. Only its sections are read, through the
    // headers' own table.
    let image = unsafe {
        let len = crate::pe::Pe::image_size(std::slice::from_raw_parts(base as *const u8, 0x1000))
            .map_err(|e| e.to_string())?;
        std::slice::from_raw_parts(base as *const u8, len)
    };
    let pe = crate::pe::Pe::parse_mapped(image).map_err(|e| e.to_string())?;
    const EXECUTE: u32 = 0x2000_0000;
    const READ: u32 = 0x4000_0000;
    const WRITE: u32 = 0x8000_0000;
    let spans: Vec<Span<'_>> = pe
        .sections
        .iter()
        .filter(|s| s.characteristics & READ != 0)
        .filter(|s| s.characteristics & EXECUTE != 0 || s.characteristics & WRITE == 0)
        .filter_map(|s| {
            Some(Span {
                addr: base + s.virtual_address as usize,
                bytes: pe.section_data(s)?,
                executable: s.characteristics & EXECUTE != 0,
            })
        })
        .collect();
    let (rva, size) = pe.exception_dir;
    let functions = image
        .get(rva as usize..rva as usize + size as usize)
        .ok_or("no exception directory")?;
    mic_block::mic_block(&Library {
        spans: &spans,
        base,
        functions,
    })
    .map_err(|e| format!("not located: {e}"))
}

/// Prepares the detour in `set`.
///
/// # Safety
/// `at.process` must be the entry of a mapped function of [`ProcessFn`]'s shape that stays
/// mapped, whose answer and input hold the bytes `at` names.
unsafe fn prepare(set: &mut HookSet, at: MicBlock, mixer: Arc<Mixer>) -> Result<(), HookError> {
    let detour: ProcessFn = detour;
    // SAFETY: the caller's contract; the detour has the same signature.
    let hook = unsafe { set.add(at.process as *const (), detour as *const ()) }?;
    ORIGINAL.store(hook.original() as usize, Ordering::Release);
    let _ = STATE.set(State { at, mixer });
    Ok(())
}

unsafe extern "C-unwind" fn detour(
    out: *mut u8,
    processor: *mut u8,
    block: *mut f32,
    samples: usize,
    input: *const u8,
) -> *mut u8 {
    // SAFETY: set to the trampoline of the engine's function before the detour went in.
    let original: ProcessFn = unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) };
    // SAFETY: the engine's own call, passed on as it came.
    let answer = unsafe { original(out, processor, block, samples, input) };
    if let Some(state) = STATE.get()
        && !BROKEN.load(Ordering::Relaxed)
    {
        // The mixer has no panic in it; one must still never unwind into the engine.
        let mixed = panic::catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: the engine's own arguments, after its function has run: it is the only
            // user of the block and of its answer until this returns.
            unsafe { after(state, out, processor as usize, block, samples, input) }
        }));
        if mixed.is_err() {
            BROKEN.store(true, Ordering::Relaxed);
        }
    }
    answer
}

/// Adds the sounds to a processed block.
///
/// # Safety
/// The arguments of [`ProcessFn`] after the function returned: when not null, `out` and `input`
/// hold the bytes `state.at` names, and `block` is `samples` floats nobody else uses meanwhile.
unsafe fn after(
    state: &State,
    out: *mut u8,
    processor: usize,
    block: *mut f32,
    samples: usize,
    input: *const u8,
) {
    if out.is_null()
        || input.is_null()
        || block.is_null()
        || !block.is_aligned()
        || !(FRAMES..=FRAMES * MAX_CHANNELS).contains(&samples)
        || !samples.is_multiple_of(FRAMES)
    {
        return;
    }
    let at = &state.at;
    // SAFETY: the caller's contract; `open` is read only when the function did not fail, which
    // is when it is written.
    let (muted, open) = unsafe {
        if out.add(at.failed).read() != 0 {
            return;
        }
        (input.add(at.muted).read() != 0, out.add(at.open).read())
    };
    if open > 1 {
        return;
    }
    // SAFETY: the caller's contract, with the null, alignment and size checked above.
    let block = unsafe { std::slice::from_raw_parts_mut(block, samples) };
    if state.mixer.mix(processor, muted, open == 1, block) {
        // SAFETY: as for the read.
        unsafe { out.add(at.open).write(1) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_core::plugin::HostResponse;
    use phoecord_core::{Event, Host, Plugin, Val, Verdict};
    use phoecord_plugins::soundboard_to_voice::{Mic, SoundboardToVoice, VoiceMixer};
    use std::sync::{Mutex, MutexGuard};

    /// The engine's function as a stand-in: the same shape, checks and answer.
    #[repr(C, align(8))]
    struct Answer([u8; 0x38]);
    #[repr(C, align(8))]
    struct Input([u8; 0x10]);
    #[repr(C)]
    struct Processor {
        channels: usize,
        /// What the voice gate decides: 0, 1, or nonsense.
        gate: u8,
    }

    /// Halves the block, as a stand-in for its processing, and answers the gate.
    #[inline(never)]
    unsafe extern "C-unwind" fn process(
        out: *mut u8,
        processor: *mut u8,
        block: *mut f32,
        samples: usize,
        input: *const u8,
    ) -> *mut u8 {
        // SAFETY: the tests below pass these.
        unsafe {
            let processor = &*processor.cast::<Processor>();
            let ok = (1..=8).contains(&processor.channels) && samples == processor.channels * 480;
            out.cast::<u32>().write(u32::from(!ok));
            if ok {
                for i in 0..samples {
                    *block.add(i) *= 0.5;
                }
                let muted = input.add(8).read() != 0;
                out.add(0x30).write(if muted { 0 } else { processor.gate });
            }
        }
        std::hint::black_box(out)
    }

    /// One block through the engine as its worker does it: process, publish the gate, silence a
    /// muted block. Gives the block that is sent and whether it is.
    fn capture(
        f: ProcessFn,
        processor: &mut Processor,
        muted: bool,
        mut block: Vec<f32>,
    ) -> (Vec<u32>, u32, u8) {
        let mut out = Answer([0xEE; 0x38]);
        let mut input = Input([0; 0x10]);
        input.0[8] = u8::from(muted);
        let to = out.0.as_mut_ptr();
        // SAFETY: the stand-in's or the detour's arguments, all live.
        let answer = unsafe {
            f(
                to,
                std::ptr::from_mut(processor).cast(),
                block.as_mut_ptr(),
                block.len(),
                input.0.as_ptr(),
            )
        };
        assert_eq!(answer, to);
        if muted {
            block.fill(0.0);
        }
        let bits = block.iter().map(|s| s.to_bits()).collect();
        (
            bits,
            u32::from_le_bytes(out.0[..4].try_into().unwrap()),
            out.0[0x30],
        )
    }

    /// The hooked `process` and its mixer; one test at a time, as the detour is one per process.
    fn hooked() -> (MutexGuard<'static, ()>, Arc<Mixer>) {
        static ONE: Mutex<()> = Mutex::new(());
        static SET: OnceLock<HookSet> = OnceLock::new();
        let one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
        SET.get_or_init(|| {
            let mut set = HookSet::new();
            let at = MicBlock {
                process: process as *const () as usize,
                failed: 0,
                open: 0x30,
                muted: 8,
            };
            let mixer = Arc::new(Mixer::new(now_ms));
            // SAFETY: the stand-in has the shape and the bytes `at` names.
            set.install_new(|set| unsafe { prepare(set, at, mixer.clone()) })
                .unwrap();
            mixer.installed();
            set
        });
        let mixer = STATE.get().unwrap().mixer.clone();
        mixer.stop();
        (one, mixer)
    }

    /// The engine's own function, not through the detour.
    fn original() -> ProcessFn {
        // SAFETY: the trampoline of `process`.
        unsafe { std::mem::transmute(ORIGINAL.load(Ordering::Acquire)) }
    }

    fn voice(len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| ((i * 37 % 200) as f32 - 100.0) / 120.0)
            .collect()
    }

    fn floats(bits: &[u32]) -> Vec<f32> {
        bits.iter().map(|&b| f32::from_bits(b)).collect()
    }

    #[test]
    fn with_no_sound_the_engine_gets_every_block_byte_for_byte() {
        let (_one, _mixer) = hooked();
        for channels in 1..=8 {
            for gate in [0, 1, 7] {
                for muted in [false, true] {
                    let mut p = Processor { channels, gate };
                    let mut block = voice(channels * 480);
                    block[3] = f32::NAN;
                    block[4] = 9.0;
                    let expected = capture(original(), &mut p, muted, block.clone());
                    assert_eq!(capture(process, &mut p, muted, block), expected);
                }
            }
        }
    }

    #[test]
    fn a_block_the_engine_refuses_or_an_unknown_gate_stays_as_it_was() {
        let (_one, mixer) = hooked();
        let mut live = Processor {
            channels: 1,
            gate: 1,
        };
        capture(process, &mut live, false, voice(480));
        mixer.play(&vec![[0.5, 0.5]; 48_000], 1.0).unwrap();
        for (channels, len) in [(1, 960), (2, 480), (0, 480), (9, 4320), (1, 441), (1, 1)] {
            let mut p = Processor { channels, gate: 1 };
            let expected = capture(original(), &mut p, false, voice(len));
            assert_eq!(capture(process, &mut p, false, voice(len)), expected);
        }
        let mut p = Processor {
            channels: 1,
            gate: 2,
        };
        let expected = capture(original(), &mut p, false, voice(480));
        assert_eq!(capture(process, &mut p, false, voice(480)), expected);
    }

    #[test]
    fn a_sound_is_sent_with_the_voice_or_alone_and_never_muted() {
        let (_one, mixer) = hooked();
        for channels in 1..=8usize {
            let mut p = Processor { channels, gate: 1 };
            let own = floats(&capture(process, &mut p, false, voice(channels * 480)).0);
            assert_eq!(mixer.microphone(), Mic::Live);
            mixer.play(&vec![[0.25, 0.25]; 3 * 480], 1.0).unwrap();
            // Speaking: both, in the first two channels, and within range.
            let (block, failed, open) = capture(process, &mut p, false, voice(channels * 480));
            assert_eq!((failed, open), (0, 1));
            for (i, (mixed, own)) in floats(&block).iter().zip(&own).enumerate() {
                let add = if i % channels < 2 { 0.25 } else { 0.0 };
                assert!((mixed - (own + add).clamp(-1.0, 1.0)).abs() < 1e-3);
            }
            // Not speaking, or the push-to-talk key is up: the gate opens for the sound alone.
            p.gate = 0;
            let (block, _, open) = capture(process, &mut p, false, voice(channels * 480));
            assert_eq!(open, 1);
            for (i, mixed) in floats(&block).iter().enumerate() {
                let only = if i % channels < 2 { 0.25 } else { 0.0 };
                assert!((mixed - only).abs() < 1e-3, "the microphone leaked");
            }
            // Muted in the middle of it: the gate stays closed, zeros are sent.
            let (block, _, open) = capture(process, &mut p, true, voice(channels * 480));
            assert_eq!(open, 0);
            assert!(block.iter().all(|&b| b == 0));
            // Unmuted: the rest of the sound is gone.
            let expected = capture(original(), &mut p, false, voice(channels * 480));
            let after = capture(process, &mut p, false, voice(channels * 480));
            assert_eq!(after, expected);
        }
    }

    #[test]
    fn null_and_unaligned_blocks_are_not_touched() {
        let (_one, mixer) = hooked();
        let mut p = Processor {
            channels: 1,
            gate: 1,
        };
        capture(process, &mut p, false, voice(480));
        mixer.play(&vec![[0.5, 0.5]; 48_000], 1.0).unwrap();
        let state = STATE.get().unwrap();
        let mut out = Answer([0; 0x38]);
        let input = Input([0; 0x10]);
        let mut bytes = vec![0x11u32; 482];
        let (to, from) = (out.0.as_mut_ptr(), input.0.as_ptr());
        let block = bytes.as_mut_ptr().cast::<f32>();
        // SAFETY: nothing null or unaligned is dereferenced, which is what is tested; the
        // buffers are longer than the blocks named.
        unsafe {
            after(state, std::ptr::null_mut(), 1, block, 480, from);
            after(state, to, 1, block, 480, std::ptr::null());
            after(state, to, 1, std::ptr::null_mut(), 480, from);
            after(state, to, 1, block.byte_add(1), 480, from);
            after(state, to, 1, block, 481, from);
            after(state, to, 1, block, 0, from);
        }
        assert!(bytes.iter().all(|&b| b == 0x11));
        assert_eq!(out.0, [0; 0x38]);
    }

    /// A host that has one sound's file.
    struct Cdn;
    impl Host for Cdn {
        fn setting(&self, _: &str) -> Option<Val> {
            None
        }
        fn kv_get(&self, _: &str) -> Option<Val> {
            None
        }
        fn kv_set(&mut self, _: &str, _: Val) {}
        fn self_id(&self) -> Option<u64> {
            Some(5)
        }
        fn notify(&mut self, _: &str, body: &str) {
            panic!("{body}");
        }
        fn log(&mut self, message: &str) {
            panic!("{message}");
        }
        fn emit_send(&mut self, _: i64, _: Val) {}
        fn guild_emojis(&self, _: u64) -> Vec<u64> {
            Vec::new()
        }
        fn channel_guild(&self, _: u64) -> Option<u64> {
            None
        }
        fn fetch_with(
            &mut self,
            _: &str,
            _: &str,
            _: &[(&str, &str)],
            _: Option<&Val>,
        ) -> Result<HostResponse, String> {
            let mut answer = HostResponse::new(200);
            answer.bytes = Some(
                include_bytes!(
                    "../../../phoecord-plugins/tests/data/soundboard-44100-stereo-vorbis.ogg"
                )
                .to_vec(),
            );
            Ok(answer)
        }
    }

    /// The whole way: a click on a sound, its file decoded, and the tone in the blocks sent.
    #[test]
    fn a_click_is_heard_in_the_blocks_the_engine_sends() {
        let (_one, mixer) = hooked();
        let plugin = SoundboardToVoice::with_mixer(mixer);
        let mut p = Processor {
            channels: 2,
            gate: 0,
        };
        capture(process, &mut p, false, voice(960));
        let mut body = Val::map();
        body.set("sound_id", Val::Str("7".into()));
        let verdict = plugin.on_event(
            &mut Cdn,
            Event::RestRequest {
                method: "POST",
                route: "/channels/50/send-soundboard-sound",
                body: Some(&mut body),
            },
        );
        assert!(matches!(verdict, Verdict::Reply { status: 204, .. }));
        let mut sent = Vec::new();
        loop {
            let (block, _, open) = capture(process, &mut p, false, voice(960));
            if open == 0 {
                break;
            }
            sent.extend(floats(&block));
            assert!(sent.len() < 960 * 60, "the sound does not end");
        }
        let ms = sent.len() / 96;
        assert!((240..=330).contains(&ms), "{ms} ms");
        // 440 Hz at half volume on the left, 880 Hz at a quarter on the right.
        for (side, hz, level) in [(0, 440.0, 0.5), (1, 880.0, 0.25)] {
            let (mut re, mut im) = (0.0, 0.0);
            for i in 0..4800 {
                let s = f64::from(sent[2 * (i + 3000) + side]);
                let a = std::f64::consts::TAU * hz * i as f64 / 48_000.0;
                re += s * a.cos();
                im += s * a.sin();
            }
            let got = (re * re + im * im).sqrt() / 2400.0;
            assert!((got - level).abs() < 0.05, "{hz} Hz: {got}");
        }
    }

    /// The real engine library, mapped without running it: `PHOECORD_MEDIA_DLL` names it.
    #[test]
    #[ignore = "needs PHOECORD_MEDIA_DLL"]
    fn the_detour_goes_into_the_real_engine_library() {
        use windows_sys::Win32::System::LibraryLoader::{
            DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW,
        };
        let path = std::env::var("PHOECORD_MEDIA_DLL").expect("PHOECORD_MEDIA_DLL");
        let name: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        // SAFETY: maps the DLL as an image without resolving imports or calling `DllMain`.
        let module = unsafe {
            LoadLibraryExW(
                name.as_ptr(),
                std::ptr::null_mut(),
                DONT_RESOLVE_DLL_REFERENCES,
            )
        };
        assert!(!module.is_null(), "{path} not loaded");
        let at = locate(module as usize).unwrap();
        // SAFETY: the entry of a mapped function that nothing calls.
        let entry = || unsafe { (at.process as *const [u8; 16]).read() };
        let before = entry();
        let mut set = HookSet::new();
        let detour: ProcessFn = detour;
        // SAFETY: as above; the detour is never entered.
        let hook = unsafe { set.add(at.process as *const (), detour as *const ()) }.unwrap();
        set.install_all().unwrap();
        assert!(hook.is_enabled());
        assert_ne!(entry(), before);
        set.uninstall_all().unwrap();
        assert_eq!(entry(), before);
    }
}
