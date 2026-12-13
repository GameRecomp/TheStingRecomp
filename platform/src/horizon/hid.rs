// SPDX-License-Identifier: MIT
//! The Switch's controllers and touch screen through libnx's HID service: the Joy-Cons
//! (attached, held together or one alone) and a Pro Controller as the game's one gamepad, their
//! rumble as the game's force feedback asks for it, and the touch screen's fingers (handheld
//! mode; docked there is none) as Bevy's touch input, which the shared touch handling takes
//! (`bevy_screen::touch`: the on-screen controls while playing, the mouse in the menus).

use crate::{input, pad, Input};
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use std::time::{Duration, Instant};

/// libnx's `PadState` (runtime/pad.h).
#[repr(C)]
#[derive(Default)]
struct PadState {
    id_mask: u8,
    active_id_mask: u8,
    read_handheld: bool,
    active_handheld: bool,
    style_set: u32,
    attributes: u32,
    buttons_cur: u64,
    buttons_old: u64,
    sticks: [[i32; 2]; 2],
    gc_triggers: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VibrationValue {
    amp_low: f32,
    freq_low: f32,
    amp_high: f32,
    freq_high: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TouchState {
    delta_time: u64,
    attributes: u32,
    finger_id: u32,
    x: u32,
    y: u32,
    diameter_x: u32,
    diameter_y: u32,
    rotation_angle: u32,
    reserved: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TouchScreenState {
    sampling_number: u64,
    count: i32,
    reserved: u32,
    touches: [TouchState; 16],
}

unsafe extern "C" {
    fn padConfigureInput(max_players: u32, style_set: u32);
    fn padInitializeWithMask(pad: *mut PadState, mask: u64);
    fn padUpdate(pad: *mut PadState);
    fn hidGetNpadStyleSet(id: u32) -> u32;
    fn hidInitializeVibrationDevices(handles: *mut u32, total: i32, id: u32, style: u32) -> u32;
    fn hidSendVibrationValues(
        handles: *const u32,
        values: *const VibrationValue,
        count: i32,
    ) -> u32;
    fn hidInitializeTouchScreen();
    fn hidGetTouchScreenStates(states: *mut TouchScreenState, count: usize) -> usize;
}

/// `HidNpadIdType`: the first player's controller, and the Joy-Cons attached to the console.
const PLAYER_1: u32 = 0;
const HANDHELD: u32 = 0x20;
/// `HidNpadStyleSet_NpadStandard`: Pro Controller, Joy-Cons attached, both held, one alone.
const STANDARD: u32 = 0x1f;

/// The game's pad by the Switch's buttons (`HidNpadButton`), by their place: A east, B south,
/// X north, Y west, as the game's PlayStation pad has them; − and + its Select and Start.
const BUTTONS: [(u64, u16); 12] = [
    (1 << 0, pad::CIRCLE),   // A
    (1 << 1, pad::CROSS),    // B
    (1 << 2, pad::TRIANGLE), // X
    (1 << 3, pad::SQUARE),   // Y
    (1 << 4, pad::L3),       // left stick pressed
    (1 << 5, pad::R3),       // right stick pressed
    (1 << 6, pad::L1),       // L
    (1 << 7, pad::R1),       // R
    (1 << 8, pad::L2),       // ZL
    (1 << 9, pad::R2),       // ZR
    (1 << 11, pad::SELECT),  // −
    (1 << 10, pad::START),   // +
];
/// The directional buttons: left, up, right, down.
const DPAD: [u64; 4] = [1 << 12, 1 << 13, 1 << 14, 1 << 15];

/// The controllers: read once a frame by [`controllers`], and between the frames.
pub(crate) struct Controllers {
    pad: PadState,
    last: Option<(u16, i16, i16)>,
    rumble: Rumble,
    touch: Vec<(u32, Vec2)>,
}

impl Controllers {
    pub(crate) fn new() -> Controllers {
        // The first player's controllers, every standard style; and the touch screen.
        let mut pad = PadState::default();
        // SAFETY: plain calls into libnx's HID (set up by libnx at start); `pad` is a PadState.
        unsafe {
            padConfigureInput(1, STANDARD);
            padInitializeWithMask(&mut pad, (1 << PLAYER_1) | (1 << HANDHELD));
            hidInitializeTouchScreen();
        }
        pad::set_style(pad::Style::Nintendo);
        Controllers {
            pad,
            last: None,
            rumble: Rumble::default(),
            touch: Vec::new(),
        }
    }

    /// Between the window's frames: the buttons handed on and the rumble kept up as they
    /// change; whether a finger has come or gone since the last frame, which takes one (the
    /// touch screen's input goes through Bevy).
    pub(crate) fn between_frames(&mut self) -> bool {
        self.pad();
        self.rumble.follow(crate::rumble::strength());
        let mut state = TouchScreenState::default();
        // SAFETY: room for one state.
        if unsafe { hidGetTouchScreenStates(&mut state, 1) } == 0 {
            return false;
        }
        let now = &state.touches[..state.count.clamp(0, 16) as usize];
        now.len() != self.touch.len()
            || now
                .iter()
                .any(|t| !self.touch.iter().any(|(id, _)| *id == t.finger_id))
    }

    /// The buttons and the direction to the game when they change.
    fn pad(&mut self) {
        // SAFETY: the PadState set up in `new`.
        unsafe { padUpdate(&mut self.pad) };
        let held = self.pad.buttons_cur;
        let buttons = BUTTONS
            .iter()
            .filter(|(b, _)| held & b != 0)
            .fold(0u16, |acc, (_, bit)| acc | bit);
        // The directional buttons push all the way, the left stick as far as it is pushed
        // (libnx's y points up, DirectInput's down).
        let on = |i: usize| held & DPAD[i] != 0;
        let (x, y) = if DPAD.iter().any(|&b| held & b != 0) {
            let axis = |neg: bool, pos: bool| i16::from(pos) * 32767 - i16::from(neg) * 32767;
            (axis(on(0), on(2)), axis(on(1), on(3)))
        } else {
            let [sx, sy] = self.pad.sticks[0];
            let clamp = |v: i32| v.clamp(-32767, 32767) as i16;
            (clamp(sx), clamp(-sy))
        };
        let now = (buttons, x, y);
        if self.last != Some(now) {
            self.last = Some(now);
            if now != (0, 0, 0) {
                crate::touch::set_in_use(false);
            }
            input(Input::Pad { buttons, x, y });
        }
    }

    /// The fingers' changes since the last frame, as Bevy's touch input on `window`.
    fn touch(&mut self, window: Entity, out: &mut MessageWriter<TouchInput>) {
        let mut state = TouchScreenState::default();
        // SAFETY: room for one state.
        let got = unsafe { hidGetTouchScreenStates(&mut state, 1) };
        if got == 0 {
            return;
        }
        let now: Vec<(u32, Vec2)> = state.touches[..state.count.clamp(0, 16) as usize]
            .iter()
            .map(|t| (t.finger_id, Vec2::new(t.x as f32, t.y as f32)))
            .collect();
        let mut send = |id: u32, phase, position| {
            out.write(TouchInput {
                phase,
                position,
                window,
                force: None,
                id: u64::from(id),
            });
        };
        for &(id, at) in &self.touch {
            if !now.iter().any(|(n, _)| *n == id) {
                send(id, TouchPhase::Ended, at);
            }
        }
        for &(id, at) in &now {
            match self.touch.iter().find(|(o, _)| *o == id) {
                None => send(id, TouchPhase::Started, at),
                Some((_, was)) if *was != at => send(id, TouchPhase::Moved, at),
                Some(_) => {}
            }
        }
        self.touch = now;
    }
}

/// Once a frame: the controllers read, the rumble renewed, the touch screen's fingers handed on.
pub(crate) fn controllers(
    mut c: NonSendMut<Controllers>,
    windows: Query<Entity, With<Window>>,
    mut touches: MessageWriter<TouchInput>,
) {
    c.pad();
    c.rumble.follow(crate::rumble::strength());
    if let Ok(window) = windows.single() {
        c.touch(window, &mut touches);
    }
}

/// `HidNpadStyleTag`s, and how many vibration devices each has (a Joy-Con each, or the two
/// motors of a Pro Controller).
const STYLES: [(u32, i32); 5] = [
    (1 << 0, 2), // Pro Controller
    (1 << 1, 2), // Joy-Cons attached
    (1 << 2, 2), // Joy-Cons, both held
    (1 << 3, 1), // the left Joy-Con alone
    (1 << 4, 1), // the right Joy-Con alone
];

/// The game's force feedback on every controller connected: its strength sent again a little
/// before the controller's own timeout, and 0 when it stops.
#[derive(Default)]
struct Rumble {
    /// The controllers the devices were set up for (id, style, devices), and their devices:
    /// set up again only when the controllers change.
    connected: Vec<(u32, u32, i32)>,
    devices: Vec<u32>,
    sent: f32,
    at: Option<Instant>,
}

impl Rumble {
    fn follow(&mut self, strength: f32) {
        const RENEW: Duration = Duration::from_millis(100);
        let due = self.at.is_none_or(|t| t.elapsed() >= RENEW);
        if (strength - self.sent).abs() < 0.02 && !(strength > 0.0 && due) {
            return;
        }
        let now = connected();
        if now != self.connected {
            self.devices = vibration_devices(&now);
            self.connected = now;
        }
        send(&self.devices, strength);
        self.sent = strength;
        self.at = Some(Instant::now());
    }
}

/// The controllers connected now: each one's id and the style it is used in.
fn connected() -> Vec<(u32, u32, i32)> {
    let mut out = Vec::new();
    for id in [PLAYER_1, HANDHELD] {
        // SAFETY: a plain query of libnx's HID service.
        let set = unsafe { hidGetNpadStyleSet(id) };
        if let Some(&(style, n)) = STYLES.iter().find(|(s, _)| set & s != 0) {
            out.push((id, style, n));
        }
    }
    out
}

/// The vibration devices (handles) of the controllers `connected`.
fn vibration_devices(connected: &[(u32, u32, i32)]) -> Vec<u32> {
    let mut out = Vec::new();
    for &(id, style, n) in connected {
        let mut handles = [0u32; 2];
        // SAFETY: room for `n` (at most 2) handles; the style is one the controller has.
        if unsafe { hidInitializeVibrationDevices(handles.as_mut_ptr(), n, id, style) } == 0 {
            out.extend_from_slice(&handles[..n as usize]);
        }
    }
    out
}

fn send(devices: &[u32], amp: f32) {
    if devices.is_empty() {
        return;
    }
    // Low and high band at the frequencies the system uses for its own rumble.
    let v = VibrationValue {
        amp_low: amp,
        freq_low: 160.0,
        amp_high: amp,
        freq_high: 320.0,
    };
    let values = vec![v; devices.len()];
    // SAFETY: as many values as handles, both arrays alive for the call.
    unsafe { hidSendVibrationValues(devices.as_ptr(), values.as_ptr(), devices.len() as i32) };
}
