//! The bypass's light step for voice (experimental, `docs/BYPASS.md`): no driver, no
//! administrator. Right before the voice engine's IP discovery packet leaves, a few fake packets
//! of [Flowseal's zapret-discord-youtube](https://github.com/Flowseal/zapret-discord-youtube)
//! (MIT, `LICENSES/MIT-zapret-discord-youtube.txt`) go out of the same socket to the same address,
//! so that a filter judges the flow by them.
//!
//! This module is what needs no OS: the recipes, the discovery packet, and the [`Judge`] that
//! tells "the voice server answers" from "blocked". The hook is in `hooks::voice_flow`.
//!
//! The fakes go with the ordinary TTL, as in every strategy of Flowseal's: the voice server drops
//! what it does not know. A low TTL would have to be set on the engine's own socket, where another
//! thread's real packet could leave with it, and needs the distance to the filter.

use phoecord_bypass::{Mode, Phase, STATUS_FILE, Status, Step};
use phoecord_transport::config::{Config, Paths};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::SystemTime;

/// A QUIC Initial for steamcommunity.com, what most of Flowseal's strategies send for voice.
const STEAM: &[u8] = include_bytes!("../assets/voice-flow/quic_steamcommunity.bin");
/// Two QUIC packets for www.google.com.
const GOOGLE_2: &[u8] = include_bytes!("../assets/voice-flow/quic_google_2.bin");
const GOOGLE_3: &[u8] = include_bytes!("../assets/voice-flow/quic_google_3.bin");
/// A STUN binding request.
const STUN: &[u8] = include_bytes!("../assets/voice-flow/stun.bin");

/// What goes out before each discovery packet: each fake and how many times.
pub struct Recipe {
    pub name: &'static str,
    pub fakes: &'static [(&'static [u8], u8)],
}

/// The recipes, in the order of [`phoecord_bypass::VOICE_RECIPES`].
pub static RECIPES: [Recipe; phoecord_bypass::VOICE_RECIPES.len()] = [
    Recipe {
        name: "steam",
        fakes: &[(STEAM, 6)],
    },
    Recipe {
        name: "steam-google",
        fakes: &[(STEAM, 6), (GOOGLE_2, 3)],
    },
    Recipe {
        name: "google",
        fakes: &[(GOOGLE_2, 6), (GOOGLE_3, 1)],
    },
    Recipe {
        name: "stun-steam",
        fakes: &[(STUN, 3), (STEAM, 3)],
    },
];

/// The recipe of a step: only a known name of the light step has one.
pub fn recipe_of(step: Option<&Step>) -> Option<usize> {
    let Some(Step::Light(name)) = step else {
        return None;
    };
    RECIPES.iter().position(|r| r.name == name)
}

/// The length of a discovery packet, request and answer.
pub const DISCOVERY_LEN: usize = 74;

/// The packet's first eight bytes: type and length (big-endian), then the SSRC. A real voice
/// packet starts with 0x80 or more, so one of the same length is never taken for it.
fn discovery(head: [u8; 8], kind: u8) -> Option<u32> {
    let [0, k, 0, 70, a, b, c, d] = head else {
        return None;
    };
    (k == kind).then(|| u32::from_be_bytes([a, b, c, d]))
}

/// The SSRC of a discovery request.
pub fn request_ssrc(head: [u8; 8]) -> Option<u32> {
    discovery(head, 1)
}

/// The SSRC of a discovery answer.
pub fn answer_ssrc(head: [u8; 8]) -> Option<u32> {
    discovery(head, 2)
}

/// One discovery packet the hook saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    /// The voice server's answer; else the engine's request.
    pub answer: bool,
    pub ssrc: u32,
    /// Milliseconds, any clock that both ends share.
    pub at: u64,
}

const WRITTEN: u64 = 1 << 63;
const ANSWER: u64 = 1 << 62;
const TIME: u64 = (1 << 30) - 1;
const CELLS: usize = 64;

/// Events from the engine's threads to the one that judges them: no lock, no allocation, and
/// when full the oldest go.
pub struct Events {
    next: AtomicUsize,
    cells: [AtomicU64; CELLS],
}

impl Events {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Events {
        Events {
            next: AtomicUsize::new(0),
            cells: [const { AtomicU64::new(0) }; CELLS],
        }
    }

    pub fn push(&self, e: Event) {
        let kind = if e.answer { ANSWER } else { 0 };
        let word = WRITTEN | kind | (e.at & TIME) << 32 | u64::from(e.ssrc);
        let at = self.next.fetch_add(1, Ordering::Relaxed) % CELLS;
        self.cells[at].store(word, Ordering::Release);
    }

    /// Takes the events since `read` (one reader only). `now` is the clock of [`Event::at`].
    pub fn drain(&self, read: &mut usize, now: u64) -> Vec<Event> {
        let next = self.next.load(Ordering::Acquire);
        let waiting = next.wrapping_sub(*read);
        if waiting > CELLS {
            *read = next.wrapping_sub(CELLS);
        }
        let mut out = Vec::new();
        while *read != next {
            let word = self.cells[*read % CELLS].swap(0, Ordering::Acquire);
            if word == 0 {
                // Counted but not written yet: next time.
                break;
            }
            *read = read.wrapping_add(1);
            let age = now.wrapping_sub(word >> 32) & TIME;
            out.push(Event {
                answer: word & ANSWER != 0,
                ssrc: word as u32,
                // A packet later than `now` was read gives an age of almost the whole range.
                at: if age > TIME / 2 {
                    now
                } else {
                    now.saturating_sub(age)
                },
            });
        }
        out
    }
}

/// The engine repeats an unanswered request after 0.2, 0.4 and 0.8 s and then every second, up to
/// 10 s (2.0.101989): this long without one means it stopped.
const QUIET_MS: u64 = 3_000;
/// Unanswered for this long, over this many requests: blocked. A call left earlier says nothing.
const BLOCKED_MS: u64 = 4_000;
const BLOCKED_SPAN_MS: u64 = 3_000;
const BLOCKED_REQUESTS: u32 = 5;

/// One connection's requests.
struct Series {
    ssrc: u32,
    first: u64,
    last: u64,
    requests: u32,
    /// The step changed while it ran: the filter has judged this flow already, so silence says
    /// nothing about the new step.
    stale: bool,
    /// Its silence was reported.
    told: bool,
}

/// Tells from the events whether voice works under the step in use.
#[derive(Default)]
pub struct Judge {
    step: Option<Step>,
    running: Vec<Series>,
    /// The last connection's outcome under `step`, and whether the proxy has it.
    outcome: Option<(bool, bool)>,
}

impl Judge {
    /// The step in use. A new one is judged afresh.
    pub fn set_step(&mut self, step: Option<Step>) {
        if step == self.step {
            return;
        }
        self.step = step;
        self.outcome = None;
        for s in &mut self.running {
            s.stale = true;
        }
    }

    pub fn see(&mut self, e: Event) {
        let known = self
            .running
            .iter()
            .position(|s| s.ssrc == e.ssrc && e.at.saturating_sub(s.last) <= QUIET_MS);
        if e.answer {
            if let Some(i) = known {
                self.running.swap_remove(i);
                self.outcome = Some((true, false));
            } else if self.outcome.is_none_or(|(works, _)| !works) {
                // The answer to a repeat, or to the second socket: news only after silence.
                self.outcome = Some((true, false));
            }
        } else if let Some(i) = known {
            let s = &mut self.running[i];
            s.last = s.last.max(e.at);
            s.requests += 1;
        } else {
            self.running.push(Series {
                ssrc: e.ssrc,
                first: e.at,
                last: e.at,
                requests: 1,
                stale: false,
                told: false,
            });
        }
    }

    /// Looks for connections that stay unanswered.
    pub fn tick(&mut self, now: u64) {
        for s in &mut self.running {
            if !s.stale
                && !s.told
                && s.requests >= BLOCKED_REQUESTS
                && now.saturating_sub(s.first) >= BLOCKED_MS
                && s.last - s.first >= BLOCKED_SPAN_MS
            {
                s.told = true;
                self.outcome = Some((false, false));
            }
        }
        self.running
            .retain(|s| now.saturating_sub(s.last) <= QUIET_MS);
    }

    /// The outcome the proxy does not have yet: one per connection. The same one again is news to
    /// it: a new network, "Pick again" or a proxy started anew forgets the last, and the step may
    /// stay the same.
    pub fn to_report(&self) -> Option<bool> {
        self.outcome
            .and_then(|(works, sent)| (!sent).then_some(works))
    }

    pub fn reported(&mut self) {
        if let Some((_, sent)) = &mut self.outcome {
            *sent = true;
        }
    }
}

/// What the settings and the proxy's ladder want now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    /// `[bypass] mode` is not `off`.
    pub on: bool,
    pub step: Option<Step>,
}

/// Follows `config.toml` and the ladder's status file, each read again only when it changed.
pub struct Files {
    config: (PathBuf, Option<Stamp>),
    status: (PathBuf, Option<Stamp>),
    wanted: Wanted,
}

type Stamp = (SystemTime, u64);

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl Files {
    pub fn new(paths: &Paths) -> Files {
        Files {
            config: (paths.config.clone(), None),
            status: (paths.data.join(STATUS_FILE), None),
            wanted: Wanted::default(),
        }
    }

    pub fn read(&mut self) -> Wanted {
        let now = stamp(&self.config.0);
        if now.is_none() {
            // No config: the defaults, which are off.
            self.wanted.on = false;
            self.config.1 = None;
        } else if now != self.config.1
            // Held by another program for a moment: the next look reads it.
            && let Ok(c) = Config::load(&self.config.0)
        {
            self.wanted.on = c.bypass.mode != Mode::Off;
            self.config.1 = now;
        }
        let now = stamp(&self.status.0);
        if now.is_none() {
            self.wanted.step = None;
            self.status.1 = None;
        } else if now != self.status.1
            // Half written: the next look reads it.
            && let Some(s) = std::fs::read(&self.status.0)
                .ok()
                .and_then(|b| serde_json::from_slice::<Status>(&b).ok())
        {
            self.wanted.step = match s.phase {
                Phase::Off | Phase::OtherTool => None,
                _ => s.voice_step,
            };
            self.status.1 = now;
        }
        if self.wanted.on {
            self.wanted.clone()
        } else {
            Wanted::default()
        }
    }
}

/// Starts it when `[bypass]` is on; `in_process`: a launch without the proxy, whose ladder picks
/// the recipe. Off, nothing is hooked and no thread runs.
pub fn start(log: &crate::log::Logger, in_process: bool) {
    let files = &mut Files::new(&Paths::resolve());
    if !files.read().on {
        return;
    }
    #[cfg(all(windows, target_arch = "x86_64"))]
    if in_process {
        log.log("voice flow: off (this launch has no proxy to pick a recipe)");
    } else {
        crate::hooks::voice_flow::watch(log);
    }
    #[cfg(not(all(windows, target_arch = "x86_64")))]
    {
        let _ = in_process;
        log.log("voice flow: not available on this system");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(kind: u8, len: u8, ssrc: u32) -> [u8; 8] {
        let s = ssrc.to_be_bytes();
        [0, kind, 0, len, s[0], s[1], s[2], s[3]]
    }

    fn light(name: &str) -> Option<Step> {
        Some(Step::Light(name.into()))
    }

    #[test]
    fn the_recipes_are_the_shared_names_with_real_packets() {
        let names: Vec<_> = RECIPES.iter().map(|r| r.name).collect();
        assert_eq!(names, phoecord_bypass::VOICE_RECIPES);
        for r in &RECIPES {
            // Never a discovery packet itself, never in need of fragments, never a flood.
            for (fake, times) in r.fakes {
                assert!((100..=1250).contains(&fake.len()) && fake.len() != DISCOVERY_LEN);
                assert!((1..=6).contains(times));
            }
            assert!(r.fakes.iter().map(|f| f.1).sum::<u8>() <= 9);
        }
        assert_eq!((STEAM.len(), STEAM[0]), (1200, 0xc5));
        assert_eq!((GOOGLE_2.len(), GOOGLE_2[0]), (1250, 0xc3));
        assert_eq!((GOOGLE_3.len(), STUN.len()), (1200, 100));
    }

    #[test]
    fn only_a_known_light_step_has_a_recipe() {
        assert_eq!(recipe_of(light("steam").as_ref()), Some(0));
        assert_eq!(recipe_of(light("google").as_ref()), Some(2));
        assert_eq!(recipe_of(light("split").as_ref()), None);
        assert_eq!(recipe_of(Some(&Step::Flow("steam".into()))), None);
        assert_eq!(recipe_of(Some(&Step::Direct)), None);
        assert_eq!(recipe_of(None), None);
    }

    #[test]
    fn the_discovery_packet_and_nothing_else() {
        assert_eq!(request_ssrc(head(1, 70, 5145)), Some(5145));
        assert_eq!(answer_ssrc(head(2, 70, 5145)), Some(5145));
        assert_eq!(request_ssrc(head(2, 70, 1)), None);
        assert_eq!(answer_ssrc(head(1, 70, 1)), None);
        assert_eq!(request_ssrc(head(1, 69, 1)), None);
        assert_eq!(request_ssrc([0x90, 0x78, 0, 70, 0, 0, 0, 1]), None);
        assert_eq!(request_ssrc([0x13, 0x37, 0xca, 0xfe, 0, 0, 0, 1]), None);
    }

    #[test]
    fn events_come_out_in_order_and_the_oldest_go_when_full() {
        let events = Events::new();
        let mut read = 0;
        let now = (TIME + 1) * 3 + 50;
        let e = |answer, ssrc, at| Event { answer, ssrc, at };
        events.push(e(false, u32::MAX, now - 100));
        events.push(e(true, 0, now));
        // Seen after `now` was read.
        events.push(e(true, 1, now + 5));
        assert_eq!(
            events.drain(&mut read, now),
            [
                e(false, u32::MAX, now - 100),
                e(true, 0, now),
                e(true, 1, now)
            ]
        );
        assert!(events.drain(&mut read, now).is_empty());
        for i in 0..100 {
            events.push(e(false, i, now));
        }
        let got: Vec<u32> = events
            .drain(&mut read, now)
            .iter()
            .map(|e| e.ssrc)
            .collect();
        assert_eq!(got, (36..100).collect::<Vec<_>>());
    }

    /// The engine's own schedule of repeats, from `start`.
    fn requests(judge: &mut Judge, ssrc: u32, start: u64, until: u64) {
        for at in [
            0, 200, 600, 1400, 2400, 3400, 4400, 5400, 6400, 7400, 8400, 9400,
        ] {
            if at <= until {
                judge.see(Event {
                    answer: false,
                    ssrc,
                    at: start + at,
                });
                judge.tick(start + at);
            }
        }
    }

    fn answer(judge: &mut Judge, ssrc: u32, at: u64) {
        judge.see(Event {
            answer: true,
            ssrc,
            at,
        });
    }

    #[test]
    fn an_answer_works_and_is_said_once_for_each_connection() {
        let mut j = Judge::default();
        requests(&mut j, 7, 1000, 200);
        assert_eq!(j.to_report(), None);
        answer(&mut j, 7, 1300);
        assert_eq!(j.to_report(), Some(true));
        // Not sent: still to report.
        assert_eq!(j.to_report(), Some(true));
        j.reported();
        answer(&mut j, 7, 1301);
        assert_eq!(j.to_report(), None);
        requests(&mut j, 8, 60_000, 0);
        answer(&mut j, 8, 60_050);
        assert_eq!(j.to_report(), Some(true));
        j.reported();
        j.tick(90_000);
        assert_eq!(j.to_report(), None);
    }

    #[test]
    fn silence_after_the_repeats_is_blocked_and_an_answer_undoes_it() {
        let mut j = Judge::default();
        requests(&mut j, 7, 1000, 3400);
        j.tick(1000 + 3900);
        assert_eq!(j.to_report(), None);
        j.tick(1000 + 4000);
        assert_eq!(j.to_report(), Some(false));
        j.reported();
        requests(&mut j, 7, 1000 + 4400, 0);
        j.tick(1000 + 4400);
        assert_eq!(j.to_report(), None, "once for a connection");
        answer(&mut j, 7, 1000 + 4500);
        assert_eq!(j.to_report(), Some(true));
    }

    #[test]
    fn a_call_left_early_says_nothing() {
        let mut j = Judge::default();
        requests(&mut j, 7, 1000, 1400);
        j.tick(10_000);
        assert_eq!(j.to_report(), None);
        // The same SSRC much later is another connection.
        requests(&mut j, 7, 50_000, 1400);
        j.tick(54_300);
        assert_eq!(j.to_report(), None);
    }

    #[test]
    fn a_new_step_is_judged_by_new_connections_and_said_again() {
        let mut j = Judge::default();
        requests(&mut j, 7, 0, 4400);
        assert_eq!(j.to_report(), Some(false));
        j.reported();
        j.set_step(light("steam"));
        for at in [5400, 6400, 7400, 8400, 9400] {
            j.see(Event {
                answer: false,
                ssrc: 7,
                at,
            });
            j.tick(at);
        }
        assert_eq!(j.to_report(), None);
        requests(&mut j, 8, 20_000, 4400);
        assert_eq!(j.to_report(), Some(false));
        j.reported();
        j.set_step(light("steam"));
        // The next call under the same step: said again.
        requests(&mut j, 9, 40_000, 4400);
        assert_eq!(j.to_report(), Some(false));
    }

    #[test]
    fn two_connections_at_once_do_not_mix() {
        let mut j = Judge::default();
        for at in [0, 200, 600, 1400] {
            for ssrc in [1, 2] {
                j.see(Event {
                    answer: false,
                    ssrc,
                    at,
                });
            }
        }
        answer(&mut j, 1, 1500);
        j.reported();
        j.tick(4000);
        assert_eq!(j.to_report(), None);
    }

    /// Switched off while another program held the file: off a look later, not never.
    #[cfg(windows)]
    #[test]
    fn a_config_that_could_not_be_read_is_read_at_the_next_look() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: dir.path().join("config.toml"),
            data: dir.path().to_owned(),
        };
        std::fs::write(&paths.config, "[bypass]\nmode = \"light\"\n").unwrap();
        let mut files = Files::new(&paths);
        assert!(files.read().on);
        std::fs::write(&paths.config, "[bypass]\nmode = \"off\"\n").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&paths.config)
            .unwrap();
        assert!(files.read().on, "not readable: what was known stays");
        drop(held);
        assert!(!files.read().on);
    }

    #[test]
    fn the_files_say_the_step_and_off_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths {
            config: dir.path().join("config.toml"),
            data: dir.path().to_owned(),
        };
        let status = dir.path().join(STATUS_FILE);
        let mut files = Files::new(&paths);
        assert_eq!(files.read(), Wanted::default());

        std::fs::write(&paths.config, "[bypass]\nmode = \"light\"\n").unwrap();
        assert_eq!(
            files.read(),
            Wanted {
                on: true,
                step: None
            }
        );
        let write = |phase, voice_step| {
            let s = Status {
                phase,
                voice_step,
                ..Status::default()
            };
            std::fs::write(&status, serde_json::to_vec(&s).unwrap()).unwrap();
        };
        write(Phase::Working, light("steam"));
        assert_eq!(files.read().step, light("steam"));
        // Half written: what was known stays.
        std::fs::write(&status, "{\"phase\":").unwrap();
        assert_eq!(files.read().step, light("steam"));
        write(Phase::OtherTool, light("google"));
        assert_eq!(files.read().step, None);
        write(Phase::Checking, light("google"));
        assert_eq!(files.read().step, light("google"));

        std::fs::write(&paths.config, "[bypass]\nmode = \"off\"\n").unwrap();
        assert_eq!(files.read(), Wanted::default());
    }
}
