// SPDX-License-Identifier: MIT
//! The game's draws made beside it (`d3d::record_draw`): what is needed of guest memory is read on
//! the game's thread (the vertices and indices, the textures decoded, the state), and this thread
//! finds the still ones (`raster::seek`), makes the others (`raster::gpu_draw`) and adds them to the
//! batch, in the order they came. Whoever looks at the batch, or draws into it on the game's thread,
//! waits until all is done ([`drain`]). Measured with the city far into the distance it took the
//! game's thread 40 % of its time.
//!
//! In a browser, which has no threads here, and with `RC_DRAWER=0` each is made at once.

use super::*;
use std::collections::VecDeque;
use std::sync::atomic::AtomicU32;
use std::sync::{Condvar, OnceLock};

/// A draw to make: as `raster::seek` finds it or as it is (a 2D rectangle).
pub(super) struct Job {
    pub m: Mem,
    pub primitive: u32,
    pub fvf: u32,
    pub state: Box<State>,
    pub with: ddraw::DrawnWith,
    pub vertices: Vec<u8>,
    /// The indices as the game has them (16 bits each, little-endian).
    pub indices: Vec<u8>,
    pub textures: crate::raster::Handed,
    /// Whether it may be a mesh that stands still.
    pub seek: bool,
}

enum Item {
    Draw(Job),
}

/// What waits, and who: each wake costs a call into the system, and there are thousands of draws
/// a frame, so the thread is woken only when it sleeps, takes all that waits at once, and tells
/// that it is done only to one who waits for that.
#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    /// Being made now.
    busy: bool,
    /// The drawer's thread sleeps; the game's thread waits for it to be done.
    sleeps: bool,
    waits: bool,
    /// Vectors and states made free again, for the next jobs (made and let go on two threads,
    /// they kept the allocator's lock going to and fro).
    free: Vec<Vec<u8>>,
    states: States,
}

/// States made free, boxed: a job takes the box as it is, without copying the state.
#[allow(clippy::vec_box)]
type States = Vec<Box<State>>;
/// Vectors and states made free.
type Spare = (Vec<Vec<u8>>, States);

static QUEUE: Mutex<Queue> = Mutex::new(Queue {
    items: VecDeque::new(),
    busy: false,
    sleeps: false,
    waits: false,
    free: Vec::new(),
    states: Vec::new(),
});

thread_local! {
    /// What the game's thread took of the free vectors and states at once.
    static TAKEN: std::cell::RefCell<Spare> =
        const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
}
static CAME: Condvar = Condvar::new();
static DONE: Condvar = Condvar::new();
/// The target the batch collects for, as far as it is queued: another one is flushed first.
static TARGET: AtomicU32 = AtomicU32::new(0);

/// Whether draws are made beside the game.
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = !cfg!(target_family = "wasm")
            && rc_runtime::host::env("RC_DRAWER").is_none_or(|v| v != "0");
        if on {
            std::thread::Builder::new()
                .name("drawer".into())
                .spawn(work)
                .expect("the drawer's thread");
        }
        on
    })
}

/// `n` bytes of guest memory at `a` into `v` (empty), not zeroed first.
pub(super) fn read(m: Mem, a: u32, n: usize, v: &mut Vec<u8>) {
    if m.look(a, n, |b| v.extend_from_slice(b)).is_none() {
        v.resize(n, 0);
        m.read(a, v);
    }
}

/// Take some of what is free (with a lock once for many).
fn refill(t: &mut Spare) {
    let mut q = QUEUE.lock().expect("drawer");
    if t.0.is_empty() {
        let n = q.free.len().saturating_sub(64);
        t.0.extend(q.free.drain(n..));
    }
    if t.1.is_empty() {
        let n = q.states.len().saturating_sub(32);
        t.1.extend(q.states.drain(n..));
    }
}

/// An empty vector for a job's bytes.
pub(super) fn bytes() -> Vec<u8> {
    TAKEN.with_borrow_mut(|t| {
        if t.0.is_empty() {
            refill(t);
        }
        let mut v = t.0.pop().unwrap_or_default();
        v.clear();
        v
    })
}

/// A state for a job: `st` with the lights `lit`.
pub(super) fn state(st: &State, lit: crate::d3d::LightsOf) -> Box<State> {
    TAKEN.with_borrow_mut(|t| {
        if t.1.is_empty() {
            refill(t);
        }
        match t.1.pop() {
            Some(mut b) => {
                (*b).clone_from(st);
                if !Arc::ptr_eq(&b.lights, &lit) {
                    b.lights = lit;
                }
                b
            }
            None => Box::new(State {
                lights: lit,
                ..st.clone()
            }),
        }
    })
}

/// Wait until all that is queued is in the batch.
pub(super) fn drain() {
    if !on() {
        return;
    }
    let mut q = QUEUE.lock().expect("drawer");
    while q.busy || !q.items.is_empty() {
        q.waits = true;
        q = DONE.wait(q).expect("drawer");
    }
    q.waits = false;
}

/// The batch is to collect for `target` now (whose draws come next): the one before is flushed
/// first, once what is queued for it is in.
pub(super) fn target(m: Mem, target: u32) {
    if TARGET.swap(target, Ordering::Relaxed) != target {
        drain();
        batch::retarget(m, target);
    }
}

/// The game's thread changed the batch's target itself.
pub(super) fn targeted(target: u32) {
    TARGET.store(target, Ordering::Relaxed);
}

fn queue(item: Item) {
    let mut q = QUEUE.lock().expect("drawer");
    q.items.push_back(item);
    if q.sleeps {
        q.sleeps = false;
        drop(q);
        CAME.notify_one();
    }
}

/// Make `job` (beside the game, or now).
pub(super) fn draw(job: Job) {
    if on() {
        queue(Item::Draw(job));
    } else {
        make(job, &mut (Vec::new(), Vec::new()));
    }
}

fn make(job: Job, (free, states): &mut Spare) {
    use crate::raster::Sought;
    let Job {
        m,
        primitive,
        fvf,
        state,
        with,
        vertices,
        indices,
        textures,
        seek,
    } = job;
    let st: &State = &state;
    let made = crate::raster::with_handed(textures, || {
        let sought = if seek {
            crate::raster::seek(m, (st, &with), (primitive, fvf), &vertices, &indices)
        } else {
            Sought::New(None)
        };
        match sought {
            Sought::Made(d) => Some(d),
            Sought::Unseen => None,
            Sought::New(key) => {
                let indices: Vec<u16> = indices
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes(*b))
                    .collect();
                crate::raster::gpu_draw(m, (st, &with), (primitive, fvf), &vertices, &indices, key)
            }
        }
    });
    if let Some(d) = made {
        batch::add_made(st.target, d);
    }
    free.extend([vertices, indices]);
    states.push(state);
}

fn work() {
    let mut free = (Vec::new(), Vec::new());
    let mut items = VecDeque::new();
    loop {
        {
            let mut q = QUEUE.lock().expect("drawer");
            // (Kept for the next jobs: the largest are of hundreds of kilobytes, which the system
            // would hand out anew, zeroed, each time.)
            if q.free.len() < 16_384 {
                q.free.append(&mut free.0);
            }
            if q.states.len() < 4096 {
                q.states.append(&mut free.1);
            }
            free.0.clear();
            free.1.clear();
            let mut idle = 0;
            while q.items.is_empty() {
                q.busy = false;
                if q.waits {
                    q.waits = false;
                    DONE.notify_all();
                }
                // A while awake first: the next draw mostly comes within microseconds.
                if idle < 20 {
                    idle += 1;
                    drop(q);
                    std::hint::spin_loop();
                    std::thread::yield_now();
                    q = QUEUE.lock().expect("drawer");
                    continue;
                }
                q.sleeps = true;
                q = CAME.wait(q).expect("drawer");
            }
            q.busy = true;
            std::mem::swap(&mut items, &mut q.items);
        }
        for item in items.drain(..) {
            // (A panic in one is told, and the game goes on without that draw.)
            let Item::Draw(job) = item;
            let done =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(job, &mut free)));
            if done.is_err() {
                rc_runtime::log!("[d3d] a draw could not be made");
            }
        }
    }
}
