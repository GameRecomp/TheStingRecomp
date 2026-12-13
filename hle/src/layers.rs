// SPDX-License-Identifier: MIT
//! Surfaces of a still world that lie exactly on one another, such as the tops of two walls that run
//! into each other at a corner: which of them is seen is decided by the last digit of their depth,
//! another way at each turn of the camera, and they flicker. Here each gets a layer once and for
//! all: the one seen first 0, one that lies on it 1, and so on, and a little depth for its layer.
//!
//! Only faces along the axes are looked at (walls, floors, their edges), of what stands still: a
//! mesh drawn at the same place in two frames. What moves never is.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What a layer is farther away: an eighth of a step of 16-bit depth, many of a float's.
pub const STEP: f32 = 2e-6;

/// Faces this far apart are on one another.
const APART: f32 = 2e-4;

/// Faces are kept by the squares of this size they touch.
const CELL: f32 = 1.0;

/// A face's triangle on its plane.
type Flat = [[f32; 2]; 3];

struct Face {
    /// The draw it belongs to: those of one draw are not looked at against each other.
    draw: u64,
    at: f32,
    flat: Flat,
    layer: u8,
}

/// An axis, the side it looks to, the plane in steps of `10 * APART` and a square of it.
type Place = (u8, bool, i32, i32, i32);

/// The triangles' layers of a draw (`None`: all 0).
type OfDraw = Option<Arc<[u8]>>;

#[derive(Default)]
struct Layers {
    /// Draws seen in one frame so far (the frame).
    young: HashMap<u64, u64>,
    known: HashMap<u64, OfDraw>,
    faces: HashMap<Place, Vec<Face>>,
}

static LAYERS: Mutex<Option<Layers>> = Mutex::new(None);

/// The layers of the triangles of draw `key` (a hash of the mesh and where it stands), seen in
/// `frame`; `triangles` gives them in the world when they are asked for.
pub fn of(key: u64, frame: u64, triangles: impl FnOnce() -> Vec<[[f32; 3]; 3]>) -> OfDraw {
    let mut all = LAYERS.lock().expect("layers");
    let all = all.get_or_insert_with(Default::default);
    if let Some(l) = all.known.get(&key) {
        return l.clone();
    }
    match all.young.get(&key) {
        Some(&f) if f != frame => {}
        seen => {
            if seen.is_none() {
                // (Those of what moves: gone before they are many.)
                if all.young.len() > 20_000 {
                    all.young.clear();
                }
                all.young.insert(key, frame);
            }
            return None;
        }
    }
    all.young.remove(&key);
    let layers = all.add(key, &triangles());
    all.known.insert(key, layers.clone());
    layers
}

impl Layers {
    fn add(&mut self, draw: u64, triangles: &[[[f32; 3]; 3]]) -> OfDraw {
        let mut out = vec![0u8; triangles.len()];
        for (t, out) in triangles.iter().zip(&mut out) {
            let Some((axis, up, at, flat)) = flatten(t) else {
                continue;
            };
            let plane = at / (10.0 * APART);
            let squares = squares(&flat);
            // On its plane, and the next where it lies at the edge of one's step.
            let near = [plane - 0.1, plane + 0.1].map(|p| p.round() as i32);
            let planes = &near[..if near[0] == near[1] { 1 } else { 2 }];
            for (&p, &(x, y)) in planes
                .iter()
                .flat_map(|p| squares.iter().map(move |s| (p, s)))
            {
                for f in self.faces.get(&(axis, up, p, x, y)).into_iter().flatten() {
                    if f.draw != draw && (f.at - at).abs() < APART && overlap(&f.flat, &flat) {
                        *out = (*out).max(f.layer.saturating_add(1).min(8));
                    }
                }
            }
            for (x, y) in squares {
                let place = (axis, up, plane.round() as i32, x, y);
                self.faces.entry(place).or_default().push(Face {
                    draw,
                    at,
                    flat,
                    layer: *out,
                });
            }
        }
        out.iter().any(|&l| l > 0).then(|| out.into())
    }
}

/// The squares a face touches (a large one's first only).
fn squares(t: &Flat) -> Vec<(i32, i32)> {
    let range = |k: usize| {
        let (lo, hi) = bounds(t, k);
        let lo = (lo / CELL).floor() as i32;
        lo..=((hi / CELL).floor() as i32).min(lo + 15)
    };
    range(0)
        .flat_map(|x| range(1).map(move |y| (x, y)))
        .collect()
}

fn bounds(t: &Flat, k: usize) -> (f32, f32) {
    let of = t.map(|p| p[k]);
    let lo = of.into_iter().fold(f32::INFINITY, f32::min);
    (lo, of.into_iter().fold(f32::NEG_INFINITY, f32::max))
}

/// A triangle along the axes: the axis it faces, whether up along it, where on it, and the
/// triangle on that plane.
fn flatten(t: &[[f32; 3]; 3]) -> Option<(u8, bool, f32, Flat)> {
    let axis = (0..3).find(|&k| t.iter().all(|p| (p[k] - t[0][k]).abs() < APART / 4.0))?;
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    let flat = t.map(|p| [p[u], p[v]]);
    let a = twice_area(&flat);
    (a.abs() > 1e-6).then_some((axis as u8, a > 0.0, t[0][axis], flat))
}

fn twice_area([a, b, c]: &Flat) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])
}

/// Whether two triangles on one plane have an area in common: not when a line along a side of one
/// has them on its two sides (touching there by a rounding's width).
fn overlap(p: &Flat, q: &Flat) -> bool {
    const TOUCH: f32 = 1e-3;
    let parted = |p: &Flat, q: &Flat| {
        let turn = twice_area(p).signum();
        (0..3).any(|i| {
            let (a, b) = (p[i], p[(i + 1) % 3]);
            let d = [b[0] - a[0], b[1] - a[1]];
            let len = (d[0] * d[0] + d[1] * d[1]).sqrt().max(1e-9);
            let inside = |c: &[f32; 2]| turn * (d[0] * (c[1] - a[1]) - d[1] * (c[0] - a[0])) / len;
            q.iter().all(|c| inside(c) < TOUCH)
        })
    };
    !parted(p, q) && !parted(q, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles over the rectangle from `a` to `b` at height `y`.
    fn top(a: [f32; 2], b: [f32; 2], y: f32) -> Vec<[[f32; 3]; 3]> {
        let p = |x: f32, z: f32| [x, y, z];
        vec![
            [p(a[0], a[1]), p(b[0], a[1]), p(b[0], b[1])],
            [p(a[0], a[1]), p(b[0], b[1]), p(a[0], b[1])],
        ]
    }

    #[test]
    fn tops_of_walls_at_a_corner_are_in_layers() {
        let mut l = Layers::default();
        assert!(l.add(1, &top([0.0, 0.0], [5.0, 0.1], 2.0)).is_none());
        // Into it at the corner; beside it; over it; and once more.
        let corner = l.add(2, &top([0.0, 0.0], [0.1, 4.0], 2.0)).expect("on it");
        assert!(corner.contains(&1));
        assert!(l.add(3, &top([0.1, 0.1], [5.0, 4.0], 2.0)).is_none());
        assert!(l.add(4, &top([0.0, 0.0], [5.0, 0.1], 2.1)).is_none());
        let third = l.add(5, &top([0.0, 0.0], [0.1, 0.1], 2.0)).expect("on it");
        assert!(third.contains(&2));
    }

    #[test]
    fn what_moves_has_none() {
        for frame in 0..5 {
            let y = frame as f32;
            let key = 1000 + frame;
            let moving = || -> Vec<_> { panic!("looked at {y}") };
            assert!(of(key, frame, moving).is_none());
        }
        // Seen a second time: looked at, once.
        assert!(of(1004, 9, || top([0.0, 0.0], [1.0, 1.0], 77.0)).is_none());
        assert!(of(1004, 10, || panic!("known")).is_none());
    }
}
