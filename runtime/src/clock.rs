// SPDX-License-Identifier: MIT
//! Guest time: the host's monotonic clock, or a virtual clock for scripted runs
//! (`RC_CLOCK=virtual`), which advances only when the runtime moves it (each frame), or when the
//! performance counter is asked over and over in between: the game waits for time to pass.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

static VIRTUAL: AtomicBool = AtomicBool::new(false);
static VIRTUAL_MS: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<u64> = OnceLock::new();
/// How often the performance counter was asked since the virtual clock moved.
static ASKED: AtomicU64 = AtomicU64::new(0);
/// So often in one frame no game asks that does not wait (The Sting: some 20).
const WAITS: u64 = 2000;

fn since_start() -> u64 {
    let s = *START.get_or_init(crate::host::monotonic_ns);
    crate::host::monotonic_ns().saturating_sub(s)
}

/// Read `RC_CLOCK` once at start-up.
pub fn init_from_env() {
    START.get_or_init(crate::host::monotonic_ns);
    if crate::host::env("RC_CLOCK").is_some_and(|v| v == "virtual") {
        VIRTUAL.store(true, Ordering::Relaxed);
    }
}

pub fn is_virtual() -> bool {
    VIRTUAL.load(Ordering::Relaxed)
}

pub fn set_virtual(on: bool) {
    VIRTUAL.store(on, Ordering::Relaxed);
}

/// Milliseconds since start-up (`timeGetTime`, `GetTickCount`).
pub fn ticks_ms() -> u64 {
    if is_virtual() {
        VIRTUAL_MS.load(Ordering::Relaxed)
    } else {
        since_start() / 1_000_000
    }
}

/// Nanoseconds since start-up (the performance counter, `rdtsc`).
pub fn ticks_ns() -> u64 {
    if is_virtual() {
        if ASKED.fetch_add(1, Ordering::Relaxed) >= WAITS {
            advance_ms(1);
        }
        VIRTUAL_MS.load(Ordering::Relaxed) * 1_000_000
    } else {
        since_start()
    }
}

/// Milliseconds since 1970 (UTC). With the virtual clock a day of 2001 and what it has moved since: the
/// game's dice are cast by it.
pub fn wall_ms() -> u64 {
    if is_virtual() {
        1_000_000_000_000 + ticks_ms()
    } else {
        crate::host::wall_ms()
    }
}

/// A moment on the guest's clock, for what lasts a while there (a sound, a film).
#[derive(Debug, Clone, Copy)]
pub struct Moment(u64);

impl Moment {
    pub fn now() -> Moment {
        Moment(if is_virtual() {
            VIRTUAL_MS.load(Ordering::Relaxed) * 1_000_000
        } else {
            since_start()
        })
    }

    pub fn elapsed_ns(self) -> u64 {
        Moment::now().0.saturating_sub(self.0)
    }

    pub fn elapsed_ms(self) -> u64 {
        self.elapsed_ns() / 1_000_000
    }

    pub fn elapsed_secs(self) -> f64 {
        self.elapsed_ns() as f64 / 1e9
    }
}

/// Move the virtual clock on.
pub fn advance_ms(ms: u64) {
    VIRTUAL_MS.fetch_add(ms, Ordering::Relaxed);
    ASKED.store(0, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A game that waits by asking gets past it; one that asks now and then sees time stand still.
    #[test]
    fn a_wait_passes_on_the_virtual_clock() {
        set_virtual(true);
        let start = ticks_ns();
        assert!((0..100).all(|_| ticks_ns() == start));
        let asked = (0..10 * WAITS).position(|_| ticks_ns() >= start + 3_000_000);
        assert!(asked.is_some());
        set_virtual(false);
    }
}
