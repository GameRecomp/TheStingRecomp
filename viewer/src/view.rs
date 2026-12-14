// SPDX-License-Identifier: MIT
//! What part of the document is shown, and how input moves it: the pages below each other, a
//! point of the document in the middle of the screen, a zoom. Nothing here draws or waits; time
//! comes in through [`View::tick`].

use rc_platform::pad;
use rc_platform::touch::Phase;
use rc_platform::Input;

/// The gap between two pages and around them, as a part of the widest page.
const GAP: f32 = 0.025;
/// The zoom: 1 shows a whole page.
const ZOOM_MIN: f32 = 1.0;
const ZOOM_MAX: f32 = 8.0;
/// What a press of + or - changes the zoom by, and a wheel's notch.
const ZOOM_STEP: f32 = 1.3;
const ZOOM_NOTCH: f32 = 1.2;
/// The zoom a double tap goes to.
const ZOOM_TAP: f32 = 2.5;
/// A wheel's notch scrolls this part of the screen's height.
const NOTCH: f32 = 0.15;
/// How fast keys and the gamepad's stick move the page, and how fast held keys and buttons zoom
/// (screen heights, and powers of e, a second).
const MOVE_SPEED: f32 = 1.2;
const ZOOM_SPEED: f32 = 1.4;
/// A held key zooms on its own after this long (milliseconds).
const HOLD_MS: f32 = 300.0;
/// A movement that was asked for (a notch, a page, a zoom) is done smoothly: this time constant.
const GLIDE_MS: f32 = 70.0;
/// A page let go by a finger runs on: its speed falls by e in this time (as on a phone).
const FLING_MS: f32 = 325.0;
/// The finger's movement of the last milliseconds tells the speed; slower than the least it
/// stops (pixels a millisecond on a screen 1000 pixels high).
const FLING_FROM_MS: f64 = 90.0;
const FLING_MIN: f32 = 0.03;
/// Two taps this close together (milliseconds) are one double tap; a finger that moves further
/// than this part of the screen's shorter side is no tap.
const DOUBLE_MS: f64 = 320.0;
const TAP_MOVE: f32 = 0.025;

/// The buttons on the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Close,
    ZoomIn,
    ZoomOut,
}

pub const BUTTONS: [Button; 3] = [Button::Close, Button::ZoomIn, Button::ZoomOut];

/// The scroll bar (pixels): its rail from `top`, `length` long, and the part of it that stands for
/// what is on the screen.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Bar {
    pub x: f32,
    pub width: f32,
    pub top: f32,
    pub length: f32,
    pub thumb: f32,
    pub thumb_length: f32,
}

/// A page's place in the document (points): left, top, width, height.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// What a finger came down on.
#[derive(Clone, Copy, PartialEq, Debug)]
enum On {
    Page,
    Button(Button),
    /// The scroll bar: this far below its thumb's top.
    Bar(f32),
}

/// A finger or the mouse's button, down on the screen.
struct Finger {
    id: u64,
    at: (f32, f32),
    /// Where and when it came down, and whether it has moved since.
    from: (f32, f32),
    since: f64,
    moved: bool,
    on: On,
}

/// The mouse as a finger's number.
const MOUSE: u64 = u64::MAX;

#[derive(Default)]
struct Keys {
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    ctrl: bool,
    /// How long + or - has been held (milliseconds), and which (1, -1, 0 none).
    zoom: f32,
    zoom_ms: f32,
}

pub struct View {
    places: Vec<Place>,
    /// The document's size (points).
    doc: (f32, f32),
    /// The screen (pixels).
    screen: (f32, f32),
    /// Pixels a point at zoom 1.
    fit: f32,
    zoom: f32,
    /// The document's point in the middle of the screen.
    at: (f32, f32),
    /// A movement still to do (pixels), and a zoom to reach around a point of the screen.
    glide: (f32, f32),
    zoom_to: Option<(f32, (f32, f32))>,
    /// The speed a finger gave the page (pixels a millisecond).
    fling: (f32, f32),
    fingers: Vec<Finger>,
    /// The pages' movement by the fingers lately: when, by how much.
    track: Vec<(f64, f32, f32)>,
    last_tap: Option<(f64, (f32, f32))>,
    cursor: (f32, f32),
    keys: Keys,
    pad: (u16, f32, f32),
    now: f64,
    closed: bool,
    changed: bool,
}

/// The pages below each other, each in the middle, and the document's size.
fn arrange(sizes: &[(f32, f32)]) -> (Vec<Place>, (f32, f32)) {
    let widest = sizes.iter().map(|s| s.0).fold(1.0, f32::max);
    let gap = widest * GAP;
    let width = widest + 2.0 * gap;
    let mut y = gap;
    let places = sizes
        .iter()
        .map(|&(w, h)| {
            let p = Place {
                x: (width - w) / 2.0,
                y,
                w,
                h,
            };
            y += h + gap;
            p
        })
        .collect();
    (places, (width, y))
}

impl View {
    /// The document's first page, whole. `sizes` are the pages' (points).
    pub fn new(sizes: &[(f32, f32)], width: u32, height: u32) -> View {
        let (places, doc) = arrange(sizes);
        let mut v = View {
            places,
            doc,
            screen: (1.0, 1.0),
            fit: 1.0,
            zoom: 1.0,
            at: (0.0, 0.0),
            glide: (0.0, 0.0),
            zoom_to: None,
            fling: (0.0, 0.0),
            fingers: Vec::new(),
            track: Vec::new(),
            last_tap: None,
            cursor: (0.0, 0.0),
            keys: Keys::default(),
            pad: (0, 0.0, 0.0),
            now: 0.0,
            closed: false,
            changed: true,
        };
        v.resize(width, height);
        v.at = (
            v.doc.0 / 2.0,
            v.places.first().map_or(0.0, |p| p.y + p.h / 2.0),
        );
        v.clamp();
        v
    }

    /// Another screen: the same point stays in its middle.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.screen = (width.max(1) as f32, height.max(1) as f32);
        let gap = (self.doc.0 - self.places.iter().map(|p| p.w).fold(1.0, f32::max)) / 2.0;
        let tallest = self.places.iter().map(|p| p.h).fold(1.0, f32::max);
        self.fit = (self.screen.0 / self.doc.0).min(self.screen.1 / (tallest + 2.0 * gap));
        self.clamp();
        self.changed = true;
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    /// Whether the picture has changed since the last call.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Whether the zoom is on its way: pages are drawn sharp once it has arrived.
    pub fn zooming(&self) -> bool {
        self.zoom_to.is_some()
            || self.fingers.iter().filter(|f| f.on == On::Page).count() > 1
            || self.zoom_held() != 0.0
    }

    /// Pixels a point.
    pub fn scale(&self) -> f32 {
        self.fit * self.zoom
    }

    /// A page's place on the screen (pixels).
    pub fn on_screen(&self, page: usize) -> Place {
        let (p, s) = (self.places[page], self.scale());
        Place {
            x: (p.x - self.at.0) * s + self.screen.0 / 2.0,
            y: (p.y - self.at.1) * s + self.screen.1 / 2.0,
            w: p.w * s,
            h: p.h * s,
        }
    }

    /// The pages any of which is on the screen.
    pub fn visible(&self) -> std::ops::Range<usize> {
        let on = |i: &usize| {
            let p = self.on_screen(*i);
            p.y < self.screen.1 && p.y + p.h > 0.0
        };
        let first = (0..self.places.len()).find(on).unwrap_or(0);
        let last = (0..self.places.len()).rev().find(on).unwrap_or(0);
        first..last + 1
    }

    pub fn pages(&self) -> usize {
        self.places.len()
    }

    /// The page in the middle of the screen (the nearest one).
    pub fn page(&self) -> usize {
        let off = |p: &Place| (p.y - self.at.1).max(self.at.1 - p.y - p.h).max(0.0);
        (0..self.places.len())
            .min_by(|&a, &b| off(&self.places[a]).total_cmp(&off(&self.places[b])))
            .unwrap_or(0)
    }

    /// The page to name: the one in the middle, at the document's ends the first and the last (a
    /// tall screen shows several).
    pub fn number(&self) -> usize {
        let half = self.screen.1 / 2.0 / self.scale();
        if self.at.1 - half < 1.0 {
            0
        } else if self.at.1 + half > self.doc.1 - 1.0 {
            self.places.len() - 1
        } else {
            self.page()
        }
    }

    /// A button's place (pixels: left, top, side): close at the top right, + and - above the page's
    /// number at the bottom right. Larger for fingers.
    pub fn button(&self, b: Button) -> (f32, f32, f32) {
        let short = self.screen.0.min(self.screen.1);
        let side = short
            * if rc_platform::touch::in_use() {
                0.12
            } else {
                0.07
            };
        let edge = short * 0.025;
        let x = self.screen.0 - edge - side;
        let y = match b {
            Button::Close => edge,
            Button::ZoomOut => self.screen.1 - 2.0 * edge - self.label() - side,
            Button::ZoomIn => self.screen.1 - 3.0 * edge - self.label() - 2.0 * side,
        };
        (x, y, side)
    }

    /// The height of the page's number at the bottom right (pixels).
    pub fn label(&self) -> f32 {
        (self.screen.0.min(self.screen.1) * 0.05).max(14.0)
    }

    /// Whether a finger or the mouse holds a button.
    pub fn held(&self, b: Button) -> bool {
        self.fingers.iter().any(|f| f.on == On::Button(b))
    }

    /// The scroll bar, between the buttons at the right; none where the document fits on the
    /// screen, or the screen is too low for one.
    pub fn bar(&self) -> Option<Bar> {
        let (x, y, side) = self.button(Button::Close);
        let edge = y;
        let top = y + side + edge;
        let length = self.button(Button::ZoomIn).1 - edge - top;
        let shown = self.screen.1 / self.scale() / self.doc.1;
        if shown >= 1.0 || length < 1.5 * side {
            return None;
        }
        let thumb_length = (length * shown).max(side * 0.8);
        let (first, way) = self.way();
        let part = ((self.at.1 - first) / way).clamp(0.0, 1.0);
        let width = side * 0.42;
        Some(Bar {
            x: x + (side - width) / 2.0,
            width,
            top,
            length,
            thumb: top + part * (length - thumb_length),
            thumb_length,
        })
    }

    /// Whether a finger or the mouse holds the scroll bar.
    pub fn bar_held(&self) -> bool {
        self.fingers.iter().any(|f| matches!(f.on, On::Bar(_)))
    }

    /// Where the screen's middle is at the document's top, and how far it goes down from there.
    fn way(&self) -> (f32, f32) {
        let half = self.screen.1 / 2.0 / self.scale();
        (half, (self.doc.1 - 2.0 * half).max(1e-3))
    }

    /// The scroll bar's thumb to `y`, held `grip` below its top.
    fn drag_bar(&mut self, y: f32, grip: f32) {
        let Some(b) = self.bar() else {
            return;
        };
        self.stop();
        let part = (y - grip - b.top) / (b.length - b.thumb_length);
        let (first, way) = self.way();
        self.at.1 = first + part.clamp(0.0, 1.0) * way;
        self.clamp();
        self.changed = true;
    }

    /// What is at a place of the screen. The scroll bar is as wide there as the buttons; the mouse
    /// takes it anywhere (the thumb comes to it), a finger only by its thumb: one beside it moves
    /// the page, as everywhere at the screen's edge.
    fn hit(&self, (x, y): (f32, f32), mouse: bool) -> On {
        let on = BUTTONS.into_iter().find(|&b| {
            let (bx, by, side) = self.button(b);
            (bx..bx + side).contains(&x) && (by..by + side).contains(&y)
        });
        if let Some(b) = on {
            return On::Button(b);
        }
        let (bx, _, side) = self.button(Button::Close);
        let Some(b) = self.bar().filter(|_| (bx..bx + side).contains(&x)) else {
            return On::Page;
        };
        let more = if mouse { 0.0 } else { side * 0.25 };
        if (b.thumb - more..b.thumb + b.thumb_length + more).contains(&y) {
            On::Bar(y - b.thumb)
        } else if mouse && (b.top..b.top + b.length).contains(&y) {
            On::Bar(b.thumb_length / 2.0)
        } else {
            On::Page
        }
    }

    /// Keep the document on the screen: its edges at the screen's at most, in the middle where it
    /// is smaller.
    fn clamp(&mut self) -> (bool, bool) {
        let s = self.scale();
        let one = |at: &mut f32, doc: f32, screen: f32| {
            let half = screen / 2.0 / s;
            let to = if doc <= 2.0 * half {
                doc / 2.0
            } else {
                at.clamp(half, doc - half)
            };
            let hit = (to - *at).abs() > 1e-3;
            *at = to;
            hit
        };
        (
            one(&mut self.at.0, self.doc.0, self.screen.0),
            one(&mut self.at.1, self.doc.1, self.screen.1),
        )
    }

    /// Move the view by pixels (right and down); whether an edge stopped it, each way.
    fn go(&mut self, dx: f32, dy: f32) -> (bool, bool) {
        if dx == 0.0 && dy == 0.0 {
            return (false, false);
        }
        let s = self.scale();
        self.at.0 += dx / s;
        self.at.1 += dy / s;
        self.changed = true;
        self.clamp()
    }

    /// Zoom to `zoom`, the document's point under `around` staying there.
    fn zoom_at(&mut self, zoom: f32, around: (f32, f32)) {
        let zoom = zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        let off = (
            around.0 - self.screen.0 / 2.0,
            around.1 - self.screen.1 / 2.0,
        );
        let old = self.scale();
        self.zoom = zoom;
        let new = self.scale();
        self.at.0 += off.0 / old - off.0 / new;
        self.at.1 += off.1 / old - off.1 / new;
        self.clamp();
        self.changed = true;
    }

    /// Zoom by `factor` smoothly, onto what is asked for already.
    fn zoom_by(&mut self, factor: f32, around: (f32, f32)) {
        let from = self.zoom_to.map_or(self.zoom, |(z, _)| z);
        self.zoom_to = Some(((from * factor).clamp(ZOOM_MIN, ZOOM_MAX), around));
        self.stop();
    }

    fn middle(&self) -> (f32, f32) {
        (self.screen.0 / 2.0, self.screen.1 / 2.0)
    }

    fn stop(&mut self) {
        self.fling = (0.0, 0.0);
        self.glide = (0.0, 0.0);
    }

    /// Where the screen's middle is for a page: the page whole in the middle if it fits, else its
    /// top at the screen's.
    fn place_of(&self, page: usize) -> f32 {
        let p = self.places[page];
        let half = self.screen.1 / 2.0 / self.scale();
        let y = if p.h <= 2.0 * half {
            p.y + p.h / 2.0
        } else {
            p.y + half
        };
        y.min(self.doc.1 - half).max(half)
    }

    fn go_to(&mut self, page: usize) {
        self.stop();
        self.glide.1 = (self.place_of(page) - self.at.1) * self.scale();
    }

    /// The page after (`by` 1) or before (-1) the one shown, or asked for already.
    fn turn(&mut self, by: isize) {
        let here = self.at.1;
        self.at.1 += self.glide.1 / self.scale();
        self.clamp();
        // The next one that is somewhere else (near the ends several lie on the screen).
        let (from, mut page) = (self.at.1, self.number() as isize + by);
        while (0..self.places.len() as isize).contains(&page) {
            let to = self.place_of(page as usize);
            if (to - from).abs() * self.scale() > 1.0 {
                break;
            }
            page += by;
        }
        self.at.1 = here;
        self.go_to(page.clamp(0, self.places.len() as isize - 1) as usize);
    }

    fn press(&mut self, b: Button) {
        match b {
            Button::Close => {}
            Button::ZoomIn => self.zoom_by(ZOOM_STEP, self.middle()),
            Button::ZoomOut => self.zoom_by(1.0 / ZOOM_STEP, self.middle()),
        }
        self.changed = true;
    }

    fn zoom_held(&self) -> f32 {
        let pad = f32::from(u8::from(self.pad.0 & pad::R2 != 0))
            - f32::from(u8::from(self.pad.0 & pad::L2 != 0));
        if pad != 0.0 {
            pad
        } else if self.keys.zoom_ms >= HOLD_MS {
            self.keys.zoom
        } else {
            0.0
        }
    }

    /// What the host reports, in the screen's pixels.
    pub fn input(&mut self, i: Input) {
        match i {
            Input::Key { scan, vk, down } => self.key(scan, vk, down),
            Input::Scroll { dx, dy, zoom } => {
                if zoom || self.keys.ctrl {
                    self.zoom_by(ZOOM_NOTCH.powf(-dy), self.cursor);
                } else {
                    self.fling = (0.0, 0.0);
                    self.glide.0 += dx * NOTCH * self.screen.1;
                    self.glide.1 += dy * NOTCH * self.screen.1;
                }
            }
            Input::Cursor { x, y } => {
                self.cursor = (x as f32, y as f32);
                self.finger(MOUSE, Phase::Move, self.cursor);
            }
            Input::MouseButton { button: 0, down } => {
                let phase = if down { Phase::Start } else { Phase::End };
                self.finger(MOUSE, phase, self.cursor);
            }
            Input::Finger { id, phase, x, y } => self.finger(id, phase, (x, y)),
            Input::Close => self.closed = true,
            Input::Pad(state) => {
                let buttons = state.buttons;
                // (The right stick moves the page as the left one does.)
                let (x, y) = match state.direction() {
                    (0, 0) => (state.right[0], state.right[1]),
                    way => way,
                };
                let pressed = buttons & !self.pad.0;
                let axis = |v: i16| f32::from(v) / 32768.0;
                self.pad = (buttons, axis(x), axis(y));
                if pressed & (pad::CIRCLE | pad::START | pad::SELECT) != 0 {
                    self.closed = true;
                }
                if pressed & pad::R1 != 0 {
                    self.turn(1);
                }
                if pressed & pad::L1 != 0 {
                    self.turn(-1);
                }
                if pressed & (pad::R2 | pad::L2) != 0 {
                    self.stop();
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, scan: u8, vk: u32, down: bool) {
        const ESCAPE: u32 = 0x1b;
        const BACKSPACE: u32 = 0x08;
        match vk {
            0x26 => self.keys.up = down,
            0x28 => self.keys.down = down,
            0x25 => self.keys.left = down,
            0x27 => self.keys.right = down,
            0x11 => self.keys.ctrl = down,
            ESCAPE | BACKSPACE if down => self.closed = true,
            0x21 if down => self.turn(-1),
            0x22 | 0x20 if down => self.turn(1),
            0x24 if down => self.go_to(0),
            0x23 if down => self.go_to(self.places.len() - 1),
            _ => {}
        }
        // + and - by where they are: the number pad's, an American and a German keyboard's.
        let zoom = match scan {
            0x4e | 0x0d | 0x1b => 1.0,
            0x4a | 0x0c | 0x35 => -1.0,
            0x0b | 0x52 if down => {
                self.zoom_to = Some((1.0, self.middle()));
                self.stop();
                return;
            }
            _ => return,
        };
        self.keys.zoom_ms = 0.0;
        self.keys.zoom = if down { zoom } else { 0.0 };
        if down {
            self.zoom_by(ZOOM_STEP.powf(zoom), self.middle());
        }
    }

    /// The fingers on the page, not on a button or the scroll bar: their middle and how far apart two are.
    fn grip(&self) -> Option<((f32, f32), f32)> {
        let on: Vec<(f32, f32)> = self
            .fingers
            .iter()
            .filter(|f| f.on == On::Page)
            .map(|f| f.at)
            .take(2)
            .collect();
        match on[..] {
            [a] => Some((a, 0.0)),
            [a, b] => Some((
                ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0),
                ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt(),
            )),
            _ => None,
        }
    }

    fn finger(&mut self, id: u64, phase: Phase, at: (f32, f32)) {
        match phase {
            Phase::Start => {
                self.fingers.retain(|f| f.id != id);
                let on = self.hit(at, id == MOUSE);
                self.fingers.push(Finger {
                    id,
                    at,
                    from: at,
                    since: self.now,
                    moved: false,
                    on,
                });
                self.track.clear();
                match on {
                    On::Button(b) => self.press(b),
                    On::Bar(grip) => {
                        self.zoom_to = None;
                        self.drag_bar(at.1, grip);
                    }
                    On::Page => {
                        self.stop();
                        self.zoom_to = None;
                    }
                }
            }
            Phase::Move => {
                let before = self.grip();
                let far = self.screen.0.min(self.screen.1) * TAP_MOVE;
                let Some(f) = self.fingers.iter_mut().find(|f| f.id == id) else {
                    return;
                };
                f.at = at;
                f.moved |= (at.0 - f.from.0).hypot(at.1 - f.from.1) > far;
                match f.on {
                    On::Page => {}
                    On::Button(_) => return,
                    On::Bar(grip) => return self.drag_bar(at.1, grip),
                }
                let (Some((a, apart)), Some((b, now_apart))) = (before, self.grip()) else {
                    return;
                };
                let (dx, dy) = (a.0 - b.0, a.1 - b.1);
                self.go(dx, dy);
                self.track.push((self.now, dx, dy));
                if apart > 1.0 && now_apart > 1.0 {
                    self.zoom_at(self.zoom * now_apart / apart, b);
                }
            }
            Phase::Cancel => {
                // The system took it: it does nothing any more.
                self.fingers.retain(|f| f.id != id);
                self.track.clear();
                self.changed = true;
            }
            Phase::End => {
                let Some(i) = self.fingers.iter().position(|f| f.id == id) else {
                    return;
                };
                let f = self.fingers.remove(i);
                if f.on != On::Page {
                    self.changed = true;
                    let close = On::Button(Button::Close);
                    self.closed |= f.on == close && self.hit(at, id == MOUSE) == close;
                    return;
                }
                if id == MOUSE || self.grip().is_some() {
                    // The mouse lets the page lie; one finger of two lifted goes on with the other.
                    self.track.clear();
                    return;
                }
                if f.moved {
                    self.let_go();
                } else if self.now - f.since < DOUBLE_MS {
                    self.tap(at);
                }
            }
        }
    }

    /// The last finger lifted: the page runs on at its speed.
    fn let_go(&mut self) {
        let from = self.now - FLING_FROM_MS;
        self.track.retain(|t| t.0 >= from);
        let Some(first) = self.track.first() else {
            return;
        };
        let ms = (self.now - first.0).max(16.0) as f32;
        let sum = self
            .track
            .iter()
            .fold((0.0, 0.0), |s, t| (s.0 + t.1, s.1 + t.2));
        self.fling = (sum.0 / ms, sum.1 / ms);
        self.track.clear();
    }

    /// A tap; the second one of two zooms in there, or out again.
    fn tap(&mut self, at: (f32, f32)) {
        let near = self.screen.0.min(self.screen.1) * 0.1;
        let double = self.last_tap.take().is_some_and(|(t, p)| {
            self.now - t < DOUBLE_MS && (at.0 - p.0).hypot(at.1 - p.1) < near
        });
        if !double {
            self.last_tap = Some((self.now, at));
            return;
        }
        let to = if self.zoom > 1.2 { 1.0 } else { ZOOM_TAP };
        self.zoom_to = Some((to, at));
    }

    /// `ms` milliseconds later: what is held and what runs on.
    pub fn tick(&mut self, ms: f32) {
        self.now += f64::from(ms);
        // Keys and the stick.
        let key = |a: bool, b: bool| f32::from(u8::from(b)) - f32::from(u8::from(a));
        let stick = |v: f32| if v.abs() < 0.2 { 0.0 } else { v * v.abs() };
        let x = key(self.keys.left, self.keys.right) + stick(self.pad.1);
        let y = key(self.keys.up, self.keys.down) + stick(self.pad.2);
        if x != 0.0 || y != 0.0 {
            self.stop();
            let by = MOVE_SPEED * self.screen.1 * ms / 1000.0;
            self.go(x.clamp(-1.0, 1.0) * by, y.clamp(-1.0, 1.0) * by);
        }
        if self.keys.zoom != 0.0 {
            self.keys.zoom_ms += ms;
        }
        let held = self.zoom_held();
        if held != 0.0 {
            self.zoom_to = None;
            let by = (held * ZOOM_SPEED * ms / 1000.0).exp();
            self.zoom_at(self.zoom * by, self.middle());
        }
        // What was asked for, smoothly.
        let part = 1.0 - (-ms / GLIDE_MS).exp();
        if let Some((to, around)) = self.zoom_to {
            let ratio = to / self.zoom;
            if (ratio - 1.0).abs() < 0.002 {
                self.zoom_at(to, around);
                self.zoom_to = None;
            } else {
                self.zoom_at(self.zoom * ratio.powf(part), around);
            }
        }
        if self.glide != (0.0, 0.0) {
            let end = self.glide.0.abs().max(self.glide.1.abs()) < 0.5;
            let part = if end { 1.0 } else { part };
            let by = (self.glide.0 * part, self.glide.1 * part);
            self.glide = if end {
                (0.0, 0.0)
            } else {
                (self.glide.0 - by.0, self.glide.1 - by.1)
            };
            let (x, y) = self.go(by.0, by.1);
            if x {
                self.glide.0 = 0.0;
            }
            if y {
                self.glide.1 = 0.0;
            }
        }
        // A page let go by a finger.
        if self.fling != (0.0, 0.0) {
            let fall = (-ms / FLING_MS).exp();
            // The way of a speed that falls by e in `FLING_MS`, over these milliseconds.
            let way = FLING_MS * (1.0 - fall);
            let (x, y) = self.go(self.fling.0 * way, self.fling.1 * way);
            self.fling.0 *= if x { 0.0 } else { fall };
            self.fling.1 *= if y { 0.0 } else { fall };
            let least = FLING_MIN * self.screen.0.min(self.screen.1) / 1000.0;
            if self.fling.0.hypot(self.fling.1) < least {
                self.fling = (0.0, 0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEN: [(f32, f32); 10] = [(400.0, 600.0); 10];

    fn run(v: &mut View, ms: u32) {
        for _ in 0..ms / 10 {
            v.tick(10.0);
        }
    }

    fn finger(v: &mut View, id: u64, phase: Phase, x: f32, y: f32) {
        v.input(Input::Finger { id, phase, x, y });
    }

    fn key(v: &mut View, scan: u8, vk: u32) {
        v.input(Input::Key {
            scan,
            vk,
            down: true,
        });
        v.input(Input::Key {
            scan,
            vk,
            down: false,
        });
    }

    #[test]
    fn the_first_page_is_whole_and_pages_turn() {
        let mut v = View::new(&TEN, 1920, 1080);
        let p = v.on_screen(0);
        assert!(p.y >= 0.0 && p.y + p.h <= 1080.0, "{p:?}");
        assert!((p.x + p.w / 2.0 - 960.0).abs() < 0.5, "in the middle");
        assert_eq!((v.page(), v.visible()), (0, 0..1));
        key(&mut v, 0xd1, 0x22);
        key(&mut v, 0xd1, 0x22);
        run(&mut v, 1000);
        assert_eq!(v.page(), 2, "two presses in a row are two pages");
        let p = v.on_screen(2);
        assert!(p.y >= 0.0 && p.y + p.h <= 1080.5, "whole again: {p:?}");
        key(&mut v, 0xcf, 0x23);
        run(&mut v, 1500);
        assert_eq!(v.page(), 9);
        key(&mut v, 0xc7, 0x24);
        run(&mut v, 1500);
        assert_eq!(v.page(), 0);
    }

    #[test]
    fn several_pages_on_a_tall_screen() {
        let mut v = View::new(&TEN, 1080, 2400);
        assert_eq!((v.page(), v.number()), (0, 0));
        let mut seen = vec![0];
        for _ in 0..12 {
            key(&mut v, 0xd1, 0x22);
            run(&mut v, 1500);
            seen.push(v.number());
        }
        assert_eq!(seen[..4], [0, 1, 2, 3]);
        assert!(seen.windows(2).all(|w| w[0] <= w[1]) && seen.ends_with(&[9, 9]));
        key(&mut v, 0xc9, 0x21);
        run(&mut v, 1500);
        assert!(v.number() < 9);
    }

    #[test]
    fn the_wheel_scrolls_and_with_ctrl_zooms_at_the_pointer() {
        let mut v = View::new(&TEN, 1920, 1080);
        let notch = Input::Scroll {
            dx: 0.0,
            dy: 1.0,
            zoom: false,
        };
        let y = v.on_screen(0).y;
        v.input(notch);
        run(&mut v, 1000);
        assert!((y - v.on_screen(0).y - 162.0).abs() < 1.0);
        assert_eq!(v.scale(), v.fit, "not zoomed");
        v.input(Input::Cursor { x: 900, y: 500 });
        v.input(Input::Key {
            scan: 0x1d,
            vk: 0x11,
            down: true,
        });
        let under = |v: &View| {
            let p = v.on_screen(0);
            ((900.0 - p.x) / p.w, (500.0 - p.y) / p.h)
        };
        let before = under(&v);
        for _ in 0..6 {
            v.input(Input::Scroll {
                dx: 0.0,
                dy: -1.0,
                zoom: false,
            });
        }
        run(&mut v, 1000);
        assert!((v.zoom - 1.2f32.powi(6)).abs() < 0.02, "{}", v.zoom);
        let after = under(&v);
        assert!((before.1 - after.1).abs() < 0.01, "{before:?} {after:?}");
    }

    #[test]
    fn a_finger_moves_the_page_and_it_runs_on() {
        let mut v = View::new(&TEN, 1080, 2400);
        finger(&mut v, 1, Phase::Start, 500.0, 1500.0);
        for i in 1..=10 {
            v.tick(10.0);
            finger(&mut v, 1, Phase::Move, 500.0, 1500.0 - 30.0 * i as f32);
        }
        let y = v.on_screen(3).y;
        finger(&mut v, 1, Phase::End, 500.0, 1200.0);
        run(&mut v, 100);
        let soon = y - v.on_screen(3).y;
        assert!(soon > 100.0, "runs on: {soon}");
        run(&mut v, 3000);
        let all = y - v.on_screen(3).y;
        // 3 pixels a millisecond, falling by e in 325: about 1000 pixels.
        assert!((700.0..1150.0).contains(&all), "{all}");
        v.take_changed();
        run(&mut v, 500);
        assert!(!v.take_changed(), "and stops");
        // Held still before it is lifted, the page stays.
        finger(&mut v, 1, Phase::Start, 500.0, 1500.0);
        v.tick(10.0);
        finger(&mut v, 1, Phase::Move, 500.0, 1300.0);
        run(&mut v, 400);
        let y = v.on_screen(3).y;
        finger(&mut v, 1, Phase::End, 500.0, 1300.0);
        run(&mut v, 500);
        assert!((y - v.on_screen(3).y).abs() < 0.5);
    }

    #[test]
    fn two_fingers_zoom_and_a_double_tap() {
        let mut v = View::new(&TEN, 1080, 2400);
        finger(&mut v, 1, Phase::Start, 440.0, 1200.0);
        finger(&mut v, 2, Phase::Start, 640.0, 1200.0);
        assert!(v.zooming());
        finger(&mut v, 1, Phase::Move, 340.0, 1200.0);
        finger(&mut v, 2, Phase::Move, 740.0, 1200.0);
        assert!((v.zoom - 2.0).abs() < 0.01, "{}", v.zoom);
        finger(&mut v, 2, Phase::End, 740.0, 1200.0);
        finger(&mut v, 1, Phase::End, 340.0, 1200.0);
        assert!(!v.zooming());
        for _ in 0..2 {
            finger(&mut v, 3, Phase::Start, 500.0, 900.0);
            v.tick(50.0);
            finger(&mut v, 3, Phase::End, 500.0, 900.0);
            v.tick(50.0);
        }
        run(&mut v, 1000);
        assert_eq!(v.zoom, 1.0, "out again");
    }

    #[test]
    fn the_buttons_and_the_gamepad() {
        let mut v = View::new(&TEN, 1280, 720);
        let middle = |v: &View, b| {
            let (x, y, s) = v.button(b);
            (x + s / 2.0, y + s / 2.0)
        };
        let click = |v: &mut View, (x, y): (f32, f32)| {
            v.input(Input::Cursor {
                x: x as i32,
                y: y as i32,
            });
            for down in [true, false] {
                v.input(Input::MouseButton { button: 0, down });
            }
        };
        let at = middle(&v, Button::ZoomIn);
        click(&mut v, at);
        run(&mut v, 1000);
        assert!((v.zoom - ZOOM_STEP).abs() < 0.01);
        let at = middle(&v, Button::ZoomOut);
        click(&mut v, at);
        run(&mut v, 1000);
        assert!((v.zoom - 1.0).abs() < 0.01);
        // R2 zooms while held, the stick moves, R1 turns the page, circle closes.
        let pad = |buttons, y| {
            Input::Pad(pad::PadState {
                buttons,
                stick: [0, y],
                ..pad::PadState::NONE
            })
        };
        v.input(pad(pad::R2, 0));
        run(&mut v, 500);
        v.input(pad(0, 0));
        assert!((v.zoom - 0.7f32.exp()).abs() < 0.05, "{}", v.zoom);
        let y = v.on_screen(0).y;
        v.input(pad(0, 32767));
        run(&mut v, 200);
        v.input(pad(0, 0));
        assert!((y - v.on_screen(0).y - 0.24 * 720.0).abs() < 3.0);
        v.input(pad(pad::R1, 0));
        run(&mut v, 1000);
        assert_eq!(v.page(), 1);
        assert!(!v.closed());
        v.input(pad(pad::CIRCLE, 0));
        assert!(v.closed());
        let mut v = View::new(&TEN, 1280, 720);
        let at = middle(&v, Button::Close);
        click(&mut v, at);
        assert!(v.closed());
    }

    #[test]
    fn the_scroll_bar() {
        let mut v = View::new(&TEN, 1280, 720);
        let b = v.bar().expect("a bar");
        assert!((b.thumb - b.top).abs() < 0.01, "at the top: {b:?}");
        let (_, y, side) = v.button(Button::Close);
        assert!(b.top > y + side && b.top + b.length < v.button(Button::ZoomIn).1);
        let x = b.x + b.width / 2.0;
        let mouse = |v: &mut View, y: f32| {
            v.input(Input::Cursor {
                x: x as i32,
                y: y as i32,
            });
        };
        let press = |v: &mut View, down| v.input(Input::MouseButton { button: 0, down });
        // Taken by its thumb it stays where it is, then goes with the mouse, also beyond its end.
        mouse(&mut v, b.thumb + 5.0);
        press(&mut v, true);
        assert!(v.bar_held() && (v.bar().unwrap().thumb - b.thumb).abs() < 1.0);
        mouse(&mut v, b.thumb + 105.0);
        assert!((v.bar().unwrap().thumb - b.thumb - 100.0).abs() < 1.5);
        mouse(&mut v, 719.0);
        let end = v.bar().unwrap();
        assert!((end.thumb + end.thumb_length - end.top - end.length).abs() < 0.01);
        assert_eq!(v.number(), 9);
        press(&mut v, false);
        assert!(!v.bar_held());
        // A click on the rail goes there.
        mouse(&mut v, b.top + b.length / 2.0);
        press(&mut v, true);
        press(&mut v, false);
        assert!((4..=5).contains(&v.number()), "{}", v.number());
        // A finger on the rail moves the page, on the thumb the bar; let go, nothing runs on.
        let at = v.bar().unwrap();
        finger(&mut v, 1, Phase::Start, x, at.top + 2.0);
        assert!(!v.bar_held());
        finger(&mut v, 1, Phase::End, x, at.top + 2.0);
        let y = at.thumb + at.thumb_length / 2.0;
        finger(&mut v, 1, Phase::Start, x, y);
        assert!(v.bar_held());
        v.tick(10.0);
        finger(&mut v, 1, Phase::Move, x, y - 50.0);
        assert!((at.thumb - v.bar().unwrap().thumb - 50.0).abs() < 0.5);
        finger(&mut v, 1, Phase::End, x, y - 50.0);
        v.take_changed();
        run(&mut v, 500);
        assert!(!v.take_changed() && v.zoom == 1.0);
        // One page needs none.
        assert_eq!(View::new(&TEN[..1], 1280, 720).bar(), None);
    }

    #[test]
    fn the_document_stays_on_the_screen() {
        let mut v = View::new(&TEN, 1280, 720);
        v.input(Input::Scroll {
            dx: 5.0,
            dy: -50.0,
            zoom: false,
        });
        run(&mut v, 1000);
        let p = v.on_screen(0);
        assert!(p.y >= 0.0 && (p.x + p.w / 2.0 - 640.0).abs() < 0.5);
        v.input(Input::Scroll {
            dx: 0.0,
            dy: 500.0,
            zoom: false,
        });
        run(&mut v, 3000);
        let p = v.on_screen(9);
        assert!((p.y + p.h) <= 720.0 && p.y >= 0.0, "{p:?}");
        // Another screen size: the same page.
        v.resize(720, 1280);
        assert_eq!(v.page(), 9);
    }
}
