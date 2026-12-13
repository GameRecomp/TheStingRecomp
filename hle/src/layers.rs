// SPDX-License-Identifier: MIT
//! Surfaces of a still world that lie on one another, such as the tops of two walls that run into
//! each other at a corner: which of them is seen is decided by the last digit of their depth,
//! another way at each turn of the camera, and they flicker. Here each gets a layer once and for
//! all, and a little depth for its layer: where one is in front, be it by a hair, it stays there,
//! and of two on the very same plane the one seen first is.
//!
//! Only what stands still is looked at: a mesh drawn at the same place in several frames.

use rc_platform::quick::QuickMap;
use std::sync::{Arc, Mutex};

/// What a layer is farther away: an eighth of a step of 16-bit depth, many of a float's.
pub const STEP: f32 = 2e-6;

/// Faces this far apart are looked at: at some distance their depths are the same.
const APART: f32 = 3e-3;

/// This far apart is on the same plane, the rest being rounding.
const SAME: f32 = 1e-5;

/// The cosine between two normals from which on their faces are parallel.
const PARALLEL: f32 = 0.9999;

/// Faces are kept by the cubes of this size they touch.
const CELL: f32 = 1.0;

/// A mesh seen in this many frames stands still (a figure keeps a pose for a few).
const STILL: u32 = 8;

/// Faces kept at most: then all is begun anew (another place in the city by then).
const MANY: usize = 500_000;

/// Faces compared in a frame at most (about a millisecond): a place comes into sight at once, and
/// its meshes take their turn over some frames.
const A_FRAME: usize = 50_000;

/// Layers go from minus this to this.
const DEEP: i8 = 8;

type Point = [f32; 3];

#[derive(Clone)]
struct Face {
    /// The draw it belongs to: those of one draw are not looked at against each other.
    draw: u64,
    at: [Point; 3],
    normal: Point,
    layer: i8,
}

/// The triangles' layers of a draw (`None`: all 0), farther away the higher, seen from the side
/// the triangle's normal `(b - a) x (c - a)` points to; from the other side it is the opposite.
pub type OfDraw = Option<Arc<[i8]>>;

#[derive(Default)]
struct Layers {
    /// Draws not yet known to stand still: the last frame, and how many they were seen in.
    young: QuickMap<u64, (u64, u32)>,
    known: QuickMap<u64, OfDraw>,
    cells: QuickMap<[i32; 3], Vec<(u32, Point)>>,
    faces: Vec<Face>,
    /// The last frame something was compared in, and how many faces.
    spent: (u64, usize),
}

static LAYERS: Mutex<Option<Layers>> = Mutex::new(None);

/// How often all was begun anew: layers from before do not go with those since.
static BEGUN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn begun() -> u32 {
    BEGUN.load(std::sync::atomic::Ordering::Relaxed)
}

/// The layers of the triangles of draw `key` (a hash of the mesh and where it stands), seen in
/// `frame`, or `None` while they are not known; `triangles` gives them in the world when they are
/// asked for.
pub fn of(key: u64, frame: u64, triangles: impl FnOnce() -> Vec<[Point; 3]>) -> Option<OfDraw> {
    let mut all = LAYERS.lock().expect("layers");
    let all = all.get_or_insert_with(Default::default);
    if let Some(l) = all.known.get(&key) {
        return Some(l.clone());
    }
    // (Those of what moves: gone before they are many.)
    if all.young.len() > 20_000 {
        all.young.clear();
    }
    let (last, times) = all.young.entry(key).or_insert((frame, 1));
    if *last != frame {
        (*last, *times) = (frame, *times + 1);
    }
    if *times < STILL || (all.spent.0 == frame && all.spent.1 > A_FRAME) {
        return None;
    }
    if all.spent.0 != frame {
        all.spent = (frame, 0);
    }
    if all.faces.len() > MANY {
        *all = Layers::default();
        BEGUN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    all.young.remove(&key);
    let layers = all.add(key, &triangles());

    all.known.insert(key, layers.clone());
    Some(layers)
}

impl Layers {
    fn add(&mut self, draw: u64, triangles: &[[Point; 3]]) -> OfDraw {
        let mut out = vec![0i8; triangles.len()];
        let mut near: Vec<u32> = Vec::new();
        for (at, out) in triangles.iter().zip(&mut out) {
            let Some(normal) = normal(at) else {
                continue;
            };
            let cells = cells(at);
            near.clear();
            for c in &cells {
                let here = self.cells.get(c).map_or(&[][..], |v| v);
                self.spent.1 += 1 + here.len();
                let along = |&&(_, n): &&(u32, Point)| dot(n, normal).abs() > PARALLEL;
                near.extend(here.iter().filter(along).map(|&(i, _)| i));
            }
            near.sort_unstable();
            near.dedup();
            *out = layer(
                at,
                normal,
                draw,
                near.iter().map(|&i| &self.faces[i as usize]),
            );
            let index = self.faces.len() as u32;
            self.faces.push(Face {
                draw,
                at: *at,
                normal,
                layer: *out,
            });
            for c in cells {
                self.cells.entry(c).or_default().push((index, normal));
            }
        }
        out.iter().any(|&l| l != 0).then(|| out.into())
    }
}

/// The layer for a face among those near it: the one nearest to 0 that keeps the order.
fn layer<'a>(
    at: &[Point; 3],
    normal: Point,
    draw: u64,
    near: impl Iterator<Item = &'a Face>,
) -> i8 {
    // How many would be wrong, by layer.
    let mut wrong = [0u32; 2 * DEEP as usize + 1];
    let mut any = false;
    for f in near {
        let along = dot(f.normal, normal);
        if f.draw == draw || along.abs() < PARALLEL {
            continue;
        }
        // Its layer as seen from this one's side.
        let (side, theirs) = if along > 0.0 {
            (1.0, f.layer)
        } else {
            (-1.0, -f.layer)
        };
        let above = at.map(|p| dot(sub(p, f.at[0]), f.normal));
        if above.iter().any(|d| d.abs() > APART) || !overlap((at, normal), (&f.at, f.normal)) {
            continue;
        }
        // The very same triangle again, with another light: the same depth to the last digit, so
        // the one drawn first is seen, as the game has it.
        if at.iter().all(|p| f.at.contains(p)) {
            return theirs;
        }
        any = true;
        let above = side * above.iter().sum::<f32>() / 3.0;
        for (l, wrong) in (-DEEP..=DEEP).zip(&mut wrong) {
            // (Back to back on one plane, each is in front on its own side.)
            let fits = if above > SAME || (above > -SAME && side < 0.0) {
                l < theirs
            } else if above < -SAME {
                l > theirs
            } else {
                l != theirs
            };
            *wrong += u32::from(!fits);
        }
    }
    if !any {
        return 0;
    }
    // (Of two as good, the one farther away.)
    (-DEEP..=DEEP)
        .min_by_key(|&l| (wrong[(l + DEEP) as usize], l.abs(), l < 0))
        .unwrap_or(0)
}

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normal([a, b, c]: &[Point; 3]) -> Option<Point> {
    let (u, v) = (sub(*b, *a), sub(*c, *a));
    let n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let len = dot(n, n).sqrt();
    (len > 1e-6).then(|| n.map(|x| x / len))
}

/// The cubes a face touches (a large one's first only).
fn cells(t: &[Point; 3]) -> Vec<[i32; 3]> {
    let range = |k: usize| {
        let lo = t.iter().map(|p| p[k]).fold(f32::INFINITY, f32::min) - APART;
        let hi = t.iter().map(|p| p[k]).fold(f32::NEG_INFINITY, f32::max) + APART;
        let lo = (lo / CELL).floor() as i32;
        lo..=((hi / CELL).floor() as i32).min(lo + 15)
    };
    let mut out = Vec::new();
    for x in range(0) {
        for y in range(1) {
            out.extend(range(2).map(|z| [x, y, z]));
        }
    }
    out
}

/// Whether two triangles (and what they face) on one plane have an area in common: not when a line
/// along a side of one has them on its two sides (touching there by a rounding's width).
fn overlap(p: (&[Point; 3], Point), q: (&[Point; 3], Point)) -> bool {
    const TOUCH: f32 = 1e-3;
    let parted = |(p, normal): (&[Point; 3], Point), q: &[Point; 3]| {
        (0..3).any(|i| {
            let (a, d) = (p[i], sub(p[(i + 1) % 3], p[i]));
            // Into the triangle, along its plane.
            let into = [
                normal[1] * d[2] - normal[2] * d[1],
                normal[2] * d[0] - normal[0] * d[2],
                normal[0] * d[1] - normal[1] * d[0],
            ];
            let len = dot(into, into).sqrt().max(1e-9);
            q.iter().all(|c| dot(sub(*c, a), into) / len < TOUCH)
        })
    };
    !parted(p, q.0) && !parted(q, p.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles over the rectangle from `a` to `b` at height `y`, `slope` higher for each `x`.
    fn top(a: [f32; 2], b: [f32; 2], y: f32, slope: f32) -> Vec<[Point; 3]> {
        let p = |x: f32, z: f32| [x, y + slope * x, z];
        vec![
            [p(a[0], a[1]), p(b[0], b[1]), p(b[0], a[1])],
            [p(a[0], a[1]), p(a[0], b[1]), p(b[0], b[1])],
        ]
    }

    #[test]
    fn tops_of_walls_at_a_corner_are_in_layers() {
        for slope in [0.0, 0.8] {
            let mut l = Layers::default();
            let top = |a, b, y| top(a, b, y, slope);
            assert!(l.add(1, &top([0.0, 0.0], [5.0, 0.1], 2.0)).is_none());
            // Into it at the corner; beside it; over it; and once more.
            let corner = l.add(2, &top([0.0, 0.0], [0.1, 4.0], 2.0)).expect("on it");
            assert!(corner.contains(&1));
            assert!(l.add(3, &top([0.1, 0.1], [5.0, 4.0], 2.0)).is_none());
            assert!(l.add(4, &top([0.0, 0.0], [5.0, 0.1], 2.1)).is_none());
            let third = l.add(5, &top([0.0, 0.0], [0.1, 0.1], 2.0)).expect("on it");
            assert!(third.iter().all(|&t| t != 0 && t != 1));
        }
    }

    #[test]
    fn what_is_in_front_by_a_hair_stays_there() {
        let mut l = Layers::default();
        let all = |of: OfDraw, want: i8| of.is_some_and(|l| l.iter().all(|&x| x == want));
        assert!(l.add(1, &top([0.0, 0.0], [1.0, 1.0], 2.0, 0.0)).is_none());
        assert!(all(l.add(2, &top([0.2, 0.1], [0.9, 0.8], 2.0001, 0.0)), -1));
        assert!(all(l.add(3, &top([0.2, 0.2], [0.8, 0.7], 1.999, 0.0)), 1));
        // The very same once more, with another light.
        assert!(all(l.add(4, &top([0.2, 0.1], [0.9, 0.8], 2.0001, 0.0)), -1));
    }

    #[test]
    fn back_to_back_each_is_in_front_on_its_side() {
        let mut l = Layers::default();
        let turned = |t: Vec<[Point; 3]>| t.into_iter().map(|[a, b, c]| [a, c, b]);
        assert!(l.add(1, &top([0.0, 0.0], [1.0, 1.0], 2.0, 0.0)).is_none());
        let back = top([0.2, 0.1], [0.9, 0.8], 2.0, 0.0);
        let back = l.add(2, &turned(back).collect::<Vec<_>>());
        // From its side in front of a layer 0, so from the other behind it.
        assert!(back.is_some_and(|l| l.iter().all(|&x| x == -1)));
        // The very same turned round: the one drawn first, from both sides.
        let same = top([0.0, 0.0], [1.0, 1.0], 2.0, 0.0);
        let mut l = Layers::default();
        assert!(l.add(1, &same).is_none());
        assert!(l.add(2, &turned(same).collect::<Vec<_>>()).is_none());
    }

    #[test]
    fn what_moves_has_none() {
        for frame in 0..50 {
            // A figure's poses, each kept for a few frames.
            let key = 1000 + frame / 5;
            let moving = || -> Vec<_> { panic!("looked at in frame {frame}") };
            assert!(of(key, frame, moving).is_none());
        }
        // Standing still: looked at, once.
        for frame in 50..55 {
            let still = || top([0.0, 0.0], [1.0, 1.0], 77.0, 0.0);
            assert!(of(1009, frame, still).flatten().is_none());
        }
        assert_eq!(of(1009, 60, || panic!("known")), Some(None));
    }
}
