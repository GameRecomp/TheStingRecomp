// SPDX-License-Identifier: MIT
//! A keyboard on the screen, for fingers or a gamepad and a game that asks for a text: drawn over the frame, the
//! same on every system (a phone's own one does not reach a game's window on all of them, a Switch
//! or a Steam Deck has none that would). The game project says when it is wanted and which letters
//! it has ([`show`], [`hide`]); a key is the window's message a real one's would be.

use crate::user32;
use ab_glyph::{point, Font as _, ScaleFont as _};
use rc_platform::overlay::OverlayImage;
use rc_platform::pad::{self, PadState};
use rc_platform::touch::Phase;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;

/// The letters, a row a string, as small ones (large with the shift key), and how the game has
/// them: `None` for one it does not.
#[derive(Clone, Copy)]
pub struct Layout {
    pub rows: &'static [&'static str],
    pub encode: fn(char) -> Option<u8>,
}

/// x, y, width, height on the screen, margins included.
type Rect = [f32; 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Letter(char),
    Shift,
    Cancel,
    Space,
    Back,
    Done,
}

impl Key {
    /// Its letter (none on the keys with a sign).
    fn label(self, large: bool) -> char {
        match self {
            Key::Letter(c) if large => upper(c),
            Key::Letter(c) => c,
            _ => ' ',
        }
    }

    /// Its sign: the corners in a square, and the colour (the game's own for yes and no).
    fn sign(self) -> Option<(&'static [Corner], [u8; 3])> {
        match self {
            Key::Shift => Some((&UP, LABEL)),
            Key::Back => Some((&LEFT, LABEL)),
            Key::Done => Some((&YES, [70, 190, 60])),
            Key::Cancel => Some((&NO, [215, 60, 45])),
            _ => None,
        }
    }
}

/// A corner of a key's sign, in a square of 1 by 1.
type Corner = (f32, f32);

const UP: [Corner; 7] = [
    (0.5, 0.1),
    (0.9, 0.5),
    (0.67, 0.5),
    (0.67, 0.9),
    (0.33, 0.9),
    (0.33, 0.5),
    (0.1, 0.5),
];
const LEFT: [Corner; 7] = [
    (0.05, 0.5),
    (0.42, 0.14),
    (0.42, 0.37),
    (0.95, 0.37),
    (0.95, 0.63),
    (0.42, 0.63),
    (0.42, 0.86),
];
const YES: [Corner; 6] = [
    (0.06, 0.52),
    (0.2, 0.38),
    (0.4, 0.58),
    (0.8, 0.14),
    (0.94, 0.28),
    (0.4, 0.88),
];
const NO: [Corner; 12] = [
    (0.26, 0.12),
    (0.5, 0.36),
    (0.74, 0.12),
    (0.88, 0.26),
    (0.64, 0.5),
    (0.88, 0.74),
    (0.74, 0.88),
    (0.5, 0.64),
    (0.26, 0.88),
    (0.12, 0.74),
    (0.36, 0.5),
    (0.12, 0.26),
];

/// The last row, and how many letters wide each key is.
const LAST: [(Key, f32); 5] = [
    (Key::Shift, 1.5),
    (Key::Cancel, 1.5),
    (Key::Space, 4.0),
    (Key::Back, 1.5),
    (Key::Done, 1.5),
];

/// Where the keyboard begins, as a share of the screen's height: what the game shows of the text is
/// above it.
const TOP: f32 = 0.465;
/// A key held takes away more after the first time, then again and again (milliseconds).
const REPEAT: (u64, u64) = (450, 90);

struct Board {
    layout: Layout,
    size: (f32, f32),
    keys: Vec<(Rect, Key)>,
    large: bool,
    /// The fingers on it: which, on which key, when it acts again.
    held: Vec<(u64, usize, u64)>,
    /// The key the gamepad is on, its state, and what it holds that acts again: when.
    chosen: usize,
    pad: PadState,
    again: Option<(Act, u64)>,
}

/// What a gamepad does here.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    /// To the next key that way.
    Go(f32, f32),
    Press(Key),
    /// The key it is on.
    Chosen,
}

static BOARD: Mutex<Option<Board>> = Mutex::new(None);
/// The gamepad's state, also without a keyboard: what is held as one comes up does nothing on it.
static HELD: Mutex<PadState> = Mutex::new(PadState::NONE);

/// The large letter, where there is one that is a single letter.
fn upper(c: char) -> char {
    let mut all = c.to_uppercase();
    match (all.next(), all.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

fn panel((w, h): (f32, f32)) -> Rect {
    let width = w.min(h * 2.0);
    [(w - width) / 2.0, h * TOP, width, h * (1.0 - TOP)]
}

fn keys(layout: &Layout, size: (f32, f32)) -> Vec<(Rect, Key)> {
    let [x, y, w, h] = panel(size);
    let gap = h * 0.015;
    let rows: Vec<Vec<(Key, f32)>> = layout
        .rows
        .iter()
        .map(|r| {
            let there = r.chars().filter(|&c| (layout.encode)(c).is_some());
            there.map(|c| (Key::Letter(c), 1.0)).collect()
        })
        .chain([LAST.to_vec()])
        .collect();
    let width = |r: &[(Key, f32)]| r.iter().map(|k| k.1).sum::<f32>();
    let widest = rows.iter().map(|r| width(r)).fold(1.0, f32::max);
    let unit = (w - 2.0 * gap) / widest;
    let high = (h - 2.0 * gap) / rows.len() as f32;
    let mut out = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let mut left = x + (w - unit * width(row)) / 2.0;
        for &(key, n) in row {
            let top = y + gap + high * i as f32;
            out.push((
                [
                    left + gap / 2.0,
                    top + gap / 2.0,
                    unit * n - gap,
                    high - gap,
                ],
                key,
            ));
            left += unit * n;
        }
    }
    out
}

impl Board {
    fn new(layout: Layout, size: (f32, f32)) -> Board {
        Board {
            keys: keys(&layout, size),
            layout,
            size,
            // A name begins with a large letter.
            large: true,
            held: Vec::new(),
            // (The first key below the digits.)
            chosen: layout.rows.first().map_or(0, |r| r.chars().count()),
            pad: *HELD.lock().expect("pad"),
            again: None,
        }
    }

    /// What a gamepad's state asks for: its first in the order they are asked here.
    fn asked(state: &PadState) -> Option<Act> {
        let on = |b: u16| state.buttons & b != 0;
        let (x, y) = state.direction();
        let far = 16_000;
        Some(match () {
            _ if on(pad::CROSS) => Act::Chosen,
            _ if on(pad::SQUARE) => Act::Press(Key::Back),
            _ if on(pad::TRIANGLE) => Act::Press(Key::Shift),
            _ if on(pad::CIRCLE) => Act::Press(Key::Cancel),
            _ if on(pad::START) => Act::Press(Key::Done),
            _ if y.unsigned_abs().max(x.unsigned_abs()) < far => return None,
            _ if y.unsigned_abs() > x.unsigned_abs() => Act::Go(0.0, f32::from(y.signum())),
            _ => Act::Go(f32::from(x.signum()), 0.0),
        })
    }

    /// The gamepad's state changed.
    fn pad(&mut self, state: PadState, now: u64) -> Vec<Sent> {
        let before = std::mem::replace(&mut self.pad, state);
        let (was, is) = (Self::asked(&before), Self::asked(&state));
        if is == was {
            return Vec::new();
        }
        self.again = is.map(|a| (a, now + REPEAT.0));
        is.map_or(Vec::new(), |a| self.act(a))
    }

    fn act(&mut self, a: Act) -> Vec<Sent> {
        match a {
            Act::Go(x, y) => {
                self.go(x, y);
                Vec::new()
            }
            Act::Press(key) => self.press(key),
            Act::Chosen => self.press(self.keys[self.chosen].1),
        }
    }

    /// The gamepad to the nearest key to a side, or in the next row up or down; from the last to the
    /// first.
    fn go(&mut self, x: f32, y: f32) {
        let middle = |i: usize| {
            let r = self.keys[i].0;
            (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
        };
        let here = middle(self.chosen);
        let high = self.keys[self.chosen].0[3];
        let row = |i: usize| ((middle(i).1 - here.1) / high).round();
        let wide = self.size.0 * 2.0;
        let rows = 1.0
            + self
                .keys
                .iter()
                .map(|k| (k.0[1] / high).round())
                .fold(0.0, f32::max)
            - self
                .keys
                .iter()
                .map(|k| (k.0[1] / high).round())
                .fold(f32::INFINITY, f32::min);
        let far = |&i: &usize| {
            let (dx, dy) = (middle(i).0 - here.0, row(i));
            if y != 0.0 {
                let on = dy * y;
                let on = if on > 0.0 { on } else { on + rows };
                (on * wide + dx.abs(), dy != 0.0)
            } else {
                let on = dx * x;
                (
                    if on > 0.0 { on } else { on + wide },
                    dy == 0.0 && dx != 0.0,
                )
            }
        };
        let others = (0..self.keys.len()).filter(|&i| i != self.chosen && far(&i).1);
        let next = others.min_by(|a, b| far(a).0.total_cmp(&far(b).0));
        self.chosen = next.unwrap_or(self.chosen);
    }

    /// The key at a point: the nearest one's, so the gaps between them are no holes.
    fn at(&self, x: f32, y: f32) -> Option<usize> {
        let far = |r: &Rect| {
            let dx = (r[0] - x).max(x - r[0] - r[2]).max(0.0);
            let dy = (r[1] - y).max(y - r[1] - r[3]).max(0.0);
            dx * dx + dy * dy
        };
        let key = (0..self.keys.len())
            .min_by(|&a, &b| far(&self.keys[a].0).total_cmp(&far(&self.keys[b].0)))?;
        let near = self.size.1 * 0.02;
        (far(&self.keys[key].0) <= near * near).then_some(key)
    }

    /// What a key does: the messages of the keyboard.
    fn press(&mut self, key: Key) -> Vec<Sent> {
        let large = match key {
            Key::Shift => !self.large,
            Key::Letter(_) | Key::Space => false,
            _ => self.large,
        };
        let was = std::mem::replace(&mut self.large, large);
        match key {
            Key::Letter(c) => {
                // (A large letter the game does not have stays small.)
                let code = Some(key.label(was)).and_then(self.layout.encode);
                let code = code.or_else(|| (self.layout.encode)(c));
                code.map(Sent::Char).into_iter().collect()
            }
            Key::Space => vec![Sent::Char(b' ')],
            Key::Back => vec![Sent::Key(0x0e, 0x08)],
            Key::Done => vec![Sent::Key(0x1c, 0x0d)],
            Key::Cancel => vec![Sent::Key(0x01, 0x1b)],
            Key::Shift => Vec::new(),
        }
    }

    /// A finger: whether it is the keyboard's, and what it sends.
    fn finger(&mut self, id: u64, phase: Phase, (x, y): (f32, f32), now: u64) -> (bool, Vec<Sent>) {
        let held = self.held.iter().position(|h| h.0 == id);
        match phase {
            Phase::Start => {
                self.held.retain(|h| h.0 != id);
                let [px, py, pw, ph] = panel(self.size);
                let on = (px..px + pw).contains(&x) && (py..=py + ph).contains(&y);
                let Some(key) = self.at(x, y) else {
                    return (on, Vec::new());
                };
                self.held.push((id, key, now + REPEAT.0));
                (true, self.press(self.keys[key].1))
            }
            Phase::Move => (held.is_some(), Vec::new()),
            Phase::End | Phase::Cancel => {
                if let Some(i) = held {
                    self.held.remove(i);
                }
                (held.is_some(), Vec::new())
            }
        }
    }

    fn pass(&mut self, now: u64) -> Vec<Sent> {
        let mut sent = Vec::new();
        if let Some((a, at)) = self.again {
            let again = matches!(a, Act::Go(..) | Act::Press(Key::Back));
            if again && now >= at {
                self.again = Some((a, now + REPEAT.1));
                sent.extend(self.act(a));
            }
        }
        for i in 0..self.held.len() {
            let (_, key, at) = self.held[i];
            if self.keys[key].1 == Key::Back && now >= at {
                self.held[i].2 = now + REPEAT.1;
                sent.extend(self.press(Key::Back));
            }
        }
        sent
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sent {
    /// A letter as the game's code page has it.
    Char(u8),
    /// A key: scan code and virtual key.
    Key(u8, u32),
}

fn send(all: Vec<Sent>) {
    for s in all {
        match s {
            Sent::Char(code) => user32::post_input(user32::Msg {
                hwnd: 0x10010,
                msg: user32::WM_CHAR,
                wparam: code.into(),
                lparam: 1,
            }),
            Sent::Key(scan, vk) => {
                for down in [true, false] {
                    crate::on_input(rc_platform::Input::Key { scan, vk, down });
                }
            }
        }
    }
}

/// The keyboard is wanted on a screen of this size (margins included): called each frame.
pub fn show(layout: Layout, size: (f32, f32)) {
    let now = rc_runtime::clock::wall_ms();
    let sent = {
        let mut board = BOARD.lock().expect("keyboard");
        match board.as_mut() {
            Some(b) if b.size == size => b.pass(now),
            _ => {
                *board = Some(Board::new(layout, size));
                Vec::new()
            }
        }
    };
    send(sent);
}

/// Whether a key can show this letter (the fonts in `assets/fonts` hold the releases' letters only).
pub fn has(c: char) -> bool {
    crate::webbrowser::font(true).glyph_id(c).0 != 0
}

pub fn hide() {
    *BOARD.lock().expect("keyboard") = None;
}

/// A finger on the screen: whether the keyboard took it (`touch::set_catch`).
pub(crate) fn finger(id: u64, phase: Phase, x: f32, y: f32) -> bool {
    let (taken, sent) = match BOARD.lock().expect("keyboard").as_mut() {
        Some(b) => b.finger(id, phase, (x, y), rc_runtime::clock::wall_ms()),
        None => return false,
    };
    send(sent);
    taken
}

/// The gamepad's state: whether the keyboard took it.
pub(crate) fn pad(state: PadState) -> bool {
    *HELD.lock().expect("pad") = state;
    let sent = match BOARD.lock().expect("keyboard").as_mut() {
        Some(b) => b.pad(state, rc_runtime::clock::wall_ms()),
        None => return false,
    };
    send(sent);
    true
}

// --- The picture ----------------------------------------------------------------------------------

const PANEL: [u8; 3] = [38, 38, 62];
const FRAME: [u8; 3] = [196, 170, 20];
const PLATE: [u8; 3] = [66, 66, 100];
const PRESSED: [u8; 3] = [150, 140, 60];
const LABEL: [u8; 3] = [255, 232, 40];

struct Canvas<'a> {
    rgba: &'a mut [u8],
    width: usize,
    height: usize,
}

impl Canvas<'_> {
    fn blend(&mut self, x: i32, y: i32, colour: [u8; 3], cover: f32) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let at = 4 * (y as usize * self.width + x as usize);
        for (d, c) in self.rgba[at..at + 3].iter_mut().zip(colour) {
            *d = (f32::from(*d) * (1.0 - cover) + f32::from(c) * cover).round() as u8;
        }
    }

    fn plate(&mut self, [x, y, w, h]: Rect, colour: [u8; 3], cover: f32, line: i32) {
        let (l, t) = (x.round() as i32, y.round() as i32);
        let (r, b) = ((x + w).round() as i32, (y + h).round() as i32);
        for py in t..b {
            for px in l..r {
                let edge = px < l + line || px >= r - line || py < t + line || py >= b - line;
                if edge {
                    self.blend(px, py, FRAME, 0.95);
                } else {
                    self.blend(px, py, colour, cover);
                }
            }
        }
    }

    /// What is on a key: its sign or its letter.
    fn key(&mut self, r: Rect, key: Key, letter: char) {
        match key.sign() {
            Some((corners, colour)) => self.sign(r, corners, colour),
            None => self.label(r, letter),
        }
    }

    /// A sign in the middle of a rectangle.
    fn sign(&mut self, [x, y, w, h]: Rect, corners: &[Corner], colour: [u8; 3]) {
        let side = h.min(w) * 0.62;
        let (left, top) = (
            (x + (w - side) / 2.0).floor(),
            (y + (h - side) / 2.0).floor(),
        );
        let n = side.ceil().max(1.0) as usize;
        let mut r = ab_glyph_rasterizer::Rasterizer::new(n, n);
        let at = |i: usize| {
            let (cx, cy) = corners[i % corners.len()];
            ab_glyph_rasterizer::point(cx * side, cy * side)
        };
        for i in 0..corners.len() {
            r.draw_line(at(i), at(i + 1));
        }
        r.for_each_pixel_2d(|px, py, cover| {
            let (px, py) = (left as i32 + px as i32, top as i32 + py as i32);
            self.blend(px, py, colour, cover.abs().min(1.0));
        });
    }

    /// A letter in the middle of a rectangle.
    fn label(&mut self, [x, y, w, h]: Rect, c: char) {
        let font = crate::webbrowser::font(true);
        let size = (h * 0.72).min(w * 1.1);
        let scaled = font.as_scaled(size);
        let left = x + (w - scaled.h_advance(scaled.glyph_id(c))) / 2.0;
        let base = y + (h + scaled.ascent() + scaled.descent()) / 2.0;
        let glyph = font
            .glyph_id(c)
            .with_scale_and_position(size, point(left, base));
        if let Some(o) = font.outline_glyph(glyph) {
            let min = o.px_bounds().min;
            o.draw(|gx, gy, cover| {
                let (px, py) = (min.x as i32 + gx as i32, min.y as i32 + gy as i32);
                self.blend(px, py, LABEL, cover.min(1.0));
            });
        }
    }
}

fn scaled(r: Rect, k: f32) -> Rect {
    r.map(|v| v * k)
}

/// `draw` into a picture over `r` of the frame, made once per `key`.
fn picture(r: Rect, key: impl Hash, draw: impl Fn(&mut Canvas<'_>, (f32, f32))) -> OverlayImage {
    let (x, y) = (r[0].floor(), r[1].floor());
    let size = (
        (r[0] + r[2] - x).ceil().max(1.0) as u32,
        (r[1] + r[3] - y).ceil().max(1.0) as u32,
    );
    let mut hasher = DefaultHasher::new();
    ("keyboard", r.map(f32::to_bits), key).hash(&mut hasher);
    let at = (x as i32, y as i32);
    OverlayImage::make(hasher.finish(), at, size, None, |rgba, w, h| {
        let mut canvas = Canvas {
            rgba,
            width: w as usize,
            height: h as usize,
        };
        draw(&mut canvas, (x, y));
    })
}

/// The keyboard over the frame about to be shown (`scale`: how many of its pixels one of the
/// screen's is).
pub fn over(list: &mut Vec<OverlayImage>, scale: f32) {
    let board = BOARD.lock().expect("keyboard");
    let Some(b) = board.as_ref() else {
        return;
    };
    let line = ((b.size.1 * scale / 400.0).round() as i32).max(1);
    let whole = scaled(panel(b.size), scale);
    let within = |r: Rect, (x, y): (f32, f32)| [r[0] - x, r[1] - y, r[2], r[3]];
    let labels: Vec<char> = b.keys.iter().map(|k| k.1.label(b.large)).collect();
    list.push(picture(whole, (&labels, b.large), |canvas, at| {
        canvas.plate(within(whole, at), PANEL, 0.9, line);
        for (&(r, key), &c) in b.keys.iter().zip(&labels) {
            let r = within(scaled(r, scale), at);
            let lit = key == Key::Shift && b.large;
            canvas.plate(r, if lit { PRESSED } else { PLATE }, 1.0, line);
            canvas.key(r, key, c);
        }
    }));
    // The keys under the fingers on their own: the whole is not made anew for each.
    let led = rc_platform::gamepad::in_use().then_some(b.chosen);
    for i in b.held.iter().map(|h| h.1).chain(led) {
        let (r, key) = (scaled(b.keys[i].0, scale), b.keys[i].1);
        list.push(picture(r, ("held", key, labels[i]), |canvas, at| {
            canvas.plate(within(r, at), PRESSED, 1.0, line);
            canvas.key(within(r, at), key, labels[i]);
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYOUT: Layout = Layout {
        rows: &["1234567890", "qwertzuiopü", "asdfghjklöä", "yxcvbnmß,.-Ж"],
        encode: |c| match c {
            'ü' => Some(0xfc),
            'ß' => Some(0xdf),
            ' '..='~' | 'ö' | 'ä' | 'Ü' => Some(c as u32 as u8),
            _ => None,
        },
    };

    fn tap(b: &mut Board, key: Key) -> Vec<Sent> {
        let r = b.keys.iter().find(|k| k.1 == key).expect("key").0;
        let at = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        let (taken, sent) = b.finger(1, Phase::Start, at, 0);
        assert!(taken && b.finger(1, Phase::End, at, 10) == (true, Vec::new()));
        sent
    }

    #[test]
    fn the_first_letter_is_large() {
        let mut b = Board::new(LAYOUT, (640.0, 480.0));
        let text: Vec<Sent> = ['b', 'a', 'ü']
            .into_iter()
            .flat_map(|c| tap(&mut b, Key::Letter(c)))
            .collect();
        assert_eq!(text, [b'B', b'a', 0xfc].map(Sent::Char));
        assert!(tap(&mut b, Key::Shift).is_empty());
        assert_eq!(tap(&mut b, Key::Letter('ü')), [Sent::Char(0xdc)]);
        // No single large letter, none the game has: the small one.
        for (c, code) in [('ß', 0xdf), ('ö', 0xf6)] {
            tap(&mut b, Key::Shift);
            assert_eq!(tap(&mut b, Key::Letter(c)), [Sent::Char(code)]);
        }
        assert_eq!(tap(&mut b, Key::Done), [Sent::Key(0x1c, 0x0d)]);
        assert!(b.keys.iter().all(|k| k.1 != Key::Letter('Ж')));
    }

    #[test]
    fn a_gamepad_goes_from_key_to_key() {
        let mut b = Board::new(LAYOUT, (640.0, 480.0));
        b.pad = PadState::NONE;
        let on = |b: &Board| b.keys[b.chosen].1;
        assert_eq!(on(&b), Key::Letter('q'));
        let mut now = 0;
        let mut tap = |b: &mut Board, buttons: u16| {
            now += 1000;
            let state = PadState {
                buttons,
                ..PadState::NONE
            };
            let sent = b.pad(state, now);
            assert!(b.pad(PadState::NONE, now + 50).is_empty());
            sent
        };
        assert_eq!(tap(&mut b, pad::CROSS), [Sent::Char(b'Q')]);
        for (way, key) in [
            (pad::RIGHT, Key::Letter('w')),
            (pad::DOWN, Key::Letter('s')),
            (pad::LEFT, Key::Letter('a')),
            // Round the ends.
            (pad::LEFT, Key::Letter('ä')),
            (pad::RIGHT, Key::Letter('a')),
            (pad::UP, Key::Letter('q')),
            (pad::UP, Key::Letter('1')),
            (pad::UP, Key::Shift),
            (pad::DOWN, Key::Letter('1')),
        ] {
            assert!(tap(&mut b, way).is_empty());
            assert_eq!(on(&b), key);
        }
        assert_eq!(tap(&mut b, pad::CROSS), [Sent::Char(b'1')]);
        assert_eq!(tap(&mut b, pad::SQUARE), [Sent::Key(0x0e, 0x08)]);
        assert_eq!(tap(&mut b, pad::START), [Sent::Key(0x1c, 0x0d)]);
        // Held it goes on.
        let right = PadState {
            buttons: pad::RIGHT,
            ..PadState::NONE
        };
        b.pad(right, 100_000);
        assert!(b.pass(100_000 + REPEAT.0).is_empty());
        assert_eq!(on(&b), Key::Letter('3'));
    }

    #[test]
    fn the_keys_lie_on_the_panel_and_not_on_each_other() {
        for size in [(640.0, 480.0), (1280.0, 720.0), (2340.0, 1080.0)] {
            let b = Board::new(LAYOUT, size);
            let [x, y, w, h] = panel(size);
            for (i, (r, _)) in b.keys.iter().enumerate() {
                assert!(r[0] >= x && r[0] + r[2] <= x + w + 0.1);
                assert!(r[1] >= y && r[1] + r[3] <= y + h + 0.1);
                assert!(r[3] > size.1 * 0.08, "large enough for a finger");
                for (o, _) in &b.keys[i + 1..] {
                    let apart = r[0] + r[2] <= o[0]
                        || o[0] + o[2] <= r[0]
                        || r[1] + r[3] <= o[1]
                        || o[1] + o[3] <= r[1];
                    assert!(apart, "{r:?} {o:?}");
                }
            }
        }
    }

    #[test]
    fn fingers_beside_it_are_the_games() {
        let mut b = Board::new(LAYOUT, (1280.0, 720.0));
        assert!(!b.finger(1, Phase::Start, (640.0, 200.0), 0).0);
        assert!(!b.finger(1, Phase::End, (640.0, 600.0), 0).0);
    }

    #[test]
    fn taking_away_goes_on_while_held() {
        let mut b = Board::new(LAYOUT, (640.0, 480.0));
        let r = b.keys.iter().find(|k| k.1 == Key::Back).expect("key").0;
        let back = [Sent::Key(0x0e, 0x08)];
        assert_eq!(
            b.finger(7, Phase::Start, (r[0] + 5.0, r[1] + 5.0), 0).1,
            back
        );
        assert!(b.pass(449).is_empty());
        assert_eq!(b.pass(450), back);
        assert!(b.pass(500).is_empty());
        assert_eq!(b.pass(540), back);
        b.finger(7, Phase::End, (0.0, 0.0), 541);
        assert!(b.pass(9000).is_empty());
    }
}
