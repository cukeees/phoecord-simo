//! PDSTheme's UI sounds in the themes tab (3.1.2), played the way PDSTheme's `pds/sound.py`
//! plays them (PDSTheme by PrikolProvider, MIT, commit ef6e60d): the same eleven WAVs
//! (`assets/sounds/pdstheme/`, built into the binary), the same volume for each, all decoded
//! once up front, and a switch that mutes them all.
//!
//! Audio is optional, as QtMultimedia is for PDSTheme: the output device is opened on a worker
//! thread at the first sound, and when there is none (or it fails) the window stays silent.

use std::sync::mpsc::{self, Receiver, Sender};

/// One of PDSTheme's UI sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sfx {
    Click,
    Nav,
    ToggleOn,
    ToggleOff,
    Select,
    Success,
    Error,
    Swoosh,
    Tick,
    Magic,
    Startup,
}

impl Sfx {
    /// Every sound, in `SOUNDS`' order.
    pub const ALL: [Sfx; 11] = [
        Sfx::Click,
        Sfx::Nav,
        Sfx::ToggleOn,
        Sfx::ToggleOff,
        Sfx::Select,
        Sfx::Success,
        Sfx::Error,
        Sfx::Swoosh,
        Sfx::Tick,
        Sfx::Magic,
        Sfx::Startup,
    ];

    /// The file's name without `.wav`, PDSTheme's key.
    #[cfg(test)]
    fn name(self) -> &'static str {
        match self {
            Sfx::Click => "click",
            Sfx::Nav => "nav",
            Sfx::ToggleOn => "toggle_on",
            Sfx::ToggleOff => "toggle_off",
            Sfx::Select => "select",
            Sfx::Success => "success",
            Sfx::Error => "error",
            Sfx::Swoosh => "swoosh",
            Sfx::Tick => "tick",
            Sfx::Magic => "magic",
            Sfx::Startup => "startup",
        }
    }

    /// PDSTheme's `SOUNDS`: the volume `QSoundEffect::setVolume` gets (linear, 0 to 1).
    pub fn volume(self) -> f32 {
        match self {
            Sfx::Click => 0.45,
            Sfx::Nav => 0.40,
            Sfx::ToggleOn => 0.50,
            Sfx::ToggleOff => 0.45,
            Sfx::Select => 0.40,
            Sfx::Success => 0.55,
            Sfx::Error => 0.55,
            Sfx::Swoosh => 0.30,
            Sfx::Tick => 0.25,
            Sfx::Magic => 0.55,
            Sfx::Startup => 0.50,
        }
    }

    fn wav(self) -> &'static [u8] {
        macro_rules! wav {
            ($name:literal) => {
                include_bytes!(concat!("../assets/sounds/pdstheme/", $name, ".wav"))
            };
        }
        match self {
            Sfx::Click => wav!("click"),
            Sfx::Nav => wav!("nav"),
            Sfx::ToggleOn => wav!("toggle_on"),
            Sfx::ToggleOff => wav!("toggle_off"),
            Sfx::Select => wav!("select"),
            Sfx::Success => wav!("success"),
            Sfx::Error => wav!("error"),
            Sfx::Swoosh => wav!("swoosh"),
            Sfx::Tick => wav!("tick"),
            Sfx::Magic => wav!("magic"),
            Sfx::Startup => wav!("startup"),
        }
    }

    /// The sound decoded at its volume, ready to be mixed; `None` when it does not decode.
    fn decode(self) -> Option<rodio::buffer::SamplesBuffer> {
        use rodio::Source;
        let d = rodio::Decoder::new_wav(std::io::Cursor::new(self.wav())).ok()?;
        let (channels, rate) = (d.channels(), d.sample_rate());
        let samples: Vec<f32> = d.amplify(self.volume()).collect();
        Some(rodio::buffer::SamplesBuffer::new(channels, rate, samples))
    }
}

/// The window's sounds: PDSTheme's `SoundManager`.
pub struct Sounds {
    enabled: bool,
    /// The worker that plays them, started by the first sound; `None` before that and after
    /// the output turned out to be missing.
    tx: Option<Sender<Sfx>>,
    started: bool,
}

impl Sounds {
    pub fn new(enabled: bool) -> Sounds {
        Sounds {
            enabled,
            tx: None,
            started: false,
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    /// Play a sound unless they are muted; never blocks and never fails.
    pub fn play(&mut self, sfx: Sfx) {
        if !self.enabled {
            return;
        }
        if !self.started {
            self.started = true;
            let (tx, rx) = mpsc::channel();
            if std::thread::Builder::new()
                .name("phoecord-sounds".into())
                .spawn(move || worker(rx))
                .is_ok()
            {
                self.tx = Some(tx);
            }
        }
        // The worker is gone when there is no output: stay silent from then on.
        if self.tx.as_ref().is_some_and(|tx| tx.send(sfx).is_err()) {
            self.tx = None;
        }
    }
}

/// Opens the output, decodes every sound once (PDSTheme preloads its `QSoundEffect`s) and
/// mixes each sound it is sent over the ones still playing.
fn worker(rx: Receiver<Sfx>) {
    let Ok(mut sink) = rodio::DeviceSinkBuilder::open_default_sink() else {
        return;
    };
    sink.log_on_drop(false);
    let sounds: Vec<_> = Sfx::ALL.iter().map(|s| s.decode()).collect();
    while let Ok(sfx) = rx.recv() {
        if let Some(Some(buf)) = Sfx::ALL.iter().position(|s| *s == sfx).map(|i| &sounds[i]) {
            sink.mixer().add(buf.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_decodes_with_pdsthemes_volume() {
        let readme = include_str!("../assets/sounds/pdstheme/README.md").replace('\n', " ");
        for s in Sfx::ALL {
            let buf = s
                .decode()
                .unwrap_or_else(|| panic!("{} does not decode", s.name()));
            assert!(buf.count() > 0, "{} is empty", s.name());
            // The README lists PDSTheme's volumes as `name 0.45`.
            let listed = format!("{} {:.2}", s.name(), s.volume());
            assert!(readme.contains(&listed), "{listed} is not in the README");
        }
    }

    #[test]
    fn muted_sounds_never_start_the_output() {
        let mut s = Sounds::new(false);
        s.play(Sfx::Click);
        assert!(!s.started);
        assert!(s.tx.is_none());
    }
}
