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
}

impl<const N: usize> Default for Table<N> {
    fn default() -> Self {
        Table {
            values: [0; N],
            set: [false; N],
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

    /// Set state `k`; whether that changed anything.
    pub fn insert(&mut self, k: u32, v: u32) -> bool {
        if k as usize >= N || self.get(k) == Some(v) {
            return false;
        }
        self.values[k as usize] = v;
        self.set[k as usize] = true;
        true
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
}
