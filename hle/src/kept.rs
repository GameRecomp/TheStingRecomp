// SPDX-License-Identifier: MIT
//! Things made once and kept to be used again, such as a game's textures enlarged: within a limit
//! of bytes, beyond which those used longest ago go. What was used lately stays even then: thrown
//! away, it would be made anew for the next frame, and again for the one after it.

use rc_platform::quick::QuickMap;
use std::hash::Hash;

/// Frames for which a thing stays after its last use, whatever the limit.
const LATELY: u64 = 120;

struct Entry<V> {
    value: V,
    bytes: usize,
    /// The frame it was last used in.
    used: u64,
}

pub struct Kept<K, V> {
    map: QuickMap<K, Entry<V>>,
    bytes: usize,
    limit: usize,
    /// No look for what can go before this frame: the last one found too little.
    next: u64,
}

impl<K: Hash + Eq + Copy, V> Kept<K, V> {
    /// Keeps about `limit` bytes.
    pub fn new(limit: usize) -> Self {
        Kept {
            map: QuickMap::default(),
            bytes: 0,
            limit,
            next: 0,
        }
    }

    /// The thing made for `k`, used in `frame`.
    pub fn get(&mut self, k: &K, frame: u64) -> Option<&V> {
        let e = self.map.get_mut(k)?;
        e.used = frame;
        Some(&e.value)
    }

    /// The same, to change it.
    #[cfg(feature = "gpu")]
    pub fn get_mut(&mut self, k: &K, frame: u64) -> Option<&mut V> {
        let e = self.map.get_mut(k)?;
        e.used = frame;
        Some(&mut e.value)
    }

    /// Each thing, with the frame it was last used in.
    #[cfg(feature = "gpu")]
    pub fn each(&mut self) -> impl Iterator<Item = (u64, &mut V)> {
        self.map.values_mut().map(|e| (e.used, &mut e.value))
    }

    /// `value` of `bytes` made for `k` in `frame`.
    pub fn insert(&mut self, k: K, value: V, bytes: usize, frame: u64) {
        let used = frame;
        self.bytes += bytes;
        if let Some(old) = self.map.insert(k, Entry { value, bytes, used }) {
            self.bytes -= old.bytes;
        }
        if self.bytes > self.limit && frame >= self.next {
            self.make_room(frame);
        }
    }

    /// Only the things whose key `f` says yes to stay.
    #[cfg(any(test, feature = "gpu"))]
    pub fn retain(&mut self, f: impl Fn(&K) -> bool) {
        self.map.retain(|k, _| f(k));
        self.bytes = self.map.values().map(|e| e.bytes).sum();
    }

    /// Down to three quarters of the limit, by what was used longest ago.
    fn make_room(&mut self, frame: u64) {
        let enough = self.limit / 4 * 3;
        let mut old: Vec<(u64, K)> = self
            .map
            .iter()
            .filter(|(_, e)| e.used + LATELY < frame)
            .map(|(k, e)| (e.used, *k))
            .collect();
        old.sort_unstable_by_key(|e| e.0);
        for (_, k) in old {
            if self.bytes <= enough {
                return;
            }
            if let Some(e) = self.map.remove(&k) {
                self.bytes -= e.bytes;
            }
        }
        self.next = frame + LATELY / 4;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ones_used_longest_ago_go() {
        let mut k = Kept::new(100);
        for i in 0..10 {
            k.insert(i, i, 10, i);
        }
        assert_eq!(k.bytes, 100);
        // The first is used again; one more is too many: down to three quarters.
        assert_eq!(k.get(&0, 1000), Some(&0));
        k.insert(10, 10, 10, 1000);
        assert_eq!(k.bytes, 70);
        assert_eq!(k.get(&0, 1001), Some(&0));
        assert!((1..5).all(|i| k.get(&i, 1001).is_none()));
        assert!((5..=10).all(|i| k.get(&i, 1001).is_some()));
    }

    #[test]
    fn what_is_in_use_stays_beyond_the_limit() {
        let mut k = Kept::new(100);
        for frame in 0..5 {
            for i in 0..50 {
                if k.get(&i, frame).is_none() {
                    assert_eq!(frame, 0, "{i} made again");
                    k.insert(i, (), 10, frame);
                }
            }
        }
        assert_eq!(k.bytes, 500);
    }

    #[test]
    fn made_again_it_counts_once() {
        let mut k = Kept::new(100);
        k.insert(1, 'a', 10, 0);
        k.insert(1, 'b', 30, 1);
        assert_eq!((k.bytes, k.get(&1, 2)), (30, Some(&'b')));
        k.retain(|_| false);
        assert_eq!((k.bytes, k.get(&1, 2)), (0, None));
    }
}
