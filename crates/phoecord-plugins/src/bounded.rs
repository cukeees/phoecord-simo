//! A map that forgets its oldest entries, for what the message-row plugins note per message or
//! per user (tasks 2.4.13).

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;

/// At most `cap` entries; inserting past it drops the oldest key.
pub(crate) struct Bounded<K, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    cap: usize,
}

impl<K: Hash + Eq + Clone, V> Bounded<K, V> {
    pub(crate) fn new(cap: usize) -> Self {
        Bounded {
            map: HashMap::new(),
            order: VecDeque::new(),
            cap,
        }
    }

    pub(crate) fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        self.map.get_mut(key)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        if self.map.insert(key.clone(), value).is_none() {
            self.order.push_back(key);
            while self.map.len() > self.cap {
                let Some(oldest) = self.order.pop_front() else {
                    break;
                };
                self.map.remove(&oldest);
            }
        }
    }

    /// Inserts `value` as the newest entry, also when `key` was there (unlike [`Self::insert`],
    /// which keeps an old key's place). Returns the value it replaced and the entries dropped
    /// past the cap, oldest first.
    pub(crate) fn put(&mut self, key: K, value: V) -> (Option<V>, Vec<(K, V)>) {
        let old = self.map.insert(key.clone(), value);
        if old.is_some() {
            self.order.retain(|known| known != &key);
        }
        self.order.push_back(key);
        let mut dropped = Vec::new();
        while self.map.len() > self.cap {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(v) = self.map.remove(&oldest) {
                dropped.push((oldest, v));
            }
        }
        (old, dropped)
    }

    pub(crate) fn remove(&mut self, key: &K) {
        if self.map.remove(key).is_some() {
            self.order.retain(|known| known != key);
        }
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_entry_goes_first() {
        let mut map = Bounded::new(2);
        map.insert(1, "a");
        map.insert(2, "b");
        map.insert(1, "c");
        map.insert(3, "d");
        assert_eq!(
            (map.get(&1), map.get(&2), map.get(&3)),
            (None, Some(&"b"), Some(&"d"))
        );
        map.remove(&2);
        assert_eq!(map.len(), 1);
    }

    #[test]
    fn put_makes_an_entry_the_newest_and_says_what_went() {
        let mut map = Bounded::new(2);
        assert_eq!(map.put(1, "a"), (None, vec![]));
        assert_eq!(map.put(2, "b"), (None, vec![]));
        // 1 again: it becomes the newest, so 2 goes first.
        assert_eq!(map.put(1, "c"), (Some("a"), vec![]));
        assert_eq!(map.put(3, "d"), (None, vec![(2, "b")]));
        assert_eq!((map.get(&1), map.get(&3)), (Some(&"c"), Some(&"d")));
    }
}
