// SPDX-License-Identifier: MIT
//! The picture: the pages over a dark ground, the buttons, the scroll bar, the page's number.

use crate::pages::{Pages, Raster};
use crate::view::{Button, View, BUTTONS};

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The ground (the blue grey of the game's windows), and the paper before its page is drawn.
const GROUND: [u8; 4] = [30, 30, 40, 255];
pub(crate) const PAPER: [u8; 4] = [232, 230, 226, 255];
/// A window's inside and its frame, and its letters.
const WINDOW: [f32; 3] = [34.0, 34.0, 46.0];
const FRAME: [f32; 3] = [200.0, 168.0, 24.0];
const LETTERS: [f32; 3] = [255.0, 240.0, 48.0];
/// The sliders: their rim's light and dark edge, the line along their middle, the brass knob.
const RIM: [[f32; 3]; 2] = [[232.0, 140.0, 36.0], [112.0, 56.0, 8.0]];
const LINE: [f32; 3] = [120.0, 120.0, 120.0];
const BRASS: [[f32; 3]; 2] = [[216.0, 184.0, 72.0], [72.0, 56.0, 8.0]];
/// The signs on the round buttons, along their middle and at their edges: the red of the game's
/// cross, the green of its tick.
const RED: [[f32; 3]; 2] = [[196.0, 8.0, 8.0], [72.0, 0.0, 0.0]];
const GREEN: [[f32; 3]; 2] = [[8.0, 176.0, 8.0], [0.0, 64.0, 0.0]];
const BLACK: [f32; 3] = [0.0; 3];
const WHITE: [f32; 3] = [255.0; 3];

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn smooth(from: f32, to: f32, v: f32) -> f32 {
    let t = ((v - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Frame {
    pub fn new(width: u32, height: u32) -> Frame {
        Frame {
            width,
            height,
            rgba: GROUND.repeat((width * height) as usize),
        }
    }

    /// Mix `c` over a pixel, covering it by `a`.
    fn over(&mut self, x: i32, y: i32, c: [f32; 3], a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let at = 4 * (y as usize * self.width as usize + x as usize);
        for (p, c) in self.rgba[at..at + 3].iter_mut().zip(c) {
            *p = (f32::from(*p) * (1.0 - a) + c * a).round() as u8;
        }
    }
}

/// The page's picture (or empty paper) over the frame, its left top at (`x`, `y`), `w` × `h`.
fn page(f: &mut Frame, raster: Option<&Raster>, (x, y, w, h): (i32, i32, i32, i32)) {
    let (fw, fh) = (f.width as i32, f.height as i32);
    let (x0, x1) = (x.clamp(0, fw), (x + w).clamp(0, fw));
    let (y0, y1) = (y.clamp(0, fh), (y + h).clamp(0, fh));
    if x0 >= x1 || y0 >= y1 || w <= 0 || h <= 0 {
        return;
    }
    let cells = (x1 - x0) as usize;
    let same = raster.is_some_and(|r| (r.width as i32, r.height as i32) == (w, h));
    for (row, out) in f
        .rgba
        .chunks_exact_mut(4 * fw as usize)
        .enumerate()
        .take(y1 as usize)
        .skip(y0 as usize)
    {
        let out = &mut out[4 * x0 as usize..4 * x1 as usize];
        let down = row as i32 - y;
        let Some(r) = raster else {
            for p in out.as_chunks_mut::<4>().0 {
                *p = PAPER;
            }
            continue;
        };
        let wide = r.width as usize;
        if same {
            let at = 4 * (down as usize * wide + (x0 - x) as usize);
            out.copy_from_slice(&r.rgba[at..at + 4 * cells]);
            continue;
        }
        // Another size than it was made in (the zoom is on its way): between the four nearest, in
        // 256ths.
        let place = |i: i32, n: i32, of: u32| {
            let p = ((f64::from(i) + 0.5) * f64::from(of) / f64::from(n) - 0.5).max(0.0);
            let a = (p as usize).min(of as usize - 1);
            (
                a,
                (a + 1).min(of as usize - 1),
                ((p - a as f64) * 256.0) as u32,
            )
        };
        let (ya, yb, yt) = place(down, h, r.height);
        let line = |y: usize| &r.rgba[4 * y * wide..4 * (y + 1) * wide];
        let (top, bottom) = (line(ya), line(yb));
        let step = u64::from(r.width) * 65536 / w as u64;
        let mut at = ((x0 - x) as u64 * step + step / 2).saturating_sub(32768);
        for p in out.as_chunks_mut::<4>().0 {
            let a = ((at >> 16) as usize).min(wide - 1);
            let b = (a + 1).min(wide - 1);
            let t = (at >> 8 & 255) as u32;
            for i in 0..3 {
                let mix =
                    |l: &[u8]| u32::from(l[4 * a + i]) * (256 - t) + u32::from(l[4 * b + i]) * t;
                p[i] = ((mix(top) * (256 - yt) + mix(bottom) * yt) >> 16) as u8;
            }
            p[3] = 255;
            at += step;
        }
    }
}

fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (dx, dy) = (x.abs() - w + r, y.abs() - h + r);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r
}

/// A rectangle (left, top, width, height) with round corners, covering by `a`; with `rim` only a
/// line of that width along its edge.
fn fill(
    f: &mut Frame,
    (x, y, w, h): (f32, f32, f32, f32),
    (r, rim): (f32, Option<f32>),
    c: [f32; 3],
    a: f32,
) {
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    for py in y.floor() as i32..=(y + h).ceil() as i32 {
        for px in x.floor() as i32..=(x + w).ceil() as i32 {
            let (u, v) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
            let d = rounded(u, v, w / 2.0, h / 2.0, r);
            let d = rim.map_or(d, |rim| (d + rim / 2.0).abs() - rim / 2.0);
            f.over(px, py, c, (0.5 - d).clamp(0.0, 1.0) * a);
        }
    }
}

/// A stroke with square ends: how far from its edge (negative inside), from its middle line `half`
/// as long, at the angle (`c`, `s`).
fn stroke(x: f32, y: f32, (c, s): (f32, f32), half: f32, width: f32) -> f32 {
    let (along, across) = (x * c + y * s, y * c - x * s);
    (along.abs() - half).max(across.abs() - width)
}

/// The steel ball of the game's round buttons: its colour at (`u`, `v`) of a circle of radius 1,
/// lit from the lower left, dark towards the upper right, with a bright rim.
fn ball(u: f32, v: f32) -> [f32; 3] {
    let lit = smooth(-0.75, 0.75, 0.62 * v - 0.78 * u);
    let inside = mix([4.0, 6.0, 8.0], WHITE, lit);
    let rim = mix(
        [112.0, 132.0, 138.0],
        [212.0, 228.0, 232.0],
        smooth(-0.8, 0.8, u - v),
    );
    mix(inside, rim, smooth(0.86, 0.91, u.hypot(v)))
}

/// A button as the game's are: the ball, a sign on it, a gloss over both. Held it is smaller, as if
/// pushed in.
fn button(f: &mut Frame, b: Button, (x, y, side): (f32, f32, f32), held: bool) {
    const DIAGONAL: f32 = std::f32::consts::FRAC_1_SQRT_2;
    let half = side / 2.0;
    let (cx, cy) = (x + half, y + half);
    let r = half * if held { 0.88 } else { 0.96 };
    let cover = |d: f32| (0.5 - d * r).clamp(0.0, 1.0);
    for py in y.floor() as i32..=(y + side).ceil() as i32 {
        for px in x.floor() as i32..=(x + side).ceil() as i32 {
            let (u, v) = ((px as f32 + 0.5 - cx) / r, (py as f32 + 0.5 - cy) / r);
            let far = u.hypot(v);
            // (A dark line around it, or it is lost on white paper.)
            f.over(px, py, BLACK, cover(far - 1.04));
            let edge = cover(far - 0.98);
            f.over(px, py, ball(u, v), edge);
            const WIDE: f32 = 0.15;
            let across = stroke(u, v, (1.0, 0.0), 0.52, WIDE);
            let (d, [light, dark]) = match b {
                Button::ZoomOut => (across, GREEN),
                Button::ZoomIn => (across.min(stroke(u, v, (0.0, 1.0), 0.52, WIDE)), GREEN),
                Button::Close => {
                    let one = stroke(u, v, (DIAGONAL, DIAGONAL), 0.68, WIDE);
                    let other = stroke(u, v, (DIAGONAL, -DIAGONAL), 0.68, WIDE);
                    (one.min(other), RED)
                }
            };
            let sign = mix(dark, light, smooth(0.0, WIDE, -d));
            f.over(px, py, sign, cover(d) * edge);
            let gloss = ((u - 0.34) / 0.17).hypot((v + 0.38) / 0.22);
            f.over(px, py, WHITE, (1.0 - smooth(0.45, 1.0, gloss)) * edge);
            if held {
                f.over(px, py, BLACK, 0.2 * edge);
            }
        }
    }
}

/// The scroll bar, as the game's sliders are, upright: a black groove with an orange rim and a line
/// along its middle, and a brass knob, as long as what is on the screen is of the document.
fn bar(f: &mut Frame, v: &View) {
    let Some(b) = v.bar() else {
        return;
    };
    let rail = (b.x + b.width * 0.12, b.top, b.width * 0.76, b.length);
    let round = rail.2 / 2.0;
    let rim = (b.width * 0.16).max(1.5);
    fill(f, rail, (round, None), BLACK, 0.85);
    fill(f, rail, (round, Some(rim)), RIM[1], 1.0);
    fill(f, rail, (round, Some(rim * 0.45)), RIM[0], 1.0);
    let line = (b.width * 0.1).max(1.0);
    let middle = b.x + b.width / 2.0;
    let way = (
        middle - line / 2.0,
        b.top + round,
        line,
        b.length - 2.0 * round,
    );
    fill(f, way, (line / 2.0, None), LINE, 1.0);
    // The knob: round across, brightest a little to the left of its middle.
    let (w, h) = (b.width, b.thumb_length);
    let (cx, cy) = (b.x + w / 2.0, b.thumb + h / 2.0);
    for py in b.thumb.floor() as i32..=(b.thumb + h).ceil() as i32 {
        for px in b.x.floor() as i32..=(b.x + w).ceil() as i32 {
            let (x, y) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
            let d = rounded(x, y, w / 2.0, h / 2.0, w / 2.0);
            // How far from the light's line along the capsule, in its radius.
            let end = (y.abs() - (h - w) / 2.0).max(0.0).copysign(y);
            let far = ((x + w * 0.12) / w * 2.0).hypot((end + w * 0.08) / w * 2.0);
            let mut c = mix(BRASS[0], BRASS[1], smooth(0.1, 1.05, far));
            if v.bar_held() {
                c = mix(c, WHITE, 0.25);
            }
            f.over(px, py, c, (0.5 - d).clamp(0.0, 1.0));
        }
    }
}

/// The page's number and how many there are, at the bottom right, in a window as the game's.
fn number(f: &mut Frame, v: &View, font: &[u8]) {
    use ab_glyph::{Font, ScaleFont};
    let Ok(font) = ab_glyph::FontRef::try_from_slice(font) else {
        return;
    };
    let text = format!("{} / {}", v.number() + 1, v.pages());
    let high = v.label();
    let font = font.as_scaled(high * 0.8);
    let width: f32 = text.chars().map(|c| font.h_advance(font.glyph_id(c))).sum();
    let pad = high * 0.4;
    // As far from the corner as the buttons above it.
    let edge = f.width.min(f.height) as f32 * 0.025;
    let (w, h) = (width + 2.0 * pad, high);
    let (x, y) = (f.width as f32 - edge - w, f.height as f32 - edge - h);
    fill(f, (x, y, w, h), (0.0, None), WINDOW, 0.85);
    let line = (high * 0.07).max(1.0);
    fill(f, (x, y, w, h), (0.0, Some(line)), FRAME, 1.0);
    let base = y + (h + font.ascent() + font.descent()) / 2.0;
    let mut at = x + pad;
    for c in text.chars() {
        let id = font.glyph_id(c);
        let glyph = id.with_scale_and_position(high * 0.8, ab_glyph::point(at, base));
        if let Some(o) = font.outline_glyph(glyph) {
            let b = o.px_bounds();
            o.draw(|gx, gy, a| {
                f.over(
                    b.min.x as i32 + gx as i32,
                    b.min.y as i32 + gy as i32,
                    LETTERS,
                    a,
                );
            });
        }
        at += font.h_advance(id);
    }
}

/// What the view shows, as a picture of the screen's size.
pub fn frame(v: &View, pages: &Pages, (width, height): (u32, u32), font: &[u8]) -> Frame {
    let mut f = Frame::new(width, height);
    for i in v.visible() {
        let p = v.on_screen(i);
        let at = (
            p.x.round() as i32,
            p.y.round() as i32,
            p.w.round() as i32,
            p.h.round() as i32,
        );
        page(&mut f, pages.get(i), at);
    }
    for b in BUTTONS {
        button(&mut f, b, v.button(b), v.held(b));
    }
    bar(&mut f, v);
    number(&mut f, v, font);
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(width: u32, height: u32) -> Raster {
        let rgba = (0..width * height)
            .flat_map(|i| {
                let v = if (i % width / 8 + i / width / 8).is_multiple_of(2) {
                    250
                } else {
                    10
                };
                [v, v / 2, 5, 255]
            })
            .collect();
        Raster {
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn a_page_is_copied_in_its_size_and_scaled_in_another() {
        let r = checks(64, 48);
        for (x, y) in [(10, 5), (-20, -30), (80, 70)] {
            let mut f = Frame::new(100, 80);
            page(&mut f, Some(&r), (x, y, 64, 48));
            for py in 0..80i32 {
                for px in 0..100i32 {
                    let at = 4 * (py * 100 + px) as usize;
                    let (u, v) = (px - x, py - y);
                    let want = if (0..64).contains(&u) && (0..48).contains(&v) {
                        let s = 4 * (v * 64 + u) as usize;
                        &r.rgba[s..s + 4]
                    } else {
                        &GROUND[..]
                    };
                    assert_eq!(&f.rgba[at..at + 4], want, "{px},{py}");
                }
            }
        }
        // Twice as large: the fields' middles keep their colours, nothing beyond is touched.
        let mut f = Frame::new(200, 120);
        page(&mut f, Some(&r), (30, 10, 128, 96));
        let at = |x: usize, y: usize| f.rgba[4 * (y * 200 + x)];
        assert_eq!((at(38, 18), at(54, 18), at(38, 34)), (250, 10, 10));
        assert_eq!((at(29, 18), at(158, 18)), (GROUND[0], GROUND[0]));
    }

    #[test]
    fn the_buttons_are_the_games_balls() {
        let mut f = Frame::new(100, 100);
        button(&mut f, Button::Close, (0.0, 0.0, 100.0), false);
        let at = |x: usize, y: usize| <[u8; 3]>::try_from(&f.rgba[4 * (y * 100 + x)..][..3]);
        let [red, green, blue] = at(50, 50).expect("a pixel");
        assert!(red > 150 && green < 40 && blue < 40, "the cross");
        assert_eq!(at(1, 1).expect("a pixel"), GROUND[..3], "round");
        let bright = |p: [u8; 3]| p.iter().map(|&v| u32::from(v)).sum::<u32>();
        let (low, high) = (at(22, 62), at(84, 50));
        assert!(bright(low.expect("a pixel")) > 2 * bright(high.expect("a pixel")));
    }
}
