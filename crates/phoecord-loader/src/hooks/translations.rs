//! Translate's per-message translations and message channels on the proxy transport: the proxy
//! runs the plugin, so without this subscription `Translations::in_rows` stays false in the proxy
//! (causing the Translate menu action to emit an ephemeral chat message) and the loader's rows have
//! nothing to draw. This keeps a `translate.sub` connection to the proxy, which pushes changes
//! (`translate.push`) into the loader's `phoecord_plugins::translate::shared_translations`.

use crate::ipc::{self, Msg, WireTranslation, WireTranslationState};
use phoecord_plugins::translate::{MessageTranslation, Translations};
use std::io::BufRead;
#[cfg(native_hooks)]
use std::sync::OnceLock;
#[cfg(native_hooks)]
use std::time::{Duration, Instant};

#[cfg(native_hooks)]
const RECONNECT: Duration = Duration::from_secs(2);
#[cfg(native_hooks)]
const RECONNECT_MAX: Duration = Duration::from_secs(30);

/// Messages whose translation or channel changed since the last frame, waiting for the UI thread
/// to mark their rows dirty ([`take_dirty`]).
static DIRTY: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
const DIRTY_MAX: usize = 256;

/// The message ids [`apply`] updated since the last call, drained by
/// [`super::row_ui::repaint_marked`].
pub fn take_dirty() -> Vec<u64> {
    std::mem::take(&mut *DIRTY.lock().unwrap_or_else(|e| e.into_inner()))
}

fn translation_of(state: &WireTranslationState) -> MessageTranslation {
    match state {
        WireTranslationState::Translating => MessageTranslation::Translating,
        WireTranslationState::Translated {
            native,
            text,
            source_language,
        } => MessageTranslation::Translated {
            native: *native,
            text: text.clone(),
            source_language: source_language.clone(),
        },
        WireTranslationState::Sent {
            original,
            source_language,
        } => MessageTranslation::Sent {
            original: original.clone(),
            source_language: source_language.clone(),
        },
        WireTranslationState::Failed { error } => MessageTranslation::Failed {
            error: error.clone(),
        },
    }
}

/// Applies one `translate.push` to `model`, queueing changed rows for repaint.
pub fn apply(
    model: &Translations,
    reset: bool,
    entries: &[WireTranslation],
    remove: &[u64],
    channels: &[(u64, u64)],
) {
    let mut dirty = Vec::new();
    if reset {
        dirty.extend(model.all().into_iter().map(|(id, _)| id));
        model.clear();
    }
    for entry in entries {
        let next = translation_of(&entry.state);
        if model.get(entry.id).as_ref() != Some(&next) {
            dirty.push(entry.id);
        }
        model.put(entry.id, next);
    }
    for id in remove {
        if model.get(*id).is_some() {
            dirty.push(*id);
        }
        model.dismiss(*id);
    }
    for &(id, channel) in channels {
        if model.channel_of(id) != Some(channel) {
            dirty.push(id);
        }
        model.put_channel(id, channel);
    }
    if !dirty.is_empty() {
        let mut queue = DIRTY.lock().unwrap_or_else(|e| e.into_inner());
        queue.extend(dirty);
        let over = queue.len().saturating_sub(DIRTY_MAX);
        queue.drain(..over);
    }
}

/// Reads `translate.push` lines from `r` into `model` until the connection ends. Returns why.
pub fn read_pushes<R: BufRead>(r: &mut R, model: &Translations) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::TranslatePush {
                    reset,
                    entries,
                    remove,
                    channels,
                }) => apply(model, reset, &entries, &remove, &channels),
                Ok(_) => return "not a translate.push".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// Tells the proxy to forget the translation of `message` after the user clicks "Dismiss".
#[cfg(native_hooks)]
pub fn dismiss_remote(message: u64) {
    #[cfg(all(native_hooks, feature = "dll"))]
    if crate::worker::in_process().is_some() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name("phoecord-translate-dismiss".into())
        .spawn(move || {
            use std::io::Write;
            let Ok(name) = crate::pipe::current_pipe_name() else {
                return;
            };
            if let Ok(mut f) = crate::pipe::connect(&name)
                && let Ok(line) = ipc::encode_line(&Msg::TranslateDismiss { message })
            {
                let _ = f.write_all(&line).and_then(|()| f.flush());
            }
        });
}

#[cfg(native_hooks)]
fn subscribe_forever() {
    use std::io::{BufReader, Write};
    let model = phoecord_plugins::translate::shared_translations();
    let mut pause = RECONNECT;
    let mut said = false;
    loop {
        let began = Instant::now();
        let Ok(name) = crate::pipe::current_pipe_name() else {
            return;
        };
        #[cfg(all(native_hooks, feature = "dll"))]
        if crate::worker::in_process().is_some() {
            return;
        }
        if let Ok(mut f) = crate::pipe::connect_waiting(&name)
            && let Ok(line) = ipc::encode_line(&Msg::TranslateSub)
            && f.write_all(&line).and_then(|()| f.flush()).is_ok()
        {
            let why = read_pushes(&mut BufReader::new(f), &model);
            if !said || began.elapsed() > RECONNECT_MAX {
                crate::log::Logger::from_env()
                    .log(&format!("translate: proxy subscription ended ({why})"));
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

/// Starts the background subscription to the proxy's `translate` model, once per process.
#[cfg(native_hooks)]
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        if let Err(e) = std::thread::Builder::new()
            .name("phoecord-translate-sub".into())
            .spawn(subscribe_forever)
        {
            crate::log::Logger::from_env()
                .log(&format!("translate: proxy subscription not started ({e})"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushes_sync_translations_channels_and_dismissals() {
        let model = Translations::default();
        let mut reader = std::io::Cursor::new(
            [
                ipc::encode_line(&Msg::TranslatePush {
                    reset: true,
                    entries: vec![WireTranslation {
                        id: 10,
                        state: WireTranslationState::Translated {
                            native: false,
                            text: "Olá".into(),
                            source_language: "English".into(),
                        },
                    }],
                    remove: Vec::new(),
                    channels: vec![(10, 99), (11, 99)],
                })
                .unwrap(),
                ipc::encode_line(&Msg::TranslatePush {
                    reset: false,
                    entries: Vec::new(),
                    remove: vec![10],
                    channels: Vec::new(),
                })
                .unwrap(),
            ]
            .concat(),
        );
        let end = read_pushes(&mut reader, &model);
        assert_eq!(end, "closed");
        assert_eq!(model.get(10), None);
        assert_eq!(model.channel_of(10), Some(99));
        assert_eq!(model.channel_of(11), Some(99));
        let dirty = take_dirty();
        assert!(dirty.contains(&10) && dirty.contains(&11), "{dirty:?}");
    }
}
