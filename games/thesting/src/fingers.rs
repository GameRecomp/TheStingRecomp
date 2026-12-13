// SPDX-License-Identifier: MIT
//! What a touch screen's fingers find on the game's screen (`rc_platform::gestures`): the world,
//! the interface over it, a menu. The game keeps a list of its interface's rectangles itself, by
//! which it tells whether the mouse is on the world: the bar at the bottom, the map, and the whole
//! screen while a menu is open.

use super::*;
use rc_platform::gestures::{self, Keys, Rect, Scene};

const MENU: gestures::Key = (0x3b, 0x70); // F1
const ESCAPE: gestures::Key = (0x01, 0x1b);

/// The bar's plate with the money, as parts of the screen's width and height: it opens the menu.
/// (On a touch screen only; with a mouse it does nothing, as in the original.)
const CASH: Rect = [0.44, 0.86, 0.12, 0.11];

/// "Back" on the options menu's first page, the one page Escape does not leave (parts of the
/// screen's width and height; the same in all releases).
const LEAVE: (f32, f32) = (0.5, 0.77);

/// The options menu ran in this frame, on its first page.
static FIRST_PAGE: AtomicBool = AtomicBool::new(false);

/// The options menu's frame, on the page `page` (0 the first).
pub fn menu_shown(page: u32) {
    FIRST_PAGE.store(page == 0, Ordering::Relaxed);
}

pub fn register() {
    gestures::set(Keys {
        menu: MENU,
        cancel: ESCAPE,
    });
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
    gestures::set_scene(Scene {
        size: (w + 2.0 * x0, h),
        carrying,
        menu: covered > 0 || window || playing,
        // (One over it, the list of saved games, say, does go with Escape.)
        leave: (FIRST_PAGE.swap(false, Ordering::Relaxed) && covered == 1 && !playing)
            .then_some((x0 + LEAVE.0 * w, LEAVE.1 * h)),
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
}

/// The object the game lights up under the mouse is drawn (or none is): while two fingers are on
/// the world everything that can be clicked is lit up, so one sees what there is. The game has a
/// list of what is on the screen, by which it finds what the mouse is on.
pub fn light_up(c: &mut Cpu) {
    if !gestures::several() {
        return;
    }
    let (m, b) = (c.mem(), build());
    let (list, n) = (m.ld32(b.visible), m.ld32(b.visible + 4).min(4096));
    let (own, lit) = (m.ld32(b.own), m.ld32(b.hovered));
    let there = |p: u32| (p != 0).then_some(p);
    let clickable = |object: u32| {
        let model = there(m.ld32(object + 0x7c))?;
        let options = there(m.ld32(model + 0x5c))?;
        (m.ld32(object + 0x2c) == 2 && m.ld8(options + 0x18) != 0).then_some(object)
    };
    let mut all: Vec<u32> = (0..n)
        .filter(|_| list != 0)
        .filter_map(|i| there(m.ld32(list + 20 * i + 8)))
        .filter(|&o| o != own && o != lit)
        .filter_map(clickable)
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
