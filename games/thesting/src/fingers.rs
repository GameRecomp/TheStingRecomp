// SPDX-License-Identifier: MIT
//! What a touch screen's fingers and a gamepad's pointer find on the game's screen
//! (`rc_platform::gestures`, `gamepad`): the world, the interface over it, a menu. The game keeps a list of its interface's rectangles itself, by
//! which it tells whether the mouse is on the world: the bar at the bottom, the map, and the whole
//! screen while a menu is open.

use super::*;
use rc_platform::gamepad::{self, Switch};
use rc_platform::gestures::{self, Keys, Rect, Scene};

const MENU: gestures::Key = (0x3b, 0x70); // F1
const ESCAPE: gestures::Key = (0x01, 0x1b);

/// The bar's plate with the money, as parts of the screen's width and height: it opens the menu.
/// (On a touch screen only; with a mouse it does nothing, as in the original.)
const CASH: Rect = [0.44, 0.86, 0.12, 0.11];

/// "Back" on the options menu's first page, the one page Escape does not leave (parts of the
/// screen's width and height; the same in all releases).
const LEAVE: (f32, f32) = (0.5, 0.77);

type Point = (f32, f32);

/// The bar's round ends, which open the map and the bag.
const MAP: (f32, f32) = (0.057, 0.91);
const BAG: (f32, f32) = (0.943, 0.91);
/// In the open bag: what closes it, what turns its pages back and on.
const BAG_CLOSE: (f32, f32) = (0.9, 0.91);
const BAG_BACK: (f32, f32) = (0.401, 0.91);
const BAG_ON: (f32, f32) = (0.301, 0.91);
/// In the open map, as parts of it: what closes it, and how much at the top and the bottom is its
/// frame and not the streets.
const MAP_CLOSE: (f32, f32) = (0.942, 0.06);
const MAP_FRAME: (f32, f32) = (0.12, 0.08);

/// Things farther ahead than this are none a gamepad goes to by itself: a city's are hundreds.
const NEAR: f32 = 4.0;

/// The options menu ran in this frame, on its first page.
static FIRST_PAGE: AtomicBool = AtomicBool::new(false);
/// That page is what the frame about to be shown has in front.
static FIRST_PAGE_NOW: AtomicBool = AtomicBool::new(false);
/// What can be chosen on it.
static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);

/// The options menu's frame, on the page `page` (0 the first), with what can be chosen on it.
pub fn menu_shown(page: u32, shown: Shown) {
    FIRST_PAGE.store(page == 0, Ordering::Relaxed);
    *SHOWN.lock().expect("shown") = Some(shown);
}

pub fn register() {
    gestures::set(Keys {
        menu: MENU,
        cancel: ESCAPE,
    });
    gamepad::set(gamepad::Keys {
        menu: MENU,
        cancel: ESCAPE,
        // Matt and up to three others, by the keys 1 to 4.
        figures: [(2, 0x31), (3, 0x32), (4, 0x33), (5, 0x34)],
    });
}

/// The things of the world that can be clicked and their places on the screen, the player's figure
/// first apart: the game has a box in the world around each (six floats from 0x4c on).
fn things(m: Mem) -> (Option<Point>, Vec<Point>) {
    let b = build();
    let Some(to) = rc_hle::d3d::world_to_screen() else {
        return (None, Vec::new());
    };
    let place = |object: u32| {
        let f = |k: u32| f32::from_bits(m.ld32(object + 0x4c + 4 * k));
        to([0, 1, 2].map(|k| (f(k) + f(k + 3)) / 2.0))
    };
    let own = m.ld32(b.own);
    let (list, n) = (m.ld32(b.visible), m.ld32(b.visible + 4).min(4096));
    let all = (0..n)
        .filter(|_| list != 0)
        .map(|i| m.ld32(list + 20 * i + 8))
        .filter(|&o| o != 0 && o != own && clickable(m, o))
        .filter_map(place)
        .filter(|p| p[2] < NEAR);
    let figure = (own != 0).then(|| place(own)).flatten();
    (
        figure.map(|p| (p[0], p[1])),
        all.map(|p| (p[0], p[1])).collect(),
    )
}

/// Whether an object's properties say that it can be clicked.
fn clickable(m: Mem, object: u32) -> bool {
    let there = |p: u32| (p != 0).then_some(p);
    let options = there(m.ld32(object + 0x7c)).and_then(|model| there(m.ld32(model + 0x5c)));
    m.ld32(object + 0x2c) == 2 && options.is_some_and(|o| m.ld8(o + 0x18) != 0)
}

/// The rectangles of the interface on a screen of `w` × `h`, and how many of them are all of it.
fn interface(rects: impl Iterator<Item = [i32; 4]>, (w, h): (i32, i32)) -> (Vec<[i32; 4]>, usize) {
    let all: Vec<[i32; 4]> = rects.filter(|[l, t, r, b]| r > l && b > t).collect();
    let menu = all
        .iter()
        .filter(|&&[l, t, r, b]| l <= 0 && t <= 0 && r >= w && b >= h)
        .count();
    (all, menu)
}

/// Tells what is where in the frame about to be shown.
pub fn scene(m: Mem) {
    let b = build();
    let Some(((w, h), margin)) = action_menu::screen(m) else {
        return;
    };
    let (list, n) = (m.ld32(b.interface), m.ld32(b.interface + 4).min(64));
    let rects = (0..n)
        .filter(|_| list != 0)
        .map(|i| [0, 4, 8, 12].map(|k| m.ld32(list + 16 * i + k) as i32));
    let (rects, covered) = interface(rects, (w as i32, h as i32));
    let carrying = m.ld32(b.carried) != 0;
    let window = b.windows.iter().any(|&a| m.ld32(a) != 0);
    let playing = rc_hle::amstream::playing();
    let x0 = margin as f32;
    let (w, h) = (w as f32, h as f32);
    let first = FIRST_PAGE.swap(false, Ordering::Relaxed) && covered == 1 && !playing;
    FIRST_PAGE_NOW.store(first, Ordering::Relaxed);
    gestures::set_scene(Scene {
        size: (w + 2.0 * x0, h),
        carrying,
        menu: covered > 0 || window || playing,
        // (One over it, the list of saved games, say, does go with Escape.)
        leave: first.then_some((x0 + LEAVE.0 * w, LEAVE.1 * h)),
        interface: rects
            .iter()
            .map(|&[l, t, r, b]| [l as f32 + x0, t as f32, (r - l) as f32, (b - t) as f32])
            .collect(),
        keys: vec![(
            [x0 + CASH[0] * w, CASH[1] * h, CASH[2] * w, CASH[3] * h],
            MENU,
        )],
        pages: rc_hle::webbrowser::shown()
            .into_iter()
            .map(|(x, y, w, h)| [x as f32 + x0, y as f32, w as f32, h as f32])
            .collect(),
    });
    if gamepad::in_use() {
        for_gamepad(m, (w, h, x0), covered > 0 || window || playing, &rects);
    }
}

/// The same for a gamepad's pointer, on a screen of `w` × `h` with a margin.
fn for_gamepad(m: Mem, (w, h, x0): (f32, f32, f32), menu: bool, rects: &[[i32; 4]]) {
    let b = build();
    let at = |(x, y): (f32, f32)| (x0 + x * w, y * h);
    // (From parts of the screen from its middle.)
    let place = |[l, t, r, b]: [f32; 4]| {
        let (x, y) = (
            |v: f32| x0 + (v + 1.0) / 2.0 * w,
            |v: f32| (v + 1.0) / 2.0 * h,
        );
        [x(l), y(t), x(r) - x(l), y(b) - y(t)]
    };
    let shown = SHOWN.lock().expect("shown").take().unwrap_or_default();
    let lines: Vec<Rect> = shown.lines.into_iter().map(place).collect();
    let sliders: Vec<_> = shown
        .sliders
        .into_iter()
        .map(|(r, arrow)| {
            let (r, arrow) = (place(r), arrow / 2.0 * w);
            let y = r[1] + r[3] / 2.0;
            // (The arrow is the outer half of it.)
            let up = r[0] + r[2] - arrow / 4.0;
            (r, (r[0] + arrow / 4.0, y), (up, y))
        })
        .collect();
    let (figure, things) = if menu { (None, Vec::new()) } else { things(m) };
    let beside = |p: &(f32, f32)| {
        let on = |r: &[i32; 4]| {
            let [l, t, r, b] = r.map(|v| v as f32);
            (l..r).contains(&p.0) && (t..b).contains(&p.1)
        };
        (-x0..w + x0).contains(&p.0) && (0.0..h).contains(&p.1) && !rects.iter().any(on)
    };
    let hovered = m.ld32(b.hovered);
    // The map is the one part of the interface above the bar that is not all of the screen.
    let map = rects
        .iter()
        .map(|r| r.map(|v| v as f32))
        .find(|[l, t, r, b]| *b < h * 0.8 && b - t < h * 0.7 && r - l < w * 0.7)
        .filter(|_| !menu)
        .map(|[l, t, r, b]| [l + x0, t, r - l, b - t]);
    let first = FIRST_PAGE_NOW.load(Ordering::Relaxed);
    // (One is drawn several times over; and the bar's ends do nothing while a menu is open.)
    static DRAWER: AtomicBool = AtomicBool::new(false);
    let places = rc_hle::raster::places(DRAWER.load(Ordering::Relaxed));
    let middle = |[x, y, w, h]: [f32; 4]| (x + w / 2.0, y + h / 2.0);
    let near = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).hypot(p.1 - q.1) < h * 0.03;
    let mut buttons: Vec<(f32, f32)> = Vec::new();
    for p in places.flat.into_iter().filter(|_| menu).map(middle) {
        if !buttons.iter().any(|&q| near(p, q)) {
            buttons.push(p);
        }
    }
    // The bag, and the saved games, which are laid out alike, have buttons on the bar; what is in
    // them is in perspective as the world is, which stands still behind them.
    let bag = [BAG_CLOSE, BAG_BACK, BAG_ON]
        .iter()
        .all(|&k| buttons.iter().any(|&q| near(at(k), q)));
    DRAWER.store(bag, Ordering::Relaxed);
    if bag {
        // (A thing is several draws.)
        let mut all: Vec<[f32; 4]> = Vec::new();
        for [x, y, w, h] in places.solid {
            let touches = |r: &&mut [f32; 4]| {
                x < r[0] + r[2] && r[0] < x + w && y < r[1] + r[3] && r[1] < y + h
            };
            match all.iter_mut().find(touches) {
                Some(r) => {
                    let (l, t) = (r[0].min(x), r[1].min(y));
                    let (e, b) = ((r[0] + r[2]).max(x + w), (r[1] + r[3]).max(y + h));
                    *r = [l, t, e - l, b - t];
                }
                None => all.push([x, y, w, h]),
            }
        }
        buttons.extend(all.into_iter().map(middle));
    } else {
        buttons.retain(|&p| ![MAP, BAG].iter().any(|&k| near(at(k), p)));
    }
    // A window that asks yes or no hears no key: no is the one to the right of the two.
    let no = match buttons[..] {
        [a, b] if lines.is_empty() && (a.1 - b.1).abs() < h * 0.02 => {
            Some(if a.0 > b.0 { a } else { b })
        }
        _ => None,
    };
    gamepad::set_scene(gamepad::Scene {
        size: (w + 2.0 * x0, h),
        menu,
        leave: if first { Some(at(LEAVE)) } else { no },
        page: !rc_hle::webbrowser::shown().is_empty(),
        lines,
        sliders,
        buttons,
        things: things
            .into_iter()
            .filter(beside)
            .map(|p| (p.0 + x0, p.1))
            .collect(),
        lit: hovered != 0 && hovered != m.ld32(b.own),
        figure: figure.filter(beside).map(|p| (p.0 + x0, p.1)),
        bag: Switch {
            open: bag,
            at: Some(at(if bag { BAG_CLOSE } else { BAG })),
            then: Some(at((0.5, 0.45))),
        },
        map: Switch {
            open: map.is_some(),
            at: Some(map.map_or(at(MAP), |[l, t, w, h]| {
                (l + MAP_CLOSE.0 * w, t + MAP_CLOSE.1 * h)
            })),
            then: Some(at((0.18, 0.2))),
        },
        turn: bag.then(|| (at(BAG_BACK), at(BAG_ON))),
        streets: map.map(|[l, t, w, h]| {
            let (top, bottom) = (MAP_FRAME.0 * h, MAP_FRAME.1 * h);
            [l, t + top, w, h - top - bottom]
        }),
    });
}

/// The object the game lights up under the mouse is drawn (or none is): while two fingers are on
/// the world everything that can be clicked is lit up, so one sees what there is. The game has a
/// list of what is on the screen, by which it finds what the mouse is on.
pub fn light_up(c: &mut Cpu) {
    if !gestures::several() && !gamepad::all() {
        return;
    }
    let (m, b) = (c.mem(), build());
    let (list, n) = (m.ld32(b.visible), m.ld32(b.visible + 4).min(4096));
    let (own, lit) = (m.ld32(b.own), m.ld32(b.hovered));
    let there = |p: u32| (p != 0).then_some(p);
    let mut all: Vec<u32> = (0..n)
        .filter(|_| list != 0)
        .filter_map(|i| there(m.ld32(list + 20 * i + 8)))
        .filter(|&o| o != own && o != lit)
        .filter(|&o| clickable(m, o))
        .collect();
    all.sort_unstable();
    all.dedup();
    for object in all {
        call_member(c, b.light, object, &[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rectangle_over_the_whole_screen_is_a_menu() {
        let bar = [31, 415, 608, 456];
        let of = |all: &[[i32; 4]]| interface(all.iter().copied(), (640, 480));
        assert_eq!(of(&[bar, [0; 4]]), (vec![bar], 0));
        assert_eq!(of(&[bar, [0, 0, 640, 480]]).1, 1);
    }
}
