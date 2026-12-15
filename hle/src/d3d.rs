// SPDX-License-Identifier: MIT
//! d3d: Direct3D 7 (immediate mode), reached through `IDirectDraw7::QueryInterface`.
//!
//! This layer keeps the device state the game sets (render states, texture stage states,
//! transforms, viewport, material, lights, textures) and records each draw with a copy of its
//! vertices and indices and the state it was made in, into the frame's command list
//! ([`take_frame`]). The platform's renderer replays that list with wgpu (docs/PLAN.md,
//! "Platform: Bevy"). `Clear` is done here, on the render target's and z-buffer's pixels in guest
//! memory, so 2D work on the same surfaces stays correct without the renderer.

#![allow(non_snake_case)]

use crate::com::{self, Interface, E_NOINTERFACE, S_OK};
use crate::ddraw;
use rc_runtime::cpu::Cpu;
use rc_runtime::dispatch::call_guest;
use rc_runtime::imports::ret_stdcall;
use rc_runtime::mem::Mem;
use rc_runtime::vm;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

const D3DERR_INVALIDCALL: u32 = 0x8876_086c;

const IID_RGB: [u8; 16] = com::guid(
    0xa466_5c60,
    0x2673,
    0x11cf,
    [0xa3, 0x1a, 0x00, 0xaa, 0x00, 0xb9, 0x33, 0x56],
);
const IID_HAL: [u8; 16] = com::guid(
    0x84e6_3de0,
    0x46aa,
    0x11cf,
    [0x81, 0x6f, 0x00, 0x00, 0xc0, 0x20, 0x15, 0x6e],
);
const IID_TNLHAL: [u8; 16] = com::guid(
    0xf504_9e78,
    0x4861,
    0x11d2,
    [0xa4, 0x07, 0x00, 0xa0, 0xc9, 0x06, 0x29, 0xa8],
);

/// A 4x4 matrix as Direct3D stores it (row-major, row vectors).
pub type Matrix = [f32; 16];

const IDENTITY: Matrix = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// The values the game set of the render states, and of a texture stage's.
pub type RenderStates = crate::table::Table<160>;
pub type StageStates = crate::table::Table<32>;

/// The lights by index: the 104-byte D3DLIGHT7, enabled. Shared by the copies of a state until
/// one changes.
type Lights = Arc<crate::lights::Lights>;
pub(crate) type LightsOf = Lights;

/// The fixed-function state a draw is made in.
#[derive(Debug)]
pub struct State {
    pub render: crate::table::Shared<RenderStates>,
    /// Texture stage states, `[stage][type]`.
    pub stages: crate::table::Shared<[StageStates; 8]>,
    /// The textures bound to the stages: the surface object and its version.
    pub textures: [Option<(u32, u32)>; 8],
    pub world: Matrix,
    pub view: Matrix,
    pub projection: Matrix,
    /// x, y, width, height, min z, max z.
    pub viewport: [f32; 6],
    /// Diffuse, ambient, specular, emissive (RGBA each), power.
    pub material: [f32; 17],
    /// Light index → (the 104-byte D3DLIGHT7, enabled).
    pub lights: Lights,
    /// The render target surface object.
    pub target: u32,
}

impl Clone for State {
    fn clone(&self) -> Self {
        let mut s = State {
            render: self.render.clone(),
            stages: self.stages.clone(),
            lights: self.lights.clone(),
            ..State::default()
        };
        s.clone_from(self);
        s
    }

    /// The tables and the lights only where they are others: their counts are shared with the
    /// thread that makes the draws (`drawer`), which a frame hands thousands of states.
    fn clone_from(&mut self, source: &Self) {
        self.render.clone_from(&source.render);
        self.stages.clone_from(&source.stages);
        if !Arc::ptr_eq(&self.lights, &source.lights) {
            self.lights = source.lights.clone();
        }
        self.textures = source.textures;
        self.world = source.world;
        self.view = source.view;
        self.projection = source.projection;
        self.viewport = source.viewport;
        self.material = source.material;
        self.target = source.target;
    }
}

impl Default for State {
    fn default() -> Self {
        State {
            render: Default::default(),
            stages: Default::default(),
            textures: [None; 8],
            world: IDENTITY,
            view: IDENTITY,
            projection: IDENTITY,
            viewport: [0.0, 0.0, 640.0, 480.0, 0.0, 1.0],
            material: [0.0; 17],
            lights: Lights::default(),
            target: 0,
        }
    }
}

/// One recorded command of a frame.
#[derive(Debug, Clone)]
pub enum Command {
    Clear {
        rects: Vec<[i32; 4]>,
        flags: u32,
        color: u32,
        z: f32,
    },
    Draw {
        primitive: u32,
        fvf: u32,
        vertices: Vec<u8>,
        indices: Vec<u16>,
        state: Arc<State>,
    },
}

struct Device {
    /// (In a box: it is lent to each draw, see `record_draw`.)
    state: Box<State>,
    /// The state the last draw saw, shared by the draws until it changes.
    snapshot: Option<Arc<State>>,
    /// While a state block is recorded.
    recording: Option<Recording>,
    /// The lights that are on, for the draws' snapshots (`None`: to be found again after a
    /// light changed). A game may set lights at ever new indices (The Sting: thousands), all
    /// kept for `GetLight`; a draw needs the few that are on.
    lit: Option<Lights>,
}

/// A state block being recorded: the state before it began and the lights that were on, and the
/// render and stage states, textures and material set since, those too that were so before: applied later,
/// when something else holds, the block sets them.
struct Recording {
    before: State,
    lit: Option<Lights>,
    set: StateBlock,
}

impl Recording {
    /// The block, `after` the state at its end.
    fn end(&mut self, after: &State) -> StateBlock {
        let mut b = StateBlock::diff(&self.before, after);
        b.render.append(&mut self.set.render);
        for (all, set) in b.stages.iter_mut().zip(&mut self.set.stages) {
            all.append(set);
        }
        b.textures.append(&mut self.set.textures);
        b.material = self.set.material.or(b.material);
        b
    }
}

/// `D3DTSS_ADDRESS`, and the two states it stands for: `ADDRESSU` and `ADDRESSV`.
const TSS_ADDRESS: [u32; 3] = [12, 13, 14];

/// The stage states that setting `k` sets: itself, and with `D3DTSS_ADDRESS` both directions'.
/// (The Sting has the figures' shadows clamped by it: wrapped, each lay all over the street.)
fn stage_states(k: u32) -> impl Iterator<Item = u32> {
    let both = if k == TSS_ADDRESS[0] {
        &TSS_ADDRESS[1..]
    } else {
        &[]
    };
    std::iter::once(k).chain(both.iter().copied())
}

/// A state block: the parts of the state it holds, with their values.
#[derive(Debug, Clone, Default)]
struct StateBlock {
    render: BTreeMap<u32, u32>,
    stages: [BTreeMap<u32, u32>; 8],
    textures: BTreeMap<usize, Option<(u32, u32)>>,
    world: Option<Matrix>,
    view: Option<Matrix>,
    projection: Option<Matrix>,
    viewport: Option<[f32; 6]>,
    material: Option<[f32; 17]>,
    lights: crate::lights::Lights,
}

impl StateBlock {
    /// What differs between `before` and `after`, with the values of `after`.
    fn diff(before: &State, after: &State) -> StateBlock {
        let mut b = StateBlock::default();
        for (k, v) in after.render.iter() {
            if before.render.get(k) != Some(v) {
                b.render.insert(k, v);
            }
        }
        for i in 0..8 {
            for (k, v) in after.stages[i].iter() {
                if before.stages[i].get(k) != Some(v) {
                    b.stages[i].insert(k, v);
                }
            }
            if before.textures[i] != after.textures[i] {
                b.textures.insert(i, after.textures[i]);
            }
        }
        b.world = (before.world != after.world).then_some(after.world);
        b.view = (before.view != after.view).then_some(after.view);
        b.projection = (before.projection != after.projection).then_some(after.projection);
        b.viewport = (before.viewport != after.viewport).then_some(after.viewport);
        b.material = (before.material != after.material).then_some(after.material);
        // The same map while none was set: there may be thousands.
        let lights = (!Arc::ptr_eq(&before.lights, &after.lights)).then_some(&after.lights);
        for (k, v) in lights.into_iter().flat_map(|l| l.iter()) {
            if before.lights.get(k) != Some(v) {
                b.lights.insert(k, *v);
            }
        }
        b
    }

    /// Everything of `s` (D3DSBT_ALL 1), its pixel states (2) or its vertex states (3).
    fn of(s: &State, kind: u32) -> StateBlock {
        let mut b = StateBlock::default();
        let pixel = kind != 3;
        let vertex = kind != 2;
        if pixel || vertex {
            b.render = s.render.iter().collect();
        }
        if pixel {
            b.stages = std::array::from_fn(|i| s.stages[i].iter().collect());
            for (i, t) in s.textures.iter().enumerate() {
                b.textures.insert(i, *t);
            }
        }
        if vertex {
            b.world = Some(s.world);
            b.view = Some(s.view);
            b.projection = Some(s.projection);
            b.viewport = Some(s.viewport);
            b.material = Some(s.material);
            b.lights = (*s.lights).clone();
        }
        b
    }

    fn apply(&self, s: &mut State) {
        for (k, v) in &self.render {
            s.render.insert(*k, *v);
        }
        for i in 0..8 {
            for (k, v) in &self.stages[i] {
                s.stages[i].insert(*k, *v);
            }
        }
        for (i, t) in &self.textures {
            s.textures[*i] = *t;
        }
        if let Some(m) = self.world {
            s.world = m;
        }
        if let Some(m) = self.view {
            s.view = m;
        }
        if let Some(m) = self.projection {
            s.projection = m;
        }
        if let Some(v) = self.viewport {
            s.viewport = v;
        }
        if let Some(v) = self.material {
            s.material = v;
        }
        if !self.lights.is_empty() {
            let all = Arc::make_mut(&mut s.lights);
            self.lights.iter().for_each(|(k, v)| all.insert(k, *v));
        }
    }

    /// The parts this block holds, with the values `s` has now.
    fn capture(&mut self, s: &State) {
        for (k, v) in self.render.iter_mut() {
            *v = s.render.get(*k).unwrap_or(*v);
        }
        for i in 0..8 {
            for (k, v) in self.stages[i].iter_mut() {
                *v = s.stages[i].get(*k).unwrap_or(*v);
            }
        }
        for (i, t) in self.textures.iter_mut() {
            *t = s.textures[*i];
        }
        if self.world.is_some() {
            self.world = Some(s.world);
        }
        if self.view.is_some() {
            self.view = Some(s.view);
        }
        if self.projection.is_some() {
            self.projection = Some(s.projection);
        }
        if self.viewport.is_some() {
            self.viewport = Some(s.viewport);
        }
        if self.material.is_some() {
            self.material = Some(s.material);
        }
        let held: Vec<u32> = self.lights.iter().map(|(k, _)| k).collect();
        for k in held {
            if let Some(x) = s.lights.get(k) {
                self.lights.insert(k, *x);
            }
        }
    }
}

static BLOCKS: Mutex<(u32, BTreeMap<u32, StateBlock>)> = Mutex::new((1, BTreeMap::new()));

fn new_block(b: StateBlock) -> u32 {
    let mut t = BLOCKS.lock().expect("state blocks");
    let h = t.0;
    t.0 += 1;
    t.1.insert(h, b);
    h
}

/// The six planes of the frustum of a world × view × projection matrix (left, right, top, bottom,
/// front, back), and the length of each one's normal.
pub(crate) struct Frustum {
    planes: [[f32; 4]; 6],
    lengths: [f32; 6],
}

pub(crate) fn frustum(m: &Matrix) -> Frustum {
    // Column j of the row-vector matrix.
    let col = |j: usize| [m[j], m[4 + j], m[8 + j], m[12 + j]];
    let (c1, c2, c3, c4) = (col(0), col(1), col(2), col(3));
    let add = |a: [f32; 4], b: [f32; 4], k: f32| {
        [
            a[0] + k * b[0],
            a[1] + k * b[1],
            a[2] + k * b[2],
            a[3] + k * b[3],
        ]
    };
    let planes = [
        add(c4, c1, 1.0),
        add(c4, c1, -1.0),
        add(c4, c2, -1.0),
        add(c4, c2, 1.0),
        c3,
        add(c4, c3, -1.0),
    ];
    let lengths = planes.map(|p| (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-12));
    Frustum { planes, lengths }
}

/// The visibility of a sphere (centre in model space, radius) against a frustum, as Direct3D 7
/// reports it: for each plane (bit `i`) D3DSTATUS_CLIPUNION (`1 << i`) when the sphere is not
/// wholly inside it and D3DSTATUS_CLIPINTERSECTION (`0x1000 << i`) when it is wholly outside.
pub(crate) fn visibility(f: &Frustum, (x, y, z): (f32, f32, f32), r: f32) -> u32 {
    let mut flags = 0;
    for (i, (p, n)) in f.planes.iter().zip(f.lengths).enumerate() {
        let d = (p[0] * x + p[1] * y + p[2] * z + p[3]) / n;
        if d < -r {
            flags |= (1 << i) | (0x1000 << i);
        } else if d < r {
            flags |= 1 << i;
        }
    }
    flags
}

#[cfg(test)]
fn sphere_visibility(m: &Matrix, centre: (f32, f32, f32), r: f32) -> u32 {
    visibility(&frustum(m), centre, r)
}

/// How much larger than told the spheres asked about are taken (`set_sphere_scale`), as an `f32`'s
/// bits.
static SPHERE_SCALE: AtomicU32 = AtomicU32::new(1f32.to_bits());

/// For a game whose spheres are too small for what they hold, so that things go missing at the
/// picture's edge: each is taken `scale` times as large. Called before the game runs.
pub fn set_sphere_scale(scale: f32) {
    SPHERE_SCALE.store(scale.to_bits(), Ordering::Relaxed);
}

/// `ComputeSphereVisibility(this, centres, radii, n, flags, results)`.
fn dev_ComputeSphereVisibility(c: &mut Cpu) {
    let m = c.mem();
    let scale = f32::from_bits(SPHERE_SCALE.load(Ordering::Relaxed));
    let (centres, radii, n, out) = (c.arg(1), c.arg(2), c.arg(3), c.arg(5));
    // The Sting asks before nearly each thing it draws, mostly of the same matrices: the frustum is
    // kept for them.
    type Kept = ([Matrix; 3], u32, f32, Arc<Frustum>);
    static LAST: Mutex<Option<Kept>> = Mutex::new(None);
    let made = |wvp: &Matrix| Arc::new(frustum(wvp));
    let f = with_dev(c, |d| {
        let st = &d.state;
        let (ox, w) = (ddraw::margin_of(m, st.target), st.viewport[2]);
        let matrices = [st.world, st.view, st.projection];
        let mut last = LAST.lock().expect("frustum");
        if let Some(l) = last
            .as_ref()
            .filter(|l| (l.0, l.1, l.2) == (matrices, ox, w))
        {
            return l.3.clone();
        }
        let mut wvp = multiply(&multiply(&st.world, &st.view), &st.projection);
        // Widescreen: the world is drawn over the margins too (beyond the viewport's sides),
        // so what is there is visible as well: the frustum as wide as the screen's surfaces.
        if ox > 0 && w > 0.0 {
            let k = w / (w + 2.0 * ox as f32);
            for j in [0, 4, 8, 12] {
                wvp[j] *= k;
            }
        }
        let f = made(&wvp);
        *last = Some((matrices, ox, w, f.clone()));
        f
    })
    .unwrap_or_else(|| made(&IDENTITY));
    let trace = crate::traced("d3d");
    for i in 0..n {
        let p = centres + 12 * i;
        let centre = (read_f32(m, p), read_f32(m, p + 4), read_f32(m, p + 8));
        let r = read_f32(m, radii + 4 * i) * scale;
        let v = visibility(&f, centre, r);
        if trace {
            rc_runtime::log!("[d3d] sphere {centre:?} r {r} = {v:#x}");
        }
        m.st32(out + 4 * i, v);
    }
    ret_stdcall(c, S_OK, 6);
}

fn dev_BeginStateBlock(c: &mut Cpu) {
    with_dev(c, |d| {
        d.recording = Some(Recording {
            before: (*d.state).clone(),
            lit: d.lit.clone(),
            set: StateBlock::default(),
        });
    });
    ret_stdcall(c, S_OK, 1);
}

/// `EndStateBlock(this, &handle)`: what the calls since `BeginStateBlock` set, which were
/// recorded and not applied.
fn dev_EndStateBlock(c: &mut Cpu) {
    let out = c.arg(1);
    let b = with_dev(c, |d| {
        let mut r = d.recording.take()?;
        let b = r.end(&d.state);
        *d.state = r.before;
        d.lit = r.lit;
        Some(b)
    })
    .flatten()
    .unwrap_or_default();
    c.mem().st32(out, new_block(b));
    ret_stdcall(c, S_OK, 2);
}

fn dev_ApplyStateBlock(c: &mut Cpu) {
    let h = c.arg(1);
    let blocks = BLOCKS.lock().expect("state blocks");
    if let Some(b) = blocks.1.get(&h) {
        with_dev(c, |d| {
            b.apply(&mut d.state);
            for (i, _) in b.lights.iter() {
                light_changed(d, i);
            }
        });
    }
    ret_stdcall(c, S_OK, 2);
}

fn dev_CaptureStateBlock(c: &mut Cpu) {
    let h = c.arg(1);
    let state = with_dev(c, |d| (*d.state).clone());
    if let (Some(s), Some(b)) = (state, BLOCKS.lock().expect("state blocks").1.get_mut(&h)) {
        b.capture(&s);
    }
    ret_stdcall(c, S_OK, 2);
}

fn dev_DeleteStateBlock(c: &mut Cpu) {
    BLOCKS.lock().expect("state blocks").1.remove(&c.arg(1));
    ret_stdcall(c, S_OK, 2);
}

/// `CreateStateBlock(this, type, &handle)`.
fn dev_CreateStateBlock(c: &mut Cpu) {
    let (kind, out) = (c.arg(1), c.arg(2));
    let b = with_dev(c, |d| StateBlock::of(&d.state, kind)).unwrap_or_default();
    c.mem().st32(out, new_block(b));
    ret_stdcall(c, S_OK, 3);
}

struct VertexBuffer {
    buf: u32,
    fvf: u32,
    count: u32,
}

struct Global {
    devices: BTreeMap<u32, Device>,
    buffers: BTreeMap<u32, VertexBuffer>,
    next: u32,
    frame: Vec<Command>,
    /// Draws taken aside instead of drawn (see [`capture`]).
    captured: Option<Vec<Draw>>,
}

static G: Mutex<Global> = Mutex::new(Global {
    devices: BTreeMap::new(),
    buffers: BTreeMap::new(),
    next: 1,
    frame: Vec::new(),
    captured: None,
});

/// A draw as recorded: the primitive, its vertices and indices, and the state it was made in.
#[derive(Debug, Clone)]
pub struct Draw {
    pub primitive: u32,
    pub fvf: u32,
    pub vertices: Vec<u8>,
    pub indices: Vec<u16>,
    pub state: Arc<State>,
}

/// Run `f` with the draws it makes taken aside instead of drawn into their target, and return
/// them (for the project's patches: the game's mouse pointer becomes a hardware cursor).
pub fn capture(f: impl FnOnce()) -> Vec<Draw> {
    g().captured = Some(Vec::new());
    f();
    g().captured.take().unwrap_or_default()
}

fn g() -> std::sync::MutexGuard<'static, Global> {
    G.lock().expect("d3d")
}

fn next_id() -> u32 {
    let mut s = g();
    let id = s.next;
    s.next += 1;
    id
}

#[cfg(feature = "gpu")]
#[path = "drawer.rs"]
mod drawer;

/// The GPU path: draws of one render target collected until the CPU needs its pixels.
#[cfg(feature = "gpu")]
mod batch {
    use rc_platform::gpu::{Command, Renderer};
    use rc_runtime::mem::Mem;
    use std::sync::Mutex;

    static BATCH: Mutex<(u32, Vec<Command>)> = Mutex::new((0, Vec::new()));
    /// The eye the batch's last meshes are seen with.
    static EYE: Mutex<Option<std::sync::Arc<rc_platform::gpu::Eye>>> = Mutex::new(None);
    /// The last batch's memory for the next (a thousand draws and more).
    static SPARE: Mutex<Vec<Command>> = Mutex::new(Vec::new());

    /// A batch drawn: its memory kept, the larger one of two. What is in it is let go by whoever
    /// collects into it next, the game's thread: its draws share textures and meshes with those that
    /// are being made, and two threads counting them up and down kept taking them from each other's
    /// caches.
    fn spare(commands: Vec<Command>) {
        let mut s = SPARE.lock().expect("spare");
        if commands.capacity() > s.capacity() {
            *s = commands;
        }
    }

    /// The batch collected, and that memory to collect into.
    fn taken() -> Vec<Command> {
        let mut next = std::mem::take(&mut *SPARE.lock().expect("spare"));
        next.clear();
        *EYE.lock().expect("eye") = None;
        std::mem::replace(&mut BATCH.lock().expect("batch").1, next)
    }
    static RENDERER: Mutex<Option<Option<Renderer>>> = Mutex::new(None);

    /// The thread that draws a frame on the GPU while the game goes on to the next: one frame at
    /// a time, and whoever needs the renderer waits until it is done (`renderer`).
    #[cfg(not(target_family = "wasm"))]
    mod worker {
        use std::sync::mpsc::{channel, Sender};
        use std::sync::{Condvar, Mutex, OnceLock};

        pub type Job = Box<dyn FnOnce() + Send>;

        static BUSY: Mutex<bool> = Mutex::new(false);
        static DONE: Condvar = Condvar::new();

        /// Done, also when the job panicked.
        struct Busy;
        impl Drop for Busy {
            fn drop(&mut self) {
                *BUSY.lock().unwrap_or_else(|e| e.into_inner()) = false;
                DONE.notify_all();
            }
        }

        fn jobs() -> &'static Mutex<Sender<Job>> {
            static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
            JOBS.get_or_init(|| {
                let (send, jobs) = channel::<Job>();
                std::thread::Builder::new()
                    .name("render".into())
                    .spawn(move || {
                        for job in jobs {
                            let _busy = Busy;
                            job();
                        }
                    })
                    .expect("the render thread");
                Mutex::new(send)
            })
        }

        /// Wait until no frame is being drawn.
        pub fn settle() {
            let mut busy = BUSY.lock().expect("render thread");
            while *busy {
                busy = DONE.wait(busy).expect("render thread");
            }
        }

        pub fn run(job: Job) {
            settle();
            *BUSY.lock().expect("render thread") = true;
            jobs().lock().expect("jobs").send(job).expect("its thread");
        }
    }

    /// Wait until no frame is being drawn on the render thread (and all draws are in the batch).
    pub fn settle() {
        super::drawer::drain();
        #[cfg(not(target_family = "wasm"))]
        worker::settle();
    }

    /// The renderer, for the game's thread.
    fn renderer() -> std::sync::MutexGuard<'static, Option<Option<Renderer>>> {
        settle();
        RENDERER.lock().expect("renderer")
    }

    /// Whether a GPU renders (its renderer is made when first asked for).
    pub fn available() -> bool {
        // Asked for each draw: not of the renderer, which may be at work.
        static AVAILABLE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *AVAILABLE.get_or_init(|| {
            let made =
                Renderer::new(rc_runtime::host::env("RC_RENDERER").is_some_and(|v| v == "soft"));
            rc_runtime::log!(
                "[d3d] renderer: {}",
                if made.is_some() { "GPU" } else { "software" }
            );
            let there = made.is_some();
            *renderer() = Some(made);
            there
        })
    }

    pub fn push(m: Mem, target: u32, c: Command) {
        super::drawer::drain();
        super::drawer::targeted(target);
        let other = {
            let b = BATCH.lock().expect("batch");
            b.0 != target && !b.1.is_empty()
        };
        if other {
            flush(m);
        }
        let mut b = BATCH.lock().expect("batch");
        b.0 = target;
        b.1.push(c);
    }

    /// The batch is to collect for `target` (the game's thread, nothing queued): the one before is
    /// flushed first.
    pub fn retarget(m: Mem, target: u32) {
        let other = {
            let b = BATCH.lock().expect("batch");
            b.0 != target && !b.1.is_empty()
        };
        if other {
            flush(m);
        }
        BATCH.lock().expect("batch").0 = target;
    }

    /// A draw made for the GPU into the batch, on the game's thread (another target's batch is
    /// flushed first).
    pub fn push_made(m: Mem, target: u32, made: crate::raster::Made) {
        super::drawer::drain();
        super::drawer::targeted(target);
        retarget(m, target);
        add_made(target, made);
    }

    /// `c` into the batch, whose target is `target` already or which is empty (the drawer's
    /// thread: `retarget` came before).
    pub fn add(target: u32, c: Command) {
        let mut b = BATCH.lock().expect("batch");
        b.0 = target;
        b.1.push(c);
    }

    /// A draw made for the GPU into the batch as `add` does: a mesh's with the eye before it, if
    /// that is another now.
    pub fn add_made(target: u32, made: crate::raster::Made) {
        use crate::raster::Made;
        match made {
            Made::Draw(d) => add(target, Command::Draw(d)),
            Made::Kept(number, eye) => {
                // (Another target's batch is drawn first, and the next begins without an eye.)
                let here = BATCH.lock().expect("batch").0 == target;
                let last = EYE.lock().expect("eye").take().filter(|_| here);
                if !last.is_some_and(|e| std::sync::Arc::ptr_eq(&e, &eye)) {
                    add(target, Command::Eye(Box::new((*eye).clone())));
                }
                *EYE.lock().expect("eye") = Some(eye);
                add(target, Command::Kept(number));
            }
        }
    }

    /// Render what was collected into the target's pixels in guest memory.
    pub fn flush(m: Mem) {
        super::drawer::drain();
        let target = {
            let b = BATCH.lock().expect("batch");
            if !b.1.iter().any(Command::draws) {
                // Only depth clears: they wait for the next draw.
                return;
            }
            b.0
        };
        let commands = taken();
        let Some(info) = crate::ddraw::info(m, target) else {
            return;
        };
        use crate::profile::{time, Section as S};
        let (w, h) = super::shadow::render_size(&info);
        if resident_on() {
            draw_resident(m, target, &info, (w, h), &commands);
            spare(commands);
            return;
        }
        let mut r = renderer();
        let Some(Some(r)) = r.as_mut() else {
            return;
        };
        #[cfg(not(target_family = "wasm"))]
        if (w, h) != (info.width, info.height) {
            let background = time(S::FlushRead, || super::shadow::compose(m, &info, (w, h)));
            let out = time(S::FlushRender, || {
                r.render_view(w, h, (info.width, info.height), &background, &commands)
            });
            split_render();
            time(S::FlushWrite, || {
                super::shadow::store(m, &info, (w, h), out)
            });
            return;
        }
        super::shadow::drop(info.buf);
        let rgba = time(S::FlushRead, || crate::raster::to_rgba8(m, &info));
        let out = time(S::FlushRender, || {
            r.render(info.width, info.height, &rgba, &commands)
        });
        split_render();
        time(S::FlushWrite, || crate::raster::from_rgba8(m, &info, &out));
    }

    /// Flush if `obj` is the surface the collected draws go to.
    /// The render's stages out of its section (`rc_platform::gpu::LAST_RENDER`).
    fn split_render() {
        use crate::profile::{shift, Section as S};
        let t = *rc_platform::gpu::LAST_RENDER.lock().expect("render times");
        shift(S::FlushRender, S::GpuPrepare, t[0]);
        shift(S::FlushRender, S::GpuWait, t[1]);
        shift(S::FlushRender, S::GpuUnpack, t[2] + t[3]);
    }

    /// Whether `obj`'s picture is on the GPU and not in guest memory: draws to it collected,
    /// or it is the target kept on the GPU, or the front surface's picture kept there.
    pub fn on_gpu(obj: u32) -> bool {
        if obj == 0 || !resident_on() {
            return false;
        }
        super::drawer::drain();
        let pending = {
            let b = BATCH.lock().expect("batch");
            b.0 == obj && !b.1.is_empty()
        };
        pending
            || RESIDENT
                .lock()
                .expect("resident")
                .as_ref()
                .is_some_and(|r| r.obj == obj)
            || FRONT
                .lock()
                .expect("front")
                .as_ref()
                .is_some_and(|f| f.obj == obj)
    }

    pub fn flush_if(m: Mem, obj: u32) {
        super::drawer::drain();
        let pending = {
            let b = BATCH.lock().expect("batch");
            b.0 == obj && !b.1.is_empty()
        };
        if pending {
            flush(m);
        }
        to_guest(m, obj);
    }

    // --- The target kept on the GPU -------------------------------------------------------

    /// A render target whose pixels are on the GPU (`rc_platform::gpu::Renderer`'s target), not
    /// yet in guest memory: its object and buffer, its render size, and with native resolution
    /// whether the frame drawn is still being drawn (`fresh`: not yet shown).
    struct Resident {
        obj: u32,
        buf: u32,
        size: (u32, u32),
        guest: rc_platform::gpu::Guest,
        fresh: bool,
    }

    /// The front surface's picture as flipped, kept on the GPU until the game reads it.
    struct Front {
        obj: u32,
        guest: rc_platform::gpu::Guest,
    }

    static RESIDENT: Mutex<Option<Resident>> = Mutex::new(None);
    static FRONT: Mutex<Option<Front>> = Mutex::new(None);

    /// Whether render targets stay on the GPU (`RC_GPU_RESIDENT=0` reads every batch back, as
    /// before, to compare).
    /// Whether targets stay on the GPU (`RC_GPU_RESIDENT`, on unless 0).
    pub fn resident() -> bool {
        resident_on()
    }

    fn resident_on() -> bool {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| rc_runtime::host::env("RC_GPU_RESIDENT").is_none_or(|v| v != "0"))
    }

    fn guest_of(m: Mem, obj: u32, info: &crate::ddraw::SurfaceInfo) -> rc_platform::gpu::Guest {
        rc_platform::gpu::Guest {
            width: info.width,
            height: info.height,
            bits: info.masks.map(u32::count_ones),
            bpp: info.bpp,
            margin: crate::ddraw::margin_of(m, obj),
        }
    }

    /// Draw a batch on the target on the GPU: over what it holds when it holds this surface
    /// (with native resolution, a new frame first brought to what guest memory would hold),
    /// else over the surface's pixels uploaded.
    fn draw_resident(
        m: Mem,
        target: u32,
        info: &crate::ddraw::SurfaceInfo,
        size: (u32, u32),
        commands: &[Command],
    ) {
        use crate::profile::{time, Section as S};
        let guest = guest_of(m, target, info);
        let same = RESIDENT
            .lock()
            .expect("resident")
            .as_ref()
            .map(|r| r.buf == info.buf && r.size == size && r.guest == guest);
        if same == Some(false) {
            // Another surface's pixels are on the GPU: into guest memory first.
            let obj = RESIDENT
                .lock()
                .expect("resident")
                .as_ref()
                .map_or(0, |r| r.obj);
            to_guest(m, obj);
        }
        let scaled = size != (info.width, info.height);
        let mut guard = renderer();
        let Some(Some(r)) = guard.as_mut() else {
            return;
        };
        let kept = same == Some(true) && r.target_is(size);
        let background = if kept {
            None
        } else if scaled {
            Some(time(S::FlushRead, || super::shadow::compose(m, info, size)))
        } else {
            super::shadow::drop(info.buf);
            Some(time(S::FlushRead, || crate::raster::to_rgba8(m, info)))
        };
        if kept && scaled {
            let fresh = RESIDENT
                .lock()
                .expect("resident")
                .as_ref()
                .is_some_and(|r| r.fresh);
            // Not when the batch draws over all of it first (the game's background).
            if !fresh && !rc_platform::gpu::covers(commands, (info.width, info.height)) {
                time(S::FlushRender, || r.reduce(&guest));
            }
        }
        time(S::FlushRender, || {
            r.draw_resident(
                size,
                (info.width, info.height),
                &guest,
                background.as_deref(),
                (commands, false),
            )
        });
        split_render();
        *RESIDENT.lock().expect("resident") = Some(Resident {
            obj: target,
            buf: info.buf,
            size,
            guest,
            fresh: true,
        });
    }

    /// The surface `obj`'s pixels into guest memory, if they are on the GPU (the CPU is about
    /// to read or write them): as the batch's read-back would have written them, with native
    /// resolution the large picture kept as its shadow.
    fn to_guest(m: Mem, obj: u32) {
        use crate::profile::{time, Section as S};
        let front = {
            let mut f = FRONT.lock().expect("front");
            if f.as_ref().is_some_and(|f| f.obj == obj) {
                f.take()
            } else {
                None
            }
        };
        if let Some(f) = front {
            let Some(info) = crate::ddraw::info(m, f.obj) else {
                return;
            };
            let mut guard = renderer();
            if let Some(Some(r)) = guard.as_mut() {
                if let Some(low) = time(S::FlushWrite, || r.read_guest(&f.guest, true)) {
                    crate::raster::from_rgba8(m, &info, &low);
                    crate::ddraw::front_margins_black(m, f.obj);
                }
            }
            return;
        }
        let res = {
            let mut res = RESIDENT.lock().expect("resident");
            if res.as_ref().is_some_and(|r| r.obj == obj) {
                res.take()
            } else {
                None
            }
        };
        let Some(res) = res else {
            return;
        };
        let Some(info) = crate::ddraw::info(m, res.obj) else {
            return;
        };
        if info.buf != res.buf {
            return;
        }
        let mut guard = renderer();
        let Some(Some(r)) = guard.as_mut() else {
            return;
        };
        let Some(low) = time(S::FlushWrite, || r.read_guest(&res.guest, false)) else {
            return;
        };
        crate::raster::from_rgba8(m, &info, &low);
        if res.size != (info.width, info.height) {
            if let Some(big) = time(S::FlushWrite, || r.read_target()) {
                super::shadow::keep(m, &info, res.size, big, res.fresh);
            }
        }
    }

    /// [`flip`] with the GPU's part on the render thread, the game going on meanwhile: the batch
    /// drawn over what the target holds of this surface, and shown. That is each frame but a
    /// first one, or one the game looked into (its pixels are in guest memory then); those give
    /// `overlays` back.
    #[cfg(not(target_family = "wasm"))]
    fn flip_beside<F: FnOnce(u32, u32) -> Vec<rc_platform::overlay::OverlayImage>>(
        m: Mem,
        back: u32,
        front: Option<u32>,
        overlays: F,
    ) -> Result<(), F> {
        use crate::profile::{add, time, Section as S};
        use std::sync::atomic::Ordering::Relaxed;
        static TOOK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        // The frame before: the game is never more than one ahead.
        time(S::GpuWait, worker::settle);
        add(S::RenderThread, TOOK.swap(0, Relaxed));
        // Measured, it waits for the GPU (`flip`).
        if rc_runtime::host::env("RC_GPU_SYNC").is_some() || !resident_on() {
            return Err(overlays);
        }
        let draws = {
            let b = BATCH.lock().expect("batch");
            b.0 == back && b.1.iter().any(Command::draws)
        };
        let Some(info) = crate::ddraw::info(m, back).filter(|_| draws) else {
            return Err(overlays);
        };
        let size = super::shadow::render_size(&info);
        let view = (info.width, info.height);
        let guest = guest_of(m, back, &info);
        let mut res = RESIDENT.lock().expect("resident");
        let Some(state) = res
            .as_mut()
            .filter(|r| r.obj == back && r.buf == info.buf && r.size == size && r.guest == guest)
        else {
            return Err(overlays);
        };
        let kept = matches!(&*renderer(), Some(Some(r)) if r.target_is(size));
        if !kept {
            return Err(overlays);
        }
        let commands = taken();
        let reduce = size != view && !state.fresh && !rc_platform::gpu::covers(&commands, view);
        state.fresh = false;
        if let Some(f) = front {
            *FRONT.lock().expect("front") = Some(Front { obj: f, guest });
        }
        let mut list = time(S::Overlay, || overlays(size.0, size.1));
        list.extend(rc_platform::fps::overlay_image(size.0, size.1));
        let gamma = crate::small::gamma_ramp();
        let number = rc_platform::next_frame();
        worker::run(Box::new(move || {
            let started = std::time::Instant::now();
            let mut guard = RENDERER.lock().expect("renderer");
            let Some(Some(r)) = guard.as_mut() else {
                return;
            };
            if reduce {
                r.reduce(&guest);
            }
            r.draw_resident(size, view, &guest, None, (&commands, true));
            if front.is_some() {
                r.keep_front();
            }
            let pic = r.present(&guest, gamma.as_deref(), &list, view);
            r.clear_margins(&guest);
            r.submit();
            drop(guard);
            if let Some(pic) = pic {
                rc_platform::submit_gpu_frame_as(number, pic);
            }
            spare(commands);
            TOOK.store(started.elapsed().as_nanos() as u64, Relaxed);
        }));
        Ok(())
    }

    /// A flip of `back` (on the GPU) to `front`: the frame shown made on the GPU with the
    /// pictures over it, the front's picture kept for the game to read, the margins black.
    /// `None` when the back surface's pixels are not on the GPU (shown as before).
    pub fn flip(
        m: Mem,
        back: u32,
        front: Option<u32>,
        overlays: impl FnOnce(u32, u32) -> Vec<rc_platform::overlay::OverlayImage>,
    ) -> bool {
        super::drawer::drain();
        #[cfg(not(target_family = "wasm"))]
        let overlays = match flip_beside(m, back, front, overlays) {
            Ok(()) => return true,
            Err(overlays) => overlays,
        };
        let pending = {
            let b = BATCH.lock().expect("batch");
            b.0 == back && !b.1.is_empty()
        };
        if pending {
            flush(m);
        }
        let mut res = RESIDENT.lock().expect("resident");
        let Some(state) = res.as_mut().filter(|r| r.obj == back) else {
            return false;
        };
        let mut guard = renderer();
        let Some(Some(r)) = guard.as_mut() else {
            return false;
        };
        if !r.target_is(state.size) {
            return false;
        }
        use crate::profile::{time, Section as S};
        if let Some(f) = front {
            r.keep_front();
            *FRONT.lock().expect("front") = Some(Front {
                obj: f,
                guest: state.guest,
            });
        }
        let (w, h) = state.size;
        let mut list = time(S::Overlay, || overlays(w, h));
        list.extend(rc_platform::fps::overlay_image(w, h));
        let gamma = crate::small::gamma_ramp();
        let game = (state.guest.width, state.guest.height);
        let Some(pic) = time(S::Picture, || {
            r.present(&state.guest, gamma.as_deref(), &list, game)
        }) else {
            return false;
        };
        // Its wait for the frame before on the GPU is the GPU's time.
        #[cfg(not(target_family = "wasm"))]
        crate::profile::shift(
            S::Picture,
            S::GpuWait,
            rc_platform::gpu::LAST_PRESENT_WAIT.load(std::sync::atomic::Ordering::Relaxed),
        );
        r.clear_margins(&state.guest);
        // The frame's work to the GPU in one submit (each one can wait).
        time(S::Picture, || r.submit());
        state.fresh = false;
        if rc_runtime::host::env("RC_GPU_SYNC").is_some() {
            // Measured: the GPU's work of the frame waited for (else the next frame waits for it,
            // the CPU's work meanwhile overlapping).
            time(S::GpuWait, || r.wait());
        }
        drop(guard);
        drop(res);
        time(S::Submit, || rc_platform::submit_gpu_frame(pic));
        true
    }

    /// A surface's pixels moved or went away: what the GPU held of them is forgotten.
    pub fn forget(buf: u32) {
        let mut res = RESIDENT.lock().expect("resident");
        if res.as_ref().is_some_and(|r| r.buf == buf) {
            *res = None;
        }
    }
}

/// Native resolution (`rc_platform::render`): a render target the size of the screen is drawn
/// larger on the GPU. The large picture is kept as the surface's shadow; guest memory gets it
/// scaled down (what the game reads), and a copy of what was written. A pixel of the surface
/// still as written shows the shadow's pixels; one the game has written since (2D) shows its
/// own, enlarged. A colour clear drops the shadow.
#[cfg(feature = "gpu")]
#[cfg_attr(target_family = "wasm", allow(dead_code))]
mod shadow {
    use crate::ddraw::SurfaceInfo;
    use rc_runtime::mem::Mem;
    use std::collections::HashMap;
    use std::sync::Mutex;

    struct Shadow {
        size: (u32, u32),
        rgba: Vec<u8>,
        /// Drawn since the surface was last shown: the next draws of the frame build on it.
        /// Once shown, a new frame's first draws start from the surface itself (what the
        /// scene does not cover, a strip half a screen pixel wide along its edges, would keep
        /// old pictures).
        fresh: bool,
        /// The surface's bytes as last written from the shadow (rows without padding).
        written: Vec<u8>,
    }

    static SHADOWS: Mutex<Option<HashMap<u32, Shadow>>> = Mutex::new(None);

    /// The size to render `info` at: the screen's surfaces (the display mode's size) as the
    /// platform says, others as they are.
    pub fn render_size(info: &SurfaceInfo) -> (u32, u32) {
        let (w, h) = crate::ddraw::screen_size();
        // In a browser only on the GPU's own target (the read-back path draws at the game's size).
        if (cfg!(target_family = "wasm") && !super::batch::resident())
            || (info.width, info.height) != (w, h)
        {
            return (info.width, info.height);
        }
        rc_platform::render::size_for(w, h)
    }

    pub fn drop(buf: u32) {
        if let Some(map) = SHADOWS.lock().expect("shadows").as_mut() {
            map.remove(&buf);
        }
    }

    fn raw(m: Mem, info: &SurfaceInfo) -> Vec<u8> {
        let row = (info.width * (info.bpp / 8)) as usize;
        let mut out = vec![0u8; row * info.height as usize];
        for y in 0..info.height as usize {
            m.read(
                info.buf + y as u32 * info.pitch,
                &mut out[y * row..(y + 1) * row],
            );
        }
        out
    }

    /// The `size` picture of the surface: its shadow where the surface is as written from it,
    /// else its own pixels (`low`, RGBA8) enlarged.
    pub fn compose(m: Mem, info: &SurfaceInfo, size: (u32, u32)) -> Vec<u8> {
        compose_with(m, info, size, true)
    }

    fn compose_with(m: Mem, info: &SurfaceInfo, size: (u32, u32), to_draw_on: bool) -> Vec<u8> {
        let (lw, lh) = (info.width as usize, info.height as usize);
        let (w, h) = (size.0 as usize, size.1 as usize);
        let bytes = (info.bpp / 8) as usize;
        let now = raw(m, info);
        let rows = crate::raster::RowsToRgba8::new(info);
        let shadows = SHADOWS.lock().expect("shadows");
        let shadow = shadows
            .as_ref()
            .and_then(|map| map.get(&info.buf))
            .filter(|s| s.size == size && s.written.len() == now.len())
            .filter(|s| s.fresh || !to_draw_on);
        let mut out = vec![0u8; w * h * 4];
        // Which of the surface's pixels a row and column of the large picture show.
        let xs: Vec<usize> = (0..w).map(|x| (x * lw / w).min(lw - 1)).collect();
        let row_bytes = lw * bytes;
        // The surface's row `ly` as RGBA8 and which of its pixels are as written from the
        // shadow, made once for all the large rows that show it.
        let mut low_row = vec![0u8; lw * 4];
        let mut same = vec![false; lw];
        let mut made: Option<usize> = None;
        // The last large row made from the surface's row alone (none of it as written): the
        // next large rows that show the same row copy it.
        let mut plain: Option<usize> = None;
        for y in 0..h {
            let ly = (y * lh / h).min(lh - 1);
            let now_row = &now[ly * row_bytes..(ly + 1) * row_bytes];
            if let Some(s) = shadow {
                if s.written[ly * row_bytes..(ly + 1) * row_bytes] == *now_row {
                    // The whole row as written: the shadow's row.
                    out[4 * y * w..4 * (y + 1) * w]
                        .copy_from_slice(&s.rgba[4 * y * w..4 * (y + 1) * w]);
                    plain = None;
                    continue;
                }
            }
            if plain == Some(ly) {
                // The row above showed the same row of the surface, none of it as written.
                let (above, here) = out.split_at_mut(4 * y * w);
                here[..4 * w].copy_from_slice(&above[4 * (y - 1) * w..]);
                continue;
            }
            if made != Some(ly) {
                rows.convert(now_row, &mut low_row);
                for (lx, v) in same.iter_mut().enumerate() {
                    *v = shadow.is_some_and(|s| {
                        let i = ly * row_bytes + lx * bytes;
                        s.written[i..i + bytes] == now[i..i + bytes]
                    });
                }
                made = Some(ly);
            }
            let line = &mut out[4 * y * w..4 * (y + 1) * w];
            if !same.iter().any(|&v| v) {
                let px = line.as_chunks_mut::<4>().0;
                let low = low_row.as_chunks::<4>().0;
                for (p, &lx) in px.iter_mut().zip(&xs) {
                    *p = low[lx];
                }
                plain = Some(ly);
                continue;
            }
            plain = None;
            for (x, &lx) in xs.iter().enumerate() {
                let o = 4 * x;
                match shadow {
                    Some(s) if same[lx] => {
                        let i = 4 * (y * w + x);
                        line[o..o + 4].copy_from_slice(&s.rgba[i..i + 4]);
                    }
                    _ => line[o..o + 4].copy_from_slice(&low_row[4 * lx..4 * lx + 4]),
                }
            }
        }
        out
    }

    /// Keep `rgba` (`size`) as the shadow of the surface's pixels as they are now.
    pub fn keep(m: Mem, info: &SurfaceInfo, size: (u32, u32), rgba: Vec<u8>, fresh: bool) {
        let written = raw(m, info);
        SHADOWS
            .lock()
            .expect("shadows")
            .get_or_insert_with(HashMap::new)
            .insert(
                info.buf,
                Shadow {
                    size,
                    rgba,
                    written,
                    fresh,
                },
            );
    }

    /// Keep `rgba` (`size`) as the surface's shadow and write it scaled down into the surface.
    pub fn store(m: Mem, info: &SurfaceInfo, size: (u32, u32), rgba: Vec<u8>) {
        let (lw, lh) = (info.width as usize, info.height as usize);
        let (w, h) = (size.0 as usize, size.1 as usize);
        let mut low = vec![0u8; lw * lh * 4];
        // The large picture's pixel at the centre of each of the surface's.
        let xs: Vec<usize> = (0..lw)
            .map(|lx| ((2 * lx + 1) * w / (2 * lw)).min(w - 1))
            .collect();
        let big = rgba.as_chunks::<4>().0;
        for (ly, line) in low.as_chunks_mut::<4>().0.chunks_exact_mut(lw).enumerate() {
            let y = ((2 * ly + 1) * h / (2 * lh)).min(h - 1);
            let row = &big[y * w..(y + 1) * w];
            for (p, &x) in line.iter_mut().zip(&xs) {
                *p = row[x];
            }
        }
        crate::raster::from_rgba8(m, info, &low);
        let written = raw(m, info);
        SHADOWS
            .lock()
            .expect("shadows")
            .get_or_insert_with(HashMap::new)
            .insert(
                info.buf,
                Shadow {
                    size,
                    rgba,
                    written,
                    fresh: true,
                },
            );
    }

    /// The surface's picture at its render size, if it has a shadow (for showing it).
    pub fn picture(m: Mem, info: &SurfaceInfo) -> Option<(u32, u32, Vec<u8>)> {
        let size = {
            let shadows = SHADOWS.lock().expect("shadows");
            shadows.as_ref()?.get(&info.buf)?.size
        };
        let picture = compose_with(m, info, size, false);
        if let Some(s) = SHADOWS
            .lock()
            .expect("shadows")
            .as_mut()
            .and_then(|map| map.get_mut(&info.buf))
        {
            s.fresh = false;
        }
        Some((size.0, size.1, picture))
    }
}

/// What the world was last drawn with: view and projection as one, and the viewport (the game's own:
/// no widescreen margin in it); the frame it was first drawn with in.
type Camera = (Matrix, [f32; 6]);
static CAMERA: Mutex<Option<(u64, Camera)>> = Mutex::new(None);

/// A draw in perspective: the first in a frame tells the camera.
fn seen_with(st: &State) {
    static FRAME: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
    let frame = rc_platform::frame_number();
    if st.projection[15] != 0.0 || FRAME.swap(frame, Ordering::Relaxed) == frame {
        return;
    }
    let camera = (multiply(&st.view, &st.projection), st.viewport);
    *CAMERA.lock().expect("camera") = Some((frame, camera));
}

/// From a point of the world to the game's screen (without a widescreen margin) as the frame being
/// made shows it: x, y and how far ahead, `None` behind the eye. `None` when it shows no world.
pub fn world_to_screen() -> Option<impl Fn([f32; 3]) -> Option<[f32; 3]>> {
    let (frame, (to, port)) = (*CAMERA.lock().expect("camera"))?;
    let [x0, y0, w, h, ..] = port;
    (frame == rc_platform::frame_number()).then_some(move |p: [f32; 3]| {
        let at = |k: usize| p[0] * to[k] + p[1] * to[4 + k] + p[2] * to[8 + k] + to[12 + k];
        let (z, ahead) = (at(2), at(3));
        (z > 0.0 && ahead > 1e-6).then(|| {
            [
                x0 + (at(0) / ahead + 1.0) / 2.0 * w,
                y0 + (1.0 - at(1) / ahead) / 2.0 * h,
                ahead,
            ]
        })
    })
}

/// The size the screen is rendered at: the display mode, or larger with native resolution when
/// a GPU renders (the software renderer draws at the game's size, and so does the browser
/// without its target on the GPU, `RC_GPU_RESIDENT=0`).
pub fn screen_render_size() -> (u32, u32) {
    let (w, h) = ddraw::screen_size();
    #[cfg(feature = "gpu")]
    if batch::available() && (!cfg!(target_family = "wasm") || batch::resident()) {
        return rc_platform::render::size_for(w, h);
    }
    (w, h)
}

/// The surface's picture at native resolution, if it is drawn at one (see `shadow`).
pub fn native_picture(m: Mem, info: &crate::ddraw::SurfaceInfo) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(feature = "gpu")]
    return shadow::picture(m, info);
    #[cfg(not(feature = "gpu"))]
    {
        let _ = (m, info);
        None
    }
}

/// Before the CPU touches surface `obj`: the GPU's pending draws into it are done.
/// A surface's pixels moved (`ddraw`'s margin changed): what was kept of the old ones goes.
pub fn forget_surface(buf: u32) {
    #[cfg(feature = "gpu")]
    shadow::drop(buf);
    #[cfg(feature = "gpu")]
    batch::forget(buf);
    #[cfg(not(feature = "gpu"))]
    let _ = buf;
}

/// A flip of `back` to `front` shown from the GPU (see `batch::flip`); false when the back
/// surface's pixels are not there.
pub fn flip_on_gpu(
    m: Mem,
    back: u32,
    front: Option<u32>,
    overlays: impl FnOnce(u32, u32) -> Vec<rc_platform::overlay::OverlayImage>,
) -> bool {
    #[cfg(feature = "gpu")]
    return batch::available() && batch::flip(m, back, front, overlays);
    #[cfg(not(feature = "gpu"))]
    {
        let _ = (m, back, front, overlays);
        false
    }
}

/// Wait until no frame is being drawn beside the game (`batch::flip`): before one is shown
/// another way, and before the process ends.
pub fn settle() {
    #[cfg(feature = "gpu")]
    batch::settle();
}

/// Whether `obj`'s picture is on the GPU rather than in guest memory (draws to it collected, or
/// kept there), so a CPU access to it would read it back first.
pub fn on_gpu(obj: u32) -> bool {
    #[cfg(feature = "gpu")]
    {
        batch::available() && batch::on_gpu(obj)
    }
    #[cfg(not(feature = "gpu"))]
    {
        let _ = obj;
        false
    }
}

/// DirectDraw's `Blt` of `src` (its rectangle `sr`, [left, top, right, bottom], in its buffer's
/// pixels, margins included) onto `dst`'s rectangle `dr` done on the GPU, when `dst`'s picture is there: a rectangle textured with the
/// source (its own colour key when `keyed`), drawn as the game's draws are, so the target need
/// not come back into guest memory. False when it is not done (the target is in guest memory,
/// or no GPU draws): the caller blits in guest memory.
pub fn gpu_blit(m: Mem, dst: u32, dr: [i32; 4], src: u32, sr: [i32; 4], keyed: bool) -> bool {
    #[cfg(not(feature = "gpu"))]
    {
        let _ = (m, dst, dr, src, sr, keyed);
        return false;
    }
    #[cfg(feature = "gpu")]
    {
        if !batch::available() || !batch::on_gpu(dst) || batch::on_gpu(src) {
            return false;
        }
        let Some(si) = ddraw::info(m, src) else {
            return false;
        };
        let (sw, sh) = (si.width.max(1) as f32, si.height.max(1) as f32);
        let uv = |x: i32, y: i32| [x as f32 / sw, y as f32 / sh];
        let corners = [
            (dr[0], dr[1], uv(sr[0], sr[1])),
            (dr[2], dr[1], uv(sr[2], sr[1])),
            (dr[0], dr[3], uv(sr[0], sr[3])),
            (dr[2], dr[3], uv(sr[2], sr[3])),
        ];
        let mut state = blit_state(m, dst);
        state.textures[0] = Some((src, ddraw::version_of(m, src)));
        state.render.insert(41, u32::from(keyed)); // COLORKEYENABLE
        for (k, v) in [(1, 2), (2, 2), (4, 2), (5, 2)] {
            // COLOROP and ALPHAOP: SELECTARG1, of the texture
            state.stages[0].insert(k, v);
        }
        let mut data = Vec::with_capacity(4 * 24);
        for (x, y, [u, v]) in corners {
            // Pre-transformed (D3DFVF_XYZRHW | D3DFVF_TEX1): pixel centres at whole coordinates.
            for f in [x as f32 - 0.5, y as f32 - 0.5, 0.0, 1.0, u, v] {
                data.extend_from_slice(&f.to_le_bytes());
            }
        }
        push_2d(m, dst, &state, 0x104, &data)
    }
}

/// DirectDraw's colour fill of `dst`'s rectangle `dr` with the pixel value `v`, on the GPU when
/// `dst`'s picture is there (as [`gpu_blit`]).
pub fn gpu_fill(m: Mem, dst: u32, dr: [i32; 4], v: u32) -> bool {
    let Some(di) = ddraw::info(m, dst) else {
        return false;
    };
    // The pixel value as 8-bit channels by the surface's masks.
    let ch = |mask: u32| -> u32 {
        if mask == 0 {
            return 0xff;
        }
        let bits = mask.count_ones();
        let x = (v & mask) >> mask.trailing_zeros();
        x * 255 / ((1u32 << bits) - 1).max(1)
    };
    let argb = (ch(di.masks[3]) << 24)
        | (ch(di.masks[0]) << 16)
        | (ch(di.masks[1]) << 8)
        | ch(di.masks[2]);
    gpu_fill_argb(m, dst, &[dr], argb)
}

/// The rectangles `rects` of `dst` filled with the colour `argb` on the GPU, when `dst`'s
/// picture is there (DirectDraw's colour fills, Direct3D's clears).
pub fn gpu_fill_argb(m: Mem, dst: u32, rects: &[[i32; 4]], argb: u32) -> bool {
    #[cfg(not(feature = "gpu"))]
    {
        let _ = (m, dst, rects, argb);
        return false;
    }
    #[cfg(feature = "gpu")]
    {
        if !batch::available() || !batch::on_gpu(dst) {
            return false;
        }
        let mut state = blit_state(m, dst);
        for (k, v) in [(1, 2), (2, 0), (4, 2), (5, 0)] {
            // COLOROP and ALPHAOP: SELECTARG1, of the diffuse colour
            state.stages[0].insert(k, v);
        }
        for dr in rects {
            let mut data = Vec::with_capacity(4 * 20);
            for (x, y) in [
                (dr[0], dr[1]),
                (dr[2], dr[1]),
                (dr[0], dr[3]),
                (dr[2], dr[3]),
            ] {
                // D3DFVF_XYZRHW | D3DFVF_DIFFUSE
                for f in [x as f32 - 0.5, y as f32 - 0.5, 0.0, 1.0] {
                    data.extend_from_slice(&f.to_le_bytes());
                }
                data.extend_from_slice(&argb.to_le_bytes());
            }
            if !push_2d(m, dst, &state, 0x44, &data) {
                return false;
            }
        }
        true
    }
}

/// The state a DirectDraw operation drawn on the GPU takes: the target, its whole size as the
/// viewport, no depth, no blending, no alpha test, no fog, no culling, point sampling, clamped.
#[cfg(feature = "gpu")]
fn blit_state(m: Mem, dst: u32) -> State {
    let (w, h) = ddraw::info(m, dst).map_or((640, 480), |i| (i.width, i.height));
    let mut st = State {
        target: dst,
        viewport: [0.0, 0.0, w as f32, h as f32, 0.0, 1.0],
        ..State::default()
    };
    for (k, v) in [
        (7, 0),   // ZENABLE
        (14, 0),  // ZWRITEENABLE
        (15, 0),  // ALPHATESTENABLE
        (22, 1),  // CULLMODE: none
        (27, 0),  // ALPHABLENDENABLE
        (28, 0),  // FOGENABLE
        (137, 0), // LIGHTING
        (41, 0),  // COLORKEYENABLE
    ] {
        st.render.insert(k, v);
    }
    for (k, v) in [(11, 0), (13, 3), (14, 3), (16, 1), (17, 1)] {
        // TEXCOORDINDEX 0, ADDRESSU and V clamp, MAGFILTER and MINFILTER point
        st.stages[0].insert(k, v);
    }
    st.stages[1].insert(1, 1); // stage 1's COLOROP: DISABLE
    st
}

/// A rectangle (a triangle strip of four pre-transformed vertices) drawn onto `dst` on the GPU.
#[cfg(feature = "gpu")]
fn push_2d(m: Mem, dst: u32, state: &State, fvf: u32, data: &[u8]) -> bool {
    let mut state = drawer::state(state, state.lights.clone());
    state.target = dst;
    drawer::target(m, dst);
    let with = ddraw::drawn_with(m, [0, 1].map(|s| state.textures[s].map(|t| t.0)), dst);
    let textures = crate::raster::hand(m, &state, &with);
    let mut vertices = drawer::bytes();
    vertices.clear();
    vertices.extend_from_slice(data);
    drawer::draw(drawer::Job {
        m,
        primitive: 5,
        fvf,
        state,
        with,
        vertices,
        indices: drawer::bytes(),
        textures,
        seek: false,
    });
    true
}

pub fn flush_if_target(m: Mem, obj: u32) {
    #[cfg(feature = "gpu")]
    batch::flush_if(m, obj);
    #[cfg(not(feature = "gpu"))]
    let _ = (m, obj);
}

/// The frame's commands so far, handed to the renderer (at `Flip`).
pub fn take_frame() -> Vec<Command> {
    std::mem::take(&mut g().frame)
}

/// The `IDirect3D7` object for the DirectDraw object `ddraw`.
pub fn create(m: Mem, ddraw: u32) -> Option<u32> {
    let _ = ddraw;
    Some(com::new_object(m, &D3D7, 0))
}

fn with_dev<R>(c: &Cpu, f: impl FnOnce(&mut Device) -> R) -> Option<R> {
    let id = com::id_of(c.mem(), c.arg(0));
    let mut s = g();
    let d = s.devices.get_mut(&id)?;
    d.snapshot = None;
    Some(f(d))
}

/// Set one of the states a game sets over and over: the snapshot stays when `f` says that
/// nothing changed. `note` has it in the state block being recorded.
fn set_state(c: &Cpu, note: impl FnOnce(&mut StateBlock), f: impl FnOnce(&mut State) -> bool) {
    let id = com::id_of(c.mem(), c.arg(0));
    let mut s = g();
    if let Some(d) = s.devices.get_mut(&id) {
        if let Some(r) = &mut d.recording {
            note(&mut r.set);
        }
        if f(&mut d.state) {
            d.snapshot = None;
        }
    }
}

fn read_f32(m: Mem, a: u32) -> f32 {
    f32::from_bits(m.ld32(a))
}

fn read_matrix(m: Mem, a: u32) -> Matrix {
    let mut x = [0f32; 16];
    for (i, v) in x.iter_mut().enumerate() {
        *v = read_f32(m, a + 4 * i as u32);
    }
    x
}

fn write_matrix(m: Mem, a: u32, x: &Matrix) {
    for (i, v) in x.iter().enumerate() {
        m.st32(a + 4 * i as u32, v.to_bits());
    }
}

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut r = [0f32; 16];
    for i in 0..4 {
        for j in 0..4 {
            r[4 * i + j] = (0..4).map(|k| a[4 * i + k] * b[4 * k + j]).sum();
        }
    }
    r
}

fn ok1(c: &mut Cpu) {
    ret_stdcall(c, S_OK, 1);
}
fn ok3(c: &mut Cpu) {
    ret_stdcall(c, S_OK, 3);
}

// --- IDirect3D7 ----------------------------------------------------------------------------

/// Whether the graphics card is one that transforms and lights itself (`set_transform_light`).
static TRANSFORM_LIGHT: AtomicBool = AtomicBool::new(true);

/// A game that does worse with a card that transforms and lights (a T&L device) is told of one that
/// does not: there is no difference here, vertices are transformed on the CPU all the same. Called
/// before the game runs.
pub fn set_transform_light(on: bool) {
    TRANSFORM_LIGHT.store(on, Ordering::Relaxed);
}

/// D3DDEVICEDESC7 (236 bytes) of a hardware device.
fn put_device_desc(m: Mem, p: u32, guid: &[u8; 16]) {
    for i in (0..236).step_by(4) {
        m.st32(p + i, 0);
    }
    // FLOATTLVERTEX, EXECUTESYSTEMMEMORY, TLVERTEXSYSTEMMEMORY, TEXTUREVIDEOMEMORY,
    // DRAWPRIMTLVERTEX, CANRENDERAFTERFLIP, TEXTURENONLOCALVIDMEM, DRAWPRIMITIVES2,
    // DRAWPRIMITIVES2EX, HWRASTERIZATION; HWTRANSFORMANDLIGHT
    let tnl = match TRANSFORM_LIGHT.load(Ordering::Relaxed) {
        true => 0x1_0000,
        false => 0,
    };
    m.st32(
        p,
        0x1 | 0x10 | 0x40 | 0x200 | 0x400 | 0x800 | 0x1000 | 0x2000 | 0x8000 | 0x8_0000 | tnl,
    );
    for prim in [p + 4, p + 60] {
        m.st32(prim, 56);
        m.st32(prim + 4, 0x2 | 0x10 | 0x20 | 0x40); // MASKZ, CULLNONE, CULLCW, CULLCCW
        m.st32(
            prim + 8,
            0x1 | 0x10 | 0x80 | 0x100 | 0x2000 | 0x4000 | 0x1_0000 | 0x10_0000,
        );
        m.st32(prim + 12, 0xff); // every z comparison
        m.st32(prim + 16, 0x1fff); // every source blend
        m.st32(prim + 20, 0x1fff); // every destination blend
        m.st32(prim + 24, 0xff); // every alpha comparison
        m.st32(prim + 28, 0x8 | 0x200 | 0x4000 | 0x8_0000);
        m.st32(prim + 32, 0x1 | 0x4 | 0x8); // PERSPECTIVE, ALPHA, TRANSPARENCY
        m.st32(prim + 36, 0x3f | 0x300 | 0x3_0000 | 0x300_0000);
        m.st32(prim + 40, 0xff);
        m.st32(prim + 44, 0xf); // WRAP, MIRROR, CLAMP, BORDER
    }
    m.st32(p + 116, 0x400 | 0x100); // 16 and 32-bit targets
    m.st32(p + 120, 0x400 | 0x200 | 0x100); // 16, 24, 32-bit z
    m.st32(p + 124, 1);
    m.st32(p + 128, 1);
    m.st32(p + 132, 2048);
    m.st32(p + 136, 2048);
    m.st32(p + 140, 2048);
    m.st32(p + 144, 2048);
    m.st32(p + 148, 1);
    m.st32(p + 176, 8); // FVF: up to 8 texture coordinate sets
    m.st32(p + 180, 0x3ff_ffff);
    m.st16(p + 184, 8);
    m.st16(p + 186, 8);
    m.st32(p + 188, 8);
    m.st32(p + 192, 1e10f32.to_bits());
    m.write(p + 196, guid);
    m.st32(p + 216, 0x3f);
}

fn d3d_QueryInterface(c: &mut Cpu) {
    let m = c.mem();
    m.st32(c.arg(2), 0);
    ret_stdcall(c, E_NOINTERFACE, 3);
}

fn d3d_EnumDevices(c: &mut Cpu) {
    let m = c.mem();
    let (cb, ctx) = (c.arg(1), c.arg(2));
    let block = vm::heap_alloc(m, 512, true);
    let (desc, name, dd) = (block, block + 64, block + 128);
    let devices: [(&[u8], &[u8], [u8; 16]); 3] = [
        (
            b"Microsoft Direct3D RGB Software Emulation\0",
            b"RGB Emulation\0",
            IID_RGB,
        ),
        (
            b"Microsoft Direct3D Hardware acceleration through Direct3D HAL\0",
            b"Direct3D HAL\0",
            IID_HAL,
        ),
        (
            b"Microsoft Direct3D Hardware Transform and Lighting acceleration capable device\0",
            b"Direct3D T&L HAL\0",
            IID_TNLHAL,
        ),
    ];
    let tnl = TRANSFORM_LIGHT.load(Ordering::Relaxed);
    for (d, n, gd) in devices {
        if gd == IID_TNLHAL && !tnl {
            continue;
        }
        m.write(desc, &d[..d.len().min(63)]);
        m.st8(desc + 63, 0);
        m.write(name, n);
        put_device_desc(m, dd, &gd);
        if call_guest(c, cb, &[desc, name, dd, ctx]) == 0 {
            break;
        }
    }
    vm::heap_free(block);
    ret_stdcall(c, S_OK, 3);
}

fn d3d_EnumZBufferFormats(c: &mut Cpu) {
    let m = c.mem();
    let (cb, ctx) = (c.arg(2), c.arg(3));
    let pf = vm::heap_alloc(m, 32, true);
    for bits in [16u32, 24, 32] {
        for i in (0..32).step_by(4) {
            m.st32(pf + i, 0);
        }
        m.st32(pf, 32);
        m.st32(pf + 4, 0x400); // DDPF_ZBUFFER
        m.st32(pf + 12, bits);
        m.st32(pf + 20, if bits == 16 { 0xffff } else { 0x00ff_ffff });
        if call_guest(c, cb, &[pf, ctx]) == 0 {
            break;
        }
    }
    vm::heap_free(pf);
    ret_stdcall(c, S_OK, 4);
}

fn d3d_CreateDevice(c: &mut Cpu) {
    let m = c.mem();
    let (target, out) = (c.arg(2), c.arg(3));
    let id = next_id();
    let (_, w, h, _, _) = ddraw::surface_of(m, target).unwrap_or((0, 640, 480, 0, 16));
    let mut state = State {
        target,
        ..State::default()
    };
    state.viewport = [0.0, 0.0, w as f32, h as f32, 0.0, 1.0];
    g().devices.insert(
        id,
        Device {
            state: Box::new(state),
            snapshot: None,
            lit: None,
            recording: None,
        },
    );
    m.st32(out, com::new_object(m, &DEVICE7, id));
    ret_stdcall(c, S_OK, 4);
}

fn d3d_CreateVertexBuffer(c: &mut Cpu) {
    let m = c.mem();
    let (desc, out) = (c.arg(1), c.arg(2));
    // D3DVERTEXBUFFERDESC: size, caps, FVF, number of vertices.
    let (fvf, count) = (m.ld32(desc + 8), m.ld32(desc + 12));
    let stride = fvf_stride(fvf);
    let buf = vm::heap_alloc(m, (stride * count).max(4), true);
    let id = next_id();
    g().buffers.insert(id, VertexBuffer { buf, fvf, count });
    m.st32(out, com::new_object(m, &VB7, id));
    ret_stdcall(c, S_OK, 4);
}

// --- vertices ------------------------------------------------------------------------------

/// The size of one vertex of a flexible vertex format.
pub fn fvf_stride(fvf: u32) -> u32 {
    let mut n = match fvf & 0xe {
        0x2 => 12, // XYZ
        0x4 => 16, // XYZRHW
        0x6 => 16, // XYZB1
        0x8 => 20, // XYZB2
        0xa => 24, // XYZB3
        0xc => 28, // XYZB4
        0xe => 32, // XYZB5
        _ => 0,
    };
    if fvf & 0x10 != 0 {
        n += 12; // normal
    }
    if fvf & 0x20 != 0 {
        n += 4; // point size (reserved1 in DX7)
    }
    if fvf & 0x40 != 0 {
        n += 4; // diffuse
    }
    if fvf & 0x80 != 0 {
        n += 4; // specular
    }
    let sets = (fvf >> 8) & 0xf;
    for i in 0..sets {
        // D3DFVF_TEXCOORDSIZEn: 0 → 2 floats, 1 → 3, 2 → 4, 3 → 1.
        let size = match (fvf >> (16 + 2 * i)) & 3 {
            0 => 2,
            1 => 3,
            2 => 4,
            _ => 1,
        };
        n += 4 * size;
    }
    n
}

/// The lights that are on.
fn lit(d: &mut Device) -> Lights {
    let st = &d.state;
    let lit = d.lit.get_or_insert_with(|| {
        let on = st.lights.iter().filter(|(_, (_, on))| *on);
        Arc::new(on.map(|(k, v)| (k, *v)).collect())
    });
    lit.clone()
}

fn snapshot(d: &mut Device) -> Arc<State> {
    if let Some(s) = &d.snapshot {
        return s.clone();
    }
    let lit = lit(d);
    let st = &d.state;
    // Everything but the lights that are off (copied for each change of state, so cheap).
    let s = Arc::new(State {
        render: st.render.clone(),
        stages: st.stages.clone(),
        textures: st.textures,
        world: st.world,
        view: st.view,
        projection: st.projection,
        viewport: st.viewport,
        material: st.material,
        lights: lit,
        target: st.target,
    });
    d.snapshot = Some(s.clone());
    s
}

static WHOLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Run `f` with its draws placed on a widescreen target's whole width (not moved into its
/// middle): for a game patched to draw its world over the margins (`ddraw::margin`).
pub fn on_whole_width<R>(f: impl FnOnce() -> R) -> R {
    use std::sync::atomic::Ordering;
    let before = WHOLE.swap(true, Ordering::Relaxed);
    let r = f();
    WHOLE.store(before, Ordering::Relaxed);
    r
}

/// Whether a surface of one colour over the game's whole screen is drawn over the margins too
/// (`set_wide_fades`).
static WIDE_FADES: AtomicBool = AtomicBool::new(false);

/// Widescreen: what covers the game's whole screen without a texture (a fade to white or black)
/// covers the margins too: for a game whose world is seen there. Called before the game runs.
pub fn set_wide_fades(on: bool) {
    WIDE_FADES.store(on, Ordering::Relaxed);
}

/// Pre-transformed vertices that span the game's whole screen of `size`, moved by the margin
/// `ox`, stretched over the margins; whether they do.
fn stretch_fade(vertices: &mut [u8], stride: usize, size: (u32, u32), ox: u32) -> bool {
    let read = |v: &[u8], k: usize| f32::from_le_bytes([v[k], v[k + 1], v[k + 2], v[k + 3]]);
    let (w, h) = (size.0 as f32, size.1 as f32);
    // A pixel's tolerance: a game may take the screen's last pixel for its edge.
    let (left, right) = (|x: f32| x <= 1.0, |x: f32| x >= w - 1.0);
    let spans = |k: usize, end: f32| {
        let of = || vertices.chunks_exact(stride).map(|v| read(v, k));
        of().any(|p| p <= 1.0) && of().any(|p| p >= end - 1.0)
    };
    let edges = |v: &[u8]| left(read(v, 0)) || right(read(v, 0));
    if !spans(0, w) || !spans(4, h) || !vertices.chunks_exact(stride).all(edges) {
        return false;
    }
    for v in vertices.chunks_exact_mut(stride) {
        let x = read(v, 0);
        let x = if left(x) { x } else { x + 2.0 * ox as f32 };
        v[..4].copy_from_slice(&x.to_le_bytes());
    }
    true
}

/// Move a draw into a widescreen target's middle (`ddraw::margin`): pre-transformed vertices by
/// their screen position, others by the viewport, which is to go so much to the right.
fn widen(m: Mem, state: &State, fvf: u32, vertices: &mut [u8]) -> u32 {
    let ox = ddraw::margin_of(m, state.target);
    if ox == 0 || WHOLE.load(std::sync::atomic::Ordering::Relaxed) {
        return 0;
    }
    if fvf & 0xe == 0x4 {
        // D3DFVF_XYZRHW: x is the first float.
        let stride = fvf_stride(fvf) as usize;
        if state.textures[0].is_none() && WIDE_FADES.load(Ordering::Relaxed) {
            let (w, h, _) = ddraw::display_mode();
            if stretch_fade(vertices, stride, (w, h), ox) {
                return 0;
            }
        }
        for v in vertices.chunks_exact_mut(stride) {
            let x = f32::from_le_bytes([v[0], v[1], v[2], v[3]]) + ox as f32;
            v[..4].copy_from_slice(&x.to_le_bytes());
        }
        return 0;
    }
    ox
}

/// A draw's vertices (where, how many bytes) and indices (where, how many) in guest memory.
#[derive(Clone, Copy)]
struct Given {
    vertices: (u32, u32),
    indices: (u32, u32),
}

impl Given {
    fn read(self, m: Mem) -> (Vec<u8>, Vec<u16>) {
        let (at, n) = self.indices;
        let indices = if n == 0 {
            Vec::new()
        } else {
            read_indices(m, at, n)
        };
        (read_bytes(m, self.vertices.0, self.vertices.1), indices)
    }
}

fn record(c: &Cpu, primitive: u32, fvf: u32, given: Given) {
    crate::profile::time(crate::profile::Section::Record, || {
        record_draw(c, primitive, fvf, given);
    });
}

/// When a draw begins, if the frame rate's trace is to say how much of the time they take (the clock
/// asked twice for each is a part of it).
fn raster_time() -> Option<rc_runtime::host::Stamp> {
    crate::traced("fps").then(rc_runtime::host::Stamp::now)
}

fn raster_took(since: Option<rc_runtime::host::Stamp>) {
    if let Some(t) = since {
        crate::RASTER_NS.fetch_add(t.elapsed_ns(), Ordering::Relaxed);
    }
}

fn record_draw(c: &Cpu, primitive: u32, fvf: u32, given: Given) {
    let m = c.mem();
    let id = com::id_of(m, c.arg(0));
    let mut s = g();
    let captured = s.captured.is_some();
    let Some(d) = s.devices.get_mut(&id) else {
        return;
    };
    if fvf & 0xe == 0x2 {
        seen_with(&d.state);
    }
    #[cfg(feature = "gpu")]
    if !captured && batch::available() {
        if !drawer::on() {
            // Each made at once (a browser, `RC_DRAWER=0`): the device's state lent, nothing copied.
            // The device's own state is lent for the draw's time, with its lights and its viewport as
            // the draw is to see them: to copy its two kilobytes, for nearly each draw, took longer
            // than to find a mesh that is on the GPU already.
            static SPARE: Mutex<Option<Box<State>>> = Mutex::new(None);
            let t = raster_time();
            let lit = lit(d);
            let spare = SPARE.lock().expect("spare").take().unwrap_or_default();
            let mut state = std::mem::replace(&mut d.state, spare);
            drop(s);
            let all = std::mem::replace(&mut state.lights, lit);
            let x = state.viewport[0];
            let mut read = None;
            // What the world is made of moves only with its viewport.
            let world = fvf & 0xe != 0x4;
            if world {
                state.viewport[0] += widen(m, &state, fvf, &mut []) as f32;
            }
            // Mostly a mesh that is there already: told by its vertices and indices where they are.
            let (at, n) = given.vertices;
            let (to, count) = given.indices;
            let with = ddraw::drawn_with(
                m,
                [0, 1].map(|s| state.textures[s].map(|t| t.0)),
                state.target,
            );
            let sought = m.look(at, n as usize, |data| {
                m.look(to, 2 * count as usize, |indices| {
                    crate::raster::seek(m, (&state, &with), (primitive, fvf), data, indices)
                })
            });
            use crate::raster::Sought;
            let made = match sought.flatten().unwrap_or(Sought::New(None)) {
                Sought::Made(d) => Some(d),
                Sought::Unseen => None,
                Sought::New(key) => {
                    let (mut vertices, indices) = given.read(m);
                    if !world {
                        widen(m, &state, fvf, &mut vertices);
                    }
                    let made = crate::raster::gpu_draw(
                        m,
                        (&state, &with),
                        (primitive, fvf),
                        &vertices,
                        &indices,
                        key,
                    );
                    read = Some((vertices, indices));
                    made
                }
            };
            if let Some(d) = made {
                batch::push_made(m, state.target, d);
            }
            (state.lights, state.viewport[0]) = (all, x);
            if let Some(d) = g().devices.get_mut(&id) {
                let spare = std::mem::replace(&mut d.state, state);
                *SPARE.lock().expect("spare") = Some(spare);
            }
            if let Some((vertices, indices)) = read {
                read_again(vertices, indices);
            }
            raster_took(t);
            return;
        }
        // The state as the draw sees it, with its lights and its viewport (its tables shared with
        // the device's until one changes), and all it needs of guest memory, for the drawer.
        let lit = lit(d);
        let mut state = drawer::state(&d.state, lit);
        drop(s);
        // What the world is made of moves only with its viewport.
        let world = fvf & 0xe != 0x4;
        if world {
            state.viewport[0] += widen(m, &state, fvf, &mut []) as f32;
        }
        let (at, n) = given.vertices;
        let (to, count) = given.indices;
        let mut vertices = drawer::bytes();
        drawer::read(m, at, n as usize, &mut vertices);
        let mut indices = drawer::bytes();
        drawer::read(m, to, 2 * count as usize, &mut indices);
        if !world {
            widen(m, &state, fvf, &mut vertices);
        }
        // (Another target's draws are flushed first: its pixels may be one of the textures.)
        drawer::target(m, state.target);
        let with = ddraw::drawn_with(
            m,
            [0, 1].map(|s| state.textures[s].map(|t| t.0)),
            state.target,
        );
        let textures = crate::raster::hand(m, &state, &with);
        drawer::draw(drawer::Job {
            m,
            primitive,
            fvf,
            state,
            with,
            vertices,
            indices,
            textures,
            seek: true,
        });
        return;
    }
    let (mut vertices, indices) = given.read(m);
    let mut state = snapshot(d);
    if !captured {
        let ox = widen(m, &state, fvf, &mut vertices);
        if ox != 0 {
            let mut s = (*state).clone();
            s.viewport[0] += ox as f32;
            state = Arc::new(s);
        }
    }
    if let Some(list) = s.captured.as_mut() {
        list.push(Draw {
            primitive,
            fvf,
            vertices,
            indices,
            state,
        });
        return;
    }
    let t = raster_time();
    // The software renderer draws now, into the target in guest memory.
    crate::raster::draw(m, &state, primitive, fvf, &vertices, &indices);
    raster_took(t);
    s.frame.push(Command::Draw {
        primitive,
        fvf,
        vertices,
        indices,
        state,
    });
}

/// What the last draw's vertices and indices were read into, for the next one's.
static READ: Mutex<(Vec<u8>, Vec<u16>)> = Mutex::new((Vec::new(), Vec::new()));

#[cfg(feature = "gpu")]
fn read_again(vertices: Vec<u8>, indices: Vec<u16>) {
    *READ.lock().expect("read") = (vertices, indices);
}

fn read_bytes(m: Mem, a: u32, n: u32) -> Vec<u8> {
    let mut v = std::mem::take(&mut READ.lock().expect("read").0);
    v.resize(n as usize, 0);
    m.read(a, &mut v);
    v
}

fn read_indices(m: Mem, a: u32, n: u32) -> Vec<u16> {
    let mut v = std::mem::take(&mut READ.lock().expect("read").1);
    static BYTES: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    let mut bytes = BYTES.lock().expect("read");
    bytes.resize(2 * n as usize, 0);
    m.read(a, &mut bytes);
    v.clear();
    let pairs = bytes.as_chunks::<2>().0;
    v.extend(pairs.iter().map(|b| u16::from_le_bytes(*b)));
    v
}

// --- IDirect3DDevice7 ----------------------------------------------------------------------

fn dev_GetCaps(c: &mut Cpu) {
    let device = match TRANSFORM_LIGHT.load(Ordering::Relaxed) {
        true => &IID_TNLHAL,
        false => &IID_HAL,
    };
    put_device_desc(c.mem(), c.arg(1), device);
    ret_stdcall(c, S_OK, 2);
}

/// The texture formats offered: 16-bit 565, 1555, 4444 and 32-bit 8888.
fn dev_EnumTextureFormats(c: &mut Cpu) {
    let m = c.mem();
    let (cb, ctx) = (c.arg(1), c.arg(2));
    let pf = vm::heap_alloc(m, 32, true);
    let formats: [(u32, u32, [u32; 4]); 4] = [
        (0x40, 16, [0xf800, 0x07e0, 0x001f, 0]),
        (0x41, 16, [0x7c00, 0x03e0, 0x001f, 0x8000]),
        (0x41, 16, [0x0f00, 0x00f0, 0x000f, 0xf000]),
        (
            0x41,
            32,
            [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000],
        ),
    ];
    for (flags, bits, masks) in formats {
        m.st32(pf, 32);
        m.st32(pf + 4, flags); // DDPF_RGB (| DDPF_ALPHAPIXELS)
        m.st32(pf + 8, 0);
        m.st32(pf + 12, bits);
        for (i, v) in masks.iter().enumerate() {
            m.st32(pf + 16 + 4 * i as u32, *v);
        }
        if call_guest(c, cb, &[pf, ctx]) == 0 {
            break;
        }
    }
    vm::heap_free(pf);
    ret_stdcall(c, S_OK, 3);
}

fn dev_GetDirect3D(c: &mut Cpu) {
    let m = c.mem();
    m.st32(c.arg(1), com::new_object(m, &D3D7, 0));
    ret_stdcall(c, S_OK, 2);
}

fn dev_SetRenderTarget(c: &mut Cpu) {
    let t = c.arg(1);
    let old = with_dev(c, |d| d.state.target).unwrap_or(0);
    flush_if_target(c.mem(), old);
    with_dev(c, |d| d.state.target = t);
    ret_stdcall(c, S_OK, 3);
}

fn dev_GetRenderTarget(c: &mut Cpu) {
    let m = c.mem();
    let t = with_dev(c, |d| d.state.target).unwrap_or(0);
    if t != 0 {
        com::add_ref_raw(m, t);
    }
    m.st32(c.arg(1), t);
    ret_stdcall(c, S_OK, 2);
}

/// `Clear`: the render target's (D3DCLEAR_TARGET 1) and its z-buffer's (D3DCLEAR_ZBUFFER 2)
/// pixels in guest memory, within the viewport or the given rectangles; and recorded.
fn dev_Clear(c: &mut Cpu) {
    let m = c.mem();
    let (n, rects_p, flags, color, z) = (
        c.arg(1),
        c.arg(2),
        c.arg(3),
        c.arg(4),
        f32::from_bits(c.arg(5)),
    );
    let Some((target, vp)) = with_dev(c, |d| (d.state.target, d.state.viewport)) else {
        return ret_stdcall(c, D3DERR_INVALIDCALL, 7);
    };
    let mut rects: Vec<[i32; 4]> = (0..n)
        .map(|i| {
            let p = rects_p + 16 * i;
            [
                m.ld32(p) as i32,
                m.ld32(p + 4) as i32,
                m.ld32(p + 8) as i32,
                m.ld32(p + 12) as i32,
            ]
        })
        .collect();
    let ox = ddraw::margin_of(m, target) as i32;
    if rects.is_empty() {
        rects.push([
            vp[0] as i32,
            vp[1] as i32,
            (vp[0] + vp[2]) as i32,
            (vp[1] + vp[3]) as i32,
        ]);
    }
    if ox > 0 {
        // Widescreen: moved into the middle; a clear of the whole screen clears the margins too.
        let (gw, gh, _) = ddraw::display_mode();
        for r in &mut rects {
            if r[0] <= 0 && r[1] <= 0 && r[2] >= gw as i32 && r[3] >= gh as i32 {
                r[0] = -ox;
                r[2] += ox;
            }
            r[0] += ox;
            r[2] += ox;
        }
    }
    #[cfg(feature = "gpu")]
    let gpu = batch::available();
    #[cfg(not(feature = "gpu"))]
    let gpu = false;
    // The colour cleared on the GPU when the target's picture is there (else it would be read
    // back only to be overwritten).
    if flags & 1 != 0 && gpu_fill_argb(m, target, &rects, color | 0xff00_0000) {
        // done
    } else if flags & 1 != 0 {
        flush_if_target(m, target);
        if let Some((buf, w, h, pitch, bpp)) = ddraw::surface_of(m, target) {
            let v = match bpp {
                16 => {
                    let (r, gg, b) = ((color >> 16) & 0xff, (color >> 8) & 0xff, color & 0xff);
                    ((r >> 3) << 11) | ((gg >> 2) << 5) | (b >> 3)
                }
                _ => color,
            };
            fill(m, buf, w, h, pitch, bpp, &rects, v);
            #[cfg(feature = "gpu")]
            shadow::drop(buf);
        }
    }
    #[cfg(feature = "gpu")]
    if gpu && flags & 2 != 0 {
        batch::push(
            m,
            target,
            rc_platform::gpu::Command::ClearDepth(z.clamp(0.0, 1.0)),
        );
    }
    if flags & 2 != 0 && !gpu {
        if let Some((buf, w, h, pitch, bpp)) = ddraw::zbuffer_of(m, target) {
            let max = if bpp == 16 { 0xffff } else { 0x00ff_ffff };
            let v = (z.clamp(0.0, 1.0) * max as f32) as u32;
            fill(m, buf, w, h, pitch, bpp, &rects, v);
        }
    }
    g().frame.push(Command::Clear {
        rects,
        flags,
        color,
        z,
    });
    ret_stdcall(c, S_OK, 7);
}

#[allow(clippy::too_many_arguments)]
fn fill(m: Mem, buf: u32, w: u32, h: u32, pitch: u32, bpp: u32, rects: &[[i32; 4]], v: u32) {
    for r in rects {
        for y in r[1].max(0)..r[3].min(h as i32) {
            for x in r[0].max(0)..r[2].min(w as i32) {
                let a = buf + y as u32 * pitch + x as u32 * (bpp / 8);
                match bpp {
                    16 => m.st16(a, v as u16),
                    24 => {
                        m.st16(a, v as u16);
                        m.st8(a + 2, (v >> 16) as u8);
                    }
                    _ => m.st32(a, v),
                }
            }
        }
    }
}

fn transform_slot(d: &mut Device, kind: u32) -> Option<&mut Matrix> {
    match kind {
        1 => Some(&mut d.state.world), // D3DTRANSFORMSTATE_WORLD (DX7 also 256)
        256 => Some(&mut d.state.world),
        2 => Some(&mut d.state.view),
        3 => Some(&mut d.state.projection),
        _ => None,
    }
}

fn dev_SetTransform(c: &mut Cpu) {
    let m = c.mem();
    let (kind, p) = (c.arg(1), c.arg(2));
    let x = read_matrix(m, p);
    with_dev(c, |d| {
        if let Some(t) = transform_slot(d, kind) {
            *t = x;
        }
    });
    ret_stdcall(c, S_OK, 3);
}

fn dev_GetTransform(c: &mut Cpu) {
    let m = c.mem();
    let (kind, p) = (c.arg(1), c.arg(2));
    let x = with_dev(c, |d| transform_slot(d, kind).map(|t| *t))
        .flatten()
        .unwrap_or(IDENTITY);
    write_matrix(m, p, &x);
    ret_stdcall(c, S_OK, 3);
}

fn dev_MultiplyTransform(c: &mut Cpu) {
    let m = c.mem();
    let (kind, p) = (c.arg(1), c.arg(2));
    let x = read_matrix(m, p);
    with_dev(c, |d| {
        if let Some(t) = transform_slot(d, kind) {
            *t = multiply(&x, t);
        }
    });
    ret_stdcall(c, S_OK, 3);
}

fn dev_SetViewport(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(1);
    let v = [
        m.ld32(p) as f32,
        m.ld32(p + 4) as f32,
        m.ld32(p + 8) as f32,
        m.ld32(p + 12) as f32,
        read_f32(m, p + 16),
        read_f32(m, p + 20),
    ];
    with_dev(c, |d| d.state.viewport = v);
    ret_stdcall(c, S_OK, 2);
}

fn dev_GetViewport(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(1);
    let v = with_dev(c, |d| d.state.viewport).unwrap_or([0.0, 0.0, 640.0, 480.0, 0.0, 1.0]);
    for (i, x) in v[..4].iter().enumerate() {
        m.st32(p + 4 * i as u32, *x as u32);
    }
    m.st32(p + 16, v[4].to_bits());
    m.st32(p + 20, v[5].to_bits());
    ret_stdcall(c, S_OK, 2);
}

fn dev_SetMaterial(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(1);
    let mut x = [0f32; 17];
    for (i, v) in x.iter_mut().enumerate() {
        *v = read_f32(m, p + 4 * i as u32);
    }
    set_state(
        c,
        |b| b.material = Some(x),
        |s| std::mem::replace(&mut s.material, x) != x,
    );
    ret_stdcall(c, S_OK, 2);
}

fn dev_GetMaterial(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(1);
    let x = with_dev(c, |d| d.state.material).unwrap_or([0.0; 17]);
    for (i, v) in x.iter().enumerate() {
        m.st32(p + 4 * i as u32, v.to_bits());
    }
    ret_stdcall(c, S_OK, 2);
}

/// Light `i` was set or switched: the lights that are on follow, without going through them all
/// (there are ever more of them the longer The Sting runs).
fn light_changed(d: &mut Device, i: u32) {
    if let (Some(lit), Some(l)) = (&mut d.lit, d.state.lights.get(i)) {
        if !l.1 && lit.get(i).is_none() {
            return;
        }
        let lit = Arc::make_mut(lit);
        if l.1 {
            lit.insert(i, *l);
        } else {
            lit.remove(i);
        }
    }
}

fn dev_SetLight(c: &mut Cpu) {
    let m = c.mem();
    let (i, p) = (c.arg(1), c.arg(2));
    let mut l = [0u8; 104];
    m.read(p, &mut l);
    with_dev(c, |d| {
        let before = d.state.lights.get(i);
        // (The Sting sets all of them anew in each frame.)
        if before.is_some_and(|x| x.0 == l) {
            return;
        }
        let on = before.is_some_and(|x| x.1);
        Arc::make_mut(&mut d.state.lights).insert(i, (l, on));
        light_changed(d, i);
    });
    ret_stdcall(c, S_OK, 3);
}

fn dev_GetLight(c: &mut Cpu) {
    let m = c.mem();
    let (i, p) = (c.arg(1), c.arg(2));
    let l = with_dev(c, |d| d.state.lights.get(i).map(|x| x.0)).flatten();
    match l {
        Some(l) => {
            m.write(p, &l);
            ret_stdcall(c, S_OK, 3);
        }
        None => ret_stdcall(c, D3DERR_INVALIDCALL, 3),
    }
}

fn dev_LightEnable(c: &mut Cpu) {
    let (i, on) = (c.arg(1), c.arg(2) != 0);
    with_dev(c, |d| {
        let light = d.state.lights.get(i).map_or([0; 104], |l| l.0);
        Arc::make_mut(&mut d.state.lights).insert(i, (light, on));
        light_changed(d, i);
    });
    ret_stdcall(c, S_OK, 3);
}

fn dev_GetLightEnable(c: &mut Cpu) {
    let m = c.mem();
    let (i, p) = (c.arg(1), c.arg(2));
    let on = with_dev(c, |d| d.state.lights.get(i).is_some_and(|x| x.1)).unwrap_or(false);
    m.st32(p, u32::from(on));
    ret_stdcall(c, S_OK, 3);
}

fn dev_SetRenderState(c: &mut Cpu) {
    let (k, v) = (c.arg(1), c.arg(2));
    set_state(
        c,
        |b| {
            b.render.insert(k, v);
        },
        // (Not copied while a draw has it, when nothing changes.)
        |s| s.render.differs(k, v) && s.render.insert(k, v),
    );
    ret_stdcall(c, S_OK, 3);
}

fn dev_GetRenderState(c: &mut Cpu) {
    let m = c.mem();
    let (k, p) = (c.arg(1), c.arg(2));
    let v = with_dev(c, |d| d.state.render.get(k))
        .flatten()
        .unwrap_or(0);
    m.st32(p, v);
    ret_stdcall(c, S_OK, 3);
}

fn dev_SetTextureStageState(c: &mut Cpu) {
    let (stage, k, v) = (c.arg(1) as usize, c.arg(2), c.arg(3));
    set_state(
        c,
        |b| {
            if let Some(s) = b.stages.get_mut(stage) {
                s.extend(stage_states(k).map(|k| (k, v)));
            }
        },
        |s| {
            let set = |s: &mut StageStates| {
                let mut changed = false;
                for k in stage_states(k) {
                    changed |= s.insert(k, v);
                }
                changed
            };
            let differs = s
                .stages
                .get(stage)
                .is_some_and(|t| stage_states(k).any(|k| t.differs(k, v)));
            differs && s.stages.get_mut(stage).is_some_and(set)
        },
    );
    ret_stdcall(c, S_OK, 4);
}

fn dev_GetTextureStageState(c: &mut Cpu) {
    let m = c.mem();
    let (stage, k, p) = (c.arg(1) as usize, c.arg(2), c.arg(3));
    let v = with_dev(c, |d| d.state.stages.get(stage).and_then(|s| s.get(k)))
        .flatten()
        .unwrap_or(0);
    m.st32(p, v);
    ret_stdcall(c, S_OK, 4);
}

fn dev_SetTexture(c: &mut Cpu) {
    let m = c.mem();
    let (stage, tex) = (c.arg(1) as usize, c.arg(2));
    let version = if tex != 0 {
        ddraw::version_of(m, tex)
    } else {
        0
    };
    let new = (tex != 0).then_some((tex, version));
    let note = |b: &mut StateBlock| {
        if stage < b.stages.len() {
            b.textures.insert(stage, new);
        }
    };
    set_state(c, note, |s| {
        let old = s.textures.get_mut(stage).map(|t| std::mem::replace(t, new));
        old.is_some_and(|old| old != new)
    });
    ret_stdcall(c, S_OK, 3);
}

fn dev_GetTexture(c: &mut Cpu) {
    let m = c.mem();
    let (stage, p) = (c.arg(1) as usize, c.arg(2));
    let t = with_dev(c, |d| d.state.textures.get(stage).copied().flatten())
        .flatten()
        .map_or(0, |t| t.0);
    if t != 0 {
        com::add_ref_raw(m, t);
    }
    m.st32(p, t);
    ret_stdcall(c, S_OK, 3);
}

fn dev_DrawPrimitive(c: &mut Cpu) {
    let (prim, fvf, verts, n) = (c.arg(1), c.arg(2), c.arg(3), c.arg(4));
    let given = Given {
        vertices: (verts, fvf_stride(fvf) * n),
        indices: (0, 0),
    };
    record(c, prim, fvf, given);
    ret_stdcall(c, S_OK, 6);
}

fn dev_DrawIndexedPrimitive(c: &mut Cpu) {
    let (prim, fvf, verts, nv, idx, ni) =
        (c.arg(1), c.arg(2), c.arg(3), c.arg(4), c.arg(5), c.arg(6));
    let given = Given {
        vertices: (verts, fvf_stride(fvf) * nv),
        indices: (idx, ni),
    };
    record(c, prim, fvf, given);
    ret_stdcall(c, S_OK, 8);
}

fn vb(m: Mem, obj: u32) -> Option<(u32, u32, u32)> {
    let id = com::id_of(m, obj);
    g().buffers.get(&id).map(|b| (b.buf, b.fvf, b.count))
}

fn dev_DrawPrimitiveVB(c: &mut Cpu) {
    let m = c.mem();
    let (prim, vbo, start, n) = (c.arg(1), c.arg(2), c.arg(3), c.arg(4));
    if let Some((buf, fvf, _)) = vb(m, vbo) {
        let s = fvf_stride(fvf);
        let given = Given {
            vertices: (buf + s * start, s * n),
            indices: (0, 0),
        };
        record(c, prim, fvf, given);
    }
    ret_stdcall(c, S_OK, 6);
}

fn dev_DrawIndexedPrimitiveVB(c: &mut Cpu) {
    let m = c.mem();
    let (prim, vbo, start, nv, idx, ni) =
        (c.arg(1), c.arg(2), c.arg(3), c.arg(4), c.arg(5), c.arg(6));
    if let Some((buf, fvf, _)) = vb(m, vbo) {
        let s = fvf_stride(fvf);
        let given = Given {
            vertices: (buf + s * start, s * nv),
            indices: (idx, ni),
        };
        record(c, prim, fvf, given);
    }
    ret_stdcall(c, S_OK, 8);
}

fn dev_Load(c: &mut Cpu) {
    let m = c.mem();
    let ok = ddraw::load(m, c.arg(1), c.arg(2), c.arg(3), c.arg(4));
    ret_stdcall(c, if ok { S_OK } else { D3DERR_INVALIDCALL }, 6);
}

fn dev_ValidateDevice(c: &mut Cpu) {
    let p = c.arg(1);
    if p != 0 {
        c.mem().st32(p, 1);
    }
    ret_stdcall(c, S_OK, 2);
}

fn dev_PreLoad(c: &mut Cpu) {
    ret_stdcall(c, S_OK, 2);
}

fn dev_SetClipStatus(c: &mut Cpu) {
    ret_stdcall(c, S_OK, 2);
}

fn dev_GetClipStatus(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(1);
    for i in (0..24).step_by(4) {
        m.st32(p + i, 0);
    }
    ret_stdcall(c, S_OK, 2);
}

fn dev_GetInfo(c: &mut Cpu) {
    ret_stdcall(c, 1, 4); // S_FALSE: no statistics
}

// --- IDirect3DVertexBuffer7 ----------------------------------------------------------------

fn vb_Lock(c: &mut Cpu) {
    let m = c.mem();
    let (out, size) = (c.arg(2), c.arg(3));
    match vb(m, c.arg(0)) {
        Some((buf, fvf, count)) => {
            m.st32(out, buf);
            if size != 0 {
                m.st32(size, fvf_stride(fvf) * count);
            }
            ret_stdcall(c, S_OK, 4);
        }
        None => ret_stdcall(c, D3DERR_INVALIDCALL, 4),
    }
}

/// `ProcessVertices(this, op, dest index, count, source, source index, device, flags)`: the
/// source's vertices transformed (D3DVOP_TRANSFORM), lit when D3DVOP_LIGHT (0x400), into this
/// buffer's format.
fn vb_ProcessVertices(c: &mut Cpu) {
    let m = c.mem();
    let (op, di, n, src, si, dev) = (c.arg(1), c.arg(2), c.arg(3), c.arg(4), c.arg(5), c.arg(6));
    let (Some((dbuf, dfvf, dcount)), Some((sbuf, sfvf, _))) = (vb(m, c.arg(0)), vb(m, src)) else {
        return ret_stdcall(c, D3DERR_INVALIDCALL, 8);
    };
    let state = {
        let id = com::id_of(m, dev);
        g().devices.get(&id).map(|d| (*d.state).clone())
    };
    let Some(state) = state else {
        return ret_stdcall(c, D3DERR_INVALIDCALL, 8);
    };
    let n = n.min(dcount.saturating_sub(di));
    let ss = fvf_stride(sfvf);
    let data = read_bytes(m, sbuf + ss * si, ss * n);
    let out = crate::raster::process(m, &state, sfvf, &data, dfvf, op & 0x400 != 0);
    m.write(dbuf + fvf_stride(dfvf) * di, &out);
    ret_stdcall(c, S_OK, 8);
}

fn vb_GetVertexBufferDesc(c: &mut Cpu) {
    let m = c.mem();
    let p = c.arg(1);
    if let Some((_, fvf, count)) = vb(m, c.arg(0)) {
        m.st32(p, 16);
        m.st32(p + 4, 0);
        m.st32(p + 8, fvf);
        m.st32(p + 12, count);
    }
    ret_stdcall(c, S_OK, 2);
}

// --- interfaces ----------------------------------------------------------------------------

static D3D7: Interface = Interface {
    dll: "ddraw.dll",
    name: "IDirect3D7",
    methods: &[
        ("QueryInterface", Some(d3d_QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("EnumDevices", Some(d3d_EnumDevices)),
        ("CreateDevice", Some(d3d_CreateDevice)),
        ("CreateVertexBuffer", Some(d3d_CreateVertexBuffer)),
        ("EnumZBufferFormats", Some(d3d_EnumZBufferFormats)),
        ("EvictManagedTextures", Some(ok1)),
    ],
};

static DEVICE7: Interface = Interface {
    dll: "ddraw.dll",
    name: "IDirect3DDevice7",
    methods: &[
        ("QueryInterface", None),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetCaps", Some(dev_GetCaps)),
        ("EnumTextureFormats", Some(dev_EnumTextureFormats)),
        ("BeginScene", Some(ok1)),
        ("EndScene", Some(ok1)),
        ("GetDirect3D", Some(dev_GetDirect3D)),
        ("SetRenderTarget", Some(dev_SetRenderTarget)),
        ("GetRenderTarget", Some(dev_GetRenderTarget)),
        ("Clear", Some(dev_Clear)),
        ("SetTransform", Some(dev_SetTransform)),
        ("GetTransform", Some(dev_GetTransform)),
        ("SetViewport", Some(dev_SetViewport)),
        ("MultiplyTransform", Some(dev_MultiplyTransform)),
        ("GetViewport", Some(dev_GetViewport)),
        ("SetMaterial", Some(dev_SetMaterial)),
        ("GetMaterial", Some(dev_GetMaterial)),
        ("SetLight", Some(dev_SetLight)),
        ("GetLight", Some(dev_GetLight)),
        ("SetRenderState", Some(dev_SetRenderState)),
        ("GetRenderState", Some(dev_GetRenderState)),
        ("BeginStateBlock", Some(dev_BeginStateBlock)),
        ("EndStateBlock", Some(dev_EndStateBlock)),
        ("PreLoad", Some(dev_PreLoad)),
        ("DrawPrimitive", Some(dev_DrawPrimitive)),
        ("DrawIndexedPrimitive", Some(dev_DrawIndexedPrimitive)),
        ("SetClipStatus", Some(dev_SetClipStatus)),
        ("GetClipStatus", Some(dev_GetClipStatus)),
        ("DrawPrimitiveStrided", None),
        ("DrawIndexedPrimitiveStrided", None),
        ("DrawPrimitiveVB", Some(dev_DrawPrimitiveVB)),
        ("DrawIndexedPrimitiveVB", Some(dev_DrawIndexedPrimitiveVB)),
        ("ComputeSphereVisibility", Some(dev_ComputeSphereVisibility)),
        ("GetTexture", Some(dev_GetTexture)),
        ("SetTexture", Some(dev_SetTexture)),
        ("GetTextureStageState", Some(dev_GetTextureStageState)),
        ("SetTextureStageState", Some(dev_SetTextureStageState)),
        ("ValidateDevice", Some(dev_ValidateDevice)),
        ("ApplyStateBlock", Some(dev_ApplyStateBlock)),
        ("CaptureStateBlock", Some(dev_CaptureStateBlock)),
        ("DeleteStateBlock", Some(dev_DeleteStateBlock)),
        ("CreateStateBlock", Some(dev_CreateStateBlock)),
        ("Load", Some(dev_Load)),
        ("LightEnable", Some(dev_LightEnable)),
        ("GetLightEnable", Some(dev_GetLightEnable)),
        ("SetClipPlane", Some(ok3)),
        ("GetClipPlane", None),
        ("GetInfo", Some(dev_GetInfo)),
    ],
};

static VB7: Interface = Interface {
    dll: "ddraw.dll",
    name: "IDirect3DVertexBuffer7",
    methods: &[
        ("QueryInterface", None),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("Lock", Some(vb_Lock)),
        ("Unlock", Some(ok1)),
        ("ProcessVertices", Some(vb_ProcessVertices)),
        ("GetVertexBufferDesc", Some(vb_GetVertexBufferDesc)),
        ("Optimize", Some(ok3)),
        ("ProcessVerticesStrided", None),
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spheres_against_the_frustum() {
        // A projection of x and y onto [-w, w] with w = z, z onto [0, w] for z in [1, 100].
        let (zn, zf) = (1.0f32, 100.0f32);
        let q = zf / (zf - zn);
        let proj: Matrix = [
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
            0.0,
            0.0,
            0.0,
            0.0,
            q,
            1.0,
            0.0,
            0.0,
            -q * zn,
            0.0,
        ];
        assert_eq!(sphere_visibility(&proj, (0.0, 0.0, 50.0), 1.0), 0);
        // Behind the front plane: wholly outside it.
        assert_eq!(
            sphere_visibility(&proj, (0.0, 0.0, -10.0), 1.0) & 0x10010,
            0x10010
        );
        // Across the front plane.
        assert_eq!(
            sphere_visibility(&proj, (0.0, 0.0, 1.0), 2.0) & 0x10010,
            0x10
        );
        // Outside on the right.
        assert_eq!(
            sphere_visibility(&proj, (200.0, 0.0, 50.0), 1.0) & 0x2002,
            0x2002
        );
    }

    #[test]
    fn address_sets_both_directions() {
        assert_eq!(stage_states(12).collect::<Vec<_>>(), [12, 13, 14]);
        assert_eq!(stage_states(13).collect::<Vec<_>>(), [13]);
    }

    #[test]
    fn a_recorded_block_sets_what_was_so_before_too() {
        // Wrapped before, and the block says so once more; clamped when it is applied.
        let mut before = State::default();
        before.stages[0].insert(13, 1);
        let after = before.clone();
        let mut r = Recording {
            before,
            lit: None,
            set: StateBlock::default(),
        };
        r.set.stages[0].insert(13, 1);
        let b = r.end(&after);
        let mut now = State::default();
        now.stages[0].insert(13, 3);
        b.apply(&mut now);
        assert_eq!(now.stages[0].get(13), Some(1));
    }

    #[test]
    fn a_fade_covers_the_margins_and_a_panel_does_not() {
        let quad = |x0: f32, x1: f32| -> Vec<u8> {
            let corners = [(x0, 0.0), (x1, 0.0), (x1, 720.0), (x0, 720.0f32)];
            let vertex = |(x, y): (f32, f32)| [x, y, 0.0, 1.0, 0.0].map(f32::to_le_bytes).concat();
            corners.into_iter().flat_map(vertex).collect()
        };
        let mut fade = quad(0.0, 960.0);
        assert!(stretch_fade(&mut fade, 20, (960, 720), 160));
        assert_eq!(fade, quad(0.0, 1280.0));
        let mut panel = quad(100.0, 960.0);
        assert!(!stretch_fade(&mut panel, 20, (960, 720), 160));
        assert_eq!(panel, quad(100.0, 960.0));
    }

    #[test]
    fn vertex_sizes() {
        assert_eq!(fvf_stride(0x1c4), 32); // XYZRHW | DIFFUSE | SPECULAR | TEX1
        assert_eq!(fvf_stride(0x112), 32); // XYZ | NORMAL | TEX1
        assert_eq!(fvf_stride(0x142), 24); // XYZ | DIFFUSE | TEX1
    }
}
