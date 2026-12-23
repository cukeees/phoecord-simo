//! A log-only probe of `ProfileView`'s state, for builds where the viewed user's offset is not
//! known (Discord 2.0.x): the profile surface stays off there, and this lists, for the first few
//! profiles opened, every word of the view that reads as a user id, with its offset. Comparing
//! two profiles (your own and someone else's) gives the offset the profile wrap reads
//! (`view_layout::ViewLayout::profile_user`). It writes nothing.

use super::abi::Memory;
use super::view_wrap::{RenderCall, ViewHook};
use crate::hooks::guard::LogFn;
use std::sync::Mutex;

/// How much of the view is read (0.1.0.2498's offset is 0x10a0).
const SPAN: usize = 0x2000;
/// How many distinct profiles are logged per launch.
const PROFILES: usize = 4;
/// The most ids listed per profile.
const IDS: usize = 48;

/// The probe on `ProfileView`'s render.
pub struct ProfileProbe<M: Memory + Send + Sync + 'static> {
    mem: M,
    log: LogFn,
    /// The id sets already logged.
    seen: Mutex<Vec<Vec<(usize, u64)>>>,
}

impl<M: Memory + Send + Sync + 'static> ProfileProbe<M> {
    pub fn new(mem: M, log: LogFn) -> ProfileProbe<M> {
        ProfileProbe {
            mem,
            log,
            seen: Mutex::new(Vec::new()),
        }
    }
}

/// Every word of `view` (read through `word`, `SPAN` bytes) that reads as a user id, with its
/// offset.
pub fn ids_in(word: impl Fn(usize) -> Option<usize>, view: usize) -> Vec<(usize, u64)> {
    (0..SPAN)
        .step_by(8)
        .filter_map(|off| {
            let v = word(view.checked_add(off)?)? as u64;
            crate::ui::context_menu::plausible_user_id(v).then_some((off, v))
        })
        .take(IDS)
        .collect()
}

impl<M: Memory + Send + Sync + 'static> ViewHook for ProfileProbe<M> {
    fn after(&self, call: &RenderCall) {
        let Ok(mut seen) = self.seen.try_lock() else {
            return;
        };
        if seen.len() >= PROFILES {
            return;
        }
        let ids = ids_in(|a| self.mem.word(a), call.state);
        if ids.is_empty() || seen.contains(&ids) {
            return;
        }
        let list = ids
            .iter()
            .map(|(off, v)| format!("+{off:#x}={v}"))
            .collect::<Vec<_>>()
            .join(" ");
        (self.log)(&format!(
            "profile probe #{}: user ids in ProfileView's state: {list}",
            seen.len() + 1
        ));
        seen.push(ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_that_read_as_user_ids_are_listed() {
        let id: u64 = 1_219_803_151_180_370_021;
        let words = |a: usize| match a {
            0x1010 => Some(id as usize),
            0x1018 => Some(5),
            a if a < 0x1000 + SPAN => Some(0),
            _ => None,
        };
        assert_eq!(ids_in(words, 0x1000), [(0x10, id)]);
    }
}
