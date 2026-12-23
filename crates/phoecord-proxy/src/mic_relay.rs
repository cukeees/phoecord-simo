//! SoundboardToVoice's way to the microphone on a proxy launch (P.72): the plugin runs here, the
//! voice engine is in the client. The loader there subscribes with `mic.sub` once it is in the
//! engine; [`MicRelay`] pushes it the plugin's questions and sounds (`mic.push`) and waits shortly
//! for each answer (`mic.done`). With no loader, or no answer, the microphone is out of reach and
//! the plugin leaves the sound to Discord.
//!
//! Several clients can share one proxy. Each one's loader stays subscribed, and a sound goes only
//! to the loader of the client whose request is being answered ([`CLIENT`]): that client's user is
//! in the voice channel. With no loader of that client, the sound is left to Discord.

use crate::ipc::reply_to;
use phoecord_loader::ipc::{self, Msg, WireMic};
use phoecord_plugins::soundboard_to_voice::{Mic, Refused, VoiceMixer, pack};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::SocketAddr;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

/// How long an answer may take. The loader only looks at a few values or copies the samples.
const ANSWER: Duration = Duration::from_secs(2);
/// How long after the click the loader may still play a sound. Under [`ANSWER`], so that one it
/// does play is answered for in time.
const PLAY_WITHIN: Duration = Duration::from_millis(1500);

tokio::task_local! {
    /// Where the connection this task serves comes from ([`crate::server`]).
    pub static CLIENT: SocketAddr;
}

/// One client's `mic.sub` connection.
struct Loader {
    id: u64,
    pid: Option<u32>,
    queue: VecDeque<Msg>,
}

#[derive(Default)]
struct State {
    loaders: Vec<Loader>,
    /// Questions still waited for, and their answers.
    asked: HashMap<u64, Option<(Mic, bool)>>,
    last: u64,
}

impl State {
    fn loader(&mut self, id: u64) -> Option<&mut Loader> {
        self.loaders.iter_mut().find(|l| l.id == id)
    }

    /// The loader for a request of process `from` (`None`: not known). Never another known
    /// client's: with no way to tell, only a loader that is alone.
    fn target(&self, from: Option<u32>) -> Option<u64> {
        let alone = match &self.loaders[..] {
            [only] => Some(only),
            _ => None,
        };
        let loader = match from {
            Some(pid) => (self.loaders.iter().find(|l| l.pid == Some(pid)))
                .or_else(|| alone.filter(|l| l.pid.is_none())),
            None => alone,
        };
        loader.map(|l| l.id)
    }
}

pub struct MicRelay {
    state: Mutex<State>,
    changed: Condvar,
    answer: Duration,
    process_of: fn(SocketAddr) -> Option<u32>,
}

/// The proxy's relay.
pub fn shared() -> Arc<MicRelay> {
    static RELAY: OnceLock<Arc<MicRelay>> = OnceLock::new();
    RELAY
        .get_or_init(|| Arc::new(MicRelay::new(ANSWER)))
        .clone()
}

impl MicRelay {
    pub(crate) fn new(answer: Duration) -> MicRelay {
        MicRelay {
            state: Mutex::default(),
            changed: Condvar::new(),
            answer,
            process_of: crate::peer::process_of,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Pushes what the plugin asks to the loader of process `pid` on `writer` until that breaks
    /// or the same client subscribes again; a keep-alive every `tick`. Returns why it ended.
    pub fn serve<W: Write>(&self, writer: &mut W, pid: Option<u32>, tick: Duration) -> String {
        let me = {
            let mut s = self.state();
            s.last += 1;
            let id = s.last;
            s.loaders.retain(|l| l.pid != pid);
            s.loaders.push(Loader {
                id,
                pid,
                queue: VecDeque::new(),
            });
            id
        };
        self.changed.notify_all();
        tracing::info!("soundboard_to_voice: a client's microphone is within reach");
        let end = loop {
            let lines: Vec<Msg> = {
                let waiting = |s: &mut State| s.loader(me).is_some_and(|l| l.queue.is_empty());
                let (mut s, _) = self
                    .changed
                    .wait_timeout_while(self.state(), tick, waiting)
                    .unwrap_or_else(PoisonError::into_inner);
                let Some(loader) = s.loader(me) else {
                    break "mic push: the client subscribed again".to_string();
                };
                loader.queue.drain(..).collect()
            };
            let idle = [Msg::MicPush {
                id: 0,
                until: None,
                gain: None,
                samples: String::new(),
                more: false,
            }];
            let lines = if lines.is_empty() { &idle[..] } else { &lines };
            if let Err(e) = lines.iter().try_for_each(|m| reply_to(writer, m)) {
                break format!("mic push: write failed: {e}");
            }
        };
        self.state().loaders.retain(|l| l.id != me);
        self.changed.notify_all();
        end
    }

    /// The loader's answer to question `id`; one nobody waits for any more is dropped.
    pub fn done(&self, id: u64, mic: WireMic, full: bool) {
        if let Some(answer) = self.state().asked.get_mut(&id) {
            let mic = match mic {
                WireMic::OutOfReach => Mic::OutOfReach,
                WireMic::Silent => Mic::Silent,
                WireMic::Muted => Mic::Muted,
                WireMic::Live => Mic::Live,
            };
            *answer = Some((mic, full));
        }
        self.changed.notify_all();
    }

    /// Asks the loader with the lines `ask` makes for the question's id, and waits for its answer.
    fn ask(&self, ask: impl FnOnce(u64) -> Vec<Msg>) -> Option<(Mic, bool)> {
        // Looked up before the lock: it reads the system's connection table.
        let from = CLIENT
            .try_with(|peer| (self.process_of)(*peer))
            .ok()
            .flatten();
        let mut s = self.state();
        let Some(loader) = s.target(from) else {
            if !s.loaders.is_empty() {
                tracing::debug!(
                    "soundboard_to_voice: no microphone of the client that asked ({from:?})"
                );
            }
            return None;
        };
        s.last += 1;
        let id = s.last;
        s.loader(loader)?.queue.extend(ask(id));
        s.asked.insert(id, None);
        self.changed.notify_all();
        let waiting =
            |s: &mut State| s.loader(loader).is_some() && matches!(s.asked.get(&id), Some(None));
        let (mut s, _) = self
            .changed
            .wait_timeout_while(s, self.answer, waiting)
            .unwrap_or_else(PoisonError::into_inner);
        let answer = s.asked.remove(&id).flatten();
        if answer.is_none() {
            // Said to be unplayed: what of it was not sent yet must not play later.
            if let Some(loader) = s.loader(loader) {
                loader
                    .queue
                    .retain(|m| !matches!(m, Msg::MicPush { id: of, .. } if *of == id));
            }
        }
        answer
    }
}

/// The `mic.push` lines that play `sound`.
fn mic_lines(id: u64, sound: &[[f32; 2]], gain: f32) -> Vec<Msg> {
    let until = Some(ipc::unix_ms() + PLAY_WITHIN.as_millis() as u64);
    let count = sound.len().div_ceil(ipc::MIC_FRAMES);
    sound
        .chunks(ipc::MIC_FRAMES)
        .enumerate()
        .map(|(i, part)| Msg::MicPush {
            id,
            until,
            gain: Some(gain),
            samples: pack(part),
            more: i + 1 < count,
        })
        .collect()
}

impl VoiceMixer for MicRelay {
    fn microphone(&self) -> Mic {
        self.ask(|id| {
            vec![Msg::MicPush {
                id,
                until: None,
                gain: None,
                samples: String::new(),
                more: false,
            }]
        })
        .map_or(Mic::OutOfReach, |(mic, _)| mic)
    }

    fn play(&self, sound: &[[f32; 2]], gain: f32) -> Result<(), Refused> {
        if sound.is_empty() {
            return Ok(());
        }
        match self.ask(|id| mic_lines(id, sound, gain)) {
            Some((Mic::Live, false)) => Ok(()),
            Some((Mic::Live, true)) => Err(Refused::Full),
            Some((mic, _)) => Err(Refused::Microphone(mic)),
            None => Err(Refused::Microphone(Mic::OutOfReach)),
        }
    }

    /// Nothing stops sounds from here: a muted or ended call does in the client.
    fn stop(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// The loader's end: every line the relay writes goes to a channel.
    struct Pipe(mpsc::Sender<Msg>);

    impl Write for Pipe {
        fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
            let msg = ipc::decode_line(line.strip_suffix(b"\n").unwrap()).unwrap();
            self.0
                .send(msg)
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
            Ok(line.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    const TICK: Duration = Duration::from_millis(20);

    #[test]
    fn with_no_loader_the_microphone_is_out_of_reach_at_once() {
        let relay = MicRelay::new(Duration::from_secs(60));
        assert_eq!(relay.microphone(), Mic::OutOfReach);
        assert_eq!(
            relay.play(&[[0.5, 0.5]], 1.0),
            Err(Refused::Microphone(Mic::OutOfReach))
        );
    }

    #[test]
    fn questions_and_sounds_are_answered_by_the_loader() {
        let relay = MicRelay::new(Duration::from_secs(10));
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|s| {
            let served = s.spawn(|| relay.serve(&mut Pipe(tx), None, TICK));
            // The loader: live, takes the first sound, then full, then muted.
            let loader = s.spawn(|| {
                let mut sounds = Vec::new();
                for msg in &rx {
                    let Msg::MicPush {
                        id,
                        gain,
                        samples,
                        more,
                        ..
                    } = msg
                    else {
                        panic!("{msg:?}");
                    };
                    match (id, gain, more) {
                        (0, ..) | (_, Some(_), true) => {}
                        (_, None, _) => relay.done(id, WireMic::Live, false),
                        (_, Some(_), false) => {
                            sounds.push(samples);
                            match sounds.len() {
                                1 => relay.done(id, WireMic::Live, false),
                                2 => relay.done(id, WireMic::Live, true),
                                _ => {
                                    relay.done(id, WireMic::Muted, false);
                                    break;
                                }
                            }
                        }
                    }
                }
                drop(rx);
                sounds.len()
            });
            while relay.state().loaders.is_empty() {
                std::thread::yield_now();
            }
            assert_eq!(relay.microphone(), Mic::Live);
            let sound = vec![[0.5, 0.5]; ipc::MIC_FRAMES * 3];
            assert_eq!(relay.play(&sound, 1.0), Ok(()));
            assert_eq!(relay.play(&sound, 1.0), Err(Refused::Full));
            assert_eq!(
                relay.play(&sound, 1.0),
                Err(Refused::Microphone(Mic::Muted))
            );
            assert_eq!(loader.join().unwrap(), 3);
            // The client is gone: the next keep-alive finds out.
            assert!(served.join().unwrap().contains("write failed"));
        });
        assert_eq!(relay.microphone(), Mic::OutOfReach);
        assert!(relay.state().asked.is_empty() && relay.state().loaders.is_empty());
    }

    #[test]
    fn a_loader_that_does_not_answer_is_not_waited_for_long() {
        let relay = MicRelay::new(Duration::from_millis(30));
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(|| relay.serve(&mut Pipe(tx), None, TICK));
            while relay.state().loaders.is_empty() {
                std::thread::yield_now();
            }
            assert_eq!(relay.microphone(), Mic::OutOfReach);
            // Its late answer is nobody's.
            relay.done(2, WireMic::Live, false);
            assert!(relay.state().asked.is_empty());
            drop(rx);
        });
    }

    #[test]
    fn a_sound_nobody_took_in_time_is_not_sent_later() {
        let relay = MicRelay::new(Duration::from_millis(30));
        relay.state().loaders.push(Loader {
            id: 1,
            pid: None,
            queue: VecDeque::new(),
        });
        assert_eq!(
            relay.play(&vec![[0.5, 0.5]; ipc::MIC_FRAMES * 2], 1.0),
            Err(Refused::Microphone(Mic::OutOfReach))
        );
        assert!(relay.state().loaders[0].queue.is_empty());
    }

    #[test]
    fn a_new_loader_takes_the_place_of_the_old_one() {
        let relay = MicRelay::new(Duration::from_millis(30));
        let (old, _old) = mpsc::channel();
        let (new, news) = mpsc::channel();
        std::thread::scope(|s| {
            let first = s.spawn(|| relay.serve(&mut Pipe(old), Some(1), TICK));
            while relay.state().loaders.is_empty() {
                std::thread::yield_now();
            }
            let second = s.spawn(|| relay.serve(&mut Pipe(new), Some(1), TICK));
            assert!(first.join().unwrap().contains("subscribed again"));
            assert_eq!(relay.state().loaders.len(), 1);
            drop(news);
            assert!(second.join().unwrap().contains("write failed"));
        });
        assert!(relay.state().loaders.is_empty());
    }

    #[test]
    fn a_second_clients_loader_does_not_take_the_first_ones_place() {
        let relay = MicRelay::new(Duration::from_millis(30));
        let (one, ones) = mpsc::channel();
        let (two, twos) = mpsc::channel();
        std::thread::scope(|s| {
            let first = s.spawn(|| relay.serve(&mut Pipe(one), Some(1), TICK));
            ones.recv().unwrap();
            s.spawn(|| relay.serve(&mut Pipe(two), Some(2), TICK));
            twos.recv().unwrap();
            std::thread::sleep(TICK * 5);
            let dropped = first.is_finished();
            drop((ones, twos));
            assert!(!dropped, "the first client's loader was cut off");
        });
    }

    /// The client a connection comes from, in tests: its port is its process.
    fn port(peer: SocketAddr) -> Option<u32> {
        Some(u32::from(peer.port()))
    }

    #[test]
    fn a_sound_goes_only_to_the_client_that_asked_for_it() {
        let mut relay = MicRelay::new(Duration::from_secs(10));
        relay.process_of = port;
        let relay = &relay;
        let (one, ones) = mpsc::channel();
        let (two, twos) = mpsc::channel();
        // Each client's loader answers, and says which sounds it got.
        let loader = |lines: mpsc::Receiver<Msg>| {
            move || {
                let mut sounds = 0;
                for msg in &lines {
                    match msg {
                        Msg::MicPush { id: 0, .. } => {}
                        Msg::MicPush { id, gain, .. } => {
                            sounds += usize::from(gain.is_some());
                            relay.done(id, WireMic::Live, false);
                            if gain.is_some() {
                                break;
                            }
                        }
                        other => panic!("{other:?}"),
                    }
                }
                sounds
            }
        };
        let ask = |pid: u16| {
            CLIENT.sync_scope(SocketAddr::from(([127, 0, 0, 1], pid)), || {
                (relay.microphone(), relay.play(&[[0.5, 0.5]], 1.0))
            })
        };
        let out = (Mic::OutOfReach, Err(Refused::Microphone(Mic::OutOfReach)));
        std::thread::scope(|s| {
            s.spawn(|| relay.serve(&mut Pipe(one), Some(1), TICK));
            let first = s.spawn(loader(ones));
            while relay.state().loaders.is_empty() {
                std::thread::yield_now();
            }
            // Another client's click, with only the first one's loader there.
            assert_eq!(ask(2), out);
            s.spawn(|| relay.serve(&mut Pipe(two), Some(2), TICK));
            let second = s.spawn(loader(twos));
            while relay.state().loaders.len() < 2 {
                std::thread::yield_now();
            }
            // No way to tell whose, and a third client: nobody's microphone.
            assert_eq!(relay.microphone(), Mic::OutOfReach);
            assert_eq!(ask(3), out);
            assert_eq!(ask(1), (Mic::Live, Ok(())));
            assert_eq!(first.join().unwrap(), 1);
            assert!(!second.is_finished());
            assert_eq!(ask(2), (Mic::Live, Ok(())));
            assert_eq!(second.join().unwrap(), 1);
        });
    }
}
