//! SoundboardToVoice on a proxy launch (P.72): the plugin runs in the proxy, the microphone is in
//! this process. Once the detour ([`super::mic_block`]) is in, this keeps a `mic.sub` connection
//! to the proxy, which pushes the sounds to play (`mic.push`); each answer (`mic.done`) goes back
//! on a connection of its own, as a pipe end that waits in a read cannot write.

use crate::ipc::{self, Msg, WireMic};
use crate::log::Logger;
use phoecord_plugins::soundboard_to_voice::{
    MAX_FRAMES, Mic, PLUGIN_ID, Refused, VoiceMixer, unpack,
};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

const RECONNECT: Duration = Duration::from_secs(2);
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// A sound whose lines are still coming.
struct Coming {
    id: u64,
    sound: Vec<[f32; 2]>,
}

/// Runs what `mic.push` lines from `r` ask of `mixer` and hands each answer to `answer`, until
/// the connection ends or a line is not one of ours. Returns why.
pub fn read_pushes<R: BufRead>(
    r: &mut R,
    mixer: &dyn VoiceMixer,
    answer: &mut dyn FnMut(Msg),
) -> String {
    let mut coming: Option<Coming> = None;
    loop {
        let line = match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => l,
        };
        let (id, until, gain, samples, more) = match ipc::decode_line(&line) {
            Ok(Msg::MicPush {
                id,
                until,
                gain,
                samples,
                more,
            }) => (id, until, gain, samples, more),
            Ok(_) => return "not a mic.push".into(),
            Err(e) => return format!("bad line: {e}"),
        };
        if id == 0 {
            continue;
        }
        let Some(gain) = gain else {
            answer(done(id, Err(Refused::Microphone(mixer.microphone()))));
            continue;
        };
        let Some(part) = unpack(&samples) else {
            return "bad samples".into();
        };
        // Lines of another sound that never ended are dropped with it.
        let mut now = coming.take().filter(|c| c.id == id).unwrap_or(Coming {
            id,
            sound: Vec::new(),
        });
        if now.sound.len() + part.len() > MAX_FRAMES {
            return "a sound is too long".into();
        }
        now.sound.extend(part);
        if more {
            coming = Some(now);
        } else if until.is_some_and(|until| ipc::unix_ms() > until) {
            // This end did not read for a while: the proxy stopped waiting, and the click is
            // long past.
            answer(done(id, Err(Refused::Microphone(Mic::OutOfReach))));
        } else {
            answer(done(id, mixer.play(&now.sound, gain)));
        }
    }
}

fn done(id: u64, played: Result<(), Refused>) -> Msg {
    let (mic, full) = match played {
        Ok(()) => (Mic::Live, false),
        Err(Refused::Microphone(mic)) => (mic, false),
        Err(Refused::Full) => (Mic::Live, true),
    };
    Msg::MicDone {
        id,
        mic: match mic {
            Mic::OutOfReach => WireMic::OutOfReach,
            Mic::Silent => WireMic::Silent,
            Mic::Muted => WireMic::Muted,
            Mic::Live => WireMic::Live,
        },
        full,
    }
}

/// One `mic.sub` connection to the proxy at `name`, until it ends. Returns why it did.
pub fn serve(name: &str, mixer: &dyn VoiceMixer) -> std::io::Result<String> {
    let mut pipe = crate::pipe::connect_waiting(name)?;
    let line = ipc::encode_line(&Msg::MicSub {
        pid: Some(std::process::id()),
    })
    .map_err(std::io::Error::other)?;
    pipe.write_all(&line)?;
    pipe.flush()?;
    Ok(read_pushes(&mut BufReader::new(pipe), mixer, &mut |msg| {
        // The proxy waits for it only shortly and then goes on without.
        let _ = crate::pipe::send_all(name, &[msg]);
    }))
}

/// Keeps the connection for the life of the process.
pub fn serve_forever(mixer: &dyn VoiceMixer, log: &Logger) {
    let mut pause = RECONNECT;
    let mut said = false;
    loop {
        let began = Instant::now();
        let Ok(name) = crate::pipe::current_pipe_name() else {
            return log.log(&format!("{PLUGIN_ID}: no way to the proxy (no pipe name)"));
        };
        if let Ok(why) = serve(&name, mixer) {
            if !said || began.elapsed() > RECONNECT_MAX {
                log.log(&format!(
                    "{PLUGIN_ID}: the proxy's connection ended ({why})"
                ));
                said = true;
            }
            if began.elapsed() > RECONNECT_MAX {
                pause = RECONNECT;
            }
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(RECONNECT_MAX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use phoecord_plugins::soundboard_to_voice::pack;
    use std::io::Cursor;
    use std::sync::Mutex;

    /// The proxy's lines for `sound`.
    fn mic_lines(id: u64, sound: &[[f32; 2]], gain: f32) -> Vec<Msg> {
        let count = sound.len().div_ceil(ipc::MIC_FRAMES);
        sound
            .chunks(ipc::MIC_FRAMES)
            .enumerate()
            .map(|(i, part)| Msg::MicPush {
                id,
                until: None,
                gain: Some(gain),
                samples: pack(part),
                more: i + 1 < count,
            })
            .collect()
    }

    struct Fake {
        mic: Mic,
        full: bool,
        played: Mutex<Vec<(Vec<[f32; 2]>, f32)>>,
    }

    impl VoiceMixer for Fake {
        fn microphone(&self) -> Mic {
            self.mic
        }
        fn play(&self, sound: &[[f32; 2]], gain: f32) -> Result<(), Refused> {
            match (self.mic, self.full) {
                (Mic::Live, false) => {
                    self.played.lock().unwrap().push((sound.to_vec(), gain));
                    Ok(())
                }
                (Mic::Live, true) => Err(Refused::Full),
                (mic, _) => Err(Refused::Microphone(mic)),
            }
        }
        fn stop(&self) {}
    }

    fn run(fake: &Fake, msgs: &[Msg]) -> (String, Vec<Msg>) {
        let bytes: Vec<u8> = msgs
            .iter()
            .flat_map(|m| ipc::encode_line(m).unwrap())
            .collect();
        let mut answers = Vec::new();
        let end = read_pushes(&mut Cursor::new(bytes), fake, &mut |m| answers.push(m));
        (end, answers)
    }

    fn fake(mic: Mic) -> Fake {
        Fake {
            mic,
            full: false,
            played: Mutex::default(),
        }
    }

    fn answer(id: u64, mic: WireMic, full: bool) -> Msg {
        Msg::MicDone { id, mic, full }
    }

    #[test]
    fn a_sound_in_many_lines_is_played_once_whole() {
        let sound: Vec<[f32; 2]> = (0..ipc::MIC_FRAMES * 2 + 5)
            .map(|i| [(i % 100) as f32 / 100.0, -0.5])
            .collect();
        let mut msgs = vec![Msg::MicPush {
            id: 0,
            until: None,
            gain: None,
            samples: String::new(),
            more: false,
        }];
        msgs.extend(mic_lines(3, &sound, 1.5));
        assert_eq!(msgs.len(), 4);
        let f = fake(Mic::Live);
        let (end, answers) = run(&f, &msgs);
        assert_eq!(end, "closed");
        assert_eq!(answers, [answer(3, WireMic::Live, false)]);
        let played = f.played.lock().unwrap();
        assert_eq!((played.len(), played[0].1), (1, 1.5));
        assert_eq!(played[0].0.len(), sound.len());
        for (a, b) in played[0].0.iter().flatten().zip(sound.iter().flatten()) {
            assert!((a - b).abs() < 1e-3);
        }
    }

    #[test]
    fn the_microphone_is_told_and_a_refusal_too() {
        let ask = Msg::MicPush {
            id: 1,
            until: None,
            gain: None,
            samples: String::new(),
            more: false,
        };
        let play = mic_lines(2, &[[0.5, 0.5]; 10], 1.0).remove(0);
        for (mic, wire) in [
            (Mic::OutOfReach, WireMic::OutOfReach),
            (Mic::Silent, WireMic::Silent),
            (Mic::Muted, WireMic::Muted),
        ] {
            let f = fake(mic);
            let (_, answers) = run(&f, &[ask.clone(), play.clone()]);
            assert_eq!(answers, [answer(1, wire, false), answer(2, wire, false)]);
            assert!(f.played.lock().unwrap().is_empty());
        }
        let mut f = fake(Mic::Live);
        f.full = true;
        assert_eq!(run(&f, &[play]).1, [answer(2, WireMic::Live, true)]);
    }

    #[test]
    fn a_sound_read_too_late_is_not_played() {
        let at = |id, until_ms| {
            let mut line = mic_lines(id, &[[0.5, 0.5]; 10], 1.0).remove(0);
            if let Msg::MicPush { until, .. } = &mut line {
                *until = Some(until_ms);
            }
            line
        };
        // The first waited in the pipe past its moment; the second is in time.
        let f = fake(Mic::Live);
        let lines = [at(1, ipc::unix_ms() - 1), at(2, ipc::unix_ms() + 60_000)];
        let (_, answers) = run(&f, &lines);
        assert_eq!(
            answers,
            [
                answer(1, WireMic::OutOfReach, false),
                answer(2, WireMic::Live, false)
            ]
        );
        assert_eq!(f.played.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_unfinished_or_too_long_sound_is_not_played() {
        let mut lines = mic_lines(1, &vec![[0.5, 0.5]; ipc::MIC_FRAMES + 1], 1.0);
        lines.truncate(1);
        lines.extend(mic_lines(2, &[[0.25, 0.25]; 10], 1.0));
        let f = fake(Mic::Live);
        assert_eq!(run(&f, &lines).1, [answer(2, WireMic::Live, false)]);
        assert_eq!(f.played.lock().unwrap()[0].0.len(), 10);

        let f = fake(Mic::Live);
        let long = mic_lines(1, &vec![[0.5, 0.5]; MAX_FRAMES + 1], 1.0);
        let (end, answers) = run(&f, &long);
        assert_eq!(end, "a sound is too long");
        assert!(answers.is_empty() && f.played.lock().unwrap().is_empty());
        let (end, _) = run(&f, &[Msg::MicSub { pid: None }]);
        assert_eq!(end, "not a mic.push");
    }
}
