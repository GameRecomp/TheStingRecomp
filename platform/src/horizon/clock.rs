// SPDX-License-Identifier: MIT
//! The CPU's clock: homebrew runs at the clock the system gives a game, 1020 MHz, where the
//! lifted game's main thread, the renderer's preparation and the GL driver share a core of it.
//! [`boost`] raises the CPU to 1785 MHz, the rate the system itself uses for a game's loading
//! (`appletSetCpuBoostMode` would get it too, but lowers the GPU to its least clock with it);
//! the GPU and memory keep theirs. Through `clkrst` (system 8.0.0 and later), the service the
//! system's own clock settings go through (not the older `pcv`, which ends the program where the
//! system lacks it); where it is not open to the program, the clock stays as it is. The rate the
//! CPU had comes back when the program ends, and the system setting it anew (the console docked or
//! taken out) is answered by [`keep`]. `RC_CPU_BOOST=0` leaves the clock alone.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

/// libnx's `ClkrstSession`: a `Service` (16 bytes), room to spare.
#[repr(C, align(8))]
struct Session([u8; 32]);

unsafe extern "C" {
    fn clkrstInitialize() -> u32;
    fn clkrstOpenSession(session: *mut Session, module: u32, unk: u32) -> u32;
    fn clkrstSetClockRate(session: *mut Session, hz: u32) -> u32;
    fn clkrstGetClockRate(session: *mut Session, hz: *mut u32) -> u32;
    /// newlib: `f` called when the program ends through `exit`.
    fn atexit(f: extern "C" fn()) -> i32;
}

/// `PcvModuleId_CpuBus`.
const CPU: u32 = 0x4000_0001;
/// The boost's rate.
const BOOST_HZ: u32 = 1_785_000_000;

/// The session the CPU's clock is set through.
struct Clock(Session);

// SAFETY: the session is a handle of the process's, used under the mutex only.
unsafe impl Send for Clock {}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
/// The CPU's rate before the boost (0: not boosted).
static BEFORE: AtomicU32 = AtomicU32::new(0);

impl Clock {
    fn open() -> Option<Clock> {
        let mut s = Session([0; 32]);
        // SAFETY: plain calls into libnx with a session it fills.
        let r = unsafe { clkrstInitialize() == 0 && clkrstOpenSession(&mut s, CPU, 3) == 0 };
        r.then_some(Clock(s))
    }

    fn get(&mut self) -> Option<u32> {
        let mut hz = 0;
        // SAFETY: as in `open`.
        let r = unsafe { clkrstGetClockRate(&mut self.0, &mut hz) };
        (r == 0 && hz > 0).then_some(hz)
    }

    fn set(&mut self, hz: u32) -> bool {
        // SAFETY: as in `open`.
        unsafe { clkrstSetClockRate(&mut self.0, hz) == 0 }
    }
}

/// At the start: the CPU at the boost's rate.
pub fn boost() {
    if std::env::var("RC_CPU_BOOST").is_ok_and(|v| v == "0") {
        return;
    }
    let Some(mut clock) = Clock::open() else {
        eprintln!("switch: the CPU's clock cannot be set here");
        return;
    };
    let Some(before) = clock.get() else {
        eprintln!("switch: the CPU's clock cannot be read here");
        return;
    };
    if before >= BOOST_HZ || !clock.set(BOOST_HZ) {
        eprintln!("switch: the CPU stays at {} MHz", before / 1_000_000);
        return;
    }
    eprintln!(
        "switch: the CPU at {} MHz (was {} MHz)",
        BOOST_HZ / 1_000_000,
        before / 1_000_000
    );
    BEFORE.store(before, Ordering::Relaxed);
    *CLOCK.lock().expect("clock") = Some(clock);
    // SAFETY: registers a plain function with newlib.
    unsafe { atexit(restore) };
}

/// Now and then (a few seconds apart): the boost again if the system set the clock anew.
pub fn keep() {
    if BEFORE.load(Ordering::Relaxed) == 0 {
        return;
    }
    let mut guard = CLOCK.lock().expect("clock");
    if let Some(clock) = guard.as_mut() {
        if clock.get().is_some_and(|hz| hz != BOOST_HZ) {
            clock.set(BOOST_HZ);
        }
    }
}

/// At the end: the rate before the boost.
extern "C" fn restore() {
    let before = BEFORE.swap(0, Ordering::Relaxed);
    if before == 0 {
        return;
    }
    if let Ok(mut guard) = CLOCK.lock() {
        if let Some(clock) = guard.as_mut() {
            clock.set(before);
        }
    }
}
