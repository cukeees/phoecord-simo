//! FakeNitro's received emoji and stickers on the proxy transport: the plugin runs in the proxy, so
//! the rows' own [`phoecord_plugins::fake_nitro_view`] stays empty. This keeps a `fakenitro.sub`
//! connection to the proxy, which pushes each such message's emoji and sticker ids
//! (`fakenitro.push`); the rows build the pictures' addresses from them, always on Discord's CDN.
//! While the connection stays open the proxy's plugin hides the embeds the pictures replace, so it
//! is made only where the rows can draw pictures.

use crate::ipc::{self, Msg, WireFake};
use phoecord_plugins::fake_nitro_view::{FakeEmoji, FakeSticker, Transformed, View};
use std::io::BufRead;
#[cfg(native_hooks)]
use std::sync::OnceLock;
use std::time::Instant;

#[cfg(native_hooks)]
const RECONNECT: std::time::Duration = std::time::Duration::from_secs(2);
#[cfg(native_hooks)]
const RECONNECT_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// What a row draws of `wire`, at most what one line may carry.
fn shown(wire: &WireFake) -> Transformed {
    Transformed {
        emojis: wire
            .emojis
            .iter()
            .take(ipc::FAKE_EMOJIS)
            .map(|&(id, animated)| FakeEmoji {
                range: 0..0,
                id,
                name: String::new(),
                animated,
            })
            .collect(),
        stickers: wire
            .stickers
            .iter()
            .take(ipc::FAKE_STICKERS)
            .map(|&(id, gif)| FakeSticker {
                range: None,
                id,
                name: String::new(),
                gif,
            })
            .collect(),
        hidden: Vec::new(),
    }
}

/// Applies one `fakenitro.push` to `view`; the messages whose rows it changed.
fn apply(view: &View, reset: bool, entries: &[WireFake], remove: &[u64]) -> Vec<u64> {
    let mut changed = if reset { view.forget_all() } else { Vec::new() };
    for entry in entries {
        if view.put(entry.id, shown(entry)) && !changed.contains(&entry.id) {
            changed.push(entry.id);
        }
    }
    changed.extend(remove.iter().copied().filter(|&id| view.forget(id)));
    changed
}

/// Reads `fakenitro.push` lines from `r` into `view` until the connection ends, telling `redraw`
/// of each changed message. Returns why.
pub fn read_pushes<R: BufRead>(r: &mut R, view: &View, redraw: impl Fn(u64)) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("bad line: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".into(),
            Ok(Ok(ipc::Read1::Line(l))) => match ipc::decode_line(&l) {
                Ok(Msg::FakeNitroPush {
                    reset,
                    entries,
                    remove,
                }) => apply(view, reset, &entries, &remove)
                    .into_iter()
                    .for_each(&redraw),
                Ok(_) => return "not a fakenitro.push".into(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

#[cfg(native_hooks)]
fn subscribe_forever() {
    use std::io::{BufReader, Write};
    let view = phoecord_plugins::fake_nitro_view::shared_view();
    let mut pause = RECONNECT;
    let mut said = false;
    loop {
        let began = Instant::now();
        let Ok(name) = crate::pipe::current_pipe_name() else {
            return;
        };
        if crate::worker::in_process().is_some() {
            return;
        }
        if let Ok(mut f) = crate::pipe::connect_waiting(&name)
            && let Ok(line) = ipc::encode_line(&Msg::FakeNitroSub)
            && f.write_all(&line).and_then(|()| f.flush()).is_ok()
        {
            let why = read_pushes(&mut BufReader::new(f), &view, |id| {
                super::row_ui::redraw_at(id, Instant::now());
            });
            if !said || began.elapsed() > RECONNECT_MAX {
                crate::log::Logger::from_env()
                    .log(&format!("fake_nitro: proxy subscription ended ({why})"));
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

/// The message rows are hooked: when they draw pictures, this process's plugin is told, and on the
/// proxy transport the proxy's (by the subscription, once per process and with the plugin on).
#[cfg(native_hooks)]
pub fn start() {
    use phoecord_transport::config::{Config, Paths};
    static STARTED: OnceLock<()> = OnceLock::new();
    if !crate::worker::ROW_IMAGES.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    // The proxy transport has no plugin here to hear it.
    phoecord_plugins::fake_nitro_view::shared_view().show_images();
    if crate::worker::in_process().is_some()
        || !super::message_row::rows_known()
        || !Config::load(&Paths::resolve().config).is_ok_and(|cfg| cfg.is_enabled("fake_nitro"))
    {
        return;
    }
    STARTED.get_or_init(|| {
        if let Err(e) = std::thread::Builder::new()
            .name("phoecord-fakenitro-sub".into())
            .spawn(subscribe_forever)
        {
            crate::log::Logger::from_env()
                .log(&format!("fake_nitro: proxy subscription not started ({e})"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn push(reset: bool, entries: Vec<WireFake>, remove: Vec<u64>) -> Vec<u8> {
        ipc::encode_line(&Msg::FakeNitroPush {
            reset,
            entries,
            remove,
        })
        .unwrap()
    }

    fn wave(id: u64) -> WireFake {
        WireFake {
            id,
            emojis: vec![(111, true)],
            stickers: vec![(7, false)],
        }
    }

    #[test]
    fn pushes_put_and_take_a_messages_pictures_and_redraw_only_what_changed() {
        let view = View::default();
        let redrawn = RefCell::new(Vec::new());
        let read = |lines: Vec<Vec<u8>>| {
            let end = read_pushes(&mut std::io::Cursor::new(lines.concat()), &view, |id| {
                redrawn.borrow_mut().push(id)
            });
            (end, redrawn.take())
        };
        let (end, ids) = read(vec![push(true, vec![wave(5), wave(6)], vec![])]);
        assert_eq!((end.as_str(), ids), ("closed", vec![5, 6]));
        let shown = view.message(5).unwrap();
        assert_eq!(
            shown.emojis[0].image_url(64),
            "https://cdn.discordapp.com/emojis/111.gif?size=64"
        );
        assert_eq!(
            shown.stickers[0].image_url(160),
            "https://media.discordapp.net/stickers/7.png?size=160"
        );
        // A keep-alive and the same again redraw nothing.
        let same = read(vec![
            push(false, vec![], vec![]),
            push(false, vec![wave(5)], vec![]),
        ]);
        assert!(same.1.is_empty());
        // The plugin went off: the pictures go.
        assert_eq!(read(vec![push(false, vec![], vec![5, 9])]).1, [5]);
        assert_eq!(view.message(5), None);
        assert_eq!(read(vec![push(true, vec![], vec![])]).1, [6]);
        assert_eq!(view.message(6), None);
    }

    #[test]
    fn a_line_cannot_make_a_row_draw_more_than_its_share() {
        let view = View::default();
        let many = WireFake {
            id: 5,
            emojis: vec![(1, false); 100],
            stickers: vec![(2, false); 100],
        };
        apply(&view, false, &[many], &[]);
        let shown = view.message(5).unwrap();
        assert_eq!(
            (shown.emojis.len(), shown.stickers.len()),
            (ipc::FAKE_EMOJIS, ipc::FAKE_STICKERS)
        );
    }
}
