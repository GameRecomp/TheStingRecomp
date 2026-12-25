// SPDX-License-Identifier: MIT
//! A small map from state numbers to values as Direct3D's states have them (`D3DRENDERSTATE_*`
//! up to 152, `D3DTSS_*` up to 24), in an array: a device's state is copied for nearly each of
//! the thousand draws of a frame, and looked into dozens of times for each.

/// The values set of the states below `N`; a state from `N` on is none Direct3D 7 has, and is
/// not kept.
#[derive(Clone, PartialEq)]
pub struct Table<const N: usize> {
    values: [u32; N],
    set: [bool; N],
    /// A sum of all that is set, each with its value scattered over the 64 bits (`look`).
    look: u64,
}

impl<const N: usize> Default for Table<N> {
    fn default() -> Self {
        Table {
            values: [0; N],
            set: [false; N],
            look: 0,
        }
    }
}

impl<const N: usize> Table<N> {
    /// The value of state `k`, if it was set.
    #[inline]
    pub fn get(&self, k: u32) -> Option<u32> {
        let k = k as usize;
        (k < N && self.set[k]).then(|| self.values[k])
    }

    /// Whether setting state `k` to `v` would change anything.
    pub fn differs(&self, k: u32, v: u32) -> bool {
        (k as usize) < N && self.get(k) != Some(v)
    }

    /// Set state `k`; whether that changed anything.
    pub fn insert(&mut self, k: u32, v: u32) -> bool {
        if k as usize >= N || self.get(k) == Some(v) {
            return false;
        }
        if let Some(old) = self.get(k) {
            self.look = self.look.wrapping_sub(Self::scattered(k, old));
        }
        self.look = self.look.wrapping_add(Self::scattered(k, v));
        self.values[k as usize] = v;
        self.set[k as usize] = true;
        true
    }

    /// Two tables with the same states set to the same have the same, others (as good as) never:
    /// to tell whether a draw's state is that of another without going through it.
    #[inline]
    pub fn look(&self) -> u64 {
        self.look
    }

    /// (The last step of SplitMix64.)
    fn scattered(k: u32, v: u32) -> u64 {
        let mut x = (u64::from(k) + 1) << 32 | u64::from(v);
        x = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ x >> 31
    }

    /// The states set, with their values.
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        (0..N as u32).filter_map(|k| Some((k, self.get(k)?)))
    }
}

impl<const N: usize> std::fmt::Debug for Table<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

/// A value shared by the copies of what holds it, copied when one of them changes it while others
/// hold it too: a draw's state is handed to the thread that makes it (`drawer`) many thousand times
/// a frame, its kilobytes of tables mostly as they were.
#[derive(Debug, Default)]
pub struct Shared<T: Clone>(std::sync::Arc<T>);

impl<T: Clone> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Shared(self.0.clone())
    }

    /// Nothing when it is the same already: the count is shared with the thread that reads it.
    fn clone_from(&mut self, source: &Self) {
        if !std::sync::Arc::ptr_eq(&self.0, &source.0) {
            self.0 = source.0.clone();
        }
    }
}

impl<T: Clone> std::ops::Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        std::sync::Arc::make_mut(&mut self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_kept_when_set() {
        let mut t = Table::<8>::default();
        assert_eq!(t.get(3), None);
        assert!(t.insert(3, 0), "0 is a value as well");
        assert!(!t.insert(3, 0));
        assert!(t.insert(3, 7));
        assert!(t.insert(1, 5));
        assert_eq!(t.get(3), Some(7));
        assert!(!t.insert(8, 1));
        assert_eq!(t.get(8), None);
        assert_eq!(t.iter().collect::<Vec<_>>(), [(1, 5), (3, 7)]);
    }

    #[test]
    fn the_same_states_look_the_same() {
        let (mut a, mut b) = (Table::<8>::default(), Table::<8>::default());
        assert_eq!(a.look(), b.look());
        a.insert(1, 5);
        a.insert(2, 5);
        b.insert(2, 9);
        b.insert(1, 5);
        assert_ne!(a.look(), b.look());
        b.insert(2, 5);
        assert_eq!(a.look(), b.look(), "whatever the way there");
        let before = a.look();
        a.insert(3, 0);
        assert_ne!(a.look(), before, "0 is a value as well");
        a.insert(3, 1);
        a.insert(3, 0);
        b.insert(3, 0);
        assert!(a == b && a.look() == b.look());
    }
}
