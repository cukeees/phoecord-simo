//! CustomSounds' player: the user's own files in place of the client's sounds.
//!
//! [`apply`] reads the files the settings name, on a thread of its own, into memory ([`TABLE`]);
//! the detour on the client's sound commands ([`crate::hooks::sounds`]) then asks [`play`] or
//! [`ring`] for one, which hand it to one thread that mixes what plays now ([`Mixer`]) to the
//! system's output device through winmm's `waveOut`. The device is open only while something
//! plays, so each sound goes to the output that is the default then.
//!
//! The answer is `false`, and the client's own sound stays, for a sound without a file, a file
//! that is missing, too large, too long or no sound, and while there is no output device.
//! Paths are private: none is ever logged.

use phoecord_plugins::custom_sounds::{LIMITS, PLUGIN_ID, SOUNDS};
use phoecord_plugins::soundboard_sound::{RATE, decode_within};
use phoecord_transport::config::Config;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Media::Audio::{
    CALLBACK_EVENT, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
    waveOutClose, waveOutGetNumDevs, waveOutOpen, waveOutPrepareHeader, waveOutReset,
    waveOutUnprepareHeader, waveOutWrite,
};
use windows_sys::Win32::Media::MMSYSERR_NOERROR;
use windows_sys::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

/// Left and right at [`RATE`].
type Samples = Arc<Vec<[f32; 2]>>;

#[derive(Clone, Default)]
enum File {
    /// No file, or one still being read.
    #[default]
    None,
    Ready(Samples),
    /// Why it cannot be used.
    Bad(String),
}

#[derive(Clone, Default)]
struct Entry {
    path: String,
    file: File,
}

/// One entry for each of [`SOUNDS`]; empty while the plugin is off.
static TABLE: RwLock<Vec<Entry>> = RwLock::new(Vec::new());

fn log(line: &str) {
    crate::log::Logger::from_env().log(line);
}

/// The path set for the sound `key`; empty for Discord's own.
fn path_in(config: &Config, key: &str) -> String {
    let table = config.plugins.get(PLUGIN_ID);
    let path = table.and_then(|t| t.get(key)).and_then(|v| v.as_str());
    path.unwrap_or_default().trim().trim_matches('"').to_owned()
}

/// Reads the sound file at `path`.
fn read(path: &str) -> Result<Samples, String> {
    let path = Path::new(path);
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > LIMITS.bytes as u64 {
        return Err(format!("the file is over {} MB", LIMITS.bytes >> 20));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    decode_within(&bytes, LIMITS).map(Arc::new)
}

/// Takes the settings of `config`: a file whose path changed is read again, off this thread.
pub fn apply(config: &Config) {
    let changed: Vec<(usize, String)> = {
        let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
        if !config.is_enabled(PLUGIN_ID) {
            table.clear();
            return;
        }
        table.resize_with(SOUNDS.len(), Entry::default);
        let paths = SOUNDS.iter().map(|(key, _)| path_in(config, key));
        let mut changed = Vec::new();
        for (index, (entry, path)) in table.iter_mut().zip(paths).enumerate() {
            if entry.path != path {
                *entry = Entry {
                    path: path.clone(),
                    file: File::None,
                };
                if !path.is_empty() {
                    changed.push((index, path));
                }
            }
        }
        changed
    };
    if changed.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("phoecord-sound-files".into())
        .spawn(move || {
            for (index, path) in changed {
                let read = read(&path);
                let key = SOUNDS[index].0;
                match &read {
                    Ok(s) => log(&format!(
                        "{PLUGIN_ID}: {key}: own sound ready ({} ms)",
                        s.len() * 1000 / RATE as usize
                    )),
                    Err(e) => log(&format!("{PLUGIN_ID}: {key}: Discord's own sound ({e})")),
                }
                keep(index, &path, read);
            }
        });
    if let Err(e) = spawned {
        log(&format!("{PLUGIN_ID}: the files are not read ({e})"));
    }
}

/// Puts what was read into the table, unless the setting has changed since.
fn keep(index: usize, path: &str, read: Result<Samples, String>) {
    let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = table.get_mut(index).filter(|e| e.path == path) {
        entry.file = match read {
            Ok(samples) => File::Ready(samples),
            Err(why) => File::Bad(why),
        };
    }
}

/// Reads the file at `path` for the sound `index` now, whether or not it was read before: the
/// settings page just picked it. Waits for the disk: never on the client's threads.
pub fn picked(index: usize, path: &str) {
    let read = read(path);
    let mut table = TABLE.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = table.get_mut(index) {
        path.clone_into(&mut entry.path);
    }
    drop(table);
    keep(index, path, read);
}

/// Why the file of the sound `index` cannot be used, for the settings page.
pub fn problem(index: usize) -> Option<String> {
    let table = TABLE.read().unwrap_or_else(PoisonError::into_inner);
    match &table.get(index)?.file {
        File::Bad(why) => Some(why.clone()),
        _ => None,
    }
}

fn ready(index: usize) -> Option<Samples> {
    let table = TABLE.read().unwrap_or_else(PoisonError::into_inner);
    match &table.get(index)?.file {
        File::Ready(samples) => Some(samples.clone()),
        _ => None,
    }
}

/// Plays the file at `path` once at `volume` (the settings page's preview). Waits for the disk.
pub fn preview(path: &str, volume: f32) -> Result<(), String> {
    let samples = read(path)?;
    if send(Order::Shot(samples, volume)) {
        Ok(())
    } else {
        Err("no output device".into())
    }
}

/// Plays the own sound `index` once at `volume`; `false` when the client's own is to play.
pub fn play(index: usize, volume: f32) -> bool {
    let Some(samples) = ready(index) else {
        return false;
    };
    volume <= 0.0 || send(Order::Shot(samples, volume))
}

/// The call tone is now the sound `index` at `volume`, over and over (`None`: silence, or a tone
/// without a file); `false` when the client's own is to ring.
pub fn ring(index: Option<usize>, volume: f32) -> bool {
    let own = index.and_then(|index| Some((index, ready(index)?)));
    let Some((index, samples)) = own else {
        // Only a thread that is there can have a tone to end.
        let player = PLAYER.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(orders) = &player.orders {
            let _ = orders.send(Order::RingStop);
        }
        return false;
    };
    send(Order::Ring {
        index,
        samples,
        volume,
    })
}

enum Order {
    Shot(Samples, f32),
    Ring {
        index: usize,
        samples: Samples,
        volume: f32,
    },
    RingStop,
}

/// After a device that did not open, how long the client's own sounds play.
const RETRY_AFTER: Duration = Duration::from_secs(60);

struct Player {
    orders: Option<Sender<Order>>,
    failed: Option<Instant>,
}

static PLAYER: Mutex<Player> = Mutex::new(Player {
    orders: None,
    failed: None,
});

/// Hands `order` to the thread that plays; `false` when nothing can play it.
fn send(order: Order) -> bool {
    let mut player = PLAYER.lock().unwrap_or_else(PoisonError::into_inner);
    if player.failed.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
        return false;
    }
    let order = match &player.orders {
        Some(orders) => match orders.send(order) {
            Ok(()) => return true,
            Err(back) => back.0,
        },
        None => order,
    };
    // SAFETY: no arguments, and it may be called from any thread.
    if unsafe { waveOutGetNumDevs() } == 0 {
        return false;
    }
    let (orders, taken) = channel();
    let spawned = std::thread::Builder::new()
        .name("phoecord-custom-sounds".into())
        .spawn(move || run(&taken));
    let sent = spawned.is_ok() && orders.send(order).is_ok();
    player.orders = sent.then_some(orders);
    sent
}

/// The most one-shot sounds at once; one more ends the oldest.
const MOST_SHOTS: usize = 8;

struct Voice {
    samples: Samples,
    volume: f32,
    at: usize,
}

/// What plays now.
#[derive(Default)]
struct Mixer {
    shots: Vec<Voice>,
    ring: Option<(usize, Voice)>,
}

impl Mixer {
    fn take(&mut self, order: Order) {
        match order {
            Order::Shot(samples, volume) => {
                if self.shots.len() >= MOST_SHOTS {
                    self.shots.remove(0);
                }
                self.shots.push(Voice {
                    samples,
                    volume,
                    at: 0,
                });
            }
            // The client asks again when the volume moves: the tone goes on where it is.
            Order::Ring {
                index,
                samples,
                volume,
            } => match &mut self.ring {
                Some((now, voice)) if *now == index && Arc::ptr_eq(&voice.samples, &samples) => {
                    voice.volume = volume;
                }
                ring => {
                    *ring = Some((
                        index,
                        Voice {
                            samples,
                            volume,
                            at: 0,
                        },
                    ));
                }
            },
            Order::RingStop => self.ring = None,
        }
    }

    fn silent(&self) -> bool {
        self.shots.is_empty() && self.ring.is_none()
    }

    /// Mixes the next samples into `out`, left and right in turn.
    fn fill(&mut self, out: &mut [i16]) {
        let (frames, _) = out.as_chunks_mut::<2>();
        for frame in frames {
            let mut sum = [0.0f32; 2];
            let mut add = |voice: &mut Voice, again: bool| {
                if again && voice.at >= voice.samples.len() {
                    voice.at = 0;
                }
                if let Some(sample) = voice.samples.get(voice.at) {
                    sum[0] += sample[0] * voice.volume;
                    sum[1] += sample[1] * voice.volume;
                    voice.at += 1;
                }
            };
            for voice in &mut self.shots {
                add(voice, false);
            }
            if let Some((_, voice)) = &mut self.ring {
                add(voice, true);
            }
            *frame = sum.map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16);
        }
        self.shots.retain(|v| v.at < v.samples.len());
    }
}

/// Buffers queued on the device at once, and the frames in one: 40 ms.
const BUFFERS: usize = 3;
const FRAMES: usize = RATE as usize / 25;

/// Plays what it is told until the loader goes with the process.
fn run(orders: &Receiver<Order>) {
    let mut mixer = Mixer::default();
    while let Ok(order) = orders.recv() {
        mixer.take(order);
        if mixer.silent() {
            continue;
        }
        if let Err(e) = session(&mut mixer, orders) {
            log(&format!(
                "{PLUGIN_ID}: no sound output ({e}); Discord's own sounds for a minute"
            ));
            PLAYER.lock().unwrap_or_else(PoisonError::into_inner).failed = Some(Instant::now());
            mixer = Mixer::default();
        }
    }
}

/// Plays with the device open until everything has ended.
fn session(mixer: &mut Mixer, orders: &Receiver<Order>) -> Result<(), String> {
    let mut device = Device::open()?;
    loop {
        while let Ok(order) = orders.try_recv() {
            mixer.take(order);
        }
        let mut busy = 0;
        for i in 0..BUFFERS {
            if device.queued(i) {
                busy += 1;
            } else if !mixer.silent() {
                mixer.fill(&mut device.buffers[i]);
                device.write(i)?;
                busy += 1;
            }
        }
        if busy == 0 {
            return Ok(());
        }
        // SAFETY: the device's own event, open as long as `device`.
        unsafe { WaitForSingleObject(device.event, 100) };
    }
}

/// The default output, its event and its buffers; closed on drop.
struct Device {
    handle: HWAVEOUT,
    event: HANDLE,
    /// Boxed: the device holds each header's address until it is unprepared.
    #[allow(clippy::vec_box)]
    headers: Vec<Box<WAVEHDR>>,
    buffers: Vec<Vec<i16>>,
    /// Which buffers were given to the device and not seen done yet.
    given: [bool; BUFFERS],
}

impl Device {
    fn open() -> Result<Device, String> {
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: an auto-reset event with no name and default security; checked for null.
        let event = unsafe { CreateEventW(std::ptr::null(), 0, 0, std::ptr::null()) };
        if event.is_null() {
            return Err("CreateEventW failed".into());
        }
        let mut handle: HWAVEOUT = std::ptr::null_mut();
        // SAFETY: `handle` and `format` outlive the call; the callback is the event created above,
        // which stays open until the device is closed (`Drop`).
        let opened = unsafe {
            waveOutOpen(
                &mut handle,
                WAVE_MAPPER,
                &format,
                event as usize,
                0,
                CALLBACK_EVENT,
            )
        };
        if opened != MMSYSERR_NOERROR {
            // SAFETY: the event created above, not used by anything else.
            unsafe { CloseHandle(event) };
            return Err(format!("waveOutOpen error {opened}"));
        }
        let mut device = Device {
            handle,
            event,
            headers: Vec::with_capacity(BUFFERS),
            buffers: (0..BUFFERS).map(|_| vec![0i16; FRAMES * 2]).collect(),
            given: [false; BUFFERS],
        };
        for buffer in &mut device.buffers {
            let mut header = Box::new(WAVEHDR {
                lpData: buffer.as_mut_ptr().cast(),
                dwBufferLength: (FRAMES * 4) as u32,
                dwBytesRecorded: 0,
                dwUser: 0,
                dwFlags: 0,
                dwLoops: 0,
                lpNext: std::ptr::null_mut(),
                reserved: 0,
            });
            // SAFETY: the header and its buffer are heap allocations owned by `device`, which
            // unprepares them before freeing them (`Drop`).
            let prepared =
                unsafe { waveOutPrepareHeader(handle, &mut *header, size_of::<WAVEHDR>() as u32) };
            if prepared != MMSYSERR_NOERROR {
                return Err(format!("waveOutPrepareHeader error {prepared}"));
            }
            device.headers.push(header);
        }
        Ok(device)
    }

    /// Whether the device still has buffer `i`.
    fn queued(&mut self, i: usize) -> bool {
        if self.given[i] {
            // The device sets the flag on another thread; read it as it is now. `WAVEHDR` is
            // packed, so the field is read through a raw pointer, unaligned.
            let field = &raw const self.headers[i].dwFlags;
            // SAFETY: a valid field of a header owned by `self`.
            let flags = unsafe { field.read_unaligned() };
            self.given[i] = flags & WHDR_DONE == 0;
        }
        self.given[i]
    }

    fn write(&mut self, i: usize) -> Result<(), String> {
        // SAFETY: header `i` is prepared, owned by `self` and not queued (the caller asked).
        let written = unsafe {
            waveOutWrite(
                self.handle,
                &mut *self.headers[i],
                size_of::<WAVEHDR>() as u32,
            )
        };
        if written != MMSYSERR_NOERROR {
            return Err(format!("waveOutWrite error {written}"));
        }
        self.given[i] = true;
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: the device opened in `open`; reset gives every queued buffer back, so each
        // header can be unprepared before its memory is freed with `self`; then the device and
        // its event are closed, once.
        unsafe {
            waveOutReset(self.handle);
            for header in &mut self.headers {
                waveOutUnprepareHeader(self.handle, &mut **header, size_of::<WAVEHDR>() as u32);
            }
            waveOutClose(self.handle);
            CloseHandle(self.event);
        }
    }
}

/// For the tests of the detour: the sound `index` is ready, and what would play comes back as
/// `(looped, volume)`; `None` for the end of a call tone. No device is opened.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub struct Heard(Receiver<Order>);

    impl Heard {
        pub fn all(&self) -> Vec<Option<(bool, f32)>> {
            let one = |order| match order {
                Order::Shot(_, volume) => Some((false, volume)),
                Order::Ring { volume, .. } => Some((true, volume)),
                Order::RingStop => None,
            };
            self.0.try_iter().map(one).collect()
        }
    }

    pub fn ready(indices: &[usize]) -> Heard {
        let mut table = vec![Entry::default(); SOUNDS.len()];
        for &i in indices {
            table[i].file = File::Ready(Arc::new(vec![[0.5; 2]; 10]));
        }
        *TABLE.write().unwrap_or_else(PoisonError::into_inner) = table;
        let (orders, heard) = channel();
        *PLAYER.lock().unwrap_or_else(PoisonError::into_inner) = Player {
            orders: Some(orders),
            failed: None,
        };
        Heard(heard)
    }

    pub fn end() {
        TABLE
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        PLAYER.lock().unwrap_or_else(PoisonError::into_inner).orders = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples(n: usize, value: f32) -> Samples {
        Arc::new(vec![[value, -value]; n])
    }

    #[test]
    fn a_shot_plays_once_at_its_volume_and_sounds_add_up() {
        let mut m = Mixer::default();
        m.take(Order::Shot(samples(3, 0.5), 0.5));
        m.take(Order::Shot(samples(1, 1.0), 1.0));
        let mut out = [9i16; 8];
        m.fill(&mut out);
        assert_eq!(&out[..2], &[32767, -32767], "clipped, not wrapped");
        assert_eq!(&out[2..], &[8191, -8191, 8191, -8191, 0, 0]);
        assert!(m.silent());
    }

    #[test]
    fn a_ring_goes_round_until_it_is_stopped_and_takes_a_new_volume_in_place() {
        let mut m = Mixer::default();
        let tone: Samples = Arc::new(vec![[0.1; 2], [0.2; 2], [0.3; 2]]);
        let ring = |volume| Order::Ring {
            index: 3,
            samples: tone.clone(),
            volume,
        };
        m.take(ring(1.0));
        let mut out = [0i16; 8];
        m.fill(&mut out);
        assert_eq!([out[0], out[4], out[6]], [3276, 9830, 3276]);
        m.take(ring(0.5));
        m.fill(&mut out[..2]);
        assert_eq!(out[0], 3276, "the second sample at half the volume");
        m.take(Order::RingStop);
        assert!(m.silent());
        m.fill(&mut out);
        assert_eq!(out, [0; 8]);
    }

    #[test]
    fn the_shots_at_once_are_bounded() {
        let mut m = Mixer::default();
        for _ in 0..50 {
            m.take(Order::Shot(samples(100, 0.1), 1.0));
        }
        assert_eq!(m.shots.len(), MOST_SHOTS);
    }

    #[test]
    fn a_missing_large_or_broken_file_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name).display().to_string();
        assert!(read(&file("none.mp3")).is_err());
        assert!(read(&dir.path().display().to_string()).is_err());
        std::fs::write(file("text.mp3"), "not a sound at all").unwrap();
        assert!(read(&file("text.mp3")).is_err());
        let big = std::fs::File::create(file("big.wav")).unwrap();
        big.set_len(LIMITS.bytes as u64 + 1).unwrap();
        assert_eq!(
            read(&file("big.wav")).err().as_deref(),
            Some("the file is over 10 MB")
        );
    }

    #[test]
    fn a_path_is_taken_with_the_quotes_windows_copies_it_in() {
        let config: Config =
            toml::from_str("[plugins.custom_sounds]\nmessage = ' \"C:\\a b.mp3\" '\nmute = 3")
                .unwrap();
        assert_eq!(path_in(&config, "message"), "C:\\a b.mp3");
        assert_eq!(path_in(&config, "mute"), "");
        assert_eq!(path_in(&Config::default(), "message"), "");
    }
}
