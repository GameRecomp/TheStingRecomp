// SPDX-License-Identifier: MIT
//! Gestures on a touch screen, for a game played with the mouse: where its world is, a finger
//! taps (the left button), holds (the left button held: what the game shows then), or is drawn
//! across (the right button and the mouse's movement: the camera); two fingers zoom (the wheel),
//! turn the camera too, or lie still (the middle button held). On the game's interface a finger is
//! the mouse with its button held, so things are dragged and dropped.
//!
//! The game says each frame what is where ([`set_scene`]); the fingers come through
//! `touch::finger`, whatever the system, and the game's frames through [`tick`].

use crate::touch::Phase;
use crate::Input;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// x, y, width, height in the game's screen, margins included.
pub type Rect = [f32; 4];

/// A key: DirectInput scan code and virtual key.
pub type Key = (u8, u32);

/// What the game shows.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub size: (f32, f32),
    /// Something covers the world: a menu, a video.
    pub menu: bool,
    /// The interface over the world.
    pub interface: Vec<Rect>,
    /// Places of the interface that are a key when tapped.
    pub keys: Vec<(Rect, Key)>,
    /// Where a click leaves a menu that the cancel key does not leave.
    pub leave: Option<(f32, f32)>,
    /// Pages of text: drawn up and down they scroll, a tap is a click.
    pub pages: Vec<Rect>,
    /// The pointer carries something: it stays where the finger left it.
    pub carrying: bool,
}

/// The keys of [`back`].
#[derive(Debug, Clone, Copy)]
pub struct Keys {
    /// Opens the menu, and goes back a step in one.
    pub menu: Key,
    pub cancel: Key,
}

/// So long a finger lies still before it holds; less is a tap.
const HOLD_MS: u64 = 500;
/// On the interface a second finger may come so much later and still be one gesture with the first.
const TOGETHER_MS: u64 = 90;
/// The button goes down so many of the game's frames after the pointer moved there (the game
/// looks for what is under it once a frame), and stays down at least as long.
const FRAMES: u8 = 2;
/// How far a finger may go and still lie still, as a share of the screen's height.
const STILL: f32 = 0.03;
/// Two fingers are told apart sooner: a slow pinch is none that lies still.
const PINCH: f32 = 0.01;
const APART: f32 = 0.02;
/// So many frames at most the button stays down for what the game still has to do ([`set_busy`]).
const BUSY: u8 = 60;
/// Where the pointer is while no finger touches: on nothing.
const AWAY: i32 = -4000;
/// The mouse's movement for a finger drawn across the screen's height: about half a turn.
const TURN: f32 = 400.0;
/// One notch of the wheel (120) makes the world larger by this factor.
const NOTCH: f32 = 1.08;

type Point = (f32, f32);

#[derive(Debug, Clone, Copy)]
struct Finger {
    id: u64,
    start: Point,
    at: Point,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    /// No finger, or fingers left over from a gesture that is done.
    Idle,
    /// A finger on the world, since when: a tap, a hold or the camera.
    One(u64),
    /// A finger on the interface, since when: the mouse, unless a second one comes at once.
    Soon(u64),
    /// The left button held where the finger is.
    Mouse,
    /// The camera, the right button held: where the finger or the two's middle was last.
    Turn(Point),
    /// Two fingers: their distance and middle, since when.
    Two(f32, Point, u64),
    /// Two fingers zooming: their distance last.
    Zoom(f32),
    /// Two fingers lying still, the middle button held: their middle last.
    Look(Point),
    /// A finger on a place that is a key.
    Key(Rect, Key),
    /// A finger on a page of text: where it was last, and whether it has scrolled.
    Page(f32, bool),
}

enum Out {
    Input(Input),
    Frames(u8),
    /// Waits while the game is busy, so many frames at most.
    Ready(u8),
    /// The finger that held is off.
    Unheld,
    /// The pointer away, unless it carries something or a finger is there again.
    Away,
}

struct Gestures {
    scene: Scene,
    fingers: Vec<Finger>,
    state: State,
    out: VecDeque<Out>,
    /// What is left of movements smaller than a step of the mouse or the wheel.
    rest: (f32, f32, f32),
    /// Where the finger holds (for a game that shows something there: beside the finger).
    held: Option<Point>,
    /// The game shows something that is not ready for the button to go up.
    busy: bool,
    /// When the last finger came or went, or one of two moved.
    now: u64,
}

fn within(r: &Rect, p: Point) -> bool {
    (r[0]..r[0] + r[2]).contains(&p.0) && (r[1]..r[1] + r[3]).contains(&p.1)
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn middle(a: Point, b: Point) -> Point {
    ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0)
}

/// The whole part of `v`, the rest kept in it.
fn whole(v: &mut f32) -> i32 {
    let w = v.trunc();
    *v -= w;
    w as i32
}

impl Gestures {
    const fn new() -> Gestures {
        Gestures {
            scene: Scene {
                size: (640.0, 480.0),
                menu: false,
                interface: Vec::new(),
                keys: Vec::new(),
                leave: None,
                pages: Vec::new(),
                carrying: false,
            },
            fingers: Vec::new(),
            state: State::Idle,
            out: VecDeque::new(),
            rest: (0.0, 0.0, 0.0),
            held: None,
            busy: false,
            now: 0,
        }
    }

    fn send(&mut self, i: Input) {
        self.out.push_back(Out::Input(i));
    }
    fn wait(&mut self) {
        self.out.push_back(Out::Frames(FRAMES));
    }
    fn cursor(&mut self, p: Point) {
        self.send(Input::Cursor {
            x: p.0 as i32,
            y: p.1 as i32,
        });
    }
    fn button(&mut self, button: u8, down: bool) {
        self.send(Input::MouseButton { button, down });
    }
    fn press(&mut self, p: Point) {
        self.cursor(p);
        self.wait();
        self.button(0, true);
        self.wait();
    }
    /// Nothing is under the pointer any more, once the game has seen the button.
    fn away(&mut self) {
        self.wait();
        self.out.push_back(Out::Away);
    }
    fn key(&mut self, (scan, vk): Key) {
        for down in [true, false] {
            self.send(Input::Key { scan, vk, down });
            self.wait();
        }
    }

    fn still(&self) -> f32 {
        self.scene.size.1 * STILL
    }

    /// The mouse's movement for the camera.
    fn turn(&mut self, from: Point, to: Point) {
        let k = TURN / self.scene.size.1.max(1.0);
        self.rest.0 += (to.0 - from.0) * k;
        self.rest.1 += (to.1 - from.1) * k;
        let (dx, dy) = (whole(&mut self.rest.0), whole(&mut self.rest.1));
        if (dx, dy) != (0, 0) {
            self.send(Input::MouseMotion { dx, dy });
        }
    }

    fn zoom(&mut self, from: f32, to: f32) {
        self.rest.2 += 120.0 * (to.max(1.0) / from.max(1.0)).ln() / NOTCH.ln();
        let dz = whole(&mut self.rest.2);
        if dz != 0 {
            self.send(Input::Wheel { dz });
        }
    }

    fn two(&self) -> Option<(f32, Point)> {
        match self.fingers[..] {
            [a, b, ..] => Some((distance(a.at, b.at), middle(a.at, b.at))),
            _ => None,
        }
    }

    /// What the gesture holds is let go.
    fn finish(&mut self) {
        match std::mem::replace(&mut self.state, State::Idle) {
            State::Mouse => {
                if let Some(at) = self.held {
                    // What was chosen counts once the game has drawn it, and the button goes up
                    // where it went down: on the world, whatever lies under the finger now.
                    self.wait();
                    self.out.push_back(Out::Ready(BUSY));
                    self.wait();
                    self.cursor(at);
                }
                self.button(0, false);
                self.out.push_back(Out::Unheld);
                self.away();
            }
            State::Turn(_) => self.button(1, false),
            State::Look(_) => self.button(2, false),
            State::Page(_, true) => self.away(),
            _ => {}
        }
        self.rest = (0.0, 0.0, 0.0);
    }

    fn down(&mut self, id: u64, p: Point, now: u64) {
        self.now = now;
        // One of a lost gesture (a system's took it) does not stay.
        self.fingers.retain(|f| f.id != id);
        self.fingers.push(Finger {
            id,
            start: p,
            at: p,
        });
        match (self.fingers.len(), self.state) {
            (1, _) => {
                self.finish();
                let s = &self.scene;
                let key = s
                    .keys
                    .iter()
                    .find(|(r, _)| !s.menu && within(r, p))
                    .copied();
                if let Some((r, key)) = key {
                    self.state = State::Key(r, key);
                } else if s.pages.iter().any(|r| within(r, p)) {
                    self.state = State::Page(p.1, false);
                } else if s.menu || s.interface.iter().any(|r| within(r, p)) {
                    self.state = State::Soon(now);
                } else {
                    self.state = State::One(now);
                }
            }
            (2, State::One(_) | State::Soon(_) | State::Turn(_)) => {
                self.finish();
                if let Some((d, m)) = self.two() {
                    for f in &mut self.fingers {
                        f.start = f.at;
                    }
                    self.state = State::Two(d, m, now);
                }
            }
            // A third one ends a gesture of two; beside the mouse's finger another does nothing.
            (n, State::Two(..) | State::Zoom(_) | State::Turn(_) | State::Look(_)) if n > 2 => {
                self.finish();
            }
            _ => {}
        }
    }

    fn moved(&mut self, id: u64, p: Point, now: u64) {
        let Some(i) = self.fingers.iter().position(|f| f.id == id) else {
            return;
        };
        self.fingers[i].at = p;
        let first = self.fingers[0];
        let still = self.still();
        match self.state {
            State::One(_) if distance(first.start, first.at) > still => {
                self.button(1, true);
                self.state = State::Turn(first.at);
            }
            State::Soon(_) if distance(first.start, first.at) > still => {
                self.press(first.start);
                self.cursor(first.at);
                self.state = State::Mouse;
            }
            State::Mouse if i == 0 => self.cursor(p),
            State::Page(y, scrolled) if i == 0 => {
                if scrolled || (p.1 - y).abs() > still {
                    if !scrolled {
                        self.cursor(first.start);
                    }
                    // A page of text goes with the finger: 48 pixels a notch.
                    self.rest.2 += (p.1 - y) * 120.0 / 48.0;
                    let dz = whole(&mut self.rest.2);
                    if dz != 0 {
                        self.send(Input::Wheel { dz });
                    }
                    self.state = State::Page(p.1, true);
                }
            }
            State::Turn(last) => {
                let at = self.two().map_or(first.at, |t| t.1);
                self.turn(last, at);
                self.state = State::Turn(at);
            }
            State::Two(d, m, _) => {
                let Some((now_d, now_m)) = self.two() else {
                    return;
                };
                let h = self.scene.size.1;
                let (apart, along) = ((now_d - d).abs(), distance(m, now_m));
                // The two come one after the other: of a drag side by side the first one alone
                // looks like a pinch. So both have to have moved, or one far.
                let moved = |f: &Finger| distance(f.start, f.at) > h * PINCH / 4.0;
                let both = self.fingers.iter().all(moved);
                if apart > still || both && apart > h * PINCH && apart > along {
                    self.zoom(d, now_d);
                    self.state = State::Zoom(now_d);
                } else if along > h * APART && along >= apart && !self.scene.menu {
                    self.button(1, true);
                    self.state = State::Turn(now_m);
                } else if apart > h * PINCH / 4.0 {
                    // On its way to a pinch, however slow: not still.
                    self.state = State::Two(d, m, now);
                }
            }
            State::Zoom(d) => {
                if let Some((now_d, _)) = self.two() {
                    self.zoom(d, now_d);
                    self.state = State::Zoom(now_d);
                }
            }
            State::Look(last) => {
                if let Some((_, m)) = self.two() {
                    self.turn(last, m);
                    self.state = State::Look(m);
                }
            }
            _ => {}
        }
    }

    fn up(&mut self, id: u64, p: Point, cancelled: bool, keys: Option<Keys>) {
        let Some(i) = self.fingers.iter().position(|f| f.id == id) else {
            return;
        };
        if !cancelled && self.fingers[i].at != p {
            self.moved(id, p, self.now);
        }
        let finger = self.fingers.remove(i);
        match self.state {
            State::One(_) | State::Soon(_) if !cancelled => {
                self.press(finger.start);
                self.state = State::Mouse;
            }
            State::Page(_, false) if !cancelled => {
                self.press(finger.start);
                self.state = State::Mouse;
            }
            State::Key(r, key) if !cancelled && within(&r, p) => self.key(key),
            State::Two(..) if !cancelled => {
                if let Some(keys) = keys {
                    self.back(keys);
                }
            }
            // Beside the finger that is the mouse another one was lifted.
            State::Mouse if i != 0 => return,
            _ => {}
        }
        self.finish();
    }

    /// The menu, or a step back in one.
    fn back(&mut self, keys: Keys) {
        match self.scene.leave {
            Some(p) if self.scene.menu => {
                self.press(p);
                self.button(0, false);
            }
            _ if self.scene.menu => self.key(keys.cancel),
            _ => self.key(keys.menu),
        }
    }

    /// A finger that lies long enough.
    fn pass(&mut self, now: u64) {
        match self.state {
            State::One(since) if now >= since + HOLD_MS => {
                let at = self.fingers[0].at;
                self.press(at);
                self.held = Some(at);
                self.state = State::Mouse;
            }
            State::Soon(since) if now >= since + TOGETHER_MS => {
                self.press(self.fingers[0].at);
                self.state = State::Mouse;
            }
            State::Two(_, m, since) if now >= since + HOLD_MS && !self.scene.menu => {
                self.button(2, true);
                self.state = State::Look(m);
            }
            _ => {}
        }
    }

    /// What goes to the game now: up to the next wait for its frames.
    fn due(&mut self, frame: bool) -> Vec<Input> {
        let mut now = Vec::new();
        if frame {
            if let Some(Out::Frames(n) | Out::Ready(n)) = self.out.front_mut() {
                *n -= 1;
                if *n == 0 {
                    self.out.pop_front();
                }
            }
        }
        loop {
            match self.out.front() {
                Some(Out::Input(i)) => now.push(*i),
                Some(Out::Ready(_)) if !self.busy => {}
                Some(Out::Unheld) => self.held = None,
                Some(Out::Away) => {
                    if self.fingers.is_empty() && !self.scene.carrying {
                        now.push(Input::Cursor { x: AWAY, y: AWAY });
                    }
                }
                _ => return now,
            }
            self.out.pop_front();
        }
    }
}

static GESTURES: Mutex<Gestures> = Mutex::new(Gestures::new());
static KEYS: Mutex<Option<Keys>> = Mutex::new(None);
static ON: AtomicBool = AtomicBool::new(false);

/// The fingers make gestures (a game project's choice, before the game runs).
pub fn set(keys: Keys) {
    *KEYS.lock().expect("gesture keys") = Some(keys);
    ON.store(true, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// What the game shows in the frame it is making.
pub fn set_scene(scene: Scene) {
    GESTURES.lock().expect("gestures").scene = scene;
}

/// Where a finger holds, from when it lay long enough until it is lifted.
pub fn held() -> Option<(f32, f32)> {
    GESTURES.lock().expect("gestures").held
}

/// Whether the game shows something the finger's button has to wait for (a menu that opens).
pub fn set_busy(busy: bool) {
    GESTURES.lock().expect("gestures").busy = busy;
}

/// Whether two fingers or more are on the world.
pub fn several() -> bool {
    let g = GESTURES.lock().expect("gestures");
    g.fingers.len() >= 2 && !g.scene.menu && !matches!(g.state, State::Mouse)
}

/// Does `f`, then hands on what is due.
fn with(frame: bool, f: impl FnOnce(&mut Gestures)) {
    let due = {
        let mut g = GESTURES.lock().expect("gestures");
        f(&mut g);
        g.due(frame)
    };
    due.into_iter().for_each(crate::input);
}

/// A finger at a point of the game's screen.
pub(crate) fn finger(id: u64, phase: Phase, x: f32, y: f32) {
    let keys = *KEYS.lock().expect("gesture keys");
    let now = crate::now_ms();
    with(false, |g| match phase {
        Phase::Start => g.down(id, (x, y), now),
        Phase::Move => g.moved(id, (x, y), now),
        Phase::End => g.up(id, (x, y), false, keys),
        Phase::Cancel => g.up(id, (x, y), true, keys),
    });
}

/// After each frame of the game.
pub fn tick() {
    if on() {
        let now = crate::now_ms();
        with(true, |g| g.pass(now));
    }
}

/// The system's way back (Android's): the menu, or a step back in one; whether it was taken.
pub fn back() -> bool {
    let keys = *KEYS.lock().expect("gesture keys");
    let Some(keys) = keys.filter(|_| on()) else {
        return false;
    };
    with(false, |g| g.back(keys));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: Keys = Keys {
        menu: (0x3b, 0x70),
        cancel: (1, 0x1b),
    };

    /// The gestures of one test, and all that came of them, short.
    struct Hand(Gestures, Vec<String>);

    impl Hand {
        fn new(menu: bool) -> Hand {
            let mut g = Gestures::new();
            g.scene.menu = menu;
            g.scene.interface = vec![[30.0, 415.0, 580.0, 40.0]];
            g.scene.keys = vec![([285.0, 415.0, 70.0, 40.0], KEYS.menu)];
            g.scene.pages = vec![[400.0, 10.0, 200.0, 300.0]];
            Hand(g, Vec::new())
        }
        fn note(&mut self, frame: bool) {
            for i in self.0.due(frame) {
                self.1.push(match i {
                    Input::Cursor { x, y } => format!("at {x},{y}"),
                    Input::MouseButton { button, down } => {
                        format!("{}{button}", if down { '+' } else { '-' })
                    }
                    Input::MouseMotion { dx, dy } => format!("by {dx},{dy}"),
                    Input::Wheel { dz } => format!("wheel {dz}"),
                    Input::Key { vk, down, .. } => {
                        format!("{}key {vk:x}", if down { '+' } else { '-' })
                    }
                    other => format!("{other:?}"),
                });
            }
        }
        fn down(&mut self, id: u64, x: f32, y: f32, now: u64) {
            self.0.down(id, (x, y), now);
            self.note(false);
        }
        fn to(&mut self, id: u64, x: f32, y: f32) {
            self.0.moved(id, (x, y), 0);
            self.note(false);
        }
        fn up(&mut self, id: u64, x: f32, y: f32) {
            self.0.up(id, (x, y), false, Some(KEYS));
            self.note(false);
        }
        fn frames(&mut self, n: u32, now: u64) {
            for _ in 0..n {
                self.0.pass(now);
                self.note(true);
            }
        }
        fn all(&mut self) -> String {
            self.frames(12, 0);
            self.1.join(" ")
        }
    }

    #[test]
    fn a_tap_is_a_click_where_the_finger_came_down() {
        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 0);
        h.to(1, 104.0, 203.0);
        h.up(1, 104.0, 203.0);
        assert_eq!(h.1, ["at 100,200"], "the game sees the pointer there first");
        assert_eq!(h.all(), "at 100,200 +0 -0 at -4000,-4000");
    }

    #[test]
    fn holding_holds_the_button_until_the_finger_is_lifted() {
        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 1000);
        h.frames(5, 1499);
        assert!(h.1.is_empty() && h.0.held.is_none());
        h.frames(5, 1500);
        assert_eq!(h.0.held, Some((100.0, 200.0)));
        h.to(1, 140.0, 170.0);
        // Lifted while the menu still opens: the button waits for it.
        h.0.busy = true;
        h.up(1, 140.0, 170.0);
        h.frames(20, 0);
        assert!(h.0.held.is_some() && h.1.last().unwrap() == "at 140,170");
        h.0.busy = false;
        h.frames(1, 0);
        assert_eq!(
            h.1.last().unwrap(),
            "at 140,170",
            "a frame with the menu open first"
        );
        let all = h.all();
        assert_eq!(h.0.held, None);
        let want = "at 100,200 +0 at 140,170 at 100,200 -0 at -4000,-4000";
        assert_eq!(all, want);
    }

    #[test]
    fn one_finger_turns_the_camera() {
        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 0);
        h.to(1, 120.0, 200.0);
        h.to(1, 168.0, 176.0);
        h.frames(1, 5000);
        h.up(1, 168.0, 176.0);
        assert_eq!(h.all(), "+1 by 40,-20 -1");
    }

    #[test]
    fn two_fingers_zoom_turn_look_or_go_back() {
        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 0);
        h.down(2, 200.0, 200.0, 50);
        h.to(2, 300.0, 200.0);
        h.to(2, 200.0, 200.0);
        h.up(2, 200.0, 200.0);
        // The one left does nothing more.
        h.to(1, 400.0, 400.0);
        h.up(1, 400.0, 400.0);
        assert_eq!(h.all(), "wheel 1080 wheel -1080");

        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 0);
        h.down(2, 200.0, 200.0, 50);
        for x in 1..=8 {
            h.to(1, 100.0 + 10.0 * x as f32, 200.0);
            h.to(2, 200.0 + 10.0 * x as f32, 200.0);
        }
        h.up(1, 180.0, 200.0);
        h.up(2, 280.0, 200.0);
        let all = h.all();
        assert!(all.starts_with("+1 by ") && all.ends_with(" -1"), "{all}");
        assert!(!all.contains("wheel"), "{all}");

        // Both a little, and slowly: a pinch too.
        let mut h = Hand::new(false);
        h.down(1, 200.0, 200.0, 0);
        h.down(2, 300.0, 200.0, 50);
        for x in 1..=3 {
            h.to(1, 200.0 - x as f32, 200.0);
            h.to(2, 300.0 + x as f32, 200.0);
        }
        assert!(h.all().starts_with("wheel "));

        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 0);
        h.down(2, 200.0, 200.0, 50);
        h.frames(1, 600);
        h.to(1, 148.0, 200.0);
        h.up(1, 148.0, 200.0);
        assert_eq!(h.all(), "+2 by 20,0 -2");

        for (menu, key) in [(false, "+key 70 -key 70"), (true, "+key 1b -key 1b")] {
            let mut h = Hand::new(menu);
            h.down(1, 100.0, 200.0, 0);
            h.down(2, 200.0, 200.0, 50);
            h.up(2, 200.0, 200.0);
            h.up(1, 100.0, 200.0);
            assert_eq!(h.all(), key);
        }
    }

    #[test]
    fn a_slow_pinch_zooms() {
        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 0);
        h.down(2, 200.0, 200.0, 10);
        // A pixel and a half each 400 ms: no step of it is much, and it lies still for no while.
        for i in 1..=20u64 {
            let now = 10 + 400 * i;
            h.0.moved(2, (200.0 + 1.5 * i as f32, 200.0), now);
            h.0.pass(now + 399);
            h.note(true);
        }
        let all = h.all();
        assert!(all.starts_with("wheel ") && !all.contains('+'), "{all}");
        let sum: i32 = h.1.iter().map(|s| s[6..].parse::<i32>().unwrap()).sum();
        assert_eq!(sum, 409, "as much as the same pinch at once");
    }

    #[test]
    fn what_the_pointer_carries_stays() {
        let mut h = Hand::new(false);
        h.0.scene.carrying = true;
        h.down(1, 100.0, 200.0, 0);
        h.up(1, 100.0, 200.0);
        assert_eq!(h.all(), "at 100,200 +0 -0");
    }

    #[test]
    fn back_leaves_a_menu_where_it_says() {
        let mut h = Hand::new(true);
        h.0.scene.leave = Some((320.0, 370.0));
        h.0.back(KEYS);
        h.note(false);
        assert_eq!(h.all(), "at 320,370 +0 -0");
    }

    #[test]
    fn on_the_interface_a_finger_drags() {
        for (menu, x, y) in [(true, 45.0, 350.0), (false, 100.0, 430.0)] {
            let mut h = Hand::new(menu);
            h.down(1, x, y, 0);
            // Quick: what is there is taken first, then the pointer goes on.
            h.to(1, x + 5.0, 300.0);
            h.to(1, x + 9.0, 228.0);
            h.up(1, x + 9.0, 228.0);
            let (x, y) = (x as i32, y as i32);
            let want = format!(
                "at {x},{y} +0 at {},300 at {},228 -0 at -4000,-4000",
                x + 5,
                x + 9
            );
            assert_eq!(h.all(), want);
        }
    }

    #[test]
    fn some_places_are_keys_and_pages_scroll() {
        let mut h = Hand::new(false);
        h.down(1, 320.0, 430.0, 0);
        h.up(1, 322.0, 431.0);
        assert_eq!(h.all(), "+key 70 -key 70");
        let mut h = Hand::new(false);
        h.down(1, 320.0, 430.0, 0);
        h.up(1, 320.0, 300.0);
        assert_eq!(h.all(), "", "lifted elsewhere");

        let mut h = Hand::new(false);
        h.down(1, 450.0, 200.0, 0);
        h.to(1, 450.0, 152.0);
        h.up(1, 450.0, 152.0);
        assert_eq!(h.all(), "at 450,200 wheel -120 at -4000,-4000");
        let mut h = Hand::new(false);
        h.down(1, 450.0, 200.0, 0);
        h.up(1, 450.0, 201.0);
        assert_eq!(h.all(), "at 450,200 +0 -0 at -4000,-4000");
    }

    #[test]
    fn a_finger_the_system_takes_is_no_tap() {
        let mut h = Hand::new(false);
        h.down(1, 100.0, 200.0, 0);
        h.0.up(1, (100.0, 200.0), true, Some(KEYS));
        assert_eq!(h.all(), "");
        let mut h = Hand::new(true);
        h.down(1, 100.0, 200.0, 0);
        h.frames(1, 90);
        h.0.up(1, (100.0, 200.0), true, Some(KEYS));
        let want = "at 100,200 +0 -0 at -4000,-4000";
        assert_eq!(h.all(), want, "nothing stays held");
    }
}
