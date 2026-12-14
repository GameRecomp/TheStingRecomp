// SPDX-License-Identifier: MIT
//! Direct3D's lights by their index: the 104-byte `D3DLIGHT7` and whether it is on. A game may set
//! thousands, at ever new indices, some 2,000 a frame (The Sting), and go through the few that are on
//! for each draw: so in the order of their indices in one piece, found where they mostly are, at the
//! place of their own number.

/// A light and whether it is on.
pub type Light = ([u8; 104], bool);

#[derive(Debug, Clone, Default)]
pub struct Lights {
    /// Ascending; `all` has theirs at the same places.
    indices: Vec<u32>,
    all: Vec<Light>,
}

impl Lights {
    /// Where light `i` is, or would be.
    fn place(&self, i: u32) -> Result<usize, usize> {
        let at = i as usize;
        if self.indices.get(at) == Some(&i) {
            return Ok(at);
        }
        if self.indices.last().is_none_or(|last| *last < i) {
            return Err(self.indices.len());
        }
        self.indices.binary_search(&i)
    }

    pub fn get(&self, i: u32) -> Option<&Light> {
        self.place(i).ok().map(|at| &self.all[at])
    }

    pub fn insert(&mut self, i: u32, light: Light) {
        match self.place(i) {
            Ok(at) => self.all[at] = light,
            Err(at) => {
                self.indices.insert(at, i);
                self.all.insert(at, light);
            }
        }
    }

    pub fn remove(&mut self, i: u32) {
        if let Ok(at) = self.place(i) {
            self.indices.remove(at);
            self.all.remove(at);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    /// Each with its index, by that.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &Light)> {
        self.indices.iter().copied().zip(&self.all)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut Light)> {
        self.indices.iter().copied().zip(&mut self.all)
    }
}

impl FromIterator<(u32, Light)> for Lights {
    fn from_iter<T: IntoIterator<Item = (u32, Light)>>(all: T) -> Self {
        let mut lights = Lights::default();
        all.into_iter().for_each(|(i, l)| lights.insert(i, l));
        lights
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// What a sorted map does, whatever the order they come and go in.
    #[test]
    fn as_a_sorted_map() {
        let (mut lights, mut map) = (Lights::default(), BTreeMap::new());
        let mut x = 1u32;
        for step in 0..4000u32 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // First close together, then with gaps and a few far away.
            let i = match step % 7 {
                0 => step / 7,
                1 => x >> 4,
                _ => (x >> 16) % 300,
            };
            let light = ([(x >> 24) as u8; 104], x & 0x100 != 0);
            if x & 0x600 == 0 {
                lights.remove(i);
                map.remove(&i);
            } else {
                lights.insert(i, light);
                map.insert(i, light);
            }
            assert_eq!(lights.get(i), map.get(&i));
        }
        assert!(map.len() > 200 && !lights.is_empty());
        assert!(lights.iter().eq(map.iter().map(|(k, v)| (*k, v))));
        assert!(map.iter().all(|(k, v)| lights.get(*k) == Some(v)));
        let again: Lights = map.into_iter().rev().collect();
        assert!(again.iter().eq(lights.iter()));
    }
}
