// SPDX-License-Identifier: MIT
//! The meshes of a still world, kept on the GPU. The Sting draws its city anew in each frame, some
//! 2,700 draws of a few triangles, and 97 of 100 are to the last bit those of the frame before: the
//! same vertices at the same place in the same light. Seen so in several frames, a draw's triangles
//! are lit and put into the world once (`gpu::Mesh`), and from then on only the eye changes, which
//! is the vertex shader's work. The others (figures, what the pointer lights up, the interface) go
//! on as before, each vertex worked out here (`gpu_draw`).

use super::*;
use rc_platform::gpu::{self, Eye, Mesh, MeshVertex, Placed};
use rc_platform::quick::QuickMap;
use std::sync::{Arc, Mutex};

/// A draw seen in this many frames stands still.
const STILL: u32 = 8;

/// Vertices made into meshes in a frame at most: a place comes into sight at once.
const A_FRAME: usize = 30_000;

/// The bytes meshes may take in memory (those drawn lately stay whatever they take).
const MEMORY: usize = 64 << 20;

/// A mesh, and the sphere of the world it is in. (What each frame looks at of some thousands is here,
/// the rest in a place of its own.)
struct Kept {
    middle: [f32; 3],
    radius: f32,
    known: Option<Known>,
    rest: Box<Rest>,
}

struct Rest {
    mesh: Arc<Mesh>,
    /// `Mesh::id`.
    id: u64,
    boxed: bool,
    whole: bool,
    /// Which textures its draw has, and how large the first is made.
    made: Textures,
    /// The number its draw has now.
    number: Option<gpu::kept::Number>,
}

/// All that a mesh's draw is made of beside the mesh (which the states that light it are in already),
/// as one number: the render states and those of the first two stages (`Table::look`), the textures,
/// the target.
pub(super) fn look(st: &State, with: &ddraw::DrawnWith) -> u64 {
    let mut look = u64::from(with.alpha) | u64::from(with.zbuffer) << 1;
    let mut mix = |x: u64| {
        look = (look ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        look ^= look >> 29;
    };
    mix(st.render.look());
    for s in 0..2 {
        mix(st.stages[s].look());
        // Surface, version, colour key.
        if let Some(((surface, set), (info, now))) = st.textures[s].zip(with.textures[s].as_ref()) {
            mix(u64::from(surface) << 32 | u64::from((*now).max(set)));
            mix(info
                .src_key
                .map_or(u64::MAX, |(lo, hi)| u64::from(lo) << 32 | u64::from(hi)));
        }
    }
    look
}

/// A mesh's draw as it was made in frame `since`, and its number.
struct Known {
    look: u64,
    since: u64,
    number: u32,
}

type Textures = ([Option<(u32, u32, u32)>; 2], u32);

fn textures(d: &gpu::Draw) -> Textures {
    let key = |t: &Option<gpu::Texture>| t.as_ref().map(|t| t.key);
    ([key(&d.textures[0]), key(&d.textures[1])], d.enlarged)
}

impl Known {
    /// Whether it is to be made anew in `frame`, so that the textures it has count as used
    /// (`kept::Kept`: those not asked for in 120 frames may go): after 32 to 64 frames, the meshes
    /// taking turns.
    fn old(&self, frame: u64) -> bool {
        let age = frame.saturating_sub(self.since);
        age > 64 || age > 32 && (frame ^ u64::from(self.number)).is_multiple_of(32)
    }
}

/// A draw found to be of a mesh that is kept.
pub(super) struct Found {
    pub eye: Arc<Eye>,
    /// Whether any of it can be on the screen.
    pub seen: bool,
    /// The number of the draw, if it is all as before (`gpu::kept`).
    pub known: Option<u32>,
}

#[derive(Default)]
struct Still {
    /// Draws not known to stand still: the last frame, and how many they were seen in.
    young: QuickMap<u64, (u64, u32)>,
    made: Option<crate::kept::Kept<u64, Kept>>,
    /// How many were made, for `Mesh::id`.
    number: u64,
    /// The last frame some were made in, and of how many vertices.
    spent: (u64, usize),
    /// The eye of the last draw, and what it was made from: most have the same.
    eye: Option<(Seen, Arc<Eye>, [[f32; 4]; 5])>,
    /// The last frame it was looked which draws nobody asks for any more (`know`).
    looked: u64,
}

/// View, projection, viewport and the target's size.
type Seen = ([f32; 16], [f32; 16], [f32; 6], (u32, u32));

static STILL_ONES: Mutex<Option<Still>> = Mutex::new(None);

/// Whether meshes stay on the GPU (`RC_GPU_MESHES`, on unless 0; not in a browser, whose renderer is
/// another).
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        !cfg!(target_family = "wasm")
            && rc_runtime::host::env("RC_GPU_MESHES").is_none_or(|v| v != "0")
    })
}

/// What a draw is, if it is one that could stay on the GPU: a list of triangles with normals, shown
/// from both sides, as a hash of all that decides how they look in the world.
pub(super) fn key(
    st: &State,
    primitive: u32,
    fvf: u32,
    data: &[u8],
    indices: &[u8],
) -> Option<u64> {
    // D3DFVF_XYZ, no specular colour; a perspective; D3DCULL_NONE.
    let fits = on()
        && primitive == 4
        && fvf & 0xe == 0x2
        && fvf & 0x80 == 0
        && rs(st, RS_CULLMODE, 3) == 1
        && st.projection[15] == 0.0
        && st.viewport[4] == 0.0
        && !data.is_empty();
    if !fits {
        return None;
    }
    let mut key = u64::from(fvf) << 32 ^ data.len() as u64;
    let mut mix = |x: u64| {
        key = (key ^ x).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        key ^= key >> 29;
    };
    mix(sum(data));
    mix(sum(indices));
    let mut floats = |f: &[f32]| {
        for f in f.chunks(2) {
            mix(f.iter().fold(0, |x, f| x << 32 | u64::from(f.to_bits())));
        }
    };
    floats(&st.world);
    if rs(st, RS_LIGHTING, 1) != 0 {
        floats(&st.material);
        mix(st.lights.look());
        for state in [
            RS_AMBIENT,
            RS_COLORVERTEX,
            RS_DIFFUSEMATERIALSOURCE,
            RS_AMBIENTMATERIALSOURCE,
        ] {
            mix(u64::from(rs(st, state, u32::MAX)));
        }
        mix(1);
    }
    mix(u64::from(rs(st, RS_SHADEMODE, 2)));
    // Which have layers, and since when those are worked out.
    mix(u64::from(opaque(st)) << 32 | u64::from(crate::layers::begun()));
    Some(key)
}

/// A hash of `bytes`, four times eight of them at once: each step waits for the one before, and a
/// processor does several beside each other.
fn sum(bytes: &[u8]) -> u64 {
    const BY: u64 = 0x9e37_79b9_7f4a_7c15;
    let step = |h: u64, x: u64| {
        let h = (h ^ x).wrapping_mul(BY);
        h ^ h >> 29
    };
    let eight = |b: &[u8]| {
        let mut x = [0; 8];
        x[..b.len()].copy_from_slice(b);
        u64::from_le_bytes(x)
    };
    let (blocks, rest) = bytes.as_chunks::<32>();
    let mut lanes = [1, 2, 3, 4u64];
    for b in blocks {
        let (eights, _) = b.as_chunks::<8>();
        for (h, x) in lanes.iter_mut().zip(eights) {
            *h = step(*h, u64::from_le_bytes(*x));
        }
    }
    let all = lanes.into_iter().fold(bytes.len() as u64, step);
    rest.chunks(8).map(eight).fold(all, step)
}

/// The draw `key` as a mesh, if it is known to stand still.
pub(super) fn find(st: &State, size: (u32, u32), key: u64, look: u64) -> Option<Found> {
    let mut all = STILL_ONES.lock().expect("still");
    let all = all.as_mut()?;
    let kept = all.made.as_mut()?;
    let frame = rc_platform::frame_number();
    let kept = kept.get(&key, frame)?;
    let same = |(view, projection, port, s): &Seen| {
        alike(view, &st.view)
            && alike(projection, &st.projection)
            && alike(port, &st.viewport)
            && *s == size
    };
    if !all.eye.as_ref().is_some_and(|e| same(&e.0)) {
        let seen = (st.view, st.projection, st.viewport, size);
        let eye = eye(&seen);
        let sides = sides(&eye.matrix, &seen);
        all.eye = Some((seen, Arc::new(eye), sides));
    }
    let (_, eye, sides) = all.eye.as_ref()?;
    let known = kept.known.as_ref();
    let known = known.filter(|k| k.look == look && !k.old(frame));
    Some(Found {
        eye: eye.clone(),
        seen: on_screen(kept, sides),
        known: known.map(|k| k.number),
    })
}

/// The mesh `key`, found before.
pub(super) fn mesh(key: u64) -> Option<Placed> {
    let mut all = STILL_ONES.lock().expect("still");
    let made = all.as_mut()?.made.as_mut()?;
    let kept = &made.get(&key, rc_platform::frame_number())?.rest;
    Some(Placed {
        mesh: kept.mesh.clone(),
        id: kept.id,
        boxed: kept.boxed,
        whole: kept.whole,
    })
}

/// `draw` is how mesh `key` is drawn with this look: its number from now on.
pub(super) fn know(key: u64, look: u64, draw: gpu::Draw) -> Option<u32> {
    let since = rc_platform::frame_number();
    let mut all = STILL_ONES.lock().expect("still");
    let all = all.as_mut()?;
    let made = all.made.as_mut()?;
    let kept = made.get_mut(&key, since)?;
    let textures = textures(&draw);
    let before = kept.known.as_ref().filter(|k| k.look == look);
    let number = match before.filter(|_| kept.rest.made == textures) {
        Some(k) => k.number,
        None => {
            let number = gpu::kept::hand_over(draw);
            let n = number.get();
            kept.rest.number = Some(number);
            kept.rest.made = textures;
            n
        }
    };
    kept.known = Some(Known {
        look,
        since,
        number,
    });
    // Those not drawn for long do not hold their textures.
    if since.saturating_sub(all.looked) > 256 {
        all.looked = since;
        for (used, kept) in made.each() {
            if used + 256 < since {
                kept.known = None;
                kept.rest.number = None;
            }
        }
    }
    Some(number)
}

/// Whether two lists are the same to the last bit (all looked at, which is several at a time).
fn alike(a: &[f32], b: &[f32]) -> bool {
    let differ = |(a, b): (&f32, &f32)| a.to_bits() ^ b.to_bits();
    a.iter().zip(b).map(differ).fold(0, |all, d| all | d) == 0
}

/// Where the view is from.
fn eye((view, projection, port, _): &Seen) -> Eye {
    // The eye's place: what the view moves to 0 (a view turns and moves, nothing else).
    let back = |k: usize| {
        -(view[12] * view[4 * k] + view[13] * view[4 * k + 1] + view[14] * view[4 * k + 2])
    };
    Eye {
        matrix: mul(view, projection),
        depth: [view[2], view[6], view[10], view[14]],
        at: [0, 1, 2].map(back),
        port: [port[0], port[1], port[2], port[3]],
        far: port[5],
    }
}

/// The planes of the world that bound what is seen, through the screen's edges (a few pixels on; the
/// viewport may be a part of the screen, and what is beside it is drawn) and the nearest there is:
/// a point's distance from each, positive inside, is the plane's product with (x, y, z, 1).
fn sides(m: &[f32; 16], (_, _, port, size): &Seen) -> [[f32; 4]; 5] {
    let at = |pixel: f32, from: f32, n: f32| (pixel - from) / n * 2.0 - 1.0;
    let (w, h) = (size.0 as f32 + 3.0, size.1 as f32 + 3.0);
    let (left, right) = (at(-3.0, port[0], port[2]), at(w, port[0], port[2]));
    let (low, high) = (-at(h, port[1], port[3]), -at(-3.0, port[1], port[3]));
    // The clip space's x, y, z and w of a point, each such a product.
    let column = |k: usize| [m[k], m[4 + k], m[8 + k], m[12 + k]];
    let (x, y, z, w) = (column(0), column(1), column(2), column(3));
    let plane = |a: [f32; 4], s: f32, b: [f32; 4], t: f32| {
        let p: [f32; 4] = std::array::from_fn(|i| a[i] * s + b[i] * t);
        let len = dot([p[0], p[1], p[2]], [p[0], p[1], p[2]]).sqrt();
        p.map(|v| v / len.max(1e-20))
    };
    [
        plane(x, 1.0, w, -left),
        plane(x, -1.0, w, right),
        plane(y, 1.0, w, -low),
        plane(y, -1.0, w, high),
        plane(z, 1.0, w, 0.0),
    ]
}

/// Whether the sphere of a mesh is not altogether beside the screen or behind the near plane.
fn on_screen(k: &Kept, sides: &[[f32; 4]; 5]) -> bool {
    let [x, y, z] = k.middle;
    let off = |p: &[f32; 4]| p[0] * x + p[1] * y + p[2] * z + p[3];
    sides.iter().all(|p| off(p) >= -k.radius)
}

/// The draw `key` was made of these vertices, its triangles' corners and layers: seen often enough it
/// becomes a mesh.
pub(super) fn note(
    key: u64,
    (st, fvf, data): (&State, u32, &[u8]),
    verts: &[Vert],
    triangles: impl ExactSizeIterator<Item = (usize, usize, usize)>,
    layers: Option<&[i8]>,
) {
    let frame = rc_platform::frame_number();
    let mut all = STILL_ONES.lock().expect("still");
    let all = all.get_or_insert_with(Default::default);
    // (Those of what moves: gone before they are many.)
    if all.young.len() > 20_000 {
        all.young.clear();
    }
    let (last, times) = all.young.entry(key).or_insert((frame, 1));
    if *last != frame {
        (*last, *times) = (frame, *times + 1);
    }
    if all.spent.0 != frame {
        all.spent = (frame, 0);
    }
    if *times < STILL || all.spent.1 > A_FRAME {
        return;
    }
    all.young.remove(&key);
    all.spent.1 += 3 * triangles.len();
    all.number += 1;
    let stride = crate::d3d::fvf_stride(fvf) as usize;
    let kept = make(all.number, (st, data, stride), verts, triangles, layers);
    let bytes = kept.rest.mesh.vertices.len() * std::mem::size_of::<MeshVertex>();
    all.made
        .get_or_insert_with(|| crate::kept::Kept::new(MEMORY))
        .insert(key, kept, bytes, frame);
}

fn make(
    id: u64,
    (st, data, stride): (&State, &[u8], usize),
    verts: &[Vert],
    triangles: impl ExactSizeIterator<Item = (usize, usize, usize)>,
    layers: Option<&[i8]>,
) -> Kept {
    let place = |i: usize| {
        let f = |k: usize| {
            let o = i * stride + 4 * k;
            f32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]])
        };
        let [x, y, z, _] = transform([f(0), f(1), f(2), 1.0], &st.world);
        [x, y, z]
    };
    let flat = rs(st, RS_SHADEMODE, 2) == 1;
    let (mut from, mut to) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    let mut vertices = Vec::with_capacity(3 * triangles.len());
    let (mut boxed, mut whole) = (false, true);
    for (k, (a, b, c)) in triangles.enumerate() {
        let corners = [a, b, c];
        let at = corners.map(place);
        for p in at {
            for i in 0..3 {
                from[i] = from[i].min(p[i]);
                to[i] = to[i].max(p[i]);
            }
        }
        let box0 = texel_box(corners.map(|i| verts[i].uv[0]));
        boxed |= box0 != gpu::NO_BOX;
        whole &= gpu::whole(box0);
        let back = layers.map_or(0.0, |l| f32::from(l[k]) * crate::layers::STEP);
        for i in 0..3 {
            let v = &verts[corners[i]];
            let colour = if flat { verts[a].diffuse } else { v.diffuse };
            vertices.push(MeshVertex {
                at: at[i],
                next: at[(i + 1) % 3],
                last: at[(i + 2) % 3],
                diffuse: colour.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8),
                uv0: v.uv[0],
                uv1: v.uv[1],
                box0,
                back,
                light: [0; 4],
            });
        }
    }
    let open = gpu::open(&vertices);
    let mesh = Arc::new(Mesh {
        id,
        open,
        vertices,
        boxed,
        whole,
    });
    let middle = [0, 1, 2].map(|i| (from[i] + to[i]) / 2.0);
    let half = [0, 1, 2].map(|i| (to[i] - from[i]) / 2.0);
    Kept {
        rest: Box::new(Rest {
            mesh,
            id,
            boxed,
            whole,
            made: Default::default(),
            number: None,
        }),
        middle,
        // (A little more, for what rounding takes.)
        radius: dot(half, half).sqrt() * 1.001 + 1e-4,
        known: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A view that turns by `a` round the height and `b` up, from `at`; mirrored or not.
    fn view(a: f32, b: f32, at: [f32; 3], mirrored: bool) -> [f32; 16] {
        let (sa, ca, sb, cb) = (a.sin(), a.cos(), b.sin(), b.cos());
        let s = if mirrored { -1.0 } else { 1.0 };
        let axes = [
            [s * ca, 0.0, -s * sa],
            [sa * sb, cb, ca * sb],
            [sa * cb, -sb, ca * cb],
        ];
        let mut v = [0.0; 16];
        for (k, axis) in axes.iter().enumerate() {
            for i in 0..3 {
                v[4 * i + k] = axis[i];
            }
            v[12 + k] = -dot(*axis, at);
        }
        v[15] = 1.0;
        v
    }

    const PERSPECTIVE: [f32; 16] = [
        1.2, 0.0, 0.0, 0.0, 0.0, 1.6, 0.0, 0.0, 0.0, 0.0, 1.01, 1.0, 0.0, 0.0, -0.1, 0.0,
    ];

    #[test]
    fn each_byte_counts() {
        let bytes: Vec<u8> = (0..100u32).map(|i| (i * 37) as u8).collect();
        for n in [0, 1, 7, 8, 31, 32, 33, 64, 100] {
            let all = sum(&bytes[..n]);
            for i in 0..n {
                let mut other = bytes[..n].to_vec();
                other[i] ^= 0x40;
                assert_ne!(sum(&other), all, "{i} of {n}");
                // Two changed places too.
                other.swap(i, n - 1);
                assert_ne!(sum(&other), all, "{i} of {n}");
            }
            assert_ne!(sum(&[&bytes[..n], &[0][..]].concat()), all);
        }
    }

    #[test]
    fn the_eye_is_where_the_view_has_it() {
        let at = [3.0, -2.0, 7.5];
        for mirrored in [false, true] {
            let seen = (
                view(0.7, 0.4, at, mirrored),
                PERSPECTIVE,
                [0.0, 0.0, 640.0, 480.0, 0.0, 1.0],
                (640, 480),
            );
            let eye = eye(&seen);
            for i in 0..3 {
                assert!((eye.at[i] - at[i]).abs() < 1e-5, "{:?}", eye.at);
            }
        }
    }

    /// A layer holds from the side the triangle's normal points to: the shader asks where the eye
    /// is, `gpu_draw` which way round the triangle is on the screen.
    #[test]
    fn a_side_is_the_same_for_both() {
        let port = [0.0, 0.0, 640.0, 480.0, 0.0, 1.0];
        let mut looked = 0;
        for n in 0..400u32 {
            let r = |k: u32| ((n * 131 + k * k * 37 + k * 17) as f32).sin();
            let view = view(3.0 * r(1), r(2), [r(3), r(4), r(5)], n % 2 == 0);
            // Three points before the eye, into the world by their place on the screen.
            let t: [[f32; 3]; 3] = std::array::from_fn(|i| {
                let i = 10 * i as u32;
                [r(10 + i) * 4.0, r(11 + i) * 4.0, r(12 + i) * 4.0]
            });
            let wvp = mul(&view, &PERSPECTIVE);
            let v = t.map(|p| {
                let mut v = Vert::default();
                let c = transform([p[0], p[1], p[2], 1.0], &wvp);
                project(&mut v, c, &port);
                v.clip = Some(c);
                v
            });
            if !in_front(&v) {
                continue;
            }
            let [a, b, c] = v;
            let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
            let faces = (area * handedness(&view) * handedness(&PERSPECTIVE)).signum();
            let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
            let (p, q) = (sub(t[1], t[0]), sub(t[2], t[0]));
            let normal = [
                p[1] * q[2] - p[2] * q[1],
                p[2] * q[0] - p[0] * q[2],
                p[0] * q[1] - p[1] * q[0],
            ];
            let seen = (view, PERSPECTIVE, port, (640, 480));
            let side = dot(normal, sub(eye(&seen).at, t[0]));
            if side.abs() > 1e-3 {
                assert_eq!(side.signum(), faces, "{n}");
                looked += 1;
            }
        }
        assert!(looked > 20, "{looked}");
    }

    #[test]
    fn what_is_beside_the_screen_is_not_drawn() {
        let seen = (
            view(0.0, 0.0, [0.0; 3], false),
            PERSPECTIVE,
            [0.0, 0.0, 640.0, 480.0, 0.0, 1.0],
            (640, 480),
        );
        let sides = sides(&eye(&seen).matrix, &seen);
        let mesh = Arc::new(Mesh {
            id: 1,
            open: Vec::new(),
            vertices: Vec::new(),
            boxed: false,
            whole: true,
        });
        let at = |x: f32, z: f32| {
            let k = Kept {
                rest: Box::new(Rest {
                    mesh: mesh.clone(),
                    id: 1,
                    boxed: false,
                    whole: true,
                    made: Default::default(),
                    number: None,
                }),
                middle: [x + 0.5, 0.0, z + 0.5],
                radius: 0.87,
                known: None,
            };
            on_screen(&k, &sides)
        };
        assert!(at(-0.5, 5.0));
        assert!(!at(-0.5, -5.0), "behind");
        assert!(!at(20.0, 5.0) && !at(-20.0, 5.0), "beside");
        // Partly before the eye, and round it.
        assert!(at(-0.5, -0.5));
    }
}
