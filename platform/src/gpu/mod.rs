// SPDX-License-Identifier: MIT
//! The GPU renderer: Direct3D 7's fixed-function pixel pipeline, offscreen: on wgpu natively
//! ([`wgpu`](self) backend), on WebGL2 through the browser player's JavaScript in a browser
//! (web/gl.js, which reads the batch as `web.rs` writes it).
//!
//! The HLE layer does the vertex work (transform and lighting) and hands a batch of screen-space
//! triangles per render target, each draw with its textures and state. Natively the target stays
//! on the GPU (`resident`): batches are drawn over what it holds, the frame shown is made there
//! and handed to the window as a texture, and only when the game touches the surface (`Lock`,
//! `Blt`) its pixels go into guest memory, exactly as a read-back would have written them, so
//! the game's own 2D work mixes with the 3D as on Windows. In a browser the same happens on
//! WebGL2, the frame drawn on the player's canvas. With `RC_GPU_RESIDENT=0` each batch is
//! rendered over the target's pixels uploaded from guest memory and read back. The depth buffer
//! lives on the GPU across batches of a frame.
//!
//! One shader serves every draw (the stages, alpha test and fog are uniforms); a pipeline per
//! blend and depth setting (natively). Without a usable GPU [`Renderer::new`] returns `None` and
//! the HLE layer rasterizes in software.

use std::sync::Arc;

/// The last render's stages (ns): prepared (upload, vertices, encoding), the GPU waited for
/// (drawing and the copy back), the rows unpacked, the edges filled (for profiling).
pub static LAST_RENDER: std::sync::Mutex<[u64; 4]> = std::sync::Mutex::new([0; 4]);

/// How long the last frame shown waited for the one before it on the GPU (ns; for profiling:
/// the GPU's share of a frame).
pub static LAST_PRESENT_WAIT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

mod guest;
pub use guest::Guest;
pub mod kept;
#[cfg(not(target_family = "wasm"))]
mod native;
#[cfg(not(target_family = "wasm"))]
mod timing;
#[cfg(not(target_family = "wasm"))]
pub use native::{read, Renderer};
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
pub use web::{read_present, Renderer};

/// The GPU the window draws with (Bevy's device), shared with the renderer so the frame it draws
/// is shown without leaving the GPU.
#[cfg(not(target_family = "wasm"))]
pub struct Shared {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter: wgpu::Adapter,
}

#[cfg(not(target_family = "wasm"))]
static SHARED: std::sync::OnceLock<Shared> = std::sync::OnceLock::new();
#[cfg(not(target_family = "wasm"))]
static EXPECT_SHARED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A window will share its GPU (`share`): the renderer waits for it.
#[cfg(not(target_family = "wasm"))]
pub fn expect_shared() {
    EXPECT_SHARED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The window's GPU, once it has one.
#[cfg(not(target_family = "wasm"))]
pub fn share(s: Shared) {
    let _ = SHARED.set(s);
}

/// The window's GPU: waited for when a window is to give one, up to a minute. A device of the
/// renderer's own would not do meanwhile: its textures handed to the window's device are other
/// textures there (the ids of another wgpu instance: on the Switch, where Bevy took over five
/// seconds to start, a copy from a 1 × 1 texture, and the program ended).
#[cfg(not(target_family = "wasm"))]
pub(crate) fn shared() -> Option<&'static Shared> {
    if !EXPECT_SHARED.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let start = std::time::Instant::now();
    let mut told = false;
    while start.elapsed() < std::time::Duration::from_secs(60) {
        if let Some(s) = SHARED.get() {
            return Some(s);
        }
        if !told && start.elapsed() > std::time::Duration::from_secs(5) {
            told = true;
            eprintln!("[gpu] waiting for the window's GPU");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    eprintln!("[gpu] the window gave no GPU in a minute: one of the renderer's own");
    None
}

/// While the window reconfigures its surface (a new size: full screen and back), the renderer
/// submits nothing: wgpu waits for the GPU to be idle first and fails when another thread
/// submits meanwhile ("Failed to wait for GPU to come idle before reconfiguring the Surface"),
/// which ends the program. The window closes the gate (`close`, waiting for submits under way),
/// keeps it closed a few of its frames (resizes come in a row) and opens it again (`frame`).
#[cfg(not(target_family = "wasm"))]
pub mod gate {
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    /// Window frames the gate stays closed for.
    static CLOSED: AtomicU32 = AtomicU32::new(0);
    /// Submits under way.
    static ACTIVE: AtomicU32 = AtomicU32::new(0);

    /// Frames a closing lasts.
    const FRAMES: u32 = 3;

    /// Submit `f`'s work once the gate is open.
    pub fn submit<R>(f: impl FnOnce() -> R) -> R {
        let started = std::time::Instant::now();
        loop {
            while CLOSED.load(SeqCst) > 0 {
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
            ACTIVE.fetch_add(1, SeqCst);
            if CLOSED.load(SeqCst) == 0 {
                break;
            }
            ACTIVE.fetch_sub(1, SeqCst);
        }
        let r = f();
        ACTIVE.fetch_sub(1, SeqCst);
        SUBMITTING.fetch_add(started.elapsed().as_nanos() as u64, SeqCst);
        r
    }

    /// Time spent submitting (at the gate and in the queue's submit, which waits where the
    /// driver or the window's work holds the device) since the last call (ns; for profiling).
    pub fn take_submit_time() -> u64 {
        SUBMITTING.swap(0, SeqCst)
    }

    static SUBMITTING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    /// The window is about to reconfigure: no new submits, and those under way done.
    pub fn close() {
        CLOSED.store(FRAMES, SeqCst);
        while ACTIVE.load(SeqCst) > 0 {
            std::thread::yield_now();
        }
    }

    /// Whether submits wait for the window's next frames.
    pub fn is_closed() -> bool {
        CLOSED.load(SeqCst) > 0
    }

    /// A window frame prepared: a closing lasts one frame less.
    pub fn frame() {
        let n = CLOSED.load(SeqCst);
        if n > 0 {
            // Only the window closes it again, on this same thread: no other change to lose.
            let _ = CLOSED.compare_exchange(n, n - 1, SeqCst, SeqCst);
        }
    }
}

/// The device and queue frames on the GPU were drawn with (to read one back).
#[cfg(not(target_family = "wasm"))]
static FRAMES_DEVICE: std::sync::OnceLock<(wgpu::Device, wgpu::Queue)> = std::sync::OnceLock::new();

#[cfg(not(target_family = "wasm"))]
pub(crate) fn set_device_of_frames(device: &wgpu::Device, queue: &wgpu::Queue) {
    let _ = FRAMES_DEVICE.set((device.clone(), queue.clone()));
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn device_of_frames() -> Option<&'static (wgpu::Device, wgpu::Queue)> {
    FRAMES_DEVICE.get()
}

/// The window's picture, for the renderer to draw the frames shown straight into (they went
/// through a texture of its own, copied into the window's). The window's and the renderer's work
/// go through one queue, so the window never shows a frame half drawn.
#[cfg(not(target_family = "wasm"))]
static WINDOW_PICTURE: std::sync::Mutex<Option<wgpu::Texture>> = std::sync::Mutex::new(None);

/// Hand the window's picture over (RGBA8 in sRGB; a texture that can be drawn into).
#[cfg(not(target_family = "wasm"))]
pub fn set_window_picture(t: wgpu::Texture) {
    *WINDOW_PICTURE.lock().expect("window picture") = Some(t);
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn window_picture() -> Option<wgpu::Texture> {
    WINDOW_PICTURE.lock().expect("window picture").clone()
}

/// A frame on the GPU: the texture the window shows (RGBA8; copied into an sRGB one) and the
/// device that drew it, to read it back when asked (screenshots).
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone)]
pub struct GpuPicture {
    pub texture: wgpu::Texture,
    pub width: u32,
    pub height: u32,
    /// The game's screen it shows.
    pub game: (u32, u32),
}

/// A frame on the GPU in a browser: drawn on the player's WebGL canvas, which the page shows.
#[cfg(target_family = "wasm")]
#[derive(Debug, Clone)]
pub struct GpuPicture {
    pub width: u32,
    pub height: u32,
    /// The game's screen it shows.
    pub game: (u32, u32),
}

pub use crate::overlay::OverlayImage;

/// A vertex in screen space (Direct3D's pre-transformed form).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    /// x, y (pixels), z (0..1), rhw.
    pub pos: [f32; 4],
    pub diffuse: [f32; 4],
    pub specular: [f32; 4],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    /// Distance from the eye (table fog).
    pub eye: f32,
    /// 1 when the triangle lies on the screen texel for pixel (see [`Draw::pixel_exact`]).
    pub exact: f32,
    /// For a triangle that covers a rectangle of texture 0's texels (a corner of it at each of
    /// its corners: the pieces of a window's frame, a level's tiles), that rectangle (u, v
    /// least; u, v greatest): filtering takes nothing from beyond it (half a texel in), which on
    /// a page of such pieces is the next piece and showed as a seam between them. Others:
    /// [`NO_BOX`].
    pub box0: [f32; 4],
}

/// How far something drawn over what lies at the same depth is pulled forward (`lies_on`), in the
/// steps of a float a little below 1: half a step of the 16-bit depth of the games' time. (The
/// browser's renderer has both in web/gl.js.)
#[cfg(not(target_family = "wasm"))]
pub(crate) const LIES_ON: i32 = 128;

/// Whether a draw with this depth test and write lies on what is there already: drawn where it is
/// as near or nearer, without a depth of its own (a glow over a chosen thing, a shadow). A game may
/// work its place out another way than that of the thing itself (The Sting does); the last digit
/// then differs, which 16 bits of depth did not show, but ours would, as stripes that flicker.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn lies_on((test, write): (u32, bool)) -> bool {
    test == 4 && !write
}

/// Whether a draw only puts its depth there, for one of the same triangles after it that is drawn where
/// it is as near (The Sting's buttons and the things on them): its blend (D3DBLEND_ZERO and ONE) leaves
/// the colours. The two go through shaders of their own, and a GPU may work out another last digit
/// for the one than for the other: then all but the edges of the thing was missing. So this one is
/// put back by as much as [`lies_on`] pulls forward.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn only_depth(blend: Option<(u32, u32)>, depth: Option<(u32, bool)>) -> bool {
    blend == Some((1, 2)) && depth.is_some_and(|(_, write)| write)
}

/// [`Vertex::box0`] of a triangle sampled freely.
pub const NO_BOX: [f32; 4] = [1.0, 1.0, 0.0, 0.0];

/// Whether a [`Vertex::box0`] is none, or (nearly) the whole of the texture.
pub fn whole(b: [f32; 4]) -> bool {
    b == NO_BOX || (b[2] - b[0] > 0.97 && b[3] - b[1] > 0.97)
}

/// A texture's pixels (RGBA8), identified by `key` for the GPU-side cache.
#[derive(Debug, Clone)]
pub struct Texture {
    /// The surface, its version, and how it was made (bit 0 colour-keyed, others the HLE's
    /// variants: smoothed, fonts redrawn).
    pub key: (u32, u32, u32),
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<[u8; 4]>>,
    pub bilinear: bool,
    pub clamp: (bool, bool),
}

/// The bytes the game's textures may take on the GPU (native: `Renderer::evict_textures`): little on the
/// Switch, whose GPU shares the memory with the 768 MiB of the guest's and everything else's,
/// more on phones, much on a desktop's graphics card; `RC_TEXTURE_BUDGET` (MiB) sets another.
const DEFAULT_TEXTURE_BUDGET: u64 = if cfg!(target_os = "horizon") {
    160 << 20
} else if cfg!(any(target_os = "android", target_os = "ios")) {
    384 << 20
} else {
    1 << 30
};

pub fn texture_budget() -> u64 {
    static BUDGET: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *BUDGET.get_or_init(|| {
        std::env::var("RC_TEXTURE_BUDGET")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(DEFAULT_TEXTURE_BUDGET, |mib| mib << 20)
    })
}

/// Enlarged textures the renderer dropped for others (`Texture::key`), since `take_dropped`.
static DROPPED: std::sync::Mutex<Vec<(u32, u32, u32)>> = std::sync::Mutex::new(Vec::new());

/// The renderer dropped these textures: the enlarged among them are kept for `take_dropped`.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn dropped(keys: impl Iterator<Item = (u32, u32, u32)>) {
    let enlarged = keys.filter(|k| k.0 != u32::MAX && k.2 > 1);
    DROPPED.lock().expect("dropped").extend(enlarged);
}

/// The enlarged textures that went from the GPU since the last call: drawn with again, each is
/// uploaded again.
pub fn take_dropped() -> Vec<(u32, u32, u32)> {
    std::mem::take(&mut *DROPPED.lock().expect("dropped"))
}

/// Four texels made one. Transparent ones add none of their colour to ones that are not, and of a
/// colour-keyed texture (`keyed`: a texel is there or all zero) it is there if half of it is. Where
/// all are transparent their colour stays, as not every draw asks for alpha (The Sting adds its
/// letters to the picture, some of them transparent all over).
pub fn average(four: [[u8; 4]; 4], keyed: bool) -> [u8; 4] {
    let alpha: u32 = four.iter().map(|p| u32::from(p[3])).sum();
    let colour = |k: usize| {
        let sum: u32 = four.iter().map(|p| u32::from(p[k]) * u32::from(p[3])).sum();
        (sum + alpha / 2).checked_div(alpha).unwrap_or(0) as u8
    };
    let plain = |k: usize| ((four.iter().map(|p| u32::from(p[k])).sum::<u32>() + 2) / 4) as u8;
    match alpha {
        0 => [plain(0), plain(1), plain(2), 0],
        a if keyed && a < 2 * 255 => [0; 4],
        _ if keyed => [colour(0), colour(1), colour(2), 255],
        a => [colour(0), colour(1), colour(2), ((a + 2) / 4) as u8],
    }
}

/// A texture stage: colour op and arguments, alpha op and arguments, coordinate set.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stage {
    pub cop: u32,
    pub ca1: u32,
    pub ca2: u32,
    pub aop: u32,
    pub aa1: u32,
    pub aa2: u32,
    pub coords: u32,
}

/// The stages in use, in their order (two at most).
#[derive(Debug, Clone, Copy, Default)]
pub struct Stages {
    all: [Stage; 2],
    n: usize,
}

impl Stages {
    pub fn push(&mut self, s: Stage) {
        self.all[self.n] = s;
        self.n += 1;
    }
}

impl std::ops::Deref for Stages {
    type Target = [Stage];
    fn deref(&self) -> &[Stage] {
        &self.all[..self.n]
    }
}

/// A corner of a triangle of a [`Mesh`]: where it and the two after it round the triangle are in the
/// world (the vertex shader needs all three, for the rims), and what is the same in each frame.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MeshVertex {
    pub at: [f32; 3],
    pub next: [f32; 3],
    pub last: [f32; 3],
    pub diffuse: [u8; 4],
    pub uv0: [f32; 2],
    pub uv1: [f32; 2],
    /// As [`Vertex::box0`].
    pub box0: [f32; 4],
    /// How much farther away its triangle is put, seen from the side its normal points to (from the
    /// other side as much nearer).
    pub back: f32,
    /// The renderer's own: where its light map lies on a page of them (`native::Lights`).
    pub light: [u16; 4],
}

/// Triangles that stand still in the world, lit already: they stay on the GPU, which does the rest.
#[derive(Debug)]
pub struct Mesh {
    /// Another for each: the GPU's copy goes by it.
    pub id: u64,
    pub vertices: Vec<MeshVertex>,
    /// Some triangle shows a piece of its texture only ([`MeshVertex::box0`]).
    pub boxed: bool,
    /// All of them show (nearly) the whole of it, if any.
    pub whole: bool,
    /// Which of the vertices are those of triangles that get rims ([`open`]).
    pub open: Vec<std::ops::Range<u32>>,
}

/// The vertices of those triangles of a mesh that have an edge no other of its triangles has: only
/// there another mesh meets it, and can leave a gap for [`rims`] to close. Half of a city's triangles
/// have none, being inside a surface or of something closed.
pub fn open(vertices: &[MeshVertex]) -> Vec<std::ops::Range<u32>> {
    let edges = |t: &[MeshVertex; 3]| {
        let at = t.map(|v| v.at.map(f32::to_bits));
        [(0, 1), (1, 2), (2, 0)].map(|(i, k)| (at[i].min(at[k]), at[i].max(at[k])))
    };
    let mut users = std::collections::HashMap::new();
    let triangles = vertices.as_chunks::<3>().0;
    for e in triangles.iter().flat_map(edges) {
        *users.entry(e).or_insert(0u32) += 1;
    }
    let mut out: Vec<std::ops::Range<u32>> = Vec::new();
    for (n, t) in (0..).zip(triangles) {
        if edges(t).iter().all(|e| users[e] > 1) {
            continue;
        }
        match out.last_mut().filter(|r| r.end == 3 * n) {
            Some(r) => r.end += 3,
            None => out.push(3 * n..3 * n + 3),
        }
    }
    out
}

/// From where a mesh is seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Eye {
    /// From the world to Direct3D's clip space (row vectors).
    pub matrix: [f32; 16],
    /// A point's distance along the view: its product with (x, y, z, 1).
    pub depth: [f32; 4],
    /// Where the eye is.
    pub at: [f32; 3],
    /// The viewport: x, y, width, height; its nearest depth is 0, this its farthest.
    pub port: [f32; 4],
    pub far: f32,
}

/// A mesh as a draw has it. What the renderer asks of each in each frame is here too: to look into
/// what the game's thread counts the users of takes that from its cache.
#[derive(Debug, Clone)]
pub struct Placed {
    pub mesh: Arc<Mesh>,
    pub id: u64,
    pub boxed: bool,
    pub whole: bool,
}

/// One draw: triangles (three vertices each) and the state they are drawn in.
#[derive(Debug, Clone)]
pub struct Draw {
    /// On the screen already (none with a `mesh`).
    pub vertices: Vec<Vertex>,
    /// Instead of them a mesh in the world (natively only).
    pub mesh: Option<Placed>,
    pub textures: [Option<Texture>; 2],
    pub stages: Stages,
    pub factor: [f32; 4],
    pub specular_add: bool,
    /// Colour-keyed texels are discarded.
    pub keyed: bool,
    /// Alpha test: (function, reference 0..1), `None` when off.
    pub alpha_test: Option<(u32, f32)>,
    /// Blending: (source, destination) D3DBLEND factors, `None` when off.
    pub blend: Option<(u32, u32)>,
    /// Depth: (compare function, write), `None` when the test is off.
    pub depth: Option<(u32, bool)>,
    /// Fog: colour, and for linear table fog (start, end); vertex fog otherwise.
    pub fog: Option<Fog>,
    /// Some of its triangles lie on the screen texel for pixel (2D drawn with Direct3D:
    /// panels, text; [`Vertex::exact`]): drawn larger than the screen, they are sampled at the
    /// centre of the screen's pixel each drawn pixel belongs to, so they look as at the game's
    /// size, only enlarged.
    pub pixel_exact: bool,
    /// How many times larger texture 0 is than the game's (1, or 4 for one the HLE enlarged:
    /// smoothed, fonts redrawn). Its pixel-exact triangles then take the texel the game's pixel
    /// shows, sampled within at where the screen's pixel lies in the game's: four times the
    /// detail, never a texel past the game's.
    pub enlarged: u32,
    /// Whether the target has an alpha channel (a surface with an alpha mask). Without one the
    /// draws write colour only and its alpha stays opaque: Direct3D 7 has no alpha there to
    /// change, but a blend's factors apply to the alpha too (zero and the inverse source colour,
    /// TechnoMage's footprints in the snow, left it at 0), and the window shows the target's
    /// alpha (black where it is 0).
    pub target_alpha: bool,
}

/// Fog: the colour and, for linear table fog, (start, end); vertex fog without.
pub type Fog = ([f32; 4], Option<(f32, f32)>);

/// What a batch holds, in order.
#[derive(Debug, Clone)]
pub enum Command {
    Draw(Box<Draw>),
    /// A draw of a mesh that was handed over before ([`kept`]): in a still world nearly all are.
    Kept(u32),
    /// From where the meshes after it are seen (natively only, as they are).
    Eye(Box<Eye>),
    /// Clear the depth buffer to a value (Direct3D's `Clear` with the z-buffer flag).
    ClearDepth(f32),
}

impl Command {
    /// Whether it draws something.
    pub fn draws(&self) -> bool {
        matches!(self, Command::Draw(_) | Command::Kept(_))
    }
}

/// How a batch that clears the whole picture begins.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cleared {
    pub colour: [f32; 4],
    /// The depth, if that is cleared with it.
    pub depth: Option<f32>,
    /// How many commands do that.
    pub commands: usize,
}

/// Whether `commands` begin by filling all of a `view`-sized screen with one colour (a game clears its
/// picture so; the HLE draws it as a rectangle), and the depth buffer right after: that can be how
/// the pass of the draws after it begins. Drawn, it needed what was there before brought in, and the
/// samples went through memory once more between the two.
pub(crate) fn cleared(commands: &[Command], view: (u32, u32)) -> Option<Cleared> {
    let Some(Command::Draw(d)) = commands.first() else {
        return None;
    };
    // (The one stage takes the corners' colour as it is, if there is one.)
    let as_it_is = |s: &Stage| (s.cop, s.ca1, s.aop, s.aa1) == (2, 0, 2, 0);
    let plain = d.mesh.is_none()
        && d.vertices.len() == 6
        && d.textures.iter().all(Option::is_none)
        && d.stages.iter().all(as_it_is)
        && !d.specular_add
        && d.fog.is_none()
        && d.blend.is_none()
        && d.alpha_test.is_none()
        && d.depth.is_none();
    if !plain {
        return None;
    }
    let mut colour = d.vertices[0].diffuse;
    // From edge to edge of the target: the screen's pixels have their centres at whole coordinates.
    let (w, h) = (view.0 as f32 - 0.5, view.1 as f32 - 0.5);
    let whole = |r: &[f32; 4]| r[0] <= -0.5 && r[1] <= -0.5 && r[2] >= w && r[3] >= h;
    if !d.vertices.iter().all(|v| v.diffuse == colour) || !quads(&d.vertices).iter().any(whole) {
        return None;
    }
    if !d.target_alpha {
        // (Its alpha is not drawn to, and full.)
        colour[3] = 1.0;
    }
    let depth = match commands.get(1) {
        Some(Command::ClearDepth(z)) => Some(*z),
        _ => None,
    };
    Some(Cleared {
        colour,
        depth,
        commands: 1 + usize::from(depth.is_some()),
    })
}

/// Whether `commands` begin by drawing over every pixel of a `view`-sized screen (each sample
/// too) without reading anything: opaque draws (no blending, no alpha test, no colour key) that
/// write depth with the test always passing, whose rectangles (triangle pairs) cover it. What
/// the target and its depth held before then does not matter: they need not be brought in.
/// (TechnoMage: the background's quads, which the game draws first in each frame.)
pub fn covers(commands: &[Command], view: (u32, u32)) -> bool {
    if cleared(commands, view).is_some() {
        return true;
    }
    let mut rects: Vec<[f32; 4]> = Vec::new();
    for c in commands {
        let d = match c {
            Command::Draw(d) => d,
            // A mesh, which covers nothing for sure.
            Command::Kept(_) => break,
            // A depth clear: the draws write the depth anyway.
            Command::ClearDepth(_) | Command::Eye(_) => continue,
        };
        let blind = d.blend.is_none()
            && d.alpha_test.is_none()
            && !d.keyed
            && d.depth == Some((D3DCMP_ALWAYS, true));
        if !blind {
            break;
        }
        rects.extend(quads(&d.vertices));
    }
    // Every sample's place lies within half a pixel of the screen's pixel centres, which are
    // at whole coordinates: x from -0.5 to the width - 0.5 (a little more, for rounding).
    let (x0, y0) = (-0.75, -0.75);
    let (x1, y1) = (view.0 as f32 - 0.25, view.1 as f32 - 0.25);
    covered(&rects, [x0, y0, x1, y1])
}

/// `D3DCMP_ALWAYS`.
const D3DCMP_ALWAYS: u32 = 8;

/// The axis-aligned rectangles (x0, y0, x1, y1) that pairs of consecutive triangles in `tris`
/// make: four corners, the two triangles on either side of one diagonal.
fn quads(tris: &[Vertex]) -> Vec<[f32; 4]> {
    let tris = tris.as_chunks::<3>().0;
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < tris.len() {
        let corners = |t: &[Vertex; 3]| t.map(|v| [v.pos[0], v.pos[1]]);
        let (a, b) = (corners(&tris[i]), corners(&tris[i + 1]));
        let xs = |p: &[[f32; 2]]| {
            let mut v: Vec<f32> = p.iter().map(|q| q[0]).collect();
            v.sort_by(f32::total_cmp);
            v.dedup();
            v
        };
        let ys = |p: &[[f32; 2]]| {
            let mut v: Vec<f32> = p.iter().map(|q| q[1]).collect();
            v.sort_by(f32::total_cmp);
            v.dedup();
            v
        };
        let all: Vec<[f32; 2]> = a.iter().chain(&b).copied().collect();
        let (x, y) = (xs(&all), ys(&all));
        // The corner of the rectangle a triangle leaves out (its three are distinct corners).
        let missing = |t: &[[f32; 2]; 3]| -> Option<[f32; 2]> {
            let mut seen = Vec::new();
            for p in t {
                if !x.contains(&p[0]) || !y.contains(&p[1]) || seen.contains(p) {
                    return None;
                }
                seen.push(*p);
            }
            [[x[0], y[0]], [x[1], y[0]], [x[0], y[1]], [x[1], y[1]]]
                .into_iter()
                .find(|c| !seen.contains(c))
        };
        if x.len() == 2 && y.len() == 2 {
            if let (Some(ma), Some(mb)) = (missing(&a), missing(&b)) {
                // Opposite corners: the triangles meet along the diagonal between the others.
                if ma[0] != mb[0] && ma[1] != mb[1] {
                    out.push([x[0], y[0], x[1], y[1]]);
                    i += 2;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// Whether the union of `rects` covers `area` (all x0, y0, x1, y1): each cell between their
/// edges inside it lies in one of them.
fn covered(rects: &[[f32; 4]], area: [f32; 4]) -> bool {
    let cuts = |lo: usize, hi: usize| {
        let mut v: Vec<f32> = rects
            .iter()
            .flat_map(|r| [r[lo], r[hi]])
            .filter(|&c| c > area[lo] && c < area[hi])
            .chain([area[lo], area[hi]])
            .collect();
        v.sort_by(f32::total_cmp);
        v.dedup();
        v
    };
    let (xs, ys) = (cuts(0, 2), cuts(1, 3));
    if xs.len() * ys.len() > 1 << 16 {
        return false;
    }
    xs.windows(2).all(|cx| {
        ys.windows(2).all(|cy| {
            rects
                .iter()
                .any(|r| r[0] <= cx[0] && r[2] >= cx[1] && r[1] <= cy[0] && r[3] >= cy[1])
        })
    })
}

/// Rims around `tris`, `d` screen pixels wide. The games place their vertices on whole screen
/// pixels, so meshes that meet do not quite: at the screen's size the gaps between them hit a
/// pixel centre now and then (black lines between a level's tiles where the background is
/// black, as widescreen draws it), drawn larger they are lines through which what lies behind
/// shows. A rim is the triangle grown by `d` (depth, texture coordinates and colours along its
/// planes, within the triangle's own ranges), drawn after it with its depth pushed back: it
/// fills a gap, but loses against any surface drawn there itself, the triangle too.
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
pub(crate) fn rims(tris: &[Vertex], d: f32) -> Vec<Vertex> {
    let mut out = Vec::with_capacity(tris.len());
    add_rims(tris, d, &mut |v| out.extend_from_slice(v));
    out
}

/// [`rims`], each grown triangle handed to `out`.
pub(crate) fn add_rims(tris: &[Vertex], d: f32, out: &mut impl FnMut(&[Vertex; 3])) {
    let cross = |a: [f32; 2], b: [f32; 2]| a[0] * b[1] - a[1] * b[0];
    let sub = |a: [f32; 2], b: [f32; 2]| [a[0] - b[0], a[1] - b[1]];
    'tri: for t in tris.as_chunks::<3>().0 {
        if t.iter().any(|v| v.exact != 0.0) {
            continue;
        }
        let p = t.map(|v| [v.pos[0], v.pos[1]]);
        let area = cross(sub(p[1], p[0]), sub(p[2], p[0]));
        if area.abs() < 1e-3 {
            continue;
        }
        // The corners' attributes (colours, coordinates, eye distance) and their ranges, and
        // the least rhw, once a triangle (not once an attribute and grown corner).
        let attrs = |v: &Vertex| -> [f32; 16] {
            [
                v.diffuse[0],
                v.diffuse[1],
                v.diffuse[2],
                v.diffuse[3],
                v.specular[0],
                v.specular[1],
                v.specular[2],
                v.specular[3],
                v.uv0[0],
                v.uv0[1],
                v.uv1[0],
                v.uv1[1],
                v.eye,
                // To four lanes of four.
                0.0,
                0.0,
                0.0,
            ]
        };
        let a = [attrs(&t[0]), attrs(&t[1]), attrs(&t[2])];
        let mut lo = [f32::INFINITY; 16];
        let mut hi = [f32::NEG_INFINITY; 16];
        for corner in &a {
            for k in 0..16 {
                lo[k] = lo[k].min(corner[k]);
                hi[k] = hi[k].max(corner[k]);
            }
        }
        let least = t.iter().map(|v| v.pos[3]).fold(f32::INFINITY, f32::min);
        // The edge's normal facing away from the third corner.
        let normal = |from: [f32; 2], to: [f32; 2], other: [f32; 2]| {
            let e = sub(to, from);
            let len = (e[0] * e[0] + e[1] * e[1]).sqrt();
            let n = [e[1] / len, -e[0] / len];
            let o = sub(other, from);
            if n[0] * o[0] + n[1] * o[1] > 0.0 {
                [-n[0], -n[1]]
            } else {
                n
            }
        };
        // Each edge's normal once (edge i from corner i to the next); a corner lies between
        // its own edge and the one before.
        let normals = [
            normal(p[0], p[1], p[2]),
            normal(p[1], p[2], p[0]),
            normal(p[2], p[0], p[1]),
        ];
        let mut grown = [t[0]; 3];
        for i in 0..3 {
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            let (n1, n2) = (normals[i], normals[k]);
            let dot = n1[0] * n2[0] + n1[1] * n2[1];
            // Where the two moved edges meet, at most two rim widths out.
            let mut o = if dot > -0.99 {
                let f = d / (1.0 + dot);
                [(n1[0] + n2[0]) * f, (n1[1] + n2[1]) * f]
            } else {
                [0.0, 0.0]
            };
            let len = (o[0] * o[0] + o[1] * o[1]).sqrt();
            if len > 2.0 * d || len == 0.0 {
                let a = sub(p[i], p[j]);
                let b = sub(p[i], p[k]);
                let la = (a[0] * a[0] + a[1] * a[1]).sqrt();
                let lb = (b[0] * b[0] + b[1] * b[1]).sqrt();
                let dir = [a[0] / la + b[0] / lb, a[1] / la + b[1] / lb];
                let ld = (dir[0] * dir[0] + dir[1] * dir[1]).sqrt();
                if ld < 1e-6 {
                    continue 'tri;
                }
                o = [dir[0] / ld * 2.0 * d, dir[1] / ld * 2.0 * d];
            }
            let q = [p[i][0] + o[0], p[i][1] + o[1]];
            // The point's weights of the three corners (screen space, may be negative).
            let la = cross(sub(p[1], q), sub(p[2], q)) / area;
            let lb = cross(sub(p[2], q), sub(p[0], q)) / area;
            let l = [la, lb, 1.0 - la - lb];
            let rhw: f32 = (0..3).map(|c| l[c] * t[c].pos[3]).sum();
            if rhw.is_nan() || rhw <= 0.5 * least {
                continue 'tri;
            }
            // The attributes along the triangle (perspective-correct), within their corners'
            // range.
            let lw = [0, 1, 2].map(|c| l[c] * t[c].pos[3]);
            let along: [f32; 16] = std::array::from_fn(|k| {
                let sum = lw[0] * a[0][k] + lw[1] * a[1][k] + lw[2] * a[2][k];
                (sum / rhw).max(lo[k]).min(hi[k])
            });
            let mut v = t[i];
            v.pos = [
                q[0],
                q[1],
                (0..3)
                    .map(|c| l[c] * t[c].pos[2])
                    .sum::<f32>()
                    .clamp(0.0, 1.0),
                rhw,
            ];
            v.diffuse.copy_from_slice(&along[0..4]);
            v.specular.copy_from_slice(&along[4..8]);
            v.uv0.copy_from_slice(&along[8..10]);
            v.uv1.copy_from_slice(&along[10..12]);
            v.eye = along[12];
            grown[i] = v;
        }
        // The grown triangle (drawn after, its depth pushed back: where the triangle itself is
        // it loses, so only its rim shows; a band along each edge was six times the vertices).
        out(&grown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A quad as the HLE hands a strip of four on: (0, 1, 2), (2, 1, 3).
    fn quad(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vertex> {
        let v = |x, y| Vertex {
            pos: [x, y, 0.5, 1.0],
            ..Vertex::default()
        };
        let (a, b, c, d) = (v(x0, y0), v(x1, y0), v(x0, y1), v(x1, y1));
        vec![a, b, c, c, b, d]
    }

    #[test]
    fn quads_are_found() {
        assert_eq!(
            quads(&quad(0.0, 0.0, 640.0, 240.0)),
            [[0.0, 0.0, 640.0, 240.0]]
        );
        // Two triangles on the same side of a diagonal leave a corner open.
        let t = quad(0.0, 0.0, 10.0, 10.0);
        // (0, 0), (10, 0), (0, 10) and (10, 0), (10, 10), (0, 0): both below one diagonal.
        let open = [t[0], t[1], t[2], t[1], t[5], t[0]];
        assert!(quads(&open).is_empty());
    }

    #[test]
    fn only_triangles_at_an_edge_are_open() {
        let mesh = |corners: &[[f32; 3]]| -> Vec<MeshVertex> {
            let of = |at: &[f32; 3]| MeshVertex {
                at: *at,
                ..MeshVertex::default()
            };
            corners.iter().map(of).collect()
        };
        let (a, b, c, d) = ([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]);
        // A closed body, whichever way round its sides are.
        let body = [a, b, c, a, d, b, b, d, c, a, c, d];
        assert!(open(&mesh(&body)).is_empty());
        // Without one of the sides the three others are open; with one more beside it that is.
        assert_eq!(open(&mesh(&body[3..])), vec![0..9; 1]);
        let far = [[5.0; 3], [6.0, 5.0, 5.0], [5.0, 6.0, 5.0]];
        assert_eq!(open(&mesh(&[&body[..], &far].concat())), vec![12..15; 1]);
        assert!(open(&mesh(&[&far, &body[..], &far[..]].concat())).is_empty());
    }

    #[test]
    fn a_cleared_picture_is_how_it_begins() {
        let rect = |x0: f32, y0: f32, x1: f32, y1: f32| {
            let at = |x, y| Vertex {
                pos: [x, y, 0.0, 1.0],
                diffuse: [0.2, 0.4, 0.6, 1.0],
                ..Vertex::default()
            };
            let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
            vec![a, b, c, c, b, d]
        };
        let fill = |vertices: Vec<Vertex>| Draw {
            vertices,
            mesh: None,
            textures: [None, None],
            stages: Stages::default(),
            factor: [1.0; 4],
            specular_add: false,
            keyed: false,
            alpha_test: None,
            blend: None,
            depth: None,
            fog: None,
            pixel_exact: false,
            enlarged: 1,
            target_alpha: false,
        };
        let view = (852, 480);
        let whole = fill(rect(-0.5, -0.5, 851.5, 479.5));
        let of = |d: &Draw| Command::Draw(Box::new(d.clone()));
        let start = cleared(&[of(&whole), Command::ClearDepth(0.5), of(&whole)], view);
        let want = Cleared {
            colour: [0.2, 0.4, 0.6, 1.0],
            depth: Some(0.5),
            commands: 2,
        };
        assert_eq!(start, Some(want));
        assert!(covers(&[of(&whole)], view));
        let alone = cleared(&[of(&whole), of(&whole)], view).expect("cleared");
        assert_eq!((alone.depth, alone.commands), (None, 1));
        // A part of it, one that blends, one of two colours, and one that is not the first.
        let part = fill(rect(0.0, -0.5, 851.5, 479.5));
        let mut blends = whole.clone();
        blends.blend = Some((5, 6));
        let mut two = whole.clone();
        two.vertices[4].diffuse[0] = 0.3;
        for d in [&part, &blends, &two] {
            assert!(cleared(&[of(d)], view).is_none());
        }
        assert!(cleared(&[Command::ClearDepth(1.0), of(&whole)], view).is_none());
    }

    #[test]
    fn the_background_covers_the_screen() {
        let area = |w: f32, h: f32| [-0.75, -0.75, w - 0.25, h - 0.25];
        // Two bands, a pixel past the edges.
        let bands = [[-1.0, -1.0, 853.0, 240.0], [-1.0, 240.0, 853.0, 481.0]];
        assert!(covered(&bands, area(852.0, 480.0)));
        // From the edges' pixel centres only: the half pixel before them is open.
        assert!(!covered(&[[0.0, 0.0, 852.0, 480.0]], area(852.0, 480.0)));
        // A gap between the bands.
        let gap = [[-1.0, -1.0, 853.0, 240.0], [-1.0, 241.0, 853.0, 481.0]];
        assert!(!covered(&gap, area(852.0, 480.0)));
        // Side by side, and overlapping.
        let sides = [[-1.0, -1.0, 400.0, 481.0], [300.0, -1.0, 853.0, 481.0]];
        assert!(covered(&sides, area(852.0, 480.0)));
        assert!(!covered(&[], area(852.0, 480.0)));
    }
}
