// SPDX-License-Identifier: MIT
//! A gamepad for a game played with the mouse: the left stick leads its pointer, which comes to
//! rest on what can be clicked, the right one turns the camera (the right button and the mouse's
//! movement), the triggers zoom (the wheel), a button is the left one, and others are what the
//! mouse or the keyboard needs a way or two for. The same on every system: they say what the
//! gamepad's state is (`pad::state`), the game says each frame what is where ([`set_scene`]).

use crate::gestures::{Key, Rect};
use crate::pad::{self, PadState};
use crate::Input;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

type Point = (f32, f32);

/// What the game shows.
#[derive(Debug, Clone, Default)]
pub struct Scene {
    /// The screen, margins included.
    pub size: Point,
    /// Something covers the world: a menu, a video.
    pub menu: bool,
    /// Where a click leaves a menu that the cancel key does not leave.
    pub leave: Option<Point>,
    /// A page of text is there: the right stick scrolls it.
    pub page: bool,
    /// A menu's lines, for the directional buttons.
    pub lines: Vec<Rect>,
    /// Its sliders: each with where a click moves it down and up.
    pub sliders: Vec<(Rect, Point, Point)>,
    /// The buttons and things shown on one, for the same.
    pub buttons: Vec<Point>,
    /// What can be clicked in the world, as far as one can tell: some may be behind others.
    pub things: Vec<Point>,
    /// The pointer is on something that can be clicked.
    pub lit: bool,
    /// The player's figure.
    pub figure: Option<Point>,
    /// Where a click opens the bag and the map, and where one closes them while they are open.
    pub bag: Switch,
    pub map: Switch,
    /// Where a click turns the bag's pages, back and on.
    pub turn: Option<(Point, Point)>,
    /// The open map, where a click twice sends the player's figure to a place.
    pub streets: Option<Rect>,
}

/// Something a click opens, and another one closes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Switch {
    pub open: bool,
    /// Where to click now.
    pub at: Option<Point>,
    /// Where the pointer goes to once it is open.
    pub then: Option<Point>,
}

/// The keys the buttons are.
#[derive(Debug, Clone, Copy)]
pub struct Keys {
    pub menu: Key,
    pub cancel: Key,
    /// The figures, for the directional buttons: up, right, down, left.
    pub figures: [Key; 4],
}

/// The sticks rest within this share of their way.
const DEAD: f32 = 0.18;
/// The pointer's speed with the stick pushed all the way: screens high a second; on something that
/// can be clicked so much of it.
const SPEED: f32 = 1.15;
const ON_THING: f32 = 0.45;
/// How far from the pointer (a share of the screen's height) it goes to a thing by itself, once the
/// stick is let go.
const REACH: f32 = 0.05;
/// The mouse's movement a second for the camera, and the wheel's (120 a notch).
const TURN: f32 = 900.0;
const ZOOM: f32 = 700.0;
/// A page of text: the wheel a second.
const SCROLL: f32 = 1500.0;
/// A shoulder button held so long lights up all that can be clicked; less goes to the next thing.
const HOLD_MS: u64 = 300;
/// A directional button held acts again after so long, then each time after so long.
const REPEAT: (u64, u64) = (380, 90);
/// The step a directional button moves the pointer by, a share of the screen's height.
const STEP: f32 = 0.012;
/// The game looks for what is under the pointer once a frame.
const FRAMES: u8 = 2;
/// So many frames at most the button stays down while the game's menu opens.
const BUSY: u8 = 60;
/// Things so near each other are one (a door's two sides).
const SAME: f32 = 0.02;

enum Out {
    Input(Input),
    Frames(u8),
    /// Waits while the game is busy, so many frames at most.
    Ready(u8),
    /// The choice made for the player in the game's menu of actions.
    Choose(Option<usize>),
    /// The pointer goes to the next thing in this direction if it is not on one now; so many tries.
    Seek(bool, u8),
}

/// The menu of actions while the button is held: which is chosen, by the stick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Choice {
    /// None (yet).
    Open,
    /// 0 left, 1 up, 2 right.
    Of(usize),
}

struct Pointer {
    scene: Scene,
    now: PadState,
    /// The state the last frame saw.
    before: PadState,
    at: Point,
    /// When the last frame was.
    last: u64,
    /// What is left of movements smaller than a step of the mouse or the wheel.
    rest: (f32, f32, f32),
    /// The left button is held by the player's; the stick chooses then.
    held: bool,
    choice: Option<usize>,
    /// The camera turns (the right button), or is the figure's eyes (the middle one).
    turns: bool,
    eyes: bool,
    /// The stick moved the pointer in the last frame.
    moved: bool,
    /// Since when a shoulder button is held.
    shoulder: Option<(bool, u64)>,
    /// The directional button held and when it acts again.
    again: Option<(u16, u64)>,
    out: VecDeque<Out>,
    busy: bool,
}

/// How far a stick is pushed, beyond where it rests: 0 to 1 each way.
fn pushed(stick: [i16; 2]) -> Point {
    let [x, y] = stick.map(|v| f32::from(v) / 32767.0);
    let far = x.hypot(y);
    if far <= DEAD {
        return (0.0, 0.0);
    }
    let k = ((far - DEAD) / (1.0 - DEAD)).min(1.0) / far;
    (x * k, y * k)
}

fn whole(v: &mut f32) -> i32 {
    let w = v.trunc();
    *v -= w;
    w as i32
}

fn within(r: &Rect, p: Point) -> bool {
    (r[0]..r[0] + r[2]).contains(&p.0) && (r[1]..r[1] + r[3]).contains(&p.1)
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The directional buttons and where each goes.
const DIRECTIONS: [(u16, Point); 4] = [
    (pad::UP, (0.0, -1.0)),
    (pad::RIGHT, (1.0, 0.0)),
    (pad::DOWN, (0.0, 1.0)),
    (pad::LEFT, (-1.0, 0.0)),
];

impl Pointer {
    const fn new() -> Pointer {
        Pointer {
            scene: Scene {
                size: (640.0, 480.0),
                menu: false,
                leave: None,
                page: false,
                lines: Vec::new(),
                sliders: Vec::new(),
                buttons: Vec::new(),
                things: Vec::new(),
                lit: false,
                figure: None,
                bag: Switch {
                    open: false,
                    at: None,
                    then: None,
                },
                map: Switch {
                    open: false,
                    at: None,
                    then: None,
                },
                turn: None,
                streets: None,
            },
            now: PadState::NONE,
            before: PadState::NONE,
            at: (320.0, 240.0),
            last: 0,
            rest: (0.0, 0.0, 0.0),
            held: false,
            choice: None,
            turns: false,
            eyes: false,
            moved: false,
            shoulder: None,
            again: None,
            out: VecDeque::new(),
            busy: false,
        }
    }

    fn send(&mut self, i: Input) {
        self.out.push_back(Out::Input(i));
    }
    fn wait(&mut self) {
        self.out.push_back(Out::Frames(FRAMES));
    }
    fn button(&mut self, button: u8, down: bool) {
        self.send(Input::MouseButton { button, down });
    }
    fn go(&mut self, to: Point) {
        let (w, h) = self.scene.size;
        self.at = (to.0.clamp(0.0, w - 1.0), to.1.clamp(0.0, h - 1.0));
        self.send(Input::Cursor {
            x: self.at.0 as i32,
            y: self.at.1 as i32,
        });
    }
    fn key(&mut self, (scan, vk): Key) {
        for down in [true, false] {
            self.send(Input::Key { scan, vk, down });
            self.wait();
        }
    }
    /// A click somewhere, the pointer then at `then`.
    fn click(&mut self, at: Point, then: Point) {
        self.go(at);
        self.wait();
        self.button(0, true);
        self.wait();
        self.button(0, false);
        self.wait();
        self.go(then);
    }

    fn down(&self, b: u16) -> bool {
        self.now.buttons & b != 0
    }
    fn pressed(&self, b: u16) -> bool {
        self.down(b) && self.before.buttons & b == 0
    }
    fn released(&self, b: u16) -> bool {
        !self.down(b) && self.before.buttons & b != 0
    }

    /// A step back in a menu; in the world what is open over it closes.
    fn back(&mut self, keys: &Keys) {
        match self.scene.leave {
            Some(at) if self.scene.menu => {
                let then = self.at;
                self.click(at, then);
            }
            _ if self.scene.menu => self.key(keys.cancel),
            _ if self.scene.map.open => self.switch(self.scene.map),
            _ => {}
        }
    }

    /// Opens or closes the bag or the map.
    fn switch(&mut self, s: Switch) {
        let Some(at) = s.at else {
            return;
        };
        let then = if s.open {
            self.at
        } else {
            s.then.unwrap_or(self.at)
        };
        self.click(at, then);
    }

    /// The next thing to the right of the pointer, or to the left; beyond the last the first.
    fn next(&self, right: bool) -> Option<Point> {
        let same = self.scene.size.1 * SAME;
        // (By their place across the screen, those above each other from the top.)
        let order = |p: &Point| (p.0 / same).round() * 1e4 + p.1;
        let here = order(&self.at);
        let others = || {
            let all = self.scene.things.iter().copied();
            all.filter(|&p| distance(p, self.at) > same)
        };
        let by = |a: &Point, b: &Point| order(a).total_cmp(&order(b));
        if right {
            let beyond = others().filter(|p| order(p) > here).min_by(by);
            beyond.or_else(|| others().min_by(by))
        } else {
            let beyond = others().filter(|p| order(p) < here).max_by(by);
            beyond.or_else(|| others().max_by(by))
        }
    }

    /// Where the pointer can rest in a menu: in the middle of its lines, sliders and buttons.
    fn rests(&self) -> impl Iterator<Item = Point> + Clone + '_ {
        let middle = |r: &Rect| (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        let lines = self.scene.lines.iter().map(middle);
        let sliders = self.scene.sliders.iter().map(move |s| middle(&s.0));
        lines
            .chain(sliders)
            .chain(self.scene.buttons.iter().copied())
    }

    /// A directional button in a menu: the next line or button that way, or a small step.
    fn step(&mut self, (dx, dy): Point) {
        let h = self.scene.size.1;
        let here = self.scene.sliders.iter().find(|s| within(&s.0, self.at));
        if let Some(&(_, down, up)) = here.filter(|_| dx != 0.0) {
            // (One after the other: the game has to see each.)
            if self.out.is_empty() {
                self.click(if dx < 0.0 { down } else { up }, self.at);
            }
            return;
        }
        let along = |p: Point| (p.0 - self.at.0) * dx + (p.1 - self.at.1) * dy;
        let across = |p: Point| ((p.0 - self.at.0) * dy + (p.1 - self.at.1) * dx).abs();
        // (A line is wide: from one to the next it may go far across.)
        let far = |p: Point| along(p) + across(p) * if dy != 0.0 { 0.25 } else { 3.0 };
        let next = self
            .rests()
            .filter(|&p| along(p) > h * 0.008 && (dy != 0.0 || across(p) < h * 0.1))
            .min_by(|&a, &b| far(a).total_cmp(&far(b)));
        // Beyond the last line the first.
        let first = || {
            let lines = self.rests().filter(|_| dy != 0.0);
            lines.min_by(|&a, &b| along(a).total_cmp(&along(b)))
        };
        let k = h * STEP;
        let little = (self.at.0 + dx * k, self.at.1 + dy * k);
        // On nothing at all: to what is nearest, whichever way.
        let away = |p: &Point| distance(*p, self.at);
        let nearest = || {
            let all = self
                .rests()
                .filter(|_| !self.rests().any(|p| away(&p) < h * 0.04));
            all.min_by(|a, b| away(a).total_cmp(&away(b)))
        };
        let to = next.or_else(first).or_else(nearest).unwrap_or(little);
        self.go(to);
    }

    /// The directional buttons: the figures in the world, the pointer in a menu.
    fn directions(&mut self, keys: &Keys, now: u64) {
        for (i, (b, way)) in DIRECTIONS.into_iter().enumerate() {
            if self.pressed(b) {
                if self.scene.menu || self.scene.bag.open {
                    self.step(way);
                    self.again = Some((b, now + REPEAT.0));
                } else {
                    self.key(keys.figures[i]);
                }
            }
        }
        if let Some((b, at)) = self.again {
            if !self.down(b) {
                self.again = None;
            } else if now >= at {
                let way = DIRECTIONS
                    .iter()
                    .find(|d| d.0 == b)
                    .map_or((0.0, 0.0), |d| d.1);
                self.step(way);
                self.again = Some((b, now + REPEAT.1));
            }
        }
    }

    /// The left stick: the pointer, or what is chosen while the button is held in the world.
    fn lead(&mut self, seconds: f32) {
        let (x, y) = pushed(self.now.stick);
        let (w, h) = self.scene.size;
        if self.held && !self.scene.menu && !self.scene.bag.open && !self.scene.map.open {
            if x.hypot(y) > 0.35 {
                // Left, up and right, as the menu lies; down is none.
                self.choice = match (x, y) {
                    _ if y > x.abs() => None,
                    _ if -y > x.abs() => Some(1),
                    _ if x < 0.0 => Some(0),
                    _ => Some(2),
                };
            }
            return;
        }
        if (x, y) != (0.0, 0.0) {
            // Slow at first, for what is small.
            let far = x.hypot(y);
            let slow = if self.scene.lit && !self.scene.menu {
                ON_THING
            } else {
                1.0
            };
            let k = h * SPEED * far * slow * seconds;
            let to = (self.at.0 + x * k, self.at.1 + y * k);
            self.at = (to.0.clamp(0.0, w - 1.0), to.1.clamp(0.0, h - 1.0));
            self.go(self.at);
            self.moved = true;
        } else if std::mem::take(&mut self.moved) && !self.scene.lit && !self.held {
            // Let go beside something: onto it. (A line is wide: what counts is its height.)
            let menu = self.scene.menu;
            let off = |p: &Point| {
                let (x, y) = ((p.0 - self.at.0).abs(), (p.1 - self.at.1).abs());
                if menu {
                    y + x / 8.0
                } else {
                    x.hypot(y)
                }
            };
            let things = self.scene.things.iter().copied().filter(|_| !menu);
            let near = self
                .rests()
                .filter(|_| menu)
                .chain(things)
                .min_by(|a, b| off(a).total_cmp(&off(b)))
                .filter(|p| off(p) < h * REACH);
            if let Some(p) = near {
                self.go(p);
            }
        }
    }

    /// The right stick: the camera, or a page of text.
    fn look(&mut self, seconds: f32) {
        let (x, y) = pushed(self.now.right);
        if self.scene.page {
            self.rest.2 -= y * SCROLL * seconds;
        } else if (x, y) != (0.0, 0.0) {
            if !self.turns && !self.eyes {
                self.button(1, true);
                self.turns = true;
            }
            self.rest.0 += x * TURN * seconds;
            self.rest.1 += y * TURN * seconds;
            let (dx, dy) = (whole(&mut self.rest.0), whole(&mut self.rest.1));
            if (dx, dy) != (0, 0) {
                self.send(Input::MouseMotion { dx, dy });
            }
        }
        if (x, y) == (0.0, 0.0) && std::mem::take(&mut self.turns) {
            self.button(1, false);
            // (The game puts the pointer back where it was.)
            self.go(self.at);
        }
        let [out, near] = self.now.triggers.map(|t| f32::from(t) / 255.0);
        self.rest.2 += (near - out) * ZOOM * seconds;
        let dz = whole(&mut self.rest.2);
        if dz != 0 {
            self.send(Input::Wheel { dz });
        }
    }

    /// The left button, and a thing used at once.
    fn act(&mut self) {
        let on_streets = self.scene.streets.is_some_and(|r| within(&r, self.at));
        if self.pressed(pad::CROSS) && on_streets && !self.scene.menu {
            for _ in 0..2 {
                self.button(0, true);
                self.wait();
                self.button(0, false);
                self.wait();
            }
        } else if self.pressed(pad::CROSS) && !self.turns {
            self.choice = None;
            self.held = true;
            self.button(0, true);
        }
        if self.held && self.pressed(pad::CIRCLE) {
            // Called off: the button goes up where the game takes no click, on its bar.
            self.held = false;
            let (at, (w, h)) = (self.at, self.scene.size);
            self.go((w / 2.0, h * 0.91));
            self.wait();
            self.button(0, false);
            self.wait();
            self.go(at);
            self.before.buttons |= pad::CIRCLE;
        }
        if self.released(pad::CROSS) && std::mem::take(&mut self.held) {
            if self.choice.is_some() {
                // What is chosen counts once the game has drawn it.
                self.wait();
                self.out.push_back(Out::Ready(BUSY));
                self.wait();
            }
            self.button(0, false);
            self.wait();
            self.out.push_back(Out::Choose(None));
        }
        let free = !self.held && !self.scene.menu && self.out.is_empty();
        if self.pressed(pad::SQUARE) && free && self.scene.lit {
            self.choice = Some(1);
            self.button(0, true);
            self.wait();
            self.wait();
            self.out.push_back(Out::Ready(BUSY));
            self.wait();
            self.button(0, false);
            self.wait();
            self.out.push_back(Out::Choose(None));
        }
    }

    /// A frame of the game is done.
    fn pass(&mut self, keys: &Keys, now: u64) {
        let seconds = (now.saturating_sub(self.last) as f32 / 1000.0).min(0.1);
        self.last = now;
        self.act();
        self.lead(seconds);
        self.look(seconds);
        self.directions(keys, now);
        if self.pressed(pad::CIRCLE) {
            self.back(keys);
        }
        if self.pressed(pad::START) {
            if self.scene.menu {
                self.back(keys);
            } else {
                self.key(keys.menu);
            }
        }
        if self.pressed(pad::TRIANGLE) && (!self.scene.menu || self.scene.bag.open) {
            self.switch(self.scene.bag);
        }
        if !self.scene.menu {
            if self.pressed(pad::SELECT) {
                self.switch(self.scene.map);
            }
            if self.pressed(pad::L3) {
                let (w, h) = self.scene.size;
                self.go(self.scene.figure.unwrap_or((w / 2.0, h / 2.0)));
            }
            if self.pressed(pad::R3) {
                self.eyes = !self.eyes;
                self.button(2, self.eyes);
            }
        } else if std::mem::take(&mut self.eyes) {
            self.button(2, false);
        }
        for (b, right) in [(pad::L1, false), (pad::R1, true)] {
            if self.pressed(b) {
                self.shoulder = Some((right, now));
            }
            if self.released(b) {
                let since = self.shoulder.take_if(|s| s.0 == right);
                let page = self.scene.turn.filter(|_| self.scene.bag.open);
                if let Some((back, on)) = page {
                    let then = self.at;
                    self.click(if right { on } else { back }, then);
                } else if since.is_some_and(|s| now < s.1 + HOLD_MS) && !self.scene.menu {
                    let tries = self.scene.things.len().min(12) as u8;
                    self.seek(right, tries);
                }
            }
        }
        self.before = self.now;
    }

    /// To the next thing; on the way past what turns out to be behind something else.
    fn seek(&mut self, right: bool, tries: u8) {
        if let Some(p) = self.next(right) {
            self.go(p);
            self.wait();
            if tries > 1 {
                self.out.push_back(Out::Seek(right, tries - 1));
            }
        }
    }

    /// Whether all that can be clicked is to be lit up.
    fn all(&self) -> bool {
        self.shoulder.is_some_and(|s| self.last >= s.1 + HOLD_MS) && !self.scene.menu
    }

    /// What goes to the game now: up to the next wait for its frames.
    fn due(&mut self) -> Vec<Input> {
        let mut now = Vec::new();
        if let Some(Out::Frames(n) | Out::Ready(n)) = self.out.front_mut() {
            *n -= 1;
            if *n == 0 {
                self.out.pop_front();
            }
        }
        loop {
            match self.out.front() {
                Some(Out::Input(i)) => now.push(*i),
                Some(Out::Ready(_)) if !self.busy => {}
                Some(Out::Choose(c)) => self.choice = *c,
                Some(&Out::Seek(right, tries)) => {
                    self.out.pop_front();
                    if !self.scene.lit {
                        self.seek(right, tries);
                    }
                    continue;
                }
                _ => return now,
            }
            self.out.pop_front();
        }
    }
}

static POINTER: Mutex<Pointer> = Mutex::new(Pointer::new());
static KEYS: Mutex<Option<Keys>> = Mutex::new(None);
static ON: AtomicBool = AtomicBool::new(false);
/// The gamepad is what the player uses.
static IN_USE: AtomicBool = AtomicBool::new(false);

/// The gamepad is the mouse (a game project's choice, before the game runs).
pub fn set(keys: Keys) {
    *KEYS.lock().expect("pad keys") = Some(keys);
    ON.store(true, Ordering::Relaxed);
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Whether the gamepad was used last, rather than the mouse or a finger: the pointer is drawn where
/// it leads it ([`pointer`]).
pub fn in_use() -> bool {
    IN_USE.load(Ordering::Relaxed)
}

/// Where the gamepad has the pointer (the game's screen, margins included).
pub fn pointer() -> (f32, f32) {
    POINTER.lock().expect("pad").at
}

/// What the game shows in the frame it is making.
pub fn set_scene(scene: Scene) {
    POINTER.lock().expect("pad").scene = scene;
}

/// What is chosen in the game's menu of actions, while the gamepad has it open.
pub fn choice() -> Option<Choice> {
    let p = POINTER.lock().expect("pad");
    match p.choice {
        Some(k) => Some(Choice::Of(k)),
        None => p.held.then_some(Choice::Open),
    }
}

/// Whether the game shows something the button has to wait for (a menu that opens).
pub fn set_busy(busy: bool) {
    POINTER.lock().expect("pad").busy = busy;
}

/// Whether all that can be clicked is to be lit up.
pub fn all() -> bool {
    in_use() && POINTER.lock().expect("pad").all()
}

/// The gamepad's state changed.
pub fn changed(state: PadState) {
    let mut p = POINTER.lock().expect("pad");
    p.now = state;
    if state != PadState::NONE && !IN_USE.swap(true, Ordering::Relaxed) {
        p.last = crate::now_ms();
    }
}

/// Something came from the mouse or a finger (not from here): the pointer is theirs.
pub(crate) fn other(i: &Input) {
    if let Input::Cursor { x, y } = *i {
        if x >= 0 && y >= 0 {
            POINTER.lock().expect("pad").at = (x as f32, y as f32);
        }
    }
    let mouse = matches!(
        i,
        Input::Cursor { .. } | Input::MouseMotion { .. } | Input::MouseButton { .. }
    );
    if mouse {
        IN_USE.store(false, Ordering::Relaxed);
    }
}

/// After each frame of the game.
pub fn tick() {
    let keys = *KEYS.lock().expect("pad keys");
    let Some(keys) = keys.filter(|_| in_use()) else {
        return;
    };
    let due = {
        let mut p = POINTER.lock().expect("pad");
        p.pass(&keys, crate::now_ms());
        p.due()
    };
    due.into_iter().for_each(crate::hand_on);
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: Keys = Keys {
        menu: (0x3b, 0x70),
        cancel: (1, 0x1b),
        figures: [(2, 0x31), (3, 0x32), (4, 0x33), (5, 0x34)],
    };

    /// A gamepad in a test, its frames 20 ms apart, and all that came of it, short.
    struct Player(Pointer, u64, Vec<String>);

    impl Player {
        fn new(scene: Scene) -> Player {
            let mut p = Pointer::new();
            p.scene = Scene {
                size: (640.0, 480.0),
                ..scene
            };
            p.last = 1000;
            Player(p, 1000, Vec::new())
        }
        fn frames(&mut self, n: u32) -> &mut Player {
            for _ in 0..n {
                self.1 += 20;
                self.0.pass(&KEYS, self.1);
                for i in self.0.due() {
                    self.2.push(match i {
                        Input::Cursor { x, y } => format!("at {x},{y}"),
                        Input::MouseButton { button, down } => {
                            format!("{} {button}", if down { "down" } else { "up" })
                        }
                        Input::Key { vk, down, .. } if down => format!("key {vk:x}"),
                        Input::Key { .. } => continue,
                        Input::MouseMotion { .. } => "turn".into(),
                        Input::Wheel { dz } => format!("wheel {}", dz.signum()),
                        _ => "?".into(),
                    });
                }
            }
            self
        }
        fn state(&mut self, buttons: u16, stick: Point, right: Point) -> &mut Player {
            self.0.now = PadState::new(buttons, stick, right, (0.0, 0.0));
            self
        }
        fn hold(&mut self, buttons: u16) -> &mut Player {
            self.state(buttons, (0.0, 0.0), (0.0, 0.0))
        }
        /// Pressed and let go, and all that follows.
        fn tap(&mut self, button: u16) -> Vec<String> {
            self.hold(button).frames(3).hold(0).frames(100).said()
        }
        fn said(&mut self) -> Vec<String> {
            self.2.dedup();
            std::mem::take(&mut self.2)
        }
    }

    #[test]
    fn a_button_is_the_mouses() {
        let mut p = Player::new(Scene::default());
        assert_eq!(p.tap(pad::CROSS), ["down 0", "up 0"]);
        // Held, the stick does not move the pointer but chooses; down is none.
        p.hold(pad::CROSS).frames(5);
        for (way, choice) in [
            ((-1.0, 0.1), Choice::Of(0)),
            ((0.2, -1.0), Choice::Of(1)),
            ((1.0, 0.0), Choice::Of(2)),
            ((0.0, 1.0), Choice::Open),
            ((0.0, -1.0), Choice::Of(1)),
        ] {
            p.state(pad::CROSS, way, (0.0, 0.0)).frames(2);
            assert_eq!(p.0.choice.map_or(Choice::Open, Choice::Of), choice);
        }
        assert_eq!(p.said(), ["down 0"]);
        // The choice stays until the game has seen the button go up.
        p.hold(0).frames(3);
        assert_eq!((p.0.choice, p.said()), (Some(1), vec![]));
        p.frames(20);
        assert_eq!((p.0.choice, p.said()), (None, vec!["up 0".to_string()]));
    }

    #[test]
    fn called_off_the_button_goes_up_on_the_bar() {
        let mut p = Player::new(Scene::default());
        p.hold(pad::CROSS).frames(5);
        p.hold(pad::CROSS | pad::CIRCLE)
            .frames(20)
            .hold(0)
            .frames(20);
        assert_eq!(p.said(), ["down 0", "at 320,436", "up 0", "at 320,240"]);
    }

    #[test]
    fn a_thing_is_used_at_once() {
        let mut p = Player::new(Scene::default());
        assert!(p.tap(pad::SQUARE).is_empty(), "on nothing");
        p.0.scene.lit = true;
        p.hold(pad::SQUARE).frames(1);
        // The button waits for the menu to open.
        p.0.busy = true;
        p.hold(0).frames(30);
        assert_eq!((p.said(), p.0.choice), (vec!["down 0".into()], Some(1)));
        p.0.busy = false;
        assert_eq!(
            (p.frames(10).said(), p.0.choice),
            (vec!["up 0".into()], None)
        );
    }

    #[test]
    fn the_pointer_comes_to_rest_on_what_is_near() {
        let mut p = Player::new(Scene {
            things: vec![(400.0, 245.0), (100.0, 100.0)],
            ..Scene::default()
        });
        p.state(0, (1.0, 0.0), (0.0, 0.0)).frames(6);
        let x = p.0.at.0;
        assert!((375.0..400.0).contains(&x), "{x}");
        p.hold(0).frames(1);
        assert_eq!(p.0.at, (400.0, 245.0));
        // Not from afar, and never off the screen.
        p.state(0, (0.0, -1.0), (0.0, 0.0))
            .frames(200)
            .hold(0)
            .frames(1);
        assert_eq!(p.0.at, (400.0, 0.0));
    }

    #[test]
    fn shoulders_go_from_thing_to_thing() {
        let mut p = Player::new(Scene {
            things: vec![(400.0, 200.0), (500.0, 100.0), (100.0, 300.0)],
            lit: true,
            ..Scene::default()
        });
        for (b, at) in [
            (pad::R1, (400.0, 200.0)),
            (pad::R1, (500.0, 100.0)),
            (pad::R1, (100.0, 300.0)),
            (pad::L1, (500.0, 100.0)),
        ] {
            p.tap(b);
            assert_eq!(p.0.at, at);
        }
        // What does not light up is behind something: on to the next, but not for ever.
        p.0.scene.lit = false;
        let said = p.tap(pad::R1);
        assert_eq!(said.len(), 3, "{said:?}");
        // Held it lights up all, and goes nowhere.
        let at = p.0.at;
        p.hold(pad::R1).frames(20);
        assert!(p.0.all());
        p.hold(0).frames(5);
        assert_eq!((p.0.all(), p.0.at), (false, at));
    }

    #[test]
    fn the_right_stick_is_the_camera() {
        let mut p = Player::new(Scene::default());
        p.state(0, (0.0, 0.0), (1.0, 0.0))
            .frames(5)
            .hold(0)
            .frames(3);
        assert_eq!(p.said(), ["down 1", "turn", "up 1", "at 320,240"]);
        // A page of text it scrolls.
        p.0.scene.page = true;
        p.state(0, (0.0, 0.0), (0.0, 1.0))
            .frames(5)
            .hold(0)
            .frames(3);
        assert_eq!(p.said(), ["wheel -1"]);
        p.0.scene.page = false;
        p.0.now = PadState::new(0, (0.0, 0.0), (0.0, 0.0), (0.0, 1.0));
        assert_eq!(p.frames(3).said(), ["wheel 1"]);
    }

    #[test]
    fn directions_are_figures_in_the_world_and_lines_in_a_menu() {
        let mut p = Player::new(Scene::default());
        assert_eq!(p.tap(pad::UP), ["key 31"]);
        assert_eq!(p.tap(pad::LEFT), ["key 34"]);
        p.0.scene = Scene {
            menu: true,
            lines: vec![[200.0, 100.0, 200.0, 20.0], [220.0, 140.0, 160.0, 20.0]],
            sliders: vec![([300.0, 180.0, 100.0, 20.0], (305.0, 190.0), (395.0, 190.0))],
            buttons: vec![(250.0, 300.0), (350.0, 300.0)],
            ..p.0.scene.clone()
        };
        p.0.at = (320.0, 50.0);
        for at in [
            (300.0, 110.0),
            (300.0, 150.0),
            (350.0, 190.0),
            (350.0, 300.0),
            // Beyond the last the first.
            (300.0, 110.0),
        ] {
            p.tap(pad::DOWN);
            assert_eq!(p.0.at, at);
        }
        // Sideways a slider moves, and one goes from button to button.
        p.tap(pad::UP);
        assert_eq!(p.0.at.1, 300.0);
        p.0.at = (350.0, 300.0);
        assert_eq!(p.tap(pad::LEFT), ["at 250,300"]);
        p.0.at = (350.0, 190.0);
        assert_eq!(
            p.tap(pad::RIGHT),
            ["at 395,190", "down 0", "up 0", "at 350,190"]
        );
    }

    #[test]
    fn back_leaves_what_is_open_and_nothing_else() {
        let mut p = Player::new(Scene::default());
        assert!(p.tap(pad::CIRCLE).is_empty());
        p.0.scene.map = Switch {
            open: true,
            at: Some((300.0, 20.0)),
            then: None,
        };
        assert_eq!(
            p.tap(pad::CIRCLE),
            ["at 300,20", "down 0", "up 0", "at 320,240"]
        );
        p.0.scene.menu = true;
        assert_eq!(p.tap(pad::CIRCLE), ["key 1b"]);
        p.0.scene.leave = Some((320.0, 400.0));
        assert_eq!(p.tap(pad::START)[0], "at 320,400");
        p.0.scene.menu = false;
        assert_eq!(p.tap(pad::START), ["key 70"]);
    }

    #[test]
    fn on_the_map_one_press_is_two_clicks() {
        let mut p = Player::new(Scene {
            streets: Some([300.0, 200.0, 100.0, 100.0]),
            ..Scene::default()
        });
        assert_eq!(p.tap(pad::CROSS), ["down 0", "up 0", "down 0", "up 0"]);
    }
}
