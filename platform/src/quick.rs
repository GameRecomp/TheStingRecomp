// SPDX-License-Identifier: MIT
//! A quick hash for the tables asked thousands of times a frame, by numbers of our own making: the
//! standard one withstands keys chosen to collide, which nobody does here, and takes longer than the
//! look into the table.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

pub type QuickMap<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;

#[derive(Default, Clone, Copy)]
pub struct Quick(u64);

impl Hasher for Quick {
    /// (The table goes by the low bits and the highest, the product is best in the high ones.)
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }

    fn write(&mut self, bytes: &[u8]) {
        for b in bytes.chunks(8) {
            let mut eight = [0; 8];
            eight[..b.len()].copy_from_slice(b);
            self.write_u64(u64::from_le_bytes(eight));
        }
    }

    fn write_u8(&mut self, n: u8) {
        self.write_u64(n.into());
    }

    fn write_u16(&mut self, n: u16) {
        self.write_u64(n.into());
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(n.into());
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(26) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }

    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::hash::BuildHasher;

    #[test]
    fn numbers_in_a_row_go_to_places_of_their_own() {
        let of = |k: (u32, u32, bool)| BuildHasherDefault::<Quick>::default().hash_one(k);
        // What the table goes by: the low bits, and the seven highest.
        let low: HashSet<u64> = (0..4096)
            .map(|i| of((0x1000 + 16 * i, 1, false)) & 0xffff)
            .collect();
        assert!(low.len() > 3600, "{}", low.len());
        let high: HashSet<u64> = (0..4096).map(|i| of((7, i, true)) >> 57).collect();
        assert_eq!(high.len(), 128);
    }
}
