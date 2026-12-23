//! USRBG's banners on the proxy transport (#978): every launch of Discord 2.0.x goes through the
//! proxy, since the loader cannot read its REST answers, so USRBG runs in the proxy, which gives a
//! listed user a stand-in banner hash in their profile. The picture URL hook's banner detour
//! (`super::cdn`) runs here, in the client, and reads this process's
//! `phoecord_plugins::picture_overrides::shared_pictures`. This keeps a `pictures.sub` connection
//! to the proxy, which counts the detour as in while the connection lives and pushes every change
//! of its banners (`pictures.push`) into that model.
//!
//! Only the banners the proxy pushed are ever changed or removed here: one named by hand in
//! `[plugins.picture_hook]` (`cdn::fill`, read when the loader starts) is left alone. When the
//! connection ends the pushed banners stay until the next one resets them: the client keeps the
//! stand-in hash it was given, and its banner would otherwise be a broken picture.
//!
//! The same shape as MessageLogger's marks push (`super::logger_marks`).

use crate::ipc::{self, Msg};
use phoecord_plugins::picture_overrides::PictureOverrides;
use std::collections::HashSet;
use std::io::BufRead;

/// What the loader took from the proxy.
#[derive(Default)]
pub struct Pushed {
    users: HashSet<u64>,
    /// The first banner was logged (one line for a live check).
    told: bool,
}

impl Pushed {
    /// Applies one `pictures.push` to `model`; returns the user of the first banner ever put.
    pub fn apply(
        &mut self,
        model: &PictureOverrides,
        reset: bool,
        banners: Vec<(u64, String)>,
        remove: &[u64],
    ) -> Option<u64> {
        if reset {
            for user in self.users.drain() {
                model.remove_banner(user);
            }
        }
        for user in remove {
            if self.users.remove(user) {
                model.remove_banner(*user);
            }
        }
        let mut first = None;
        for (user, url) in banners {
            // One named by hand in the config stays.
            if !self.users.contains(&user) && model.banner(user).is_some() {
                continue;
            }
            if model.set_banner(user, &url) {
                self.users.insert(user);
                if !std::mem::replace(&mut self.told, true) {
                    first = Some(user);
                }
            }
        }
        first
    }
}

/// Reads `pictures.push` lines into `model` until the connection ends; returns why it ended.
pub fn read_pushes(
    r: &mut impl BufRead,
    model: &PictureOverrides,
    pushed: &mut Pushed,
    log: &dyn Fn(&str),
) -> String {
    loop {
        match ipc::read_line(r) {
            Err(e) => return format!("read failed: {e}"),
            Ok(Err(e)) => return format!("dropped: {e}"),
            Ok(Ok(ipc::Read1::Eof)) => return "closed".to_string(),
            Ok(Ok(ipc::Read1::Line(line))) => match ipc::decode_line(&line) {
                Ok(Msg::PicturesPush {
                    reset,
                    banners,
                    remove,
                }) => {
                    // One frame for the whole push, so a banner on screen changes now.
                    if reset || !banners.is_empty() || !remove.is_empty() {
                        crate::hooks::element_rules::refresh::want_frame();
                    }
                    if let Some(user) = pushed.apply(model, reset, banners, &remove) {
                        log(&format!(
                            "{}: first USRBG banner from the proxy (user {user})",
                            super::cdn::ID
                        ));
                    }
                }
                Ok(_) => return "not a pictures.push".to_string(),
                Err(e) => return format!("bad line: {e}"),
            },
        }
    }
}

/// Keeps the push connection: subscribes, reads until it breaks, tries again with a growing
/// pause (an older proxy drops the subscription at once).
#[cfg(native_hooks)]
fn subscribe_forever() {
    use phoecord_plugins::picture_overrides::shared_pictures;
    use std::io::{BufReader, Write};
    use std::time::{Duration, Instant};
    const RECONNECT: Duration = Duration::from_secs(2);
    const RECONNECT_MAX: Duration = Duration::from_secs(30);
    let model = shared_pictures();
    let mut pushed = Pushed::default();
    let mut pause = RECONNECT;
    let mut said = false;
    let log = |l: &str| crate::log::Logger::from_env().log(l);
    loop {
        let began = Instant::now();
        let Ok(name) = crate::pipe::current_pipe_name() else {
            return;
        };
        if let Ok(mut f) = crate::pipe::connect_waiting(&name)
            && let Ok(line) = ipc::encode_line(&Msg::PicturesSub { banner: true })
            && f.write_all(&line).and_then(|()| f.flush()).is_ok()
        {
            let why = read_pushes(&mut BufReader::new(f), &model, &mut pushed, &log);
            if !said || began.elapsed() > RECONNECT_MAX {
                log(&format!(
                    "{}: USRBG banners push ended ({why})",
                    super::cdn::ID
                ));
                said = true;
            }
        }
        pause = if began.elapsed() > RECONNECT_MAX {
            RECONNECT
        } else {
            (pause * 2).min(RECONNECT_MAX)
        };
        std::thread::sleep(pause);
    }
}

/// Starts the push connection (once), on the proxy transport, after the banner detour went in.
#[cfg(native_hooks)]
pub fn start(log: &dyn Fn(&str)) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new()
            .name("phoecord-pictures".into())
            .spawn(subscribe_forever);
        match spawned {
            Ok(_) => log(&format!(
                "{}: the banner detour reads the proxy's USRBG banners (pictures.sub)",
                super::cdn::ID
            )),
            Err(e) => log(&format!("{}: no banners push thread ({e})", super::cdn::ID)),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn lines(msgs: &[Msg]) -> Vec<u8> {
        msgs.iter()
            .flat_map(|m| ipc::encode_line(m).unwrap())
            .collect()
    }

    #[test]
    fn pushed_banners_fill_the_model_and_leave_the_hand_named_ones() {
        let model = PictureOverrides::default();
        let mine = "https://e.org/mine.png";
        assert!(model.set_banner(9, mine));
        let said = Mutex::new(Vec::<String>::new());
        let log = |l: &str| said.lock().unwrap().push(l.to_string());
        let mut pushed = Pushed::default();
        let wire = lines(&[
            Msg::PicturesPush {
                reset: true,
                banners: vec![
                    (5, "https://usrbg.example/5".into()),
                    (9, "https://usrbg.example/9".into()),
                    (7, "http://not-https".into()),
                ],
                remove: Vec::new(),
            },
            Msg::PicturesPush {
                reset: false,
                banners: vec![(6, "https://usrbg.example/6".into())],
                remove: vec![9],
            },
        ]);
        let end = read_pushes(&mut wire.as_slice(), &model, &mut pushed, &log);
        assert_eq!(end, "closed");
        assert_eq!(model.banner(5).as_deref(), Some("https://usrbg.example/5"));
        assert_eq!(model.banner(6).as_deref(), Some("https://usrbg.example/6"));
        assert_eq!(model.banner(9).as_deref(), Some(mine), "named by hand");
        assert_eq!(model.banner(7), None);
        let said = said.lock().unwrap().clone();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("first USRBG banner from the proxy (user 5)"));
        // A new connection resets what came from the proxy, never the config's.
        let wire = lines(&[Msg::PicturesPush {
            reset: true,
            banners: Vec::new(),
            remove: vec![5],
        }]);
        read_pushes(&mut wire.as_slice(), &model, &mut pushed, &|_| {});
        assert_eq!(model.banner(5), None);
        assert_eq!(model.banner(6), None);
        assert_eq!(model.banner(9).as_deref(), Some(mine));
    }

    #[test]
    fn another_message_or_garbage_ends_the_connection() {
        let model = PictureOverrides::default();
        let mut pushed = Pushed::default();
        let wire = lines(&[Msg::AvatarsSub]);
        assert!(read_pushes(&mut wire.as_slice(), &model, &mut pushed, &|_| {}).contains("not a"));
        let garbage: &[u8] = b"nope\n";
        assert!(
            read_pushes(&mut { garbage }, &model, &mut pushed, &|_| {}).starts_with("bad line")
        );
    }
}
