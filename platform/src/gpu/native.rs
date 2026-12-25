// SPDX-License-Identifier: MIT
//! The renderer on wgpu: a device of its own, one WGSL shader for every draw.

use super::{Command, Draw, Eye, MeshVertex, Placed, Texture, Vertex};

#[path = "resident.rs"]
mod resident;
use crate::quick::QuickMap;
pub use resident::read;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    factor: [f32; 4],
    fog_color: [f32; 4],
    /// viewport width, height, fog start, fog end
    view: [f32; 4],
    /// The alpha test's reference (0..1).
    alpha: [f32; 4],
    /// Target pixels per screen pixel (x, y), and how much larger texture 0 is
    /// (`Draw::enlarged`, 0 when it is not).
    snap: [f32; 4],
    /// A mesh's `Eye` (0 for other draws): the matrix, the depth, where it is and the farthest
    /// depth, the viewport.
    matrix: [f32; 16],
    depth: [f32; 4],
    eye: [f32; 4],
    port: [f32; 4],
}

/// Direct3D 7's pixel pipeline. What a draw's state decides is a constant of its pipeline
/// (`Special`), not read for each pixel: the driver compiles only what the state needs (the
/// games use few combinations), without the textures it does not sample, and without the
/// `discard` where nothing is discarded (with one the GPU cannot leave out hidden pixels early).
const SHADER: &str = r#"
// The stages: colour operation and arguments, alpha operation and arguments, coordinate set.
override ON0: bool;
override COP0: u32;
override CA10: u32;
override CA20: u32;
override AOP0: u32;
override AA10: u32;
override AA20: u32;
override COORDS0: u32;
override ON1: bool;
override COP1: u32;
override CA11: u32;
override CA21: u32;
override AOP1: u32;
override AA11: u32;
override AA21: u32;
override COORDS1: u32;
// Textures bound, colour-keyed texels left out, specular added.
override TEX0: bool;
override TEX1: bool;
override KEYED: bool;
override SPECULAR: bool;
// The alpha test's function (0 off), the fog (0 off, 1 vertex, 2 table).
override ALPHA: u32;
override FOG: u32;
// Pixel-exact triangles sampled at the screen's pixel centres, from an enlarged texture 0;
// triangles that cover a piece of it (`Vertex::box0`).
override EXACT: bool;
override ENLARGED: bool;
override BOXED: bool;

struct U {
    factor: vec4<f32>,
    fog_color: vec4<f32>,
    view: vec4<f32>,
    alpha: vec4<f32>,
    snap: vec4<f32>,
    matrix: mat4x4<f32>,
    depth: vec4<f32>,
    eye: vec4<f32>,
    port: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: U;
@group(1) @binding(0) var t0: texture_2d<f32>;
@group(1) @binding(1) var s0: sampler;
@group(1) @binding(2) var t1: texture_2d<f32>;
@group(1) @binding(3) var s1: sampler;

struct In {
    @location(0) pos: vec4<f32>,
    @location(1) diffuse: vec4<f32>,
    @location(2) specular: vec4<f32>,
    @location(3) uv0: vec2<f32>,
    @location(4) uv1: vec2<f32>,
    @location(5) eye: f32,
    @location(6) exact: f32,
    @location(7) box0: vec4<f32>,
};
struct Out {
    // (The same in each pipeline: several draw the same triangles and compare their depths.)
    @invariant @builtin(position) clip: vec4<f32>,
    @location(0) diffuse: vec4<f32>,
    @location(1) specular: vec4<f32>,
    @location(2) uv0: vec2<f32>,
    @location(3) uv1: vec2<f32>,
    @location(4) eye: f32,
    @location(5) @interpolate(flat) exact: f32,
    @location(6) @interpolate(flat) box0: vec4<f32>,
    // The part of its page a light map is (0: it has none to itself).
    @location(7) @interpolate(flat) light: vec4<f32>,
};

@vertex
fn vs(i: In) -> Out {
    var o: Out;
    // Direct3D 7 has pixel centres on integer coordinates: half a pixel to the GPU's.
    let x = (i.pos.x + 0.5) / u.view.x * 2.0 - 1.0;
    let y = 1.0 - (i.pos.y + 0.5) / u.view.y * 2.0;
    var w = 1.0;
    if (i.pos.w > 0.0) { w = 1.0 / i.pos.w; }
    o.clip = vec4<f32>(x * w, y * w, clamp(i.pos.z, 0.0, 1.0) * w, w);
    o.diffuse = i.diffuse;
    o.specular = i.specular;
    o.uv0 = i.uv0;
    o.uv1 = i.uv1;
    o.eye = i.eye;
    o.exact = i.exact;
    o.box0 = i.box0;
    o.light = vec4<f32>(0.0);
    return o;
}

// A mesh that stays on the GPU (`MeshVertex`).
struct MeshIn {
    @location(0) at: vec3<f32>,
    @location(1) next: vec3<f32>,
    @location(2) last: vec3<f32>,
    @location(3) diffuse: vec4<f32>,
    @location(4) uv0: vec2<f32>,
    @location(5) uv1: vec2<f32>,
    @location(6) box0: vec4<f32>,
    @location(7) back: f32,
    @location(8) light: vec4<u32>,
};

// A point of the world in the target's clip space (pixel centres as above); what is farther than
// the farthest is drawn at it.
fn placed(at: vec3<f32>) -> vec4<f32> {
    let c = u.matrix * vec4<f32>(at, 1.0);
    let x = c.x * u.port.z / u.view.x + c.w * ((2.0 * u.port.x + u.port.z + 1.0) / u.view.x - 1.0);
    let y = c.y * u.port.w / u.view.y - c.w * ((2.0 * u.port.y + u.port.w + 1.0) / u.view.y - 1.0);
    var z = c.z * u.eye.w;
    if (c.w > 0.0) { z = min(z, c.w); }
    return vec4<f32>(x, y, z, c.w);
}

// How much the triangle's layer puts it back, by the side it is seen from.
fn pushed(i: MeshIn) -> f32 {
    let n = cross(i.next - i.at, i.last - i.at);
    return i.back * sign(dot(n, u.eye.xyz - i.at));
}

fn mesh_out(i: MeshIn, clip: vec4<f32>) -> Out {
    var o: Out;
    o.clip = clip;
    o.diffuse = i.diffuse;
    o.specular = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    o.uv0 = i.uv0;
    o.uv1 = i.uv1;
    o.eye = dot(u.depth, vec4<f32>(i.at, 1.0));
    o.exact = 0.0;
    o.box0 = i.box0;
    // (In halves of a texel.)
    o.light = vec4<f32>(i.light) / 4096.0;
    return o;
}

// The corner as it is, `clip` being its place.
fn unmoved(i: MeshIn, clip: vec4<f32>) -> Out {
    var c = clip;
    if (c.w > 0.0 && c.z >= 0.0) { c.z = clamp(c.z + pushed(i) * c.w, 0.0, c.w); }
    return mesh_out(i, c);
}

@vertex
fn vs_mesh(i: MeshIn) -> Out {
    return unmoved(i, placed(i.at));
}

// The normal of the edge between two corners on the screen that faces away from the third.
fn outward(a: vec2<f32>, b: vec2<f32>, other: vec2<f32>) -> vec2<f32> {
    let e = normalize(b - a);
    let n = vec2<f32>(e.y, -e.x);
    return select(n, -n, dot(n, other - a) > 0.0);
}

fn cross2(a: vec2<f32>, b: vec2<f32>) -> f32 { return a.x * b.y - a.y * b.x; }

// A mesh's rims: as `add_rims` makes them, but none for a triangle the near plane cuts.
@vertex
fn vs_mesh_rim(i: MeshIn) -> Out {
    const D: f32 = 0.5;
    let a = placed(i.at);
    let b = placed(i.next);
    let c = placed(i.last);
    // Without a rim the corner stays where it is, and the triangle loses against itself. (Not put away
    // somewhere: each corner decides this by itself, of a triangle seen from its edge not all three the
    // same, by rounding, and one put away alone drew the triangle out over half the picture.)
    if (min(a.w, min(b.w, c.w)) <= 0.0 || min(a.z, min(b.z, c.z)) < 0.0) { return unmoved(i, a); }
    let half_size = vec2<f32>(0.5, -0.5) * u.view.xy;
    let pa = a.xy / a.w * half_size;
    let pb = b.xy / b.w * half_size;
    let pc = c.xy / c.w * half_size;
    let area = cross2(pb - pa, pc - pa);
    if (abs(area) < 1e-3) { return unmoved(i, a); }
    // Where the two edges at this corner meet when moved out, at most two rim widths away.
    let n1 = outward(pa, pb, pc);
    let n2 = outward(pc, pa, pb);
    let along = dot(n1, n2);
    var o = vec2<f32>(0.0);
    if (along > -0.99) { o = (n1 + n2) * D / (1.0 + along); }
    let far = length(o);
    if (far > 2.0 * D || far == 0.0) {
        let dir = normalize(pa - pb) + normalize(pa - pc);
        let l = length(dir);
        o = select(vec2<f32>(0.0), dir / max(l, 1e-6) * 2.0 * D, l >= 1e-6);
    }
    var q = pa + o;
    // Its depth there along the triangle's plane.
    let la = cross2(pb - q, pc - q) / area;
    let lb = cross2(pc - q, pa - q) / area;
    let w = vec3<f32>(la, lb, 1.0 - la - lb);
    let rhws = vec3<f32>(1.0 / a.w, 1.0 / b.w, 1.0 / c.w);
    var rhw = dot(w, rhws);
    var z = dot(w, vec3<f32>(a.z, b.z, c.z) * rhws);
    if (!(rhw > 0.5 * min(rhws.x, min(rhws.y, rhws.z)))) {
        q = pa;
        rhw = rhws.x;
        z = a.z * rhws.x;
    }
    let depth = clamp(z + pushed(i), 0.0, 1.0);
    return mesh_out(i, vec4<f32>(q / half_size, depth, 1.0) / rhw);
}

fn arg(a: u32, diffuse: vec4<f32>, current: vec4<f32>, tex: vec4<f32>, spec: vec4<f32>) -> vec4<f32> {
    var v = current;
    switch (a & 15u) {
        case 0u: { v = diffuse; }
        case 1u: { v = current; }
        case 2u: { v = tex; }
        case 3u: { v = u.factor; }
        case 4u: { v = spec; }
        default: { v = current; }
    }
    if ((a & 32u) != 0u) { v = vec4<f32>(v.a); }
    if ((a & 16u) != 0u) { v = vec4<f32>(1.0) - v; }
    return v;
}

fn op(o: u32, a1: vec4<f32>, a2: vec4<f32>, ad: f32, at: f32, ac: f32) -> vec4<f32> {
    switch (o) {
        case 2u: { return a1; }
        case 3u: { return a2; }
        case 4u: { return a1 * a2; }
        case 5u: { return min(a1 * a2 * 2.0, vec4<f32>(1.0)); }
        case 6u: { return min(a1 * a2 * 4.0, vec4<f32>(1.0)); }
        case 7u: { return min(a1 + a2, vec4<f32>(1.0)); }
        case 8u: { return clamp(a1 + a2 - 0.5, vec4<f32>(0.0), vec4<f32>(1.0)); }
        case 9u: { return clamp((a1 + a2 - 0.5) * 2.0, vec4<f32>(0.0), vec4<f32>(1.0)); }
        case 10u: { return a1 - a2; }
        case 11u: { return a1 + a2 - a1 * a2; }
        case 12u: { return a1 * ad + a2 * (1.0 - ad); }
        case 13u: { return a1 * at + a2 * (1.0 - at); }
        case 15u: { return a1 * ac + a2 * (1.0 - ac); }
        default: { return a1 * a2; }
    }
}

fn compare(f: u32, a: f32, b: f32) -> bool {
    switch (f) {
        case 1u: { return false; }
        case 2u: { return a < b; }
        case 3u: { return a == b; }
        case 4u: { return a <= b; }
        case 5u: { return a > b; }
        case 6u: { return a != b; }
        case 7u: { return a >= b; }
        default: { return true; }
    }
}

// Texture 0's coordinates.
fn coords0(i: Out, d: vec2<f32>) -> vec2<f32> {
    var uv0 = i.uv0;
    if (EXACT) { uv0 = i.uv0 + dpdx(i.uv0) * d.x + dpdy(i.uv0) * d.y; }
    if (ENLARGED) {
        // An enlarged texture on a pixel-exact triangle: the texel the game's pixel shows (at
        // its centre), sampled within at where this pixel lies in the game's pixel.
        let game = i.clip.xy / u.snap.xy;
        let dc = (floor(game) + 0.5) * u.snap.xy - i.clip.xy;
        let gx = dpdx(i.uv0);
        let gy = dpdy(i.uv0);
        let at_centre = i.uv0 + gx * dc.x + gy * dc.y;
        let size = vec2<f32>(textureDimensions(t0)) / max(u.snap.w, 1.0);
        let f = fract(game);
        // Half an enlarged texel inside the game's texel at most: filtered, a sample nearer its
        // edge takes in the next texel on the page (beside a glyph a transparent black one, a
        // dark line; beside a piece of a window's frame the next piece).
        let inset = 0.5 / max(u.snap.w, 1.0);
        let within = clamp(
            vec2<f32>(select(f.x, 1.0 - f.x, gx.x < 0.0), select(f.y, 1.0 - f.y, gy.y < 0.0)),
            vec2<f32>(inset),
            vec2<f32>(1.0 - inset),
        );
        let sub = (floor(at_centre * size) + within) / size;
        uv0 = select(uv0, sub, i.exact > 0.5);
    }
    if (BOXED) {
        // A piece's texels (`Vertex::box0`): filtering takes nothing from beside them on the
        // page.
        let texels = vec2<f32>(textureDimensions(t0));
        let mid = (i.box0.xy + i.box0.zw) * 0.5;
        let within_box = clamp(
            uv0,
            min(i.box0.xy + 0.5 / texels, mid),
            max(i.box0.zw - 0.5 / texels, mid),
        );
        uv0 = select(within_box, uv0, i.box0.z < i.box0.x);
    }
    return uv0;
}

// A stage: `c` its colour operation and arguments, `a` the alpha's.
fn stage(c: vec3<u32>, a: vec3<u32>, i: Out, current: vec4<f32>, tex: vec4<f32>) -> vec4<f32> {
    let v = op(c.x, arg(c.y, i.diffuse, current, tex, i.specular), arg(c.z, i.diffuse, current, tex, i.specular), i.diffuse.a, tex.a, current.a);
    var next = vec4<f32>(clamp(v.rgb, vec3<f32>(0.0), vec3<f32>(1.0)), current.a);
    if (a.x != 1u) {
        let al = op(a.x, arg(a.y, i.diffuse, current, tex, i.specular), arg(a.z, i.diffuse, current, tex, i.specular), i.diffuse.a, tex.a, current.a);
        next.a = clamp(al.a, 0.0, 1.0);
    }
    return next;
}

@fragment
fn fs(i: Out) -> @location(0) vec4<f32> {
    // A pixel-exact draw on a larger target: its coordinates moved to the centre of the screen
    // pixel this pixel belongs to (along their gradients).
    var d = vec2<f32>(0.0);
    if (EXACT) {
        let centre = (floor(i.clip.xy / u.snap.xy) + 0.5) * u.snap.xy;
        d = select(vec2<f32>(0.0), centre - i.clip.xy, i.exact > 0.5);
    }
    var uv0 = i.uv0;
    var uv1 = i.uv1;
    if (TEX0 || TEX1) {
        uv0 = coords0(i, d);
        if (EXACT) { uv1 = i.uv1 + dpdx(i.uv1) * d.x + dpdy(i.uv1) * d.y; }
    }
    // A light map on a page with others: to its edge and no farther, as if it were by itself.
    uv1 = select(uv1, clamp(uv1, i.light.xy, i.light.zw), i.light.z > 0.0);
    // The textures are sampled in uniform control flow, then used as the stages say.
    var c0 = vec4<f32>(1.0);
    var c1 = vec4<f32>(1.0);
    if (TEX0) { c0 = textureSample(t0, s0, select(uv0, uv1, COORDS0 == 1u)); }
    if (TEX1) { c1 = textureSample(t1, s1, select(uv0, uv1, COORDS1 == 1u)); }
    var current = i.diffuse;
    var keyed = false;
    if (ON0) {
        if (KEYED && all(c0 == vec4<f32>(0.0))) { keyed = true; }
        current = stage(vec3<u32>(COP0, CA10, CA20), vec3<u32>(AOP0, AA10, AA20), i, current, c0);
    }
    if (ON1) {
        if (KEYED && all(c1 == vec4<f32>(0.0))) { keyed = true; }
        current = stage(vec3<u32>(COP1, CA11, CA21), vec3<u32>(AOP1, AA11, AA21), i, current, c1);
    }
    if (SPECULAR) { current = vec4<f32>(min(current.rgb + i.specular.rgb, vec3<f32>(1.0)), current.a); }
    if (KEYED) {
        if (keyed) { discard; }
    }
    if (ALPHA != 0u) {
        if (!compare(ALPHA, current.a, u.alpha.x)) { discard; }
    }
    if (FOG == 1u) {
        current = vec4<f32>(mix(u.fog_color.rgb, current.rgb, clamp(i.specular.a, 0.0, 1.0)), current.a);
    }
    if (FOG == 2u) {
        var f = 1.0;
        if (u.view.w > u.view.z) { f = clamp((u.view.w - i.eye) / (u.view.w - u.view.z), 0.0, 1.0); }
        current = vec4<f32>(mix(u.fog_color.rgb, current.rgb, f), current.a);
    }
    return current;
}
"#;

fn blend_factor(f: u32) -> wgpu::BlendFactor {
    use wgpu::BlendFactor as B;
    match f {
        1 => B::Zero,
        2 => B::One,
        3 => B::Src,
        4 => B::OneMinusSrc,
        5 => B::SrcAlpha,
        6 => B::OneMinusSrcAlpha,
        7 => B::DstAlpha,
        8 => B::OneMinusDstAlpha,
        9 => B::Dst,
        10 => B::OneMinusDst,
        11 => B::SrcAlphaSaturated,
        _ => B::One,
    }
}

fn compare_fn(f: u32) -> wgpu::CompareFunction {
    use wgpu::CompareFunction as C;
    match f {
        1 => C::Never,
        2 => C::Less,
        3 => C::Equal,
        4 => C::LessEqual,
        5 => C::Greater,
        6 => C::NotEqual,
        7 => C::GreaterEqual,
        _ => C::Always,
    }
}

/// A texture bind group's textures (none: white) and their samplers (bilinear, clamp u, v).
type BindKey = [(Option<(u32, u32, u32)>, SamplerKey); 2];
/// `Texture::key`, and how many mipmaps it has.
type TextureKey = ((u32, u32, u32), u8);
/// Bilinear, clamped in u and in v, and how many mipmaps it may use (anisotropic if any).
type SamplerKey = (bool, bool, bool, u8);
/// Every one of a texture's mipmaps.
const ALL_MIPS: u8 = 32;

/// Blend factors, depth test and write, the target's samples per pixel, whether it draws rims
/// (see [`rims`]: depth pushed back), whether it writes alpha (`Draw::target_alpha`), and the
/// shader's constants.
type PipelineKey = (
    Option<(u32, u32)>,
    Option<(u32, bool)>,
    u32,
    bool,
    bool,
    Special,
    bool,
);

/// What of a draw's state the shader is compiled for (the `override`s of `SHADER`); what makes
/// no difference to a draw is left at its default, so draws that look alike share a shader.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Special {
    /// Per stage in use: cop, ca1, ca2, aop, aa1, aa2, coords.
    stages: [Option<[u32; 7]>; 2],
    textures: [bool; 2],
    keyed: bool,
    specular: bool,
    alpha: u32,
    fog: u32,
    exact: bool,
    enlarged: bool,
    boxed: bool,
}

impl Special {
    /// For `d`, drawn `scaled` (larger than the screen) or not.
    fn of(d: &Draw, scaled: bool) -> Special {
        let mut stages = [None; 2];
        for (to, s) in stages.iter_mut().zip(d.stages.iter()) {
            *to = Some([s.cop, s.ca1, s.ca2, s.aop, s.aa1, s.aa2, s.coords]);
        }
        let textures = [0, 1].map(|i| stages[i].is_some() && d.textures[i].is_some());
        let sampled = textures != [false; 2];
        Special {
            stages,
            textures,
            keyed: d.keyed && sampled,
            specular: d.specular_add,
            alpha: d.alpha_test.map_or(0, |a| a.0),
            fog: d
                .fog
                .map_or(0, |(_, table)| if table.is_some() { 2 } else { 1 }),
            exact: sampled && d.pixel_exact && scaled,
            enlarged: sampled && d.pixel_exact && d.enlarged > 1,
            boxed: sampled
                && match &d.mesh {
                    Some(p) => p.boxed,
                    None => d.vertices.iter().any(|v| !free(&v.box0)),
                },
        }
    }

    fn constants(&self) -> Vec<(&'static str, f64)> {
        const NAMES: [[&str; 7]; 2] = [
            ["COP0", "CA10", "CA20", "AOP0", "AA10", "AA20", "COORDS0"],
            ["COP1", "CA11", "CA21", "AOP1", "AA11", "AA21", "COORDS1"],
        ];
        let on = |b: bool| f64::from(u8::from(b));
        let mut out = vec![
            ("ON0", on(self.stages[0].is_some())),
            ("ON1", on(self.stages[1].is_some())),
            ("TEX0", on(self.textures[0])),
            ("TEX1", on(self.textures[1])),
            ("KEYED", on(self.keyed)),
            ("SPECULAR", on(self.specular)),
            ("ALPHA", f64::from(self.alpha)),
            ("FOG", f64::from(self.fog)),
            ("EXACT", on(self.exact)),
            ("ENLARGED", on(self.enlarged)),
            ("BOXED", on(self.boxed)),
        ];
        for (names, stage) in NAMES.iter().zip(&self.stages) {
            let values = stage.unwrap_or_default();
            out.extend(names.iter().zip(values).map(|(n, v)| (*n, f64::from(v))));
        }
        out
    }
}

/// The pipelines The Sting draws its menu, a room and the city with (counted in a run): compiled when
/// the renderer starts, not when the first such draw comes in the middle of a game, which then stood
/// still for it.
fn usual(samples: u32) -> Vec<PipelineKey> {
    let stage = |coords| Some([4, 2, 0, 4, 2, 0, coords]);
    let special = |stages, textures, alpha, fog, boxed| Special {
        stages,
        textures,
        alpha,
        fog,
        boxed,
        ..Special::default()
    };
    let (none, one, both) = ([false; 2], [true, false], [true; 2]);
    let mut out = Vec::new();
    // The world: in one colour, textured, cut out of the texture, by its light map alone, with both;
    // itself and its rims, on the screen already and as meshes.
    let over = [stage(0), Some([4, 2, 1, 3, 2, 1, 1])];
    for (stages, textures, alpha) in [
        ([stage(0), None], none, 0),
        ([stage(0), None], one, 0),
        ([stage(0), None], one, 5),
        ([stage(1), None], one, 0),
        (over, both, 0),
    ] {
        for (rim, mesh) in [(false, false), (true, false), (false, true), (true, true)] {
            for boxed in [false, true] {
                if !boxed || textures != none {
                    let s = special(stages, textures, alpha, 2, boxed);
                    out.push((None, Some((2, true)), samples, rim, false, s, mesh));
                }
            }
        }
    }
    // What is laid over it (glows, shadows), and the interface.
    let shadow = [Some([2, 2, 0, 3, 2, 0, 1]), None];
    let blit = [Some([2, 2, 1, 2, 2, 1, 0]), None];
    let plain = [stage(0), None];
    let (cut, glow, alpha) = (Some((1, 2)), Some((2, 2)), Some((5, 6)));
    for (blend, depth, s) in [
        (
            Some((1, 3)),
            Some((4, false)),
            special(shadow, one, 0, 2, true),
        ),
        (
            Some((1, 3)),
            Some((4, false)),
            special(plain, none, 0, 2, false),
        ),
    ] {
        for mesh in [false, true] {
            out.push((blend, depth, samples, false, false, s, mesh));
        }
    }
    for (blend, depth, s) in [
        (alpha, Some((2, false)), special(plain, one, 0, 2, true)),
        (glow, Some((4, false)), special(plain, one, 0, 2, true)),
        (glow, Some((4, false)), special(plain, one, 0, 0, true)),
        (alpha, Some((4, false)), special(plain, none, 0, 0, false)),
        (alpha, Some((2, false)), special(plain, none, 0, 0, false)),
        (cut, Some((8, true)), special(plain, one, 0, 0, true)),
        (cut, None, special(plain, one, 0, 0, true)),
        (None, None, special(plain, one, 5, 0, true)),
        (None, None, special(blit, one, 0, 0, true)),
    ] {
        out.push((blend, depth, samples, false, false, s, false));
    }
    out
}

/// Whether a `Vertex::box0` leaves its triangle sampled freely ([`super::NO_BOX`]).
fn free(b: &[f32; 4]) -> bool {
    b[2] < b[0]
}

/// Samples per pixel with antialiasing on (`render::antialias`).
const MSAA: u32 = 4;

/// The target's pixels into a multisampled target: every sample of a pixel gets its colour.
const BLIT: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(src, vec2<i32>(p.xy), 0);
}
"#;

/// The render target: its size and samples, the single-sampled colour the CPU's pixels go in
/// and out through, the depth, and with several samples the multisampled colour.
struct Target {
    width: u32,
    height: u32,
    samples: u32,
    color: wgpu::Texture,
    depth: wgpu::Texture,
    msaa: Option<wgpu::Texture>,
    /// With several samples, a second colour the samples are resolved into, which then becomes
    /// the target's (one pass cannot read the colour and resolve into it).
    spare: Option<wgpu::Texture>,
}

/// Whether the depth buffer is still needed after a frame. A game that begins each with clearing it has
/// no use for the last one's, and on a GPU that draws in tiles it never leaves the chip then (with
/// antialiasing it is four times as large as the picture).
#[derive(Default)]
struct Depths {
    /// How many batches in a row began with clearing it.
    cleared: u32,
    /// What it held was not kept.
    lost: bool,
}

impl Depths {
    /// So many have to: what a game does in a menu or a film is another thing.
    const SURE: u32 = 60;

    /// A batch begins, with clearing it or not; whether what it holds is to be had.
    fn begin(&mut self, clears: bool) -> bool {
        self.cleared = if clears { self.cleared + 1 } else { 0 };
        !std::mem::take(&mut self.lost)
    }

    /// The batch is done, the frame's last one or not; whether to keep what it holds.
    fn keep(&mut self, last: bool) -> bool {
        self.lost = last && self.cleared >= Self::SURE;
        !self.lost
    }
}

/// The renderer: a wgpu device of its own and the caches.
pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shader: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
    uniform_layout: wgpu::BindGroupLayout,
    texture_layout: wgpu::BindGroupLayout,
    pipelines: QuickMap<PipelineKey, wgpu::RenderPipeline>,
    /// The game's textures on the GPU, by their key and whether they have mipmaps: the view, the
    /// frame it was last used in, its bytes.
    textures: QuickMap<TextureKey, (wgpu::TextureView, u64, u64)>,
    /// The bytes of `textures` together (kept within `texture_budget`).
    texture_bytes: u64,
    samplers: QuickMap<SamplerKey, wgpu::Sampler>,
    /// How many samples the GPU takes along a texture at most (1: it cannot).
    anisotropy: u16,
    white: wgpu::TextureView,
    target: Option<Target>,
    frame: u64,
    /// Whether the adapter renders the target's formats with `MSAA` samples.
    msaa: bool,
    blit_layout: wgpu::BindGroupLayout,
    blit: Option<wgpu::RenderPipeline>,
    /// The buffer results are read back through, kept while its size fits.
    readback: Option<(u64, wgpu::Buffer)>,
    /// Work recorded and not yet handed to the GPU (`defer`): a frame's goes in one submit at
    /// its flip (`submit`), as each submit can wait (for the window's present on the shared
    /// device, among other things).
    pending: Vec<wgpu::CommandBuffer>,
    /// Whether `pending` holds a frame shown (its submit is the one the next frame waits for).
    pending_present: bool,
    /// The batches' uniforms (with their bind group) and vertices, kept and written anew each
    /// batch, made larger when a batch needs more (a buffer made per batch cost much of a
    /// frame's time on the CPU, the more so on the window's device).
    uniform_buffer: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    vertex_buffer: Option<wgpu::Buffer>,
    /// The memory their contents are put together in.
    ubytes: Vec<u8>,
    vbytes: Vec<u8>,
    seen: Vec<Vertex>,
    /// The meshes that stay on the GPU, and which of their vertices the batch draws.
    meshes: Meshes,
    kept: Kept,
    lights: Lights,
    index_buffer: Option<wgpu::Buffer>,
    indices: Vec<u32>,
    /// The buffers those two are written into on their way to the GPU's, used again once the GPU is
    /// done with them, and their size (`Queue::write_buffer` makes and drops one at each call).
    belt: Option<(wgpu::util::StagingBelt, u64)>,
    /// Texture bind groups by the textures and samplers they hold, and the frame each was last
    /// used in (one made per draw before).
    binds: QuickMap<BindKey, (wgpu::BindGroup, u64)>,
    /// The target kept on the GPU (see `resident`).
    resident: Option<resident::Resident>,
    depths: Depths,
    /// `RC_TRACE=gpu`.
    pub(crate) timing: Option<super::timing::Timing>,
}

impl Renderer {
    /// A renderer on the system's GPU, or `None` without one (or when `soft` asks for none).
    pub fn new(soft: bool) -> Option<Renderer> {
        if soft {
            return None;
        }
        if let Some(s) = super::shared() {
            eprintln!("[gpu] the renderer draws on the window's GPU");
            return Some(Self::with_device(
                &s.adapter,
                s.device.clone(),
                s.queue.clone(),
            ));
        }
        // `WGPU_BACKEND` as for the window (`bevy_app::window_backends`), else any.
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::all()),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .ok()?;
        // The least limits every GPU offers, but textures as large as this one takes: a render
        // target at native resolution is as wide as the window (wider than 2048 on a large or
        // widescreen display).
        let limits = wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits());
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("thesting renderer"),
            required_features: super::timing::features(&adapter),
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        }))
        .ok()?;
        Some(Self::with_device(&adapter, device, queue))
    }

    /// The renderer on `device` (its own, or the window's).
    fn with_device(adapter: &wgpu::Adapter, device: wgpu::Device, queue: wgpu::Queue) -> Renderer {
        let msaa = [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Depth32Float,
        ]
        .iter()
        .all(|&f| {
            adapter
                .get_texture_format_features(f)
                .flags
                .sample_count_supported(MSAA)
        });
        let anisotropic = adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::ANISOTROPIC_FILTERING);
        crate::render::set_max_texture(device.limits().max_texture_dimension_2d);
        super::set_device_of_frames(&device, &queue);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fixed function"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let tex = |b: u32| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let smp = |b: u32| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("textures"),
            entries: &[tex(0), smp(1), tex(2), smp(3)],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fixed function"),
            bind_group_layouts: &[Some(&uniform_layout), Some(&texture_layout)],
            immediate_size: 0,
        });
        let white = device
            .create_texture_with_data(
                &queue,
                &wgpu::TextureDescriptor {
                    label: Some("white"),
                    size: wgpu::Extent3d {
                        width: 1,
                        height: 1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &[255, 255, 255, 255],
            )
            .create_view(&wgpu::TextureViewDescriptor::default());
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blit"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let timing = super::timing::Timing::new(&device, &queue);
        let mut r = Renderer {
            msaa,
            anisotropy: if anisotropic { 16 } else { 1 },
            blit_layout,
            blit: None,
            readback: None,
            pending: Vec::new(),
            pending_present: false,
            resident: None,
            depths: Depths::default(),
            timing,
            device,
            queue,
            shader,
            layout,
            uniform_layout,
            texture_layout,
            pipelines: QuickMap::default(),
            textures: QuickMap::default(),
            texture_bytes: 0,
            uniform_buffer: None,
            vertex_buffer: None,
            ubytes: Vec::new(),
            vbytes: Vec::new(),
            seen: Vec::new(),
            meshes: Meshes::default(),
            kept: Kept::default(),
            lights: Lights::default(),
            index_buffer: None,
            indices: Vec::new(),
            belt: None,
            binds: QuickMap::default(),
            samplers: QuickMap::default(),
            white,
            target: None,
            frame: 0,
        };
        for key in usual(r.samples()) {
            r.pipeline(key);
        }
        r
    }

    /// Samples a pixel: several with antialiasing.
    fn samples(&self) -> u32 {
        if self.msaa && crate::render::antialias() {
            MSAA
        } else {
            1
        }
    }

    fn pipeline(&mut self, key: PipelineKey) -> &wgpu::RenderPipeline {
        let (device, shader, layout) = (&self.device, &self.shader, &self.layout);
        self.pipelines.entry(key).or_insert_with(|| {
            let constants = key.5.constants();
            let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x2, 4 => Float32x2, 5 => Float32, 6 => Float32, 7 => Float32x4];
            let of_mesh = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Unorm8x4, 4 => Float32x2, 5 => Float32x2, 6 => Float32x4, 7 => Float32, 8 => Uint16x4];
            let (entry, stride, attributes) = match (key.6, key.3) {
                (false, _) => ("vs", std::mem::size_of::<Vertex>(), &attrs[..]),
                (true, false) => ("vs_mesh", std::mem::size_of::<MeshVertex>(), &of_mesh[..]),
                (true, true) => ("vs_mesh_rim", std::mem::size_of::<MeshVertex>(), &of_mesh[..]),
            };
            let blend = key.0.map(|(s, d)| wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: blend_factor(s),
                    dst_factor: blend_factor(d),
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: blend_factor(s),
                    dst_factor: blend_factor(d),
                    operation: wgpu::BlendOperation::Add,
                },
            });
            let (compare, write) = match key.1 {
                Some((f, w)) => (compare_fn(f), w),
                None => (wgpu::CompareFunction::Always, false),
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("draw"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: stride as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(compare),
                    stencil: wgpu::StencilState::default(),
                    bias: if key.3 {
                        wgpu::DepthBiasState {
                            constant: 16,
                            slope_scale: 2.0,
                            clamp: 0.0,
                        }
                    } else if super::only_depth(key.0, key.1) {
                        wgpu::DepthBiasState {
                            constant: super::LIES_ON,
                            ..Default::default()
                        }
                    } else if key.1.is_some_and(super::lies_on) {
                        wgpu::DepthBiasState {
                            constant: -super::LIES_ON,
                            ..Default::default()
                        }
                    } else {
                        wgpu::DepthBiasState::default()
                    },
                }),
                multisample: wgpu::MultisampleState {
                    count: key.2,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some("fs"),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants: &constants,
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend,
                        write_mask: if key.4 {
                            wgpu::ColorWrites::ALL
                        } else {
                            wgpu::ColorWrites::COLOR
                        },
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        })
    }

    /// Work to hand to the GPU with the next `submit`.
    pub(crate) fn defer(&mut self, enc: wgpu::CommandEncoder) {
        self.pending.push(enc.finish());
    }

    /// Hand the work recorded to the GPU (one submit); the submit's index.
    pub fn submit(&mut self) -> Option<wgpu::SubmissionIndex> {
        if self.pending.is_empty() {
            return None;
        }
        let work = std::mem::take(&mut self.pending);
        let index = crate::gpu::gate::submit(|| self.queue.submit(work));
        if std::mem::take(&mut self.pending_present) {
            if let Some(t) = &mut self.timing {
                t.submitted();
            }
            self.shown_submitted(index.clone());
        }
        Some(index)
    }

    /// The pipeline that copies the target's pixels into its multisampled colour, as the first
    /// thing in the draws' pass (beside the depth, which it leaves).
    fn blit_pipeline(&mut self) -> &wgpu::RenderPipeline {
        let (device, blit_layout) = (&self.device, &self.blit_layout);
        self.blit.get_or_insert_with(|| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("blit"),
                source: wgpu::ShaderSource::Wgsl(BLIT.into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("blit"),
                bind_group_layouts: &[Some(blit_layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("blit"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: MSAA,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        })
    }

    /// `t` on the GPU with at most `mips` mipmaps: no more than are drawn from, as each is an upload of
    /// its own and takes about as long as a small texture itself.
    fn texture_view(&mut self, t: &Texture, mips: u8) -> wgpu::TextureView {
        let frame = self.frame;
        if let Some(v) = self.textures.get_mut(&(t.key, mips)) {
            v.1 = frame;
            return v.0.clone();
        }
        let keyed = t.key.2 & 1 != 0;
        let smaller = mipmaps(&t.rgba, (t.width, t.height), keyed, mips.into());
        let mut data: std::borrow::Cow<[u8]> = bytemuck::cast_slice(t.rgba.as_slice()).into();
        for m in &smaller {
            data.to_mut().extend_from_slice(bytemuck::cast_slice(m));
        }
        let view = self
            .device
            .create_texture_with_data(
                &self.queue,
                &wgpu::TextureDescriptor {
                    label: Some("game texture"),
                    size: wgpu::Extent3d {
                        width: t.width.max(1),
                        height: t.height.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1 + smaller.len() as u32,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                },
                wgpu::util::TextureDataOrder::LayerMajor,
                &data,
            )
            .create_view(&wgpu::TextureViewDescriptor::default());
        let bytes = data.len() as u64;
        self.texture_bytes += bytes;
        self.textures
            .insert((t.key, mips), (view.clone(), frame, bytes));
        view
    }

    /// Over the budget (`super::texture_budget`): the textures used longest ago dropped (not this frame's), with the
    /// bind groups that hold them, down to three quarters of it. A game's pages come again and
    /// again as the levels load them (and larger with smooth textures): kept by their count, they
    /// filled the memory of a GPU that shares it (the Switch's lost its device after some worlds).
    fn evict_textures(&mut self) {
        let budget = super::texture_budget();
        if self.texture_bytes <= budget {
            return;
        }
        let frame = self.frame;
        let mut old: Vec<(TextureKey, u64, u64)> = self
            .textures
            .iter()
            .filter(|(_, v)| v.1 < frame)
            .map(|(k, v)| (*k, v.1, v.2))
            .collect();
        old.sort_unstable_by_key(|e| e.1);
        let mut gone = std::collections::HashSet::new();
        for (key, _, bytes) in old {
            if self.texture_bytes <= budget / 4 * 3 {
                break;
            }
            self.textures.remove(&key);
            self.texture_bytes -= bytes;
            gone.insert(key);
        }
        super::dropped(gone.iter().map(|k| k.0));
        self.binds.retain(|k, _| {
            !k.iter()
                .any(|(t, s)| t.is_some_and(|t| gone.contains(&(t, s.3))))
        });
    }

    fn sampler(&mut self, key: SamplerKey) -> wgpu::Sampler {
        let (bilinear, clamp_u, clamp_v, mips) = key;
        let (device, anisotropy) = (&self.device, self.anisotropy);
        self.samplers
            .entry(key)
            .or_insert_with(|| {
                let mode = |c: bool| {
                    if c {
                        wgpu::AddressMode::ClampToEdge
                    } else {
                        wgpu::AddressMode::Repeat
                    }
                };
                let filter = if bilinear {
                    wgpu::FilterMode::Linear
                } else {
                    wgpu::FilterMode::Nearest
                };
                device.create_sampler(&wgpu::SamplerDescriptor {
                    label: Some("game sampler"),
                    address_mode_u: mode(clamp_u),
                    address_mode_v: mode(clamp_v),
                    mag_filter: filter,
                    min_filter: filter,
                    lod_max_clamp: f32::from(mips),
                    mipmap_filter: if mips > 0 {
                        wgpu::MipmapFilterMode::Linear
                    } else {
                        wgpu::MipmapFilterMode::Nearest
                    },
                    anisotropy_clamp: if mips > 0 { anisotropy } else { 1 },
                    ..Default::default()
                })
            })
            .clone()
    }

    /// Render `commands` over the target's pixels `rgba` (width × height RGBA8) and return the
    /// result.
    pub fn render(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        commands: &[Command],
    ) -> Vec<u8> {
        self.render_view(width, height, (width, height), rgba, commands)
    }

    /// [`render`](Self::render) into a `width` × `height` target that shows a screen of `view`
    /// pixels (the draws' coordinates): larger than it, the scene is drawn at that resolution.
    pub fn render_view(
        &mut self,
        width: u32,
        height: u32,
        view: (u32, u32),
        rgba: &[u8],
        commands: &[Command],
    ) -> Vec<u8> {
        let mut out = self
            .render_inner(width, height, view, Some(rgba), commands, (true, false))
            .unwrap_or_else(|| rgba.to_vec());
        let started = std::time::Instant::now();
        let samples = self.target.as_ref().map_or(1, |t| t.samples);
        fill_edges(
            &mut out,
            (width, height),
            (
                super::guest::strip(width, view.0, samples),
                super::guest::strip(height, view.1, samples),
            ),
        );
        super::LAST_RENDER.lock().expect("render times")[3] = started.elapsed().as_nanos() as u64;
        out
    }

    /// Draw `commands` into the target (`width` × `height`, showing a screen of `view`): over
    /// `background` uploaded first, or over what the target holds; the result read back when
    /// `read` asks (else it stays on the GPU: `None`). `ends`: they are the last of a frame.
    pub(crate) fn render_inner(
        &mut self,
        width: u32,
        height: u32,
        view: (u32, u32),
        background: Option<&[u8]>,
        commands: &[Command],
        (read, ends): (bool, bool),
    ) -> Option<Vec<u8>> {
        let started = std::time::Instant::now();
        // Drawn over whole first (`covers`), or uploaded: what the target holds is not needed.
        self.settle(background.is_none() && !super::covers(commands, view));
        // A picture cleared first begins so; what comes is the rest.
        let start = super::cleared(commands, view);
        let commands = &commands[start.map_or(0, |s| s.commands)..];
        // What is recorded before goes first: the queue's writes below (the kept uniform and
        // vertex buffers, textures) come before everything in the submit they go with.
        self.submit();
        self.frame += 1;
        let samples = self.samples();
        if self
            .target
            .as_ref()
            .is_none_or(|t| (t.width, t.height, t.samples) != (width, height, samples))
        {
            let mk = |label, format, usage, samples| {
                self.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage,
                    view_formats: &[],
                })
            };
            let color = mk(
                "target",
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_DST
                    | wgpu::TextureUsages::COPY_SRC,
                1,
            );
            let depth = mk(
                "depth",
                wgpu::TextureFormat::Depth32Float,
                wgpu::TextureUsages::RENDER_ATTACHMENT,
                samples,
            );
            let msaa = (samples > 1).then(|| {
                mk(
                    "multisampled target",
                    wgpu::TextureFormat::Rgba8Unorm,
                    wgpu::TextureUsages::RENDER_ATTACHMENT,
                    samples,
                )
            });
            let spare = (samples > 1).then(|| {
                mk(
                    "target",
                    wgpu::TextureFormat::Rgba8Unorm,
                    wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_DST
                        | wgpu::TextureUsages::COPY_SRC,
                    1,
                )
            });
            self.target = Some(Target {
                width,
                height,
                samples,
                color,
                depth,
                msaa,
                spare,
            });
        }
        let (color, depth, msaa, spare) = {
            let t = self.target.as_ref().expect("target");
            (
                t.color.clone(),
                t.depth.clone(),
                t.msaa.clone(),
                t.spare.clone(),
            )
        };
        if let Some(rgba) = background {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &color,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
        let msaa_view = msaa
            .as_ref()
            .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()));
        // Multisampled, the samples are resolved into the spare colour, which then becomes the
        // target's: the copy into the samples, the draws and the resolve are one pass (on a GPU
        // that draws in tiles the samples then never leave the chip; as separate passes they went
        // through memory three times, a frame's worth of bandwidth at a tablet's resolution).
        let resolve_view = spare
            .as_ref()
            .map(|t| t.create_view(&wgpu::TextureViewDescriptor::default()));

        // (Kept between frames: they are megabytes.)
        let mut ubytes = std::mem::take(&mut self.ubytes);
        let mut vbytes = std::mem::take(&mut self.vbytes);
        let mut indices = std::mem::take(&mut self.indices);
        ubytes.clear();
        vbytes.clear();
        indices.clear();
        let anisotropic = crate::render::anisotropic();
        let scaled = (width, height) != view;
        if self.lights.begin(self.frame) {
            // (Those on the GPU say where their light maps were.)
            self.meshes.forget();
            self.kept.forget();
        }
        self.kept.take(scaled, anisotropic);
        // Those whose mesh is not on the GPU yet, or whose light map has no place so far.
        let (device, queue, frame) = (&self.device, &self.queue, self.frame);
        loop {
            let lights = &mut self.lights;
            let open = self
                .kept
                .unsettled(commands, |d| lights.place(device, queue, d));
            if open.is_empty() {
                break;
            }
            let new = open.iter().filter_map(|n| self.kept.mesh(*n));
            let moved = self.meshes.place(device, queue, new, frame);
            if moved {
                // All of the others are elsewhere too.
                self.kept.forget();
                continue;
            }
            self.kept.settle(&open, &self.meshes);
            break;
        }
        if frame.is_multiple_of(64) {
            // (So that they count as drawn lately.)
            let numbers = commands.iter().filter_map(|c| match c {
                Command::Kept(n) => self.kept.mesh(*n),
                _ => None,
            });
            numbers.for_each(|(mesh, lit)| self.meshes.drawn(mesh, lit, frame));
        }
        let kept = std::mem::take(&mut self.kept);
        let mut made = Made {
            runs: Vec::new(),
            steps: Vec::new(),
            passes: vec![0],
            draws: 0,
        };
        // Uniforms of every draw in one buffer, 256 bytes apart.
        let mut uniform = |d: &Draw, eye: Option<&Eye>| {
            let u = uniforms(d, eye, (width, height), view);
            ubytes.resize(ubytes.len().next_multiple_of(256), 0);
            let at = ubytes.len() as u32;
            ubytes.extend_from_slice(bytemuck::bytes_of(&u));
            at
        };
        // Draws one after the other in the same state are one draw to the GPU: a game draws its
        // world a few triangles at a time. Those of meshes, being numbers in one buffer, need not even
        // be one after the other (`Groups`).
        let mut groups = Groups::default();
        let mut eye: Option<&Eye> = None;
        let mut own: Option<(Asked, u32)> = None;
        let mut joins_last = false;
        for c in commands {
            match c {
                Command::Eye(e) => {
                    eye = Some(e);
                    groups.another_eye();
                }
                Command::ClearDepth(_) => {
                    groups.end(&kept, &mut made, &mut indices);
                    made.passes.push(0);
                    joins_last = false;
                }
                Command::Kept(n) => {
                    if groups.add((&kept, *n), &mut made, &mut indices, |d| uniform(d, eye)) {
                        joins_last = false;
                        made.count();
                    }
                }
                Command::Draw(d) => {
                    groups.end(&kept, &mut made, &mut indices);
                    let asked = Asked::of(d);
                    let same_uniforms = own.as_ref().is_some_and(|o| o.0 == asked);
                    if !same_uniforms {
                        own = Some((asked, uniform(d, None)));
                    }
                    let uniforms = own.as_ref().map_or(0, |o| o.1);
                    let (special, mips) = (Special::of(d, scaled), mips_of(d, anisotropic));
                    let bound = bound(d, &None);
                    let last = made.runs.last_mut().filter(|r| {
                        let alike = Special {
                            boxed: r.special.boxed,
                            ..special
                        };
                        joins_last
                            && same_uniforms
                            && r.mips == mips
                            && r.special == alike
                            && r.bound == bound
                            && joins(r.first, d)
                    });
                    match last {
                        Some(r) => {
                            r.special.boxed |= special.boxed;
                            r.all.push(d);
                        }
                        None => {
                            let run = made.runs.len();
                            made.runs.push(Run {
                                first: d,
                                all: vec![d],
                                mips,
                                special,
                                bound,
                                uniforms,
                                mesh: false,
                            });
                            for rim in [false, true] {
                                made.steps.push(Step {
                                    before: made.draws,
                                    run,
                                    rim,
                                    range: 0..0,
                                });
                            }
                        }
                    }
                    joins_last = true;
                    made.count();
                }
            }
        }
        groups.end(&kept, &mut made, &mut indices);
        let Made {
            runs,
            mut steps,
            passes,
            ..
        } = made;
        // The vertices of the draws that are not meshes: each run's own, then its rims'.
        let here = |v: &Vec<u8>| (v.len() / std::mem::size_of::<Vertex>()) as u32;
        for s in &mut steps {
            let r = &runs[s.run];
            if r.mesh {
                continue;
            }
            let start = here(&vbytes);
            if !s.rim {
                for t in r.all.iter().flat_map(|d| d.vertices.as_chunks::<3>().0) {
                    if seen(t, view) {
                        vbytes.extend_from_slice(bytemuck::cast_slice(t));
                    }
                }
                // (For the rims' step, which comes next.)
                let size = std::mem::size_of::<Vertex>();
                self.seen.clear();
                if has_rims(r.first) {
                    self.seen
                        .extend_from_slice(bytemuck::cast_slice(&vbytes[start as usize * size..]));
                }
            } else if has_rims(r.first) {
                // Opaque 3D gets rims that close the gaps between meshes (`super::rims`), after all
                // of the run: which of two opaque surfaces shows is the depth test's decision, not
                // the order's.
                super::add_rims(&self.seen, 0.5, &mut |t| {
                    vbytes.extend_from_slice(bytemuck::cast_slice(t));
                });
            }
            s.range = start..here(&vbytes);
        }
        steps.retain(|s| !s.range.is_empty());
        if ubytes.is_empty() {
            ubytes.resize(256, 0);
        }
        if vbytes.is_empty() {
            vbytes.resize(std::mem::size_of::<Vertex>(), 0);
        }
        // Into the kept buffers (larger ones when these are too small).
        let grow = |have: Option<u64>, need: usize| -> Option<u64> {
            let need = (need as u64).next_power_of_two().max(4096);
            have.is_none_or(|h| h < need).then_some(need)
        };
        if let Some(size) = grow(
            self.uniform_buffer.as_ref().map(|u| u.0.size()),
            ubytes.len(),
        ) {
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("uniforms"),
                size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("uniforms"),
                layout: &self.uniform_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &buffer,
                        offset: 0,
                        size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                    }),
                }],
            });
            self.uniform_buffer = Some((buffer, bind));
        }
        if let Some(size) = grow(
            self.vertex_buffer.as_ref().map(wgpu::Buffer::size),
            vbytes.len(),
        ) {
            self.vertex_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("vertices"),
                size,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        if let Some(size) = grow(
            self.index_buffer.as_ref().map(wgpu::Buffer::size),
            4 * indices.len(),
        ) {
            self.index_buffer = Some(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("indices"),
                size,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }));
        }
        let ibuf = self.index_buffer.clone().expect("made above");
        let ibytes: &[u8] = bytemuck::cast_slice(&indices);
        let (ubuf, ubind) = self.uniform_buffer.clone().expect("made above");
        let vbuf = self.vertex_buffer.clone().expect("made above");
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        // Written into a buffer of the belt, copied from there before the draws.
        let need = (ubytes.len() + vbytes.len() + ibytes.len() + 256) as u64;
        if self.belt.as_ref().is_none_or(|b| b.1 < need) {
            let size = need.next_power_of_two().max(1 << 18);
            let belt = wgpu::util::StagingBelt::new(self.device.clone(), size);
            self.belt = Some((belt, size));
        }
        let belt = &mut self.belt.as_mut().expect("made above").0;
        for (buffer, bytes) in [(&ubuf, &ubytes[..]), (&vbuf, &vbytes[..]), (&ibuf, ibytes)] {
            if let Some(size) = wgpu::BufferSize::new(bytes.len() as u64) {
                belt.write_buffer(&mut enc, buffer, 0, size)
                    .copy_from_slice(bytes);
            }
        }
        belt.finish_and_recall_on_submit(&enc);
        self.ubytes = ubytes;
        self.vbytes = vbytes;
        self.indices = indices;
        // Per run: its pipeline and texture bind group (made before the pass borrows them).
        let mut per_run: Vec<Option<(PipelineKey, wgpu::BindGroup)>> = Vec::new();
        per_run.resize_with(runs.len(), || None);
        for s in &steps {
            if let Some((key, _)) = &per_run[s.run] {
                let key = (key.0, key.1, key.2, s.rim, key.4, key.5, key.6);
                self.pipeline(key);
                continue;
            }
            let r = &runs[s.run];
            let d = r.first;
            let key: PipelineKey = (
                d.blend,
                d.depth,
                samples,
                false,
                d.target_alpha,
                r.special,
                r.mesh,
            );
            self.pipeline((key.0, key.1, key.2, s.rim, key.4, key.5, key.6));
            let bkey: BindKey = r.bound.map(|b| match b {
                Some((key, bilinear, clamp)) => {
                    // (A page of light maps has none.)
                    let mips = bilinear && key.0 != PAGE;
                    let mips = if mips { r.mips } else { 0 };
                    (Some(key), (bilinear, clamp.0, clamp.1, mips))
                }
                None => (None, (false, false, false, 0)),
            });
            let frame = self.frame;
            let bind = match self.binds.get_mut(&bkey) {
                Some(b) => {
                    b.1 = frame;
                    b.0.clone()
                }
                None => {
                    let mut views = Vec::new();
                    let mut samplers = Vec::new();
                    for (t, (key, sampler)) in d.textures.iter().zip(bkey) {
                        let page = key.filter(|k| k.0 == PAGE);
                        views.push(match (t, page) {
                            (_, Some((_, n, _))) => self.lights.pages[n as usize].view.clone(),
                            (Some(t), _) => self.texture_view(t, sampler.3),
                            (None, _) => self.white.clone(),
                        });
                        samplers.push(self.sampler(sampler));
                    }
                    let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("textures"),
                        layout: &self.texture_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&views[0]),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&samplers[0]),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: wgpu::BindingResource::TextureView(&views[1]),
                            },
                            wgpu::BindGroupEntry {
                                binding: 3,
                                resource: wgpu::BindingResource::Sampler(&samplers[1]),
                            },
                        ],
                    });
                    if self.binds.len() > 2048 {
                        // Drop what was not used for a while (as the textures).
                        self.binds.retain(|_, b| frame.saturating_sub(b.1) < 600);
                    }
                    self.binds.insert(bkey, (bind.clone(), frame));
                    bind
                }
            };
            // Its textures stay in use (they are dropped by age).
            for t in d.textures.iter().flatten() {
                if let Some(v) = self
                    .textures
                    .get_mut(&(t.key, if t.bilinear { r.mips } else { 0 }))
                {
                    v.1 = frame;
                }
            }
            per_run[s.run] = Some((key, bind));
        }
        // (Not before: one that a later run draws with would go first, and be uploaded again.)
        self.evict_textures();
        // Multisampled: the target's pixels into every sample first, in the first pass.
        let blit = msaa_view.as_ref().map(|_| {
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("blit"),
                layout: &self.blit_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&color_view),
                }],
            });
            (self.blit_pipeline().clone(), bind)
        });
        let mut work = super::timing::Work::default();
        let mut first = true;
        // Drawn over whole first (`covers`): what the target and its depth held is not loaded
        // (on a GPU that draws in tiles, reading them in is much of a frame's work), nor copied
        // into the samples.
        let fresh = start.is_some() || super::covers(commands, view);
        let [r, g, b, a] = start.map_or([0.0, 0.0, 0.0, 1.0], |s| s.colour.map(f64::from));
        let begins = wgpu::Color { r, g, b, a };
        let blit = blit.filter(|_| !fresh);
        // A render pass per run of draws between depth clears: `k` steps and `drawn` draws done.
        let mut k = 0;
        let (mut drawn, mut passed) = (0, 0);
        let mut i = 0;
        let mut depth_load = match start {
            Some(s) => s.depth.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
            None if fresh => wgpu::LoadOp::Clear(1.0),
            None => wgpu::LoadOp::Load,
        };
        let had = self
            .depths
            .begin(matches!(depth_load, wgpu::LoadOp::Clear(_)));
        if !had && matches!(depth_load, wgpu::LoadOp::Load) {
            // (Nothing there is nearer than the farthest.)
            depth_load = wgpu::LoadOp::Clear(1.0);
        }
        while i <= commands.len() {
            let run_end = commands[i..]
                .iter()
                .position(|c| matches!(c, Command::ClearDepth(_)))
                .map_or(commands.len(), |p| i + p);
            let n = passes.get(passed).copied().unwrap_or(0);
            passed += 1;
            let due = first && start.is_some();
            if n > 0 || due || matches!(depth_load, wgpu::LoadOp::Clear(_)) {
                // The samples are kept for a later pass of this batch, else only resolved.
                let last = run_end == commands.len();
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("draws"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: msaa_view.as_ref().unwrap_or(&color_view),
                        depth_slice: None,
                        resolve_target: resolve_view.as_ref(),
                        ops: wgpu::Operations {
                            load: if first && (fresh || blit.is_some()) {
                                wgpu::LoadOp::Clear(begins)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: if last && msaa_view.is_some() {
                                wgpu::StoreOp::Discard
                            } else {
                                wgpu::StoreOp::Store
                            },
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: depth_load,
                            store: if !last || self.depths.keep(ends) {
                                wgpu::StoreOp::Store
                            } else {
                                wgpu::StoreOp::Discard
                            },
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: self.timing.as_mut().and_then(|t| t.pass("draws")),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                if let Some((pipeline, bind)) = blit.as_ref().filter(|_| first) {
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, bind, &[]);
                    pass.draw(0..3, 0..1);
                }
                first = false;
                pass.set_index_buffer(ibuf.slice(..), wgpu::IndexFormat::Uint32);
                let mut of_meshes = None;
                drawn += n;
                // Only what changes from one draw to the next is set.
                let (mut pipeline, mut uniforms, mut textures) = (None, None, None);
                while let Some(s) = steps.get(k).filter(|s| s.before < drawn) {
                    let r = &runs[s.run];
                    let Some((key, bind)) = &per_run[s.run] else {
                        continue;
                    };
                    if uniforms.replace(r.uniforms) != Some(r.uniforms) {
                        pass.set_bind_group(0, &ubind, &[r.uniforms]);
                    }
                    if textures.replace(bind) != Some(bind) {
                        pass.set_bind_group(1, bind, &[]);
                        work.textures += 1;
                    }
                    if of_meshes.replace(r.mesh) != Some(r.mesh) {
                        let meshes = self.meshes.buffer.as_ref().filter(|_| r.mesh);
                        pass.set_vertex_buffer(0, meshes.unwrap_or(&vbuf).slice(..));
                    }
                    let key = (key.0, key.1, key.2, s.rim, key.4, key.5, key.6);
                    if pipeline.replace(key) != Some(key) {
                        pass.set_pipeline(&self.pipelines[&key]);
                        work.pipelines += 1;
                    }
                    work.draws += 1;
                    if r.mesh {
                        work.kept += s.range.len() as u64;
                        pass.draw_indexed(s.range.clone(), 0, 0..1);
                    } else {
                        work.sent += s.range.len() as u64;
                        pass.draw(s.range.clone(), 0..1);
                    }
                    k += 1;
                }
            }
            match commands.get(run_end) {
                Some(Command::ClearDepth(z)) => depth_load = wgpu::LoadOp::Clear(*z),
                _ => break,
            }
            i = run_end + 1;
        }
        drop((runs, per_run));
        self.kept = kept;
        if let Some(t) = &mut self.timing {
            work.bytes = need;
            t.work(work);
        }
        // Resolved into the spare colour: that is the target's now, the old one the spare.
        let color = match (&spare, first) {
            (Some(spare), false) => {
                if let Some(t) = self.target.as_mut() {
                    t.spare = Some(std::mem::replace(&mut t.color, spare.clone()));
                }
                spare.clone()
            }
            _ => color,
        };
        if !read {
            let prepared = started.elapsed();
            self.defer(enc);
            *super::LAST_RENDER.lock().expect("render times") =
                [prepared.as_nanos() as u64, 0, 0, 0];
            return None;
        }
        // Read the result back, rows padded to 256 bytes.
        let row = (4 * width).div_ceil(256) * 256;
        let size = u64::from(row * height);
        if self.readback.as_ref().is_none_or(|(s, _)| *s != size) {
            let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            self.readback = Some((size, buffer));
        }
        let out = self.readback.as_ref().expect("readback").1.clone();
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &color,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &out,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let prepared = started.elapsed();
        crate::gpu::gate::submit(|| self.queue.submit([enc.finish()]));
        let slice = out.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
        let waited = started.elapsed();
        let Ok(data) = slice.get_mapped_range() else {
            return None;
        };
        let result = if row == 4 * width {
            data[..(row * height) as usize].to_vec()
        } else {
            let mut result = Vec::with_capacity((4 * width * height) as usize);
            for y in 0..height as usize {
                result.extend_from_slice(
                    &data[y * row as usize..y * row as usize + 4 * width as usize],
                );
            }
            result
        };
        drop(data);
        out.unmap();
        let unpacked = started.elapsed();
        *super::LAST_RENDER.lock().expect("render times") = [
            prepared.as_nanos() as u64,
            (waited - prepared).as_nanos() as u64,
            (unpacked - waited).as_nanos() as u64,
            0,
        ];
        Some(result)
    }
}

/// The meshes on the GPU, in one buffer: which of its vertices are whose, and the frame each was last
/// drawn in.
#[derive(Default)]
struct Meshes {
    buffer: Option<wgpu::Buffer>,
    /// By their number and the light map they have from a page.
    held: QuickMap<(u64, LightKey), (std::ops::Range<u32>, u64)>,
    /// How many vertices are in it.
    used: u32,
}

impl Meshes {
    const VERTEX: u64 = std::mem::size_of::<MeshVertex>() as u64;
    /// Room for so many at first.
    const LEAST: u32 = 1 << 16;
    /// When there is no room those not drawn for so many frames go.
    const LATELY: u64 = 600;

    /// Sees to it that `meshes`, drawn in `frame`, are there; whether others had to move for it.
    fn place<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        meshes: impl Iterator<Item = (&'a Placed, Option<Lit>)>,
        frame: u64,
    ) -> bool {
        let mut new: Vec<MeshVertex> = Vec::new();
        for (m, lit) in meshes {
            let start = self.used + new.len() as u32;
            let held = self.held.entry((m.id, key(lit))).or_insert_with(|| {
                let m = &m.mesh;
                match lit {
                    Some(l) => new.extend(m.vertices.iter().map(|v| l.on_page(*v))),
                    None => new.extend_from_slice(&m.vertices),
                }
                (start..start + m.vertices.len() as u32, frame)
            });
            held.1 = frame;
        }
        if new.is_empty() {
            return false;
        }
        let all = self.used + new.len() as u32;
        let room = self.buffer.as_ref().map_or(0, |b| b.size() / Self::VERTEX);
        let moved = u64::from(all) > room;
        if moved {
            self.make_room(device, queue, new.len() as u32, frame);
        }
        if let Some(buffer) = &self.buffer {
            let at = u64::from(self.used) * Self::VERTEX;
            queue.write_buffer(buffer, at, bytemuck::cast_slice(&new));
        }
        self.used += new.len() as u32;
        moved
    }

    /// `mesh` is drawn in `frame`.
    fn drawn(&mut self, mesh: &Placed, lit: Option<Lit>, frame: u64) {
        if let Some(held) = self.held.get_mut(&(mesh.id, key(lit))) {
            held.1 = frame;
        }
    }

    /// Another buffer, with those of this one drawn lately and room for `new` vertices more: the
    /// meshes that are `held` already but not in the buffer yet are to come there.
    fn make_room(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, new: u32, frame: u64) {
        let used = self.used;
        self.held
            .retain(|_, (at, last)| at.start >= used || *last + Self::LATELY >= frame);
        let there = self.held.values().filter(|(at, _)| at.start < used);
        let kept: u32 = there.map(|(at, _)| at.len() as u32).sum();
        let room = (2 * (kept + new)).max(Self::LEAST).next_power_of_two();
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("meshes"),
            size: u64::from(room) * Self::VERTEX,
            usage: wgpu::BufferUsages::VERTEX
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let mut to = 0;
        for (at, _) in self.held.values_mut() {
            if at.start >= used {
                // (After those kept, as they are after those there now.)
                *at = at.start - used + kept..at.end - used + kept;
                continue;
            }
            let n = at.len() as u32;
            if let Some(old) = &self.buffer {
                let bytes = |v: u32| u64::from(v) * Self::VERTEX;
                enc.copy_buffer_to_buffer(old, bytes(at.start), &buffer, bytes(to), bytes(n));
            }
            *at = to..to + n;
            to += n;
        }
        crate::gpu::gate::submit(|| queue.submit([enc.finish()]));
        self.buffer = Some(buffer);
        self.used = kept;
    }

    /// Which vertices are `mesh`'s, with this light map.
    fn vertices(&self, mesh: &Placed, lit: Option<Lit>) -> std::ops::Range<u32> {
        let held = self.held.get(&(mesh.id, key(lit)));
        held.map_or(0..0, |h| h.0.clone())
    }

    /// All have to come anew.
    fn forget(&mut self) {
        self.held.clear();
        self.used = 0;
    }
}

/// `Texture::key` of a light map (0 for none).
type LightKey = (u32, u32, u32);

fn key(lit: Option<Lit>) -> LightKey {
    lit.map_or((0, 0, 0), |l| l.key)
}

/// What a draw's textures are bound as: their key, whether bilinear, clamped in u and v.
type Bound = [Option<((u32, u32, u32), bool, (bool, bool))>; 2];

/// The first of the key a page of light maps is bound as, the second its number. (The HLE's surfaces
/// have none such, its textures of one colour `u32::MAX`.)
const PAGE: u32 = u32::MAX - 1;

fn bound(d: &Draw, lit: &Option<Lit>) -> Bound {
    [0, 1].map(|i| match lit {
        Some(l) if l.stage == i => Some(((PAGE, l.page, 0), true, (true, true))),
        _ => d.textures[i].as_ref().map(|t| (t.key, t.bilinear, t.clamp)),
    })
}

/// Light maps, many to a page. The Sting has one for nearly each wall and floor, of 16 by 16 texels
/// mostly, and each as a texture of its own kept the draws apart: of 588 states a view was drawn in
/// 139 were left without them.
#[derive(Default)]
struct Lights {
    pages: Vec<Page>,
    /// Where each is.
    at: QuickMap<LightKey, Lit>,
    /// Those not on a page yet: the last frame, and how many they were seen in. (One that changes all
    /// the time would fill the pages.)
    young: QuickMap<LightKey, (u64, u32)>,
    frame: u64,
    /// There was no room in this frame.
    full: bool,
}

struct Page {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// Rows of light maps: their top, their height, how far they are filled.
    rows: Vec<(u32, u32, u32)>,
    /// Below the last row.
    bottom: u32,
}

/// A draw's light map on a page.
#[derive(Clone, Copy)]
struct Lit {
    key: LightKey,
    /// Which of the draw's textures it is.
    stage: usize,
    page: u32,
    /// x, y, width, height in texels.
    place: [u32; 4],
}

impl Lit {
    /// The vertex with its second coordinates on the page, and the light map's outermost texels'
    /// middles, in halves of a texel (`SHADER`: beyond them it is clamped, as by itself).
    fn on_page(&self, mut v: MeshVertex) -> MeshVertex {
        let [x, y, w, h] = self.place;
        let on = |u: f32, from: u32, n: u32| (from as f32 + u * n as f32) / Lights::SIDE as f32;
        v.uv1 = [on(v.uv1[0], x, w), on(v.uv1[1], y, h)];
        v.light = [2 * x + 1, 2 * y + 1, 2 * (x + w) - 1, 2 * (y + h) - 1].map(|n| n as u16);
        v
    }
}

impl Lights {
    /// A page's width and height.
    const SIDE: u32 = 2048;
    const PAGES: usize = 2;
    /// No larger ones.
    const MOST: u32 = 64;
    const STILL: u32 = 8;

    /// A frame begins; whether all the pages were full and are empty again.
    fn begin(&mut self, frame: u64) -> bool {
        self.frame = frame;
        if self.young.len() > 20_000 {
            self.young.clear();
        }
        let full = std::mem::take(&mut self.full);
        if full {
            self.at.clear();
            for p in &mut self.pages {
                p.rows.clear();
                p.bottom = 0;
            }
        }
        full
    }

    /// Where the light map of `d` is, a mesh: the texture the second coordinates are for. Put there
    /// now, if it was seen in some frames. And whether that stays so: not while it has yet to come.
    fn place(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        d: &Draw,
    ) -> (Option<Lit>, bool) {
        let Some(stage) = Self::stage(d) else {
            return (None, true);
        };
        let lit = self.placed(device, queue, d, stage);
        (lit, lit.is_some())
    }

    /// Which of its textures is a light map that can be on a page.
    fn stage(d: &Draw) -> Option<usize> {
        let stage = d.stages.iter().position(|s| s.coords == 1)?;
        let others = d.stages.iter().filter(|s| s.coords == 1).count();
        let t = d.textures[stage].as_ref()?;
        let fits = others == 1
            && t.bilinear
            && t.clamp == (true, true)
            && (1..=Self::MOST).contains(&t.width)
            && (1..=Self::MOST).contains(&t.height);
        fits.then_some(stage)
    }

    fn placed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        d: &Draw,
        stage: usize,
    ) -> Option<Lit> {
        let t = d.textures[stage].as_ref()?;
        if let Some(l) = self.at.get(&t.key) {
            return Some(Lit { stage, ..*l });
        }
        let (last, times) = self.young.entry(t.key).or_insert((self.frame, 1));
        if *last != self.frame {
            (*last, *times) = (self.frame, *times + 1);
        }
        if *times < Self::STILL || self.full {
            return None;
        }
        let Some((page, x, y)) = self.room(device, t.width, t.height) else {
            self.full = true;
            return None;
        };
        self.young.remove(&t.key);
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.pages[page].texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&t.rgba),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * t.width),
                rows_per_image: Some(t.height),
            },
            wgpu::Extent3d {
                width: t.width,
                height: t.height,
                depth_or_array_layers: 1,
            },
        );
        let lit = Lit {
            key: t.key,
            stage,
            page: page as u32,
            place: [x, y, t.width, t.height],
        };
        self.at.insert(t.key, lit);
        Some(lit)
    }

    /// Room for one more: the page and where.
    fn room(&mut self, device: &wgpu::Device, w: u32, h: u32) -> Option<(usize, u32, u32)> {
        for (i, p) in self.pages.iter_mut().enumerate() {
            if let Some((x, y)) = p.room(w, h) {
                return Some((i, x, y));
            }
        }
        if self.pages.len() >= Self::PAGES {
            return None;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("light maps"),
            size: wgpu::Extent3d {
                width: Self::SIDE,
                height: Self::SIDE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.pages.push(Page {
            texture,
            view,
            rows: Vec::new(),
            bottom: 0,
        });
        let i = self.pages.len() - 1;
        let (x, y) = self.pages[i].room(w, h)?;
        Some((i, x, y))
    }
}

impl Page {
    /// Room in a row as high as it is, or a new one.
    fn room(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        let h = h.next_power_of_two();
        let row = self
            .rows
            .iter_mut()
            .find(|r| r.1 == h && r.2 + w <= Lights::SIDE);
        if let Some(r) = row {
            r.2 += w;
            return Some((r.2 - w, r.0));
        }
        if self.bottom + h > Lights::SIDE {
            return None;
        }
        self.rows.push((self.bottom, h, w));
        self.bottom += h;
        Some((0, self.bottom - h))
    }
}

/// Draws that are one to the GPU: of those on the screen already some that come one after the other,
/// of meshes all in the same state.
struct Run<'a> {
    /// One of them, for what is the same of all.
    first: &'a Draw,
    /// Them, but for meshes.
    all: Vec<&'a Draw>,
    mips: u8,
    /// The shader's constants (`boxed` if any of the draws is).
    special: Special,
    bound: Bound,
    /// Their uniforms' offset.
    uniforms: u32,
    /// Of meshes: what is drawn are indices.
    mesh: bool,
}

/// One draw call, in the state of a run.
struct Step {
    /// The draw it belongs with: before the first depth clear after it.
    before: usize,
    run: usize,
    rim: bool,
    /// Of vertices, for meshes of indices.
    range: std::ops::Range<u32>,
}

/// What a batch has become so far.
struct Made<'a> {
    runs: Vec<Run<'a>>,
    steps: Vec<Step>,
    /// How many draws there are, and before, between and after its depth clears.
    draws: usize,
    passes: Vec<usize>,
}

impl Made<'_> {
    fn count(&mut self) {
        self.draws += 1;
        *self.passes.last_mut().expect("one at least") += 1;
    }
}

/// All that makes two meshes' draws one, but for the eye.
type State = (
    Asked,
    Bound,
    Special,
    u8,
    Option<(u32, u32)>,
    Option<(u32, bool)>,
    bool,
);

/// A draw handed over (`super::kept`) and what was worked out for it, for all frames until something
/// it goes by changes.
struct KeptDraw {
    draw: Box<Draw>,
    lit: Option<Lit>,
    /// Its vertices in the meshes' buffer.
    range: std::ops::Range<u32>,
    /// Whether it gets rims, and which of them do: the first of them here, as there are mostly no
    /// more, and a frame goes through thousands.
    rimmed: bool,
    rims: std::ops::Range<u32>,
    more_rims: Vec<std::ops::Range<u32>>,
    /// Its state's number.
    state: u32,
    boxed: bool,
    /// It can be drawn in any order with others that are so too (`nearest`).
    nearest: bool,
    /// `Kept::valid` as this was worked out.
    valid: u32,
    /// There is nothing to come: its light map has its place, or has none.
    settled: bool,
}

/// The draws that come again, by their number: a frame goes through some thousand of them.
#[derive(Default)]
struct Kept {
    all: Vec<Option<KeptDraw>>,
    states: QuickMap<State, u32>,
    by_number: Vec<State>,
    /// Another one when all has to be worked out anew.
    valid: u32,
    /// For these: whether the picture is larger than the screen, and the filter.
    of: (bool, bool),
}

impl Kept {
    const STATES: usize = 4096;

    /// What was worked out does not hold any more.
    fn forget(&mut self) {
        self.valid = self.valid.wrapping_add(1);
        if self.by_number.len() > Self::STATES {
            self.states.clear();
            self.by_number.clear();
        }
    }

    /// The draws handed over since the last batch, and those nobody has any more let go.
    fn take(&mut self, scaled: bool, anisotropic: bool) {
        if self.of != (scaled, anisotropic) || self.by_number.len() > Self::STATES {
            self.of = (scaled, anisotropic);
            self.forget();
        }
        for n in super::kept::gone() {
            if let Some(k) = self.all.get_mut(n as usize) {
                *k = None;
            }
        }
        for (n, draw) in super::kept::take() {
            let n = n as usize;
            if self.all.len() <= n {
                self.all.resize_with(n + 1, || None);
            }
            self.all[n] = Some(KeptDraw {
                draw,
                lit: None,
                range: 0..0,
                rimmed: false,
                rims: 0..0,
                more_rims: Vec::new(),
                state: 0,
                boxed: false,
                nearest: false,
                valid: self.valid.wrapping_sub(1),
                settled: false,
            });
        }
    }

    /// The numbers in `commands` with something to be worked out; `lit` says where a draw's light map
    /// is, and whether that is all there is to come.
    fn unsettled(
        &mut self,
        commands: &[Command],
        mut lit: impl FnMut(&Draw) -> (Option<Lit>, bool),
    ) -> Vec<u32> {
        let mut out = Vec::new();
        for c in commands {
            let Command::Kept(n) = c else { continue };
            let Some(Some(k)) = self.all.get_mut(*n as usize) else {
                continue;
            };
            if !k.settled || k.valid != self.valid {
                (k.lit, k.settled) = lit(&k.draw);
                out.push(*n);
            }
        }
        out
    }

    /// A draw's mesh and light map.
    fn mesh(&self, n: u32) -> Option<(&Placed, Option<Lit>)> {
        let k = self.all.get(n as usize)?.as_ref()?;
        Some((k.draw.mesh.as_ref()?, k.lit))
    }

    /// Their meshes are in the buffer now.
    fn settle(&mut self, open: &[u32], meshes: &Meshes) {
        let (scaled, anisotropic) = self.of;
        for n in open {
            let Some(Some(k)) = self.all.get_mut(*n as usize) else {
                continue;
            };
            let d = &*k.draw;
            let special = Special::of(d, scaled);
            let state = (
                Asked::of(d),
                bound(d, &k.lit),
                Special {
                    boxed: false,
                    ..special
                },
                mips_of(d, anisotropic),
                d.blend,
                d.depth,
                d.target_alpha,
            );
            k.state = *self.states.entry(state).or_insert_with(|| {
                self.by_number.push(state);
                self.by_number.len() as u32 - 1
            });
            k.boxed = special.boxed;
            k.nearest = nearest(d);
            k.range = d.mesh.as_ref().map_or(0..0, |m| meshes.vertices(m, k.lit));
            k.rimmed = has_rims(d);
            let open = d.mesh.iter().flat_map(|m| &m.mesh.open);
            let mut open = open
                .filter(|_| k.rimmed && !k.range.is_empty())
                .map(|r| k.range.start + r.start..k.range.start + r.end);
            k.rims = open.next().unwrap_or(0..0);
            k.more_rims = open.collect();
            k.valid = self.valid;
        }
    }
}

/// Meshes are drawn by their state, not in the game's order: of opaque ones that keep the nearest the
/// depth test decides what shows, so all between two other draws go together, those in the same state
/// as one and their rims after them (from a mesh's pipeline to the rims' and back costs a driver more
/// than the triangles). Those that blend are one only if they come one after the other.
#[derive(Default)]
struct Groups {
    open: Vec<Group>,
    /// The meshes' vertices and the group they are in.
    members: Vec<(u32, std::ops::Range<u32>)>,
    /// Those of them that get rims.
    rims: Vec<(u32, std::ops::Range<u32>)>,
    /// By a state's number: its group, and `eye` as that was begun.
    by_state: Vec<(u32, u32)>,
    /// Another one for each eye, and whenever the groups end.
    eye: u32,
    /// The one open is of meshes that keep their order.
    ordered: bool,
}

struct Group {
    first: u32,
    uniforms: u32,
    boxed: bool,
    indices: u32,
    /// Of their rims.
    rims: u32,
    before: usize,
}

/// The numbers in `members`' ranges after those in `indices`, each group's together: so many are in
/// each.
fn fill(
    indices: &mut Vec<u32>,
    lengths: impl Iterator<Item = u32>,
    members: impl Iterator<Item = (u32, std::ops::Range<u32>)>,
) {
    let mut end = indices.len();
    let mut to: Vec<usize> = lengths
        .map(|n| {
            end += n as usize;
            end - n as usize
        })
        .collect();
    indices.resize(end, 0);
    for (group, range) in members {
        let to = &mut to[group as usize];
        let n = range.len();
        for (i, v) in indices[*to..*to + n].iter_mut().zip(range) {
            *i = v;
        }
        *to += n;
    }
}

impl Groups {
    /// What comes is seen from elsewhere.
    fn another_eye(&mut self) {
        self.eye += 1;
    }

    /// Draw number `n`; `uniforms` makes those of a group that begins. Whether there is anything to
    /// draw.
    fn add<'a>(
        &mut self,
        (kept, n): (&'a Kept, u32),
        made: &mut Made<'a>,
        indices: &mut Vec<u32>,
        uniforms: impl FnOnce(&Draw) -> u32,
    ) -> bool {
        let Some(Some(k)) = kept.all.get(n as usize) else {
            return false;
        };
        if k.valid != kept.valid || k.range.is_empty() {
            return false;
        }
        if self.by_state.len() < kept.by_number.len() {
            self.by_state.resize(kept.by_number.len(), (0, u32::MAX));
        }
        let (group, eye) = self.by_state[k.state as usize];
        let there = eye == self.eye && !self.open.is_empty();
        let ends = if k.nearest {
            self.ordered
        } else {
            let alone = self.ordered && there && !k.rimmed;
            !self.open.is_empty() && !alone
        };
        if ends {
            self.end(kept, made, indices);
        }
        let group = if there && !ends {
            group
        } else {
            self.open.push(Group {
                first: n,
                uniforms: uniforms(&k.draw),
                boxed: false,
                indices: 0,
                rims: 0,
                before: made.draws,
            });
            self.ordered = !k.nearest;
            let group = self.open.len() as u32 - 1;
            self.by_state[k.state as usize] = (group, self.eye);
            group
        };
        let g = &mut self.open[group as usize];
        g.boxed |= k.boxed;
        g.indices += k.range.len() as u32;
        self.members.push((group, k.range.clone()));
        if !k.rims.is_empty() {
            for r in std::iter::once(&k.rims).chain(&k.more_rims) {
                g.rims += r.len() as u32;
                self.rims.push((group, r.clone()));
            }
        }
        true
    }

    /// What is open is drawn now: something else comes.
    fn end<'a>(&mut self, kept: &'a Kept, made: &mut Made<'a>, indices: &mut Vec<u32>) {
        if self.open.is_empty() {
            return;
        }
        // Each group's indices in one piece, a group after the other, then those of their rims. What
        // is open can be drawn in any order (it is gathered by state already): those of a pipeline
        // together, and of it those in the same textures, or each would change both.
        let state = |g: &Group| {
            let k = kept.all[g.first as usize].as_ref().expect("added");
            let (_, bound, special, ..) = &kept.by_number[k.state as usize];
            let d = &k.draw;
            let hash = |v: &dyn Fn(&mut std::hash::DefaultHasher)| {
                let mut h = std::hash::DefaultHasher::new();
                v(&mut h);
                std::hash::Hasher::finish(&h)
            };
            use std::hash::Hash;
            let pipeline = hash(&|h| (special, d.blend, d.depth, d.target_alpha, g.boxed).hash(h));
            (pipeline, hash(&|h| bound.hash(h)))
        };
        if self.open.len() > 2 {
            // (The members name their group by its place.)
            let mut order: Vec<usize> = (0..self.open.len()).collect();
            order.sort_by_cached_key(|&i| state(&self.open[i]));
            let mut place = vec![0u32; order.len()];
            for (to, &from) in order.iter().enumerate() {
                place[from] = to as u32;
            }
            let mut open: Vec<Option<Group>> = self.open.drain(..).map(Some).collect();
            self.open = order
                .iter()
                .map(|&i| open[i].take().expect("once"))
                .collect();
            for m in self.members.iter_mut().chain(self.rims.iter_mut()) {
                m.0 = place[m.0 as usize];
            }
        }
        let mut at = indices.len() as u32;
        let runs = made.runs.len();
        for (n, g) in self.open.iter().enumerate() {
            let k = kept.all[g.first as usize].as_ref().expect("just added");
            let (_, bound, special, mips, ..) = kept.by_number[k.state as usize];
            made.runs.push(Run {
                first: &k.draw,
                all: Vec::new(),
                mips,
                special: Special {
                    boxed: g.boxed,
                    ..special
                },
                bound,
                uniforms: g.uniforms,
                mesh: true,
            });
            made.steps.push(Step {
                before: g.before,
                run: runs + n,
                rim: false,
                range: at..at + g.indices,
            });
            at += g.indices;
        }
        for (n, g) in self.open.iter().enumerate() {
            made.steps.push(Step {
                before: g.before,
                run: runs + n,
                rim: true,
                range: at..at + g.rims,
            });
            at += g.rims;
        }
        let lengths = self.open.iter().map(|g| g.indices);
        fill(indices, lengths, self.members.drain(..));
        let lengths = self.open.iter().map(|g| g.rims);
        fill(indices, lengths, self.rims.drain(..));
        self.open.clear();
        self.ordered = false;
        self.eye += 1;
    }
}

/// What the uniforms of a draw are made of beside the eye, to tell whether the next one's are the same
/// without making them.
#[derive(PartialEq, Eq, Hash, Clone, Copy)]
struct Asked {
    factor: [u32; 4],
    fog: Option<([u32; 4], Option<[u32; 2]>)>,
    alpha: u32,
    enlarged: u32,
}

impl Asked {
    fn of(d: &Draw) -> Asked {
        let range = |(s, e): (f32, f32)| [s.to_bits(), e.to_bits()];
        Asked {
            factor: d.factor.map(f32::to_bits),
            fog: d.fog.map(|(c, r)| (c.map(f32::to_bits), r.map(range))),
            alpha: d.alpha_test.map_or(0.0, |a| a.1).to_bits(),
            enlarged: if d.pixel_exact && d.enlarged > 1 {
                d.enlarged
            } else {
                0
            },
        }
    }
}

fn uniforms(
    d: &Draw,
    eye: Option<&Eye>,
    (width, height): (u32, u32),
    view: (u32, u32),
) -> Uniforms {
    let mut u = Uniforms {
        factor: d.factor,
        fog_color: d.fog.map_or([0.0; 4], |f| f.0),
        view: [view.0 as f32, view.1 as f32, 0.0, 0.0],
        alpha: [d.alpha_test.map_or(0.0, |a| a.1), 0.0, 0.0, 0.0],
        snap: [
            width as f32 / view.0 as f32,
            height as f32 / view.1 as f32,
            0.0,
            if d.pixel_exact && d.enlarged > 1 {
                d.enlarged as f32
            } else {
                0.0
            },
        ],
        ..bytemuck::Zeroable::zeroed()
    };
    if let Some(eye) = eye {
        u.matrix = eye.matrix;
        u.depth = eye.depth;
        let [x, y, z] = eye.at;
        u.eye = [x, y, z, eye.far];
        u.port = eye.port;
    }
    if let Some((_, Some((s, e)))) = d.fog {
        (u.view[2], u.view[3]) = (s, e);
    }
    u
}

/// Whether a draw is opaque and its depth test keeps the nearest (`D3DCMP_LESS` 2, `LESSEQUAL` 4).
fn nearest(d: &Draw) -> bool {
    has_rims(d) && d.depth.is_some_and(|(test, _)| matches!(test, 2 | 4))
}

/// Whether any of a triangle can be on a screen of `view` pixels (its rim, at most a pixel
/// wide, with it). The game draws a good part of its world beside the screen.
fn seen(t: &[Vertex; 3], view: (u32, u32)) -> bool {
    let out = |i: usize, size: u32| {
        let (a, b, c) = (t[0].pos[i], t[1].pos[i], t[2].pos[i]);
        let end = size as f32 + 2.0;
        (a < -2.0 && b < -2.0 && c < -2.0) || (a > end && b > end && c > end)
    };
    !out(0, view.0) && !out(1, view.1)
}

/// How many mipmaps a draw's textures are taken from. Enlarged ones (`Draw::enlarged`) always have
/// those down to the texture's own size, where a page's pieces are as far apart as ever: without
/// them the finer texels glitter.
fn mips_of(d: &Draw, anisotropic: bool) -> u8 {
    if anisotropic && has_mips(d) {
        ALL_MIPS
    } else if d.depth.is_some() && !d.pixel_exact && d.enlarged > 1 {
        d.enlarged.ilog2() as u8
    } else {
        0
    }
}

/// Whether a draw's textures are taken from mipmaps: the world's, not what lies on the screen
/// texel for pixel, nor triangles that show a piece of a page of pieces (`Vertex::box0`): in a
/// smaller picture of the page the piece's neighbours run into it.
fn has_mips(d: &Draw) -> bool {
    let whole = super::whole;
    let all = || match &d.mesh {
        Some(p) => p.whole,
        None => d.vertices.iter().step_by(3).all(|v| whole(v.box0)),
    };
    d.depth.is_some() && !d.pixel_exact && all()
}

/// The smaller pictures of a texture, each half as large as the one before (`super::average`), down
/// to a texel, at most `most` of them.
fn mipmaps(rgba: &[[u8; 4]], size: (u32, u32), keyed: bool, most: usize) -> Vec<Vec<[u8; 4]>> {
    let (mut w, mut h) = (size.0.max(1) as usize, size.1.max(1) as usize);
    let mut out: Vec<Vec<[u8; 4]>> = Vec::new();
    while (w > 1 || h > 1) && out.len() < most {
        let from = out.last().map_or(rgba, Vec::as_slice);
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = Vec::with_capacity(nw * nh);
        for y in 0..nh {
            for x in 0..nw {
                let (x0, y0) = (2 * x, 2 * y);
                let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
                let four = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| from[y * w + x]);
                next.push(super::average(four, keyed));
            }
        }
        (w, h) = (nw, nh);
        out.push(next);
    }
    out
}

/// Whether a draw gets rims (`super::rims`): opaque 3D.
fn has_rims(d: &Draw) -> bool {
    d.blend.is_none() && d.depth.is_some_and(|(_, write)| write)
}

/// Whether draw `b` can go to the GPU in one with `a` before it, their uniforms and what their
/// textures are bound as being the same.
/// With rims only under a depth test that keeps the nearest (`D3DCMP_LESS` 2, `LESSEQUAL` 4):
/// `b`'s triangles then come before `a`'s rims.
fn joins(a: &Draw, b: &Draw) -> bool {
    a.mesh.is_some() == b.mesh.is_some()
        && a.blend == b.blend
        && a.depth == b.depth
        && a.target_alpha == b.target_alpha
        && (!has_rims(a) || a.depth.is_some_and(|(test, _)| matches!(test, 2 | 4)))
}

/// A screen drawn larger: the screen's pixel centres are at whole coordinates (Direct3D), so
/// what it draws from 0 on begins half a screen pixel into the target, and the target's first
/// columns and rows (the left and upper half of the screen's first pixels) stay as they were.
/// They show the column and row after them, which belong to the same screen pixels.
fn fill_edges(rgba: &mut [u8], (width, height): (u32, u32), strips: (u32, u32)) {
    let (w, h) = (width as usize, height as usize);
    let (sx, sy) = (strips.0 as usize, strips.1 as usize);
    for y in 0..h {
        let row = &mut rgba[4 * y * w..4 * (y + 1) * w];
        let from: [u8; 4] = row[4 * sx..4 * sx + 4].try_into().expect("pixel");
        for x in 0..sx {
            row[4 * x..4 * x + 4].copy_from_slice(&from);
        }
    }
    if sy > 0 {
        let from = rgba[4 * sy * w..4 * (sy + 1) * w].to_vec();
        for y in 0..sy {
            rgba[4 * y * w..4 * (y + 1) * w].copy_from_slice(&from);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_light_map_on_a_page_is_sampled_as_by_itself() {
        let lit = Lit {
            key: (1, 1, 0),
            stage: 1,
            page: 0,
            place: [64, 32, 16, 8],
        };
        let at = |u: f32, v: f32| {
            let v = MeshVertex {
                uv1: [u, v],
                ..MeshVertex::default()
            };
            let v = lit.on_page(v);
            (v.uv1.map(|n| n * Lights::SIDE as f32), v.light)
        };
        assert_eq!(at(0.0, 0.0).0, [64.0, 32.0]);
        assert_eq!(at(1.0, 0.5).0, [80.0, 36.0]);
        // Clamped to the middles of its outermost texels.
        assert_eq!(at(0.0, 0.0).1, [129, 65, 159, 79]);
    }

    #[test]
    fn a_page_of_light_maps_fills_up() {
        let (device, _) = pollster::block_on(async {
            let instance = wgpu::Instance::default();
            let adapter = instance.request_adapter(&Default::default()).await.ok()?;
            adapter.request_device(&Default::default()).await.ok()
        })
        .unzip();
        let Some(device) = device else {
            return; // no GPU here
        };
        let mut l = Lights::default();
        let mut taken: Vec<(usize, u32, u32)> = Vec::new();
        while let Some(at) = l.room(&device, 64, 60) {
            taken.push(at);
        }
        let side = (Lights::SIDE / 64) as usize;
        assert_eq!(taken.len(), Lights::PAGES * side * side);
        let places: std::collections::HashSet<_> = taken.iter().collect();
        assert_eq!(places.len(), taken.len());
        // Then all begins anew.
        l.full = true;
        assert!(l.begin(1) && !l.begin(2));
        assert_eq!(l.room(&device, 64, 60), Some((0, 0, 0)));
    }

    #[test]
    fn a_depth_buffer_nobody_needs_is_not_kept() {
        let mut d = Depths::default();
        let mut frame = |clears: bool| (d.begin(clears), d.keep(true));
        assert!((1..Depths::SURE).all(|_| frame(true) == (true, true)));
        assert_eq!(frame(true), (true, false));
        assert_eq!(frame(true), (false, false));
        // One that does not clear it: there is nothing, and it is kept for a while again.
        assert_eq!(frame(false), (false, true));
        assert_eq!(frame(false), (true, true));
        assert_eq!(frame(true), (true, true));
        // Within a frame it is kept whatever was before.
        let mut d = Depths {
            cleared: 1000,
            lost: false,
        };
        assert!(d.begin(true) && d.keep(false) && d.begin(false));
    }

    /// Triangles seen (nearly) from their edge, at the left of the picture: each corner of a rim works
    /// out by itself whether the triangle has an area, and rounding lets them disagree. Whatever they
    /// say, nothing may be drawn away from the triangle.
    #[test]
    fn a_rim_stays_at_its_triangle() {
        let Some(mut r) = Renderer::new(false) else {
            return; // no GPU here
        };
        let (w, h) = (640u32, 480u32);
        let mut x = 1u32;
        let mut random = || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as f32 / u32::MAX as f32
        };
        let mut vertices = Vec::new();
        for _ in 0..20_000 {
            // On the screen from the left edge to a quarter of it (-1 to -0.5), at some distance.
            let mut on = || {
                let d = 1.0 + 3.0 * random();
                ([random() * 0.5 - 1.0, random() * 2.0 - 1.0], d)
            };
            let ((a, da), (b, db), (_, dc)) = (on(), on(), on());
            let (t, off) = (random(), (random() - 0.5) * 1e-5);
            let c = [a[0] + t * (b[0] - a[0]) + off, a[1] + t * (b[1] - a[1])];
            let at = [(a, da), (b, db), (c, dc)].map(|(p, d)| [p[0] * d, p[1] * d, d]);
            for i in 0..3 {
                vertices.push(MeshVertex {
                    at: at[i],
                    next: at[(i + 1) % 3],
                    last: at[(i + 2) % 3],
                    diffuse: [255; 4],
                    box0: crate::gpu::NO_BOX,
                    ..MeshVertex::default()
                });
            }
        }
        let mesh = std::sync::Arc::new(crate::gpu::Mesh {
            id: u64::MAX,
            open: crate::gpu::open(&vertices),
            vertices,
            boxed: false,
            whole: true,
        });
        let number = crate::gpu::kept::hand_over(Draw {
            vertices: Vec::new(),
            mesh: Some(Placed {
                id: mesh.id,
                mesh,
                boxed: false,
                whole: true,
            }),
            textures: [None, None],
            stages: Default::default(),
            factor: [1.0; 4],
            specular_add: false,
            keyed: false,
            alpha_test: None,
            blend: None,
            depth: Some((4, true)),
            fog: None,
            pixel_exact: false,
            enlarged: 1,
            target_alpha: false,
        });
        // x and y as they are, w the distance, z from 0 at 0.5 on.
        let eye = Eye {
            matrix: [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, -0.5, 0.0,
            ],
            depth: [0.0, 0.0, 1.0, 0.0],
            at: [0.0; 3],
            port: [0.0, 0.0, w as f32, h as f32],
            far: 1.0,
        };
        let commands = [
            Command::ClearDepth(1.0),
            Command::Eye(Box::new(eye)),
            Command::Kept(number.get()),
        ];
        let black = [0, 0, 0, 255].repeat((w * h) as usize);
        let out = r.render(w, h, &black, &commands);
        let lit = |from: u32, to: u32| {
            let pixels = out.as_chunks::<4>().0.iter().enumerate();
            let x = |i: usize| i as u32 % w;
            pixels
                .filter(|(i, p)| (from..to).contains(&x(*i)) && p[0] > 0)
                .count()
        };
        assert!(lit(0, w / 4) > 0, "the triangles' rims are there");
        assert_eq!(lit(w / 4 + 3, w), 0, "pixels away from all triangles");
    }

    #[test]
    fn mipmaps_halve() {
        let red = [200, 0, 0, 255];
        let m = mipmaps(&[red; 8 * 2], (8, 2), false, 32);
        assert_eq!(m.iter().map(Vec::len).collect::<Vec<_>>(), [4, 2, 1]);
        assert!(m.iter().flatten().all(|&p| p == red));
        assert_eq!(mipmaps(&[red; 8 * 2], (8, 2), false, 2).len(), 2);
        // A transparent texel makes the others no darker.
        let clear = [0; 4];
        let half = [red, clear, red, clear];
        assert_eq!(mipmaps(&half, (2, 2), false, 32), [[[200, 0, 0, 128]]]);
        assert_eq!(mipmaps(&half, (2, 2), true, 32), [[red]]);
        // Transparent all over: the colour is still there for a draw that does not ask for alpha.
        let letter = [[200, 100, 0, 0]; 4];
        assert_eq!(mipmaps(&letter, (2, 2), false, 32), [[[200, 100, 0, 0]]]);
        assert_eq!(mipmaps(&[clear; 4], (2, 2), true, 32), [[clear]]);
        assert_eq!(
            mipmaps(&[red, clear, clear, clear], (2, 2), true, 32),
            [[clear]]
        );
        assert!(mipmaps(&[red], (1, 1), false, 32).is_empty());
    }
}
