// SPDX-License-Identifier: MIT
//! The action menu (talk, use, look), which comes up while the mouse button is held on something:
//! larger. The original's is 122 by 60 pixels whatever the resolution, so at 1600x1200 a tenth of
//! the screen's width. Here it is at least twice as large, and from 720 lines on it grows with the
//! screen.
//!
//! The game's function finds the place, tells which of the three the mouse is at (by the distance
//! from each one's middle) and blits one picture while the menu opens, then three pieces side by
//! side. It goes on doing so: the mouse is put before it as if the menu had its size, and its
//! pictures become one over the frame, smoothed as the pointer's is.

use super::*;
use rc_platform::gamepad::Choice;
use rc_platform::overlay::OverlayImage;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// The menu's size, and its middle in it: the place the game keeps at least that far from the
/// screen's edges.
const SIZE: (i32, i32) = (122, 60);
const MIDDLE: (i32, i32) = (61, 30);

/// A piece of the menu the game blits: the surface, from which column on, how many, and how many
/// rows.
type Piece = (u32, i32, i32, i32);

/// The menu as the game is drawing it.
#[derive(Default)]
struct Menu {
    /// The game's function runs: what it blits is the menu.
    drawing: bool,
    pieces: Vec<Piece>,
    /// Where the game had its middle last.
    middle: Option<(i32, i32)>,
    /// Where it is for the finger that holds: it stays there, also when the camera moves.
    placed: Option<(i32, i32)>,
    /// The finger's menu was made to open faster.
    hurried: bool,
}

static MENU: Mutex<Menu> = Mutex::new(Menu {
    drawing: false,
    pieces: Vec::new(),
    middle: None,
    placed: None,
    hurried: false,
});

/// The picture to lay over the frame: its middle on the game's screen, how much larger than the
/// original's it is, the pixels and their hash.
struct Shown {
    middle: (i32, i32),
    scale: f32,
    pixels: Arc<Vec<[u8; 4]>>,
    key: u64,
    /// The pointer, where the game draws it itself: its surface and place.
    pointer: Option<(u32, i32, i32)>,
}

static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// How much larger than the original's on a screen this high.
fn scale(height: u32) -> f32 {
    (height as f32 / 360.0).max(2.0)
}

/// Where the bar at the bottom begins, as a share of the screen's height.
const BAR: f32 = 0.86;

/// The middles of the three, from the menu's, and how far from one a finger still means it (the
/// game's own 20 pixels are a mouse's).
const MIDDLES: [(i32, i32); 3] = [(-39, 0), (0, -10), (38, 0)];
const REACH: i32 = 34;

/// A finger's place in the game's small menu, put on the one of the three it means.
fn meant(seen: (i32, i32), middle: (i32, i32)) -> (i32, i32) {
    let far = |&(x, y): &(i32, i32)| {
        let (dx, dy) = (seen.0 - middle.0 - x, seen.1 - middle.1 - y);
        dx * dx + dy * dy
    };
    let nearest = MIDDLES.iter().min_by_key(|m| far(m)).expect("three");
    if far(nearest) <= REACH * REACH {
        (middle.0 + nearest.0, middle.1 + nearest.1)
    } else {
        seen
    }
}

/// Where the game's small menu has the mouse for what a gamepad's stick chooses: in the middle of it,
/// or below all three.
fn chosen(choice: Choice, middle: (i32, i32)) -> (i32, i32) {
    let (x, y) = match choice {
        Choice::Of(k) => MIDDLES[k.min(2)],
        Choice::Open => (0, SIZE.1),
    };
    (middle.0 + x, middle.1 + y)
}

/// The game's menu opens for 550 milliseconds and takes no choice before; for a finger, which has
/// waited already, it opens so much sooner.
const SOONER: u32 = 400;

/// How much larger still the menu is for a finger.
const FINGER: f32 = 1.25;

/// The menu's middle with the menu clear of the finger that holds (at the height `finger`).
fn above(middle: (i32, i32), finger: Option<i32>, scale: f32, height: u32) -> (i32, i32) {
    let half = (SIZE.1 as f32 * scale / 2.0) as i32;
    let clear = |y: i32| y - half - height as i32 / 24;
    (
        middle.0,
        finger.map_or(middle.1, |y| middle.1.min(clear(y))),
    )
}

/// Where the middle of the menu `scale` times as large goes: where the game has it, as far as the
/// menu fits on the screen (`margin`: how far that goes on beyond the game's at each side).
fn place(middle: (i32, i32), scale: f32, (w, h): (u32, u32), margin: i32) -> (i32, i32) {
    let half = |n: i32| (n as f32 * scale / 2.0).ceil() as i32;
    let (hw, hh) = (half(SIZE.0), half(SIZE.1));
    let within = |v: i32, lo: i32, hi: i32| v.min(hi).max(lo);
    (
        within(middle.0, hw - margin, w as i32 + margin - hw),
        // Above the bar: the game takes no click there.
        within(middle.1, hh, (h as f32 * BAR) as i32 - hh),
    )
}

/// The mouse as the game has to see it for its own, smaller menu.
fn mouse_for(mouse: (i32, i32), middle: (i32, i32), placed: (i32, i32), scale: f32) -> (i32, i32) {
    let one = |m: i32, c: i32, p: i32| c + ((m - p) as f32 / scale).round() as i32;
    (
        one(mouse.0, middle.0, placed.0),
        one(mouse.1, middle.1, placed.1),
    )
}

/// The game's screen without the margins, and its margin.
pub fn screen(m: Mem) -> Option<((u32, u32), i32)> {
    let dst = m.ld32(build().screen);
    let ox = rc_hle::ddraw::margin_of(m, dst);
    let (_, w, h, _, _) = rc_hle::ddraw::surface_of(m, dst)?;
    Some(((w - 2 * ox, h), ox as i32))
}

/// The game's function that draws the menu (nothing while it is closed).
pub fn draw(c: &mut Cpu) {
    let (m, b) = (c.mem(), build());
    let Some((size, margin)) = screen(m) else {
        return call_original(c, b.action_menu);
    };
    // A finger covers what it holds: the menu goes above it, and is larger.
    let finger = rc_platform::gestures::held().map(|(_, y)| y as i32);
    // With a gamepad the stick chooses (it has no finger in the way).
    let choice = rc_platform::gamepad::choice();
    let held = finger.is_some() || choice.is_some();
    let scale = scale(size.1) * if held { FINGER } else { 1.0 };
    let (middle, stays) = {
        let mut menu = MENU.lock().expect("action menu");
        menu.drawing = true;
        menu.pieces.clear();
        if !held {
            (menu.placed, menu.hurried) = (None, false);
        }
        (menu.middle, menu.placed)
    };
    let placed = |middle| {
        stays.unwrap_or_else(|| place(above(middle, finger, scale, size.1), scale, size, margin))
    };
    // (It opens with one picture, the mouse matters after that: its place is known by then.)
    let at = b.action_mouse;
    let mouse = (m.ld32(at) as i32, m.ld32(at + 4) as i32);
    if let Some(middle) = middle {
        let mut seen = mouse_for(mouse, middle, placed(middle), scale);
        if finger.is_some() {
            seen = meant(seen, middle);
        }
        if let Some(choice) = choice {
            seen = chosen(choice, middle);
        }
        m.st32(at, seen.0 as u32);
        m.st32(at + 4, seen.1 as u32);
    }
    call_original(c, b.action_menu);
    m.st32(at, mouse.0 as u32);
    m.st32(at + 4, mouse.1 as u32);

    let mut menu = MENU.lock().expect("action menu");
    menu.drawing = false;
    // (One picture while it opens, three once it is open.)
    let opens = menu.pieces.len() == 1;
    rc_platform::gestures::set_busy(opens);
    rc_platform::gamepad::set_busy(opens);
    if menu.pieces.is_empty() {
        menu.middle = None;
        return;
    }
    if opens && held && !menu.hurried {
        menu.hurried = true;
        let since = m.ld32(b.action_since);
        m.st32(b.action_since, since.wrapping_sub(SOONER));
    }
    let Some(middle) = menu.middle else {
        return;
    };
    let at = placed(middle);
    if held {
        menu.placed = Some(at);
    }
    let pixels = compose(m, &menu.pieces);
    let mut key = DefaultHasher::new();
    pixels.hash(&mut key);
    *SHOWN.lock().expect("action menu") = Some(Shown {
        middle: at,
        scale,
        key: key.finish(),
        pixels: Arc::new(pixels),
        pointer: None,
    });
}

/// A sprite the game blits (its arguments): whether it is a piece of the menu, which is not blitted.
pub fn piece(a: &[i32; 7]) -> bool {
    let mut menu = MENU.lock().expect("action menu");
    if !menu.drawing {
        return false;
    }
    menu.middle = Some((a[1] - a[3] + MIDDLE.0, a[2] - a[4] + MIDDLE.1));
    menu.pieces.push((a[0] as u32, a[3], a[5], a[6]));
    true
}

/// A sprite after the menu, right at the mouse: the pointer, which belongs over the menu (where it
/// is the system's, the game blits none).
pub fn under_pointer(a: &[i32; 7], mouse: (i32, i32)) {
    if (a[1], a[2]) == mouse {
        if let Some(s) = SHOWN.lock().expect("action menu").as_mut() {
            s.pointer = Some((a[0] as u32, a[1], a[2]));
        }
    }
}

/// The pieces beside each other as one picture, transparent around it.
fn compose(m: Mem, pieces: &[Piece]) -> Vec<[u8; 4]> {
    let mut out = vec![[0u8; 4]; (SIZE.0 * SIZE.1) as usize];
    for &(surface, from, columns, rows) in pieces {
        let Some(s) = rc_hle::ddraw::info(m, surface) else {
            continue;
        };
        let rgba = rc_hle::ddraw::keyed_rgba8(m, &s);
        let rgba = rgba.as_chunks::<4>().0;
        let to = (from.saturating_add(columns))
            .min(s.width as i32)
            .min(SIZE.0);
        for y in 0..rows.min(s.height as i32).min(SIZE.1) {
            for x in from.max(0)..to {
                out[(y * SIZE.0 + x) as usize] = rgba[(y * s.width as i32 + x) as usize];
            }
        }
    }
    out
}

/// `src` (`w` × `h`) at `size`, each pixel the mean of what it covers, colours times coverage.
fn resize(src: &[[u8; 4]], (w, h): (usize, usize), size: (u32, u32)) -> Vec<[f32; 4]> {
    let (sx, sy) = (w as f32 / size.0 as f32, h as f32 / size.1 as f32);
    // The source's pixels from `from` to `to`, and how much of each.
    let covered = |from: f32, to: f32, n: usize| {
        (from as usize..n.min(to.ceil() as usize)).map(move |i| {
            let part = (to.min(i as f32 + 1.0) - from.max(i as f32)).max(0.0);
            (i, part)
        })
    };
    let mut out = Vec::with_capacity((size.0 * size.1) as usize);
    for y in 0..size.1 {
        for x in 0..size.0 {
            let (mut sum, mut all) = ([0.0f32; 4], 0.0f32);
            for (j, py) in covered(y as f32 * sy, (y + 1) as f32 * sy, h) {
                for (i, px) in covered(x as f32 * sx, (x + 1) as f32 * sx, w) {
                    let p = src[j * w + i].map(f32::from);
                    let (part, a) = (px * py, p[3] / 255.0);
                    all += part;
                    for k in 0..3 {
                        sum[k] += p[k] * a * part;
                    }
                    sum[3] += a * part;
                }
            }
            out.push(sum.map(|v| v / all.max(1e-6)));
        }
    }
    out
}

/// The menu over the frame about to be shown (`scale`: how many of its pixels one of the screen's
/// is).
pub fn over(m: Mem, list: &mut Vec<OverlayImage>, _: u32, _: u32, scale: f32) {
    let Some(s) = SHOWN.lock().expect("action menu").take() else {
        return;
    };
    let margin = screen(m).map_or(0, |s| s.1);
    let size = (
        (SIZE.0 as f32 * s.scale * scale).round().max(1.0) as u32,
        (SIZE.1 as f32 * s.scale * scale).round().max(1.0) as u32,
    );
    let at = (
        ((s.middle.0 + margin) as f32 * scale - size.0 as f32 / 2.0).round() as i32,
        (s.middle.1 as f32 * scale - size.1 as f32 / 2.0).round() as i32,
    );
    let pixels = s.pixels;
    let four = || {
        let (w, h) = (SIZE.0 as usize, SIZE.1 as usize);
        let four = rc_hle::upscale::scale4x(&pixels, w, h);
        resize(&four, (4 * w, 4 * h), size)
    };
    list.push(picture((s.key, size), at, size, four));
    let pointer = s.pointer.and_then(|(surface, x, y)| {
        let i = rc_hle::ddraw::info(m, surface)?;
        (i.width.max(i.height) <= POINTER_MAX).then_some((i, x, y))
    });
    if let Some((i, x, y)) = pointer {
        let rgba = rc_hle::ddraw::keyed_rgba8(m, &i);
        let size = [i.width, i.height].map(|n| (n as f32 * scale).round().max(1.0) as u32);
        let at = [x + margin, y].map(|n| (n as f32 * scale).round() as i32);
        let (size, at) = ((size[0], size[1]), (at[0], at[1]));
        list.push(picture((&rgba, size), at, size, || {
            let source = (i.width as usize, i.height as usize);
            resize(rgba.as_chunks::<4>().0, source, size)
        }));
    }
}

/// The pointer a gamepad leads, as the game drew it for the frame about to be shown.
static PAD_POINTER: Mutex<Option<rc_platform::cursor::Image>> = Mutex::new(None);

pub fn pad_pointer(i: rc_platform::cursor::Image) {
    *PAD_POINTER.lock().expect("pointer") = Some(i);
}

/// How high the pointer is drawn, as a share of the screen's height: it is seen from a sofa.
const POINTER_HIGH: f32 = 1.0 / 17.0;

/// It over all else, smoothed as the system's is (`smooth_pointer`).
pub fn pointer_over(list: &mut Vec<OverlayImage>, scale: f32) {
    let Some(i) = PAD_POINTER.lock().expect("pointer").take() else {
        return;
    };
    let (x, y) = rc_platform::gamepad::pointer();
    let high = (rc_hle::ddraw::screen_size().1 as f32 * scale * POINTER_HIGH).max(8.0);
    let size = (
        (high * i.width as f32 / i.height as f32).round() as u32,
        high.round() as u32,
    );
    let at = ((x * scale).round() as i32, (y * scale).round() as i32);
    list.push(picture((&i.rgba, size), at, size, || {
        let (w, h) = (i.width as usize, i.height as usize);
        let four = rc_hle::upscale::scale4x(i.rgba.as_chunks::<4>().0, w, h);
        resize(&four, (4 * w, 4 * h), size)
    }));
}

/// The picture `made` (colours times coverage) as one over the frame, made once per `key`.
fn picture(
    key: impl Hash,
    at: (i32, i32),
    size: (u32, u32),
    made: impl Fn() -> Vec<[f32; 4]>,
) -> OverlayImage {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    let pixels = OnceLock::new();
    OverlayImage::make(hasher.finish(), at, size, None, |frame, _, _| {
        let pixels = pixels.get_or_init(&made);
        for (d, p) in frame.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
            for k in 0..3 {
                d[k] = (p[k] + f32::from(d[k]) * (1.0 - p[3])).round() as u8;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// At the middle of each of the three drawn, the game sees the mouse at the middle of its own.
    #[test]
    fn the_mouse_is_where_the_game_looks_for_it() {
        for (h, middle) in [(480, (320, 240)), (720, (60, 30)), (1200, (900, 1170))] {
            let (s, size) = (scale(h), (h / 3 * 4, h));
            let placed = place(middle, s, size, 0);
            for (x, y) in [(-39, 0), (0, -10), (38, 0)] {
                let mouse = (
                    placed.0 + (x as f32 * s).round() as i32,
                    placed.1 + (y as f32 * s).round() as i32,
                );
                let seen = mouse_for(mouse, middle, placed, s);
                assert_eq!(seen, (middle.0 + x, middle.1 + y));
            }
        }
    }

    #[test]
    fn it_is_large_and_stays_on_the_screen() {
        assert_eq!((scale(480), scale(720), scale(1080)), (2.0, 2.0, 3.0));
        assert_eq!(place((60, 30), 2.0, (640, 480), 0), (122, 60));
        assert_eq!(place((60, 450), 2.0, (640, 480), 106), (60, 352));
        assert_eq!(place((580, 240), 2.0, (640, 480), 0), (518, 240));
    }

    #[test]
    fn a_finger_means_the_nearest_one() {
        let c = (300, 200);
        assert_eq!(meant((262, 180), c), (261, 200));
        assert_eq!(meant((310, 165), c), (300, 190));
        assert_eq!(meant((360, 190), c), (338, 200));
        // Where it lay when the menu came up it means none.
        assert_eq!(meant((300, 238), c), (300, 238));
    }

    #[test]
    fn a_stick_chooses_one_or_none() {
        let c = (300, 200);
        for (k, m) in MIDDLES.into_iter().enumerate() {
            assert_eq!(chosen(Choice::Of(k), c), (c.0 + m.0, c.1 + m.1));
        }
        // The game takes 20 pixels from a middle for it.
        let (x, y) = chosen(Choice::Open, c);
        let far = |m: &(i32, i32)| (x - c.0 - m.0).pow(2) + (y - c.1 - m.1).pow(2);
        assert!(MIDDLES.iter().all(|m| far(m) > 20 * 20));
    }

    #[test]
    fn it_is_above_the_finger_that_holds() {
        assert_eq!(above((300, 240), None, 2.5, 480), (300, 240));
        assert_eq!(above((300, 240), Some(250), 2.5, 480), (300, 155));
        assert_eq!(above((300, 100), Some(250), 2.5, 480), (300, 100));
    }

    #[test]
    fn resized_pictures_keep_their_colour() {
        let src = [
            [200, 100, 0, 255],
            [9, 9, 9, 0],
            [200, 100, 0, 255],
            [9, 9, 9, 0],
        ];
        assert_eq!(resize(&src, (2, 2), (1, 1)), [[100.0, 50.0, 0.0, 0.5]]);
        let large = resize(&src, (2, 2), (4, 4));
        assert_eq!((large[0][0], large[0][3], large[3][3]), (200.0, 1.0, 0.0));
    }
}
