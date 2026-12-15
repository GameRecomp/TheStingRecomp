// SPDX-License-Identifier: MIT
//! Guest address space management: page regions (`VirtualAlloc`) and heaps (`HeapAlloc`,
//! `malloc` underneath the CRT). Bookkeeping lives on the host, the blocks in guest memory.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

pub const PAGE: u32 = 0x1000;
pub const GRANULE: u32 = 0x10000;
/// Dynamic allocations go here: above the executable's image, below the TIB.
pub const DYN_LO: u32 = 0x0200_0000;
pub const DYN_HI: u32 = rc_abi::mem::GUEST_TOP - 0x100_0000;

struct Space {
    /// Reserved regions: base → size (granule aligned).
    regions: BTreeMap<u32, u32>,
    /// Heap blocks: address → size; free blocks: address → size.
    used: BTreeMap<u32, u32>,
    free: Free,
    /// Small blocks freed, by their size (in `ALIGN`s, below `SMALL`), handed out again first: a
    /// game allocates and frees thousands of the same few sizes in each frame, and the free list's
    /// trees cost a microsecond for each.
    small: [Vec<u32>; SMALL],
    lo: u32,
}

/// Sizes of small blocks (in `ALIGN`s), and how many of a size wait to be used again at most (the
/// rest goes back into the free list).
const SMALL: usize = 64;
const WAITING: usize = 4096;

/// The free heap blocks by address, and the addresses by the size's power of two: the first
/// block that is large enough (the lowest address) without looking at each, of which a game that
/// has loaded its world has thousands.
struct Free {
    blocks: BTreeMap<u32, u32>,
    by_size: [BTreeSet<u32>; 32],
}

impl Free {
    const fn new() -> Free {
        Free {
            blocks: BTreeMap::new(),
            by_size: [const { BTreeSet::new() }; 32],
        }
    }

    fn insert(&mut self, a: u32, n: u32) {
        self.remove(a);
        self.blocks.insert(a, n);
        self.by_size[n.ilog2() as usize].insert(a);
    }

    fn remove(&mut self, a: u32) -> Option<u32> {
        let n = self.blocks.remove(&a)?;
        self.by_size[n.ilog2() as usize].remove(&a);
        Some(n)
    }

    /// The last free block before address `a`.
    fn before(&self, a: u32) -> Option<(u32, u32)> {
        self.blocks.range(..a).next_back().map(|(&a, &n)| (a, n))
    }

    /// The first block of at least `want` bytes.
    fn first_fit(&self, want: u32) -> Option<(u32, u32)> {
        let class = want.ilog2() as usize;
        // Any block of a higher class is large enough: the lowest of each class's first ones.
        let sure = self.by_size[class + 1..]
            .iter()
            .filter_map(|s| s.first().copied())
            .min();
        // One of its own class may be, before that.
        let own = self.by_size[class]
            .range(..sure.unwrap_or(u32::MAX))
            .copied()
            .find(|a| self.blocks[a] >= want);
        let a = own.or(sure)?;
        Some((a, self.blocks[&a]))
    }
}

static SPACE: Mutex<Space> = Mutex::new(Space {
    regions: BTreeMap::new(),
    used: BTreeMap::new(),
    free: Free::new(),
    small: [const { Vec::new() }; SMALL],
    lo: DYN_LO,
});

/// Move the start of dynamic allocations up (above a large image).
pub fn set_floor(addr: u32) {
    let mut s = SPACE.lock().expect("vm");
    let a = addr.div_ceil(GRANULE) * GRANULE;
    if a > s.lo {
        s.lo = a;
    }
}

fn find_gap(s: &Space, size: u32) -> Option<u32> {
    let mut at = s.lo;
    for (&b, &n) in &s.regions {
        if b >= at && b - at >= size {
            return Some(at);
        }
        at = at.max(b + n);
    }
    (DYN_HI.checked_sub(at)? >= size).then_some(at)
}

/// Reserve (and commit: guest memory is always backed) `size` bytes; `want` asks for an
/// address. Returns 0 when it is taken or nothing fits.
pub fn region_alloc(want: u32, size: u32) -> u32 {
    let size = size.div_ceil(GRANULE).max(1) * GRANULE;
    let mut s = SPACE.lock().expect("vm");
    let base = if want != 0 {
        let b = want / GRANULE * GRANULE;
        // Inside an existing region: committing pages of it.
        if let Some((&rb, &rn)) = s.regions.range(..=b).next_back() {
            if b < rb + rn {
                return want / PAGE * PAGE;
            }
        }
        if s.regions.range(b..b + size).next().is_some() {
            return 0;
        }
        b
    } else {
        match find_gap(&s, size) {
            Some(b) => b,
            None => return 0,
        }
    };
    s.regions.insert(base, size);
    base
}

/// Release the region starting at `base`. The bytes stay (guest memory is never unmapped),
/// but a later allocation may reuse them; a fresh one is zeroed by the caller if it must be.
pub fn region_free(base: u32) -> bool {
    SPACE.lock().expect("vm").regions.remove(&base).is_some()
}

pub fn region_size(addr: u32) -> Option<(u32, u32)> {
    let s = SPACE.lock().expect("vm");
    let (&b, &n) = s.regions.range(..=addr).next_back()?;
    (addr < b + n).then_some((b, n))
}

const ALIGN: u32 = 16;
const CHUNK: u32 = 0x0010_0000;

/// A heap block of `size` bytes (zeroed when `zero`), 16-byte aligned; 0 when out of memory.
pub fn heap_alloc(m: crate::mem::Mem, size: u32, zero: bool) -> u32 {
    let want = size.max(1).div_ceil(ALIGN) * ALIGN;
    let mut s = SPACE.lock().expect("vm");
    let class = (want / ALIGN) as usize;
    if let Some(a) = s.small.get_mut(class).and_then(Vec::pop) {
        s.used.insert(a, want);
        drop(s);
        if zero {
            zeroed(m, a, want);
        }
        return a;
    }
    let (a, n) = match s.free.first_fit(want) {
        Some(f) => f,
        None => {
            drop(s);
            let grow = want.max(CHUNK);
            let b = region_alloc(0, grow);
            if b == 0 {
                return 0;
            }
            s = SPACE.lock().expect("vm");
            let size = grow.div_ceil(GRANULE) * GRANULE;
            s.free.insert(b, size);
            (b, size)
        }
    };
    s.free.remove(a);
    if n > want {
        s.free.insert(a + want, n - want);
    }
    s.used.insert(a, want);
    drop(s);
    if zero {
        zeroed(m, a, want);
    }
    a
}

fn zeroed(m: crate::mem::Mem, a: u32, n: u32) {
    const ZEROS: [u8; 4096] = [0; 4096];
    for at in (0..n).step_by(ZEROS.len()) {
        m.write(a + at, &ZEROS[..(n - at).min(ZEROS.len() as u32) as usize]);
    }
}

/// Free a heap block; false if `a` is not one.
pub fn heap_free(a: u32) -> bool {
    let mut s = SPACE.lock().expect("vm");
    let Some(n) = s.used.remove(&a) else {
        return false;
    };
    if let Some(waiting) = s.small.get_mut((n / ALIGN) as usize) {
        if waiting.len() < WAITING {
            waiting.push(a);
            return true;
        }
    }
    let (mut start, mut len) = (a, n);
    // Merge with the free neighbours.
    if let Some((pa, pn)) = s.free.before(a) {
        if pa + pn == a {
            s.free.remove(pa);
            start = pa;
            len += pn;
        }
    }
    if let Some(nn) = s.free.remove(a + n) {
        len += nn;
    }
    s.free.insert(start, len);
    true
}

/// The size of a live heap block (its rounded size).
pub fn heap_size(a: u32) -> Option<u32> {
    SPACE.lock().expect("vm").used.get(&a).copied()
}

/// Resize a block: in place when it fits, else a new block with the contents copied.
pub fn heap_realloc(m: crate::mem::Mem, a: u32, size: u32, zero: bool) -> u32 {
    let Some(old) = heap_size(a) else {
        return 0;
    };
    let want = size.max(1).div_ceil(ALIGN) * ALIGN;
    if want <= old {
        return a;
    }
    let b = heap_alloc(m, size, zero);
    if b == 0 {
        return 0;
    }
    for i in 0..old {
        m.st8(b + i, m.ld8(a + i));
    }
    heap_free(a);
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mem::GuestMemory;

    #[test]
    fn heap_blocks_are_distinct_and_reused() {
        let m = GuestMemory::get(1 << 30).mem();
        let a = heap_alloc(m, 100, true);
        let b = heap_alloc(m, 100, false);
        assert!(a != 0 && b != 0 && a != b);
        assert_eq!(heap_size(a), Some(112));
        assert!(heap_free(a));
        let c = heap_alloc(m, 100, false);
        assert_eq!(c, a, "a small one of the same size again");
        assert!(!heap_free(a + 16));
        assert!(heap_free(c));
        assert!(!heap_free(c), "not twice");
        // A larger one goes back into the free list, merged.
        let e = heap_alloc(m, 0x4000, false);
        assert!(heap_free(e));
        assert_eq!(heap_alloc(m, 0x3000, true), e);
        let d = heap_realloc(m, b, 5000, false);
        assert!(d != 0 && heap_size(d).unwrap() >= 5000);
    }

    /// `first_fit` against going through all the blocks by address.
    #[test]
    fn first_fit_is_the_first_that_fits() {
        let mut free = Free::new();
        let mut x = 1u32;
        let mut random = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        };
        for _ in 0..20_000 {
            let a = random() % 500 * 0x10000;
            if random() % 3 == 0 {
                free.remove(a);
            } else {
                free.insert(a, (1 + random() % (1 << (random() % 12))) * ALIGN);
            }
            let want = (1 + random() % (1 << (random() % 13))) * ALIGN;
            let all = free.blocks.iter().find(|(_, &n)| n >= want);
            assert_eq!(free.first_fit(want), all.map(|(&a, &n)| (a, n)));
        }
        assert_eq!(free.first_fit(1 << 31), None);
    }
}
