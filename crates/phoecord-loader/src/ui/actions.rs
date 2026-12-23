//! The keys of the clicks on what PhoeCord draws into the client's views (task 2.4.9).
//!
//! A click reports only a number, and each number costs one listener box that is never freed
//! (`hooks::click::CALLBACKS` for the whole process). A message row's buttons are about one
//! message each, and a long session sees thousands of messages, so a key cannot stand for one
//! action for good. [`Actions`] has a fixed number of slots: an action takes the slot used
//! longest ago, and every draw of a button touches its slot. A button on screen is drawn every
//! frame, so its slot is never the oldest; a slot is taken over only from a button that has not
//! been drawn for [`Actions::LEN`] other buttons.

use std::collections::HashMap;
use std::hash::Hash;

/// A fixed set of reusable click keys, from 0.
pub struct Actions<A> {
    slots: Vec<(A, u64)>,
    by_action: HashMap<A, usize>,
    tick: u64,
}

impl<A: Clone + Eq + Hash> Default for Actions<A> {
    fn default() -> Self {
        Actions {
            slots: Vec::new(),
            by_action: HashMap::new(),
            tick: 0,
        }
    }
}

impl<A: Clone + Eq + Hash> Actions<A> {
    /// How many keys there are.
    pub const LEN: usize = 1024;

    /// The key of `action`, kept fresh for as long as it is asked for.
    pub fn key(&mut self, action: &A) -> usize {
        self.tick += 1;
        if let Some(&key) = self.by_action.get(action) {
            self.slots[key].1 = self.tick;
            return key;
        }
        let key = if self.slots.len() < Self::LEN {
            self.slots.push((action.clone(), self.tick));
            self.slots.len() - 1
        } else {
            let (key, _) = self
                .slots
                .iter()
                .enumerate()
                .min_by_key(|(_, (_, used))| *used)
                .expect("LEN is not zero");
            let old = std::mem::replace(&mut self.slots[key], (action.clone(), self.tick));
            self.by_action.remove(&old.0);
            key
        };
        self.by_action.insert(action.clone(), key);
        key
    }

    /// What the button with `key` does now.
    pub fn get(&self, key: usize) -> Option<&A> {
        self.slots.get(key).map(|(action, _)| action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_keeps_its_key() {
        let mut a = Actions::<u64>::default();
        let k = a.key(&7);
        assert_eq!(a.key(&8), k + 1);
        assert_eq!(a.key(&7), k);
        assert_eq!(a.get(k), Some(&7));
        assert_eq!(a.get(999), None);
    }

    #[test]
    fn the_slot_used_longest_ago_is_taken_over() {
        let mut a = Actions::<u64>::default();
        for i in 0..Actions::<u64>::LEN as u64 {
            a.key(&i);
        }
        // 0 is drawn again: 1 is now the oldest.
        let zero = a.key(&0);
        let new = a.key(&100_000);
        assert_eq!(a.get(new), Some(&100_000));
        assert_ne!(new, zero);
        assert_eq!(a.get(zero), Some(&0));
        // 1 lost its slot and gets another when drawn again.
        let one = a.key(&1);
        assert_eq!(a.get(one), Some(&1));
        assert!(a.slots.len() <= Actions::<u64>::LEN);
    }
}
