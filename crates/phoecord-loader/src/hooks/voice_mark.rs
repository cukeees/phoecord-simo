//! FakeDeafen's marks on your own row under a voice channel (task P.98): while the switch is on,
//! the client draws the row with its own muted and deafened icons, as others see you. Nothing is
//! drawn by PhoeCord: the row builder gets a copy of your record with your own mute and deafen
//! flags set ([`crate::hooks::voice_user_row::Part::record`]).
//!
//! Which row is yours, and what is faked, is [`fake_deafen::own_voice`]: the account whose voice
//! state update joined the call, so with two accounts signed in the other's row stays as it is.
//! Your real flags are never cleared, only set.

use crate::hooks::found::Scan;
use crate::hooks::guard::LogFn;
use crate::hooks::voice_user_row::{Part, RECORD_MIN, Row};
use phoecord_plugins::fake_deafen::{self, OwnVoice};
use phoecord_sigs::table::voice::VoiceRowFlags;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

pub struct Marks {
    flags: VoiceRowFlags,
    log: LogFn,
    said: AtomicBool,
}

impl Marks {
    pub fn new(flags: VoiceRowFlags, log: LogFn) -> Marks {
        Marks {
            flags,
            log,
            said: AtomicBool::new(false),
        }
    }
}

/// The voice row builder's address and where its record keeps the flags, or why there are no marks
/// on this build. `base` is where the client's image is mapped.
pub fn locate(scan: &Scan<'_>, base: usize) -> Result<(usize, VoiceRowFlags), String> {
    let row = scan.voice_user_row().map_err(|e| e.to_string())?;
    let flags = match crate::structural::layouts().map(|l| &l.voice_row) {
        Some(Ok(flags)) => *flags,
        Some(Err(e)) => return Err(e.clone()),
        None => return Err("no structural layouts".to_owned()),
    };
    // A copy of the record is this long; what the row reads past it would be lost.
    if flags.last >= RECORD_MIN {
        return Err(format!("the record is longer: read at +{:#x}", flags.last));
    }
    Ok((base + row.rva as usize, flags))
}

/// Has the window drawn again when the marks on your row changed since the last call: the row is
/// not redrawn for a switch only PhoeCord knows of.
pub fn redraw_if_changed() {
    static SHOWN: Mutex<Option<OwnVoice>> = Mutex::new(None);
    if changed(&SHOWN, fake_deafen::own_voice()) {
        crate::hooks::element_rules::refresh::want();
    }
}

/// Keeps the marks of `own` in `shown`; whether they are others than before.
fn changed(shown: &Mutex<Option<OwnVoice>>, own: Option<OwnVoice>) -> bool {
    let own = own.filter(|own| own.mute || own.deaf);
    let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
    std::mem::replace(&mut *shown, own) != own
}

/// The flags to set in the record of `user`'s row.
fn marks(flags: &VoiceRowFlags, user: Option<u64>, own: Option<OwnVoice>) -> Vec<(usize, u8)> {
    let Some(own) = own.filter(|own| user == Some(own.user)) else {
        return Vec::new();
    };
    [(own.mute, flags.self_mute), (own.deaf, flags.self_deaf)]
        .into_iter()
        .filter_map(|(faked, at)| faked.then_some((at, 1)))
        .collect()
}

impl Part for Marks {
    fn record(&self, row: &Row) -> Vec<(usize, u8)> {
        let marks = marks(&self.flags, row.user, fake_deafen::own_voice());
        if marks.is_empty() {
            return marks;
        }
        // Switched off while running: what it said last stays, but is not shown.
        let on = crate::start::engine().is_none_or(|e| e.cfg().is_enabled("fake_deafen"));
        if !on {
            return Vec::new();
        }
        if !self.said.swap(true, Ordering::Relaxed) {
            (self.log)("fake deafen: your own voice row is drawn with the marks others see");
        }
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAGS: VoiceRowFlags = VoiceRowFlags {
        self_mute: 0x71,
        self_deaf: 0x72,
        last: 0x78,
    };

    #[test]
    fn the_window_is_drawn_again_only_for_other_marks() {
        let shown = Mutex::new(None);
        let own = |user, deaf| {
            Some(OwnVoice {
                user,
                mute: false,
                deaf,
            })
        };
        assert!(!changed(&shown, own(7, false)), "a call without a fake");
        assert!(changed(&shown, own(7, true)));
        assert!(!changed(&shown, own(7, true)));
        assert!(changed(&shown, own(8, true)), "the other account");
        assert!(changed(&shown, None));
        assert!(!changed(&shown, None));
    }

    #[test]
    fn only_your_own_row_is_marked_and_only_with_what_is_faked() {
        let own = |mute, deaf| {
            Some(OwnVoice {
                user: 7,
                mute,
                deaf,
            })
        };
        assert_eq!(
            marks(&FLAGS, Some(7), own(true, true)),
            [(0x71, 1), (0x72, 1)]
        );
        assert_eq!(marks(&FLAGS, Some(7), own(false, true)), [(0x72, 1)]);
        assert_eq!(marks(&FLAGS, Some(7), own(false, false)), []);
        assert_eq!(marks(&FLAGS, Some(8), own(true, true)), []);
        assert_eq!(marks(&FLAGS, None, own(true, true)), []);
        assert_eq!(marks(&FLAGS, Some(7), None), []);
    }
}
