// SPDX-License-Identifier: MIT
//! The host below the HLE layer, in pure Rust (no SDL):
//!
//! - `bevy`: the game's backend. Window, input, gamepads, audio and the frame loop come from Bevy;
//!   the Direct3D 7 and DirectDraw draws the HLE layer records are replayed in a custom render
//!   node on Bevy's wgpu device (Vulkan, Direct3D 12, Metal, WebGPU, WebGL2)
//! - `null`: no window, no audio, for tests, CI and scripted runs
//!
//! Nothing above this crate names Bevy or wgpu types. What exists so far is the frame sink both
//! backends read: the HLE layer submits each finished frame here.

#[cfg(not(target_family = "wasm"))]
use std::sync::Condvar;
use std::sync::{Mutex, OnceLock};

#[cfg(all(feature = "bevy", target_os = "android"))]
pub mod android;
#[cfg(all(feature = "bevy", not(target_os = "horizon")))]
pub mod bevy_app;
#[cfg(feature = "bevy")]
mod bevy_screen;
/// The Nintendo Switch: its own Bevy host in the place of the one on winit.
#[cfg(all(feature = "bevy", target_os = "horizon"))]
pub use horizon::bevy_app;
pub mod capture;
pub mod gamepad;
pub mod gestures;
#[cfg(feature = "gpu")]
pub mod gpu;
#[cfg(all(feature = "bevy", target_os = "horizon"))]
pub mod horizon;
#[cfg(all(feature = "bevy", target_os = "ios"))]
pub mod ios;
pub mod overlay;
#[cfg(all(feature = "bevy", target_os = "linux", not(target_os = "android")))]
mod pulse;
pub mod quick;
#[cfg(windows)]
pub mod windows;

/// The system's language for its user interface as a language tag (`de-DE`, `en`, `nl`): the
/// desktop's or the phone's (sys-locale), the Switch's system language (libnx); none in a browser,
/// whose `navigator.language` the player hands over as the setting `RC_SYSTEM_LANGUAGE`.
pub fn system_language() -> Option<String> {
    #[cfg(all(feature = "bevy", target_os = "horizon"))]
    return horizon::system_language();
    #[cfg(target_family = "wasm")]
    return None;
    #[cfg(not(any(target_os = "horizon", target_family = "wasm")))]
    return sys_locale::get_locale();
    #[allow(unreachable_code)]
    None
}

/// Input from the host, in the terms the HLE layer needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    /// A key: DirectInput scan code and Windows virtual key.
    Key { scan: u8, vk: u32, down: bool },
    /// Relative mouse motion.
    MouseMotion { dx: i32, dy: i32 },
    /// Mouse wheel (120 per notch).
    Wheel { dz: i32 },
    /// A mouse button: 0 left, 1 right, 2 middle.
    MouseButton { button: u8, down: bool },
    /// The window is being closed: the game may end itself (and keep its settings) first.
    Close,
    /// The pointer's position in the game's frame.
    Cursor { x: i32, y: i32 },
    /// The touch screen's on-screen buttons held (bit `k`: button `k`, [`touch`]).
    TouchButtons { held: u32 },
    /// The gamepads, as one PlayStation pad.
    Pad(pad::PadState),
    /// The wheel or a touchpad again, as finely as the system has it (the game has [`Input::Wheel`]'s
    /// steps): a wheel's notch is 1, right and down positive; `zoom` for the gesture that zooms.
    /// Only for what is over the game ([`capture`]).
    Scroll { dx: f32, dy: f32, zoom: bool },
    /// A finger of the touch screen, only while input is captured ([`capture`]).
    Finger {
        id: u64,
        phase: touch::Phase,
        x: f32,
        y: f32,
    },
}

/// The touch screen's on-screen buttons (a game patch's, drawn by it): where they are (the
/// game's screen, margins included) and whether touch is what the player uses.
pub mod touch {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::Mutex;

    static BUTTONS: Mutex<Vec<[f32; 4]>> = Mutex::new(Vec::new());
    static IN_USE: AtomicBool = AtomicBool::new(false);
    static PAD_LAYOUT: AtomicBool = AtomicBool::new(true);

    /// The layout while the game is played: the directional pad and the action (`finger`, the
    /// default), or the fingers as the mouse as in the menus (the earlier layout).
    pub fn set_pad_layout(on: bool) {
        PAD_LAYOUT.store(on, Ordering::Relaxed);
    }

    pub fn pad_layout() -> bool {
        PAD_LAYOUT.load(Ordering::Relaxed)
    }
    static HELD: AtomicU32 = AtomicU32::new(0);

    /// The buttons shown now (x, y, width, height); none when none are. With them the fingers
    /// play (`finger`): without them (the game's menus) they are the mouse again, and what the
    /// layout held is let go.
    pub fn set_buttons(b: Vec<[f32; 4]>) {
        let none = b.is_empty();
        *BUTTONS.lock().expect("touch buttons") = b;
        if none {
            let mut l = LAYOUT.lock().expect("touch layout");
            if let Some(d) = l.dpad.take() {
                press(d.dir, 0);
            }
            if l.action.take().is_some() {
                key(ACTION_KEY, false);
            }
        }
    }

    /// What the game shows, for the fingers (`finger`): played (the directional pad on the left
    /// half, the action on the right), a dialogue or a menu (the pad only low on the left, to
    /// go through answers and options as the arrows do; the rest the mouse's: they are chosen
    /// there too).
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Mode {
        Play,
        Dialog,
        Menu,
    }

    static MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

    pub fn set_mode(mode: Mode) {
        MODE.store(mode as u8, Ordering::Relaxed);
    }

    pub fn mode() -> Mode {
        match MODE.load(Ordering::Relaxed) {
            0 => Mode::Play,
            1 => Mode::Dialog,
            _ => Mode::Menu,
        }
    }

    /// Where a finger puts the pad down in a dialogue or menu: the left part of the screen's
    /// width, the lower part of its height (480).
    pub const DIALOG_PAD_WIDTH: f32 = 0.4;
    pub const DIALOG_PAD_TOP: f32 = 216.0;

    /// A finger's phase.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Phase {
        Start,
        Move,
        End,
        /// Taken away (a gesture of the system's).
        Cancel,
    }

    /// The directional pad on the left half: where it was put down, where the finger is, the
    /// direction (0 none, 1 to 8 from right clockwise, y down).
    #[derive(Clone, Copy, Debug)]
    pub struct DPad {
        pub id: u64,
        pub origin: (f32, f32),
        pub at: (f32, f32),
        pub dir: u8,
    }

    #[derive(Default)]
    struct Layout {
        dpad: Option<DPad>,
        /// The finger on the right half's free part (the action, held while it lies).
        action: Option<u64>,
        /// Fingers on the buttons: which finger, which button.
        on_buttons: Vec<(u64, u8)>,
    }

    static LAYOUT: Mutex<Layout> = Mutex::new(Layout {
        dpad: None,
        action: None,
        on_buttons: Vec::new(),
    });

    /// How far (the game's pixels) the finger goes from where it was put down before the pad
    /// gives a direction, and at most: further, the pad follows the finger.
    pub const DPAD_DEAD: f32 = 10.0;
    pub const DPAD_RADIUS: f32 = 56.0;

    /// The action key (Ctrl: act, attack) and the arrows, as scan code and virtual key.
    const ACTION_KEY: (u8, u32) = (0x1d, 0x11);
    const ARROWS: [(u8, u32); 4] = [(0xc8, 0x26), (0xd0, 0x28), (0xcb, 0x25), (0xcd, 0x27)];

    fn key((scan, vk): (u8, u32), down: bool) {
        crate::input(crate::Input::Key { scan, vk, down });
    }

    /// The arrows a direction holds: up, down, left, right.
    fn arrows(dir: u8) -> [bool; 4] {
        match dir {
            1 => [false, false, false, true],
            2 => [false, true, false, true],
            3 => [false, true, false, false],
            4 => [false, true, true, false],
            5 => [false, false, true, false],
            6 => [true, false, true, false],
            7 => [true, false, false, false],
            8 => [true, false, false, true],
            _ => [false; 4],
        }
    }

    /// From direction `from` to `to`: the arrows that change go up or down.
    fn press(from: u8, to: u8) {
        let (a, b) = (arrows(from), arrows(to));
        for k in 0..4 {
            if a[k] != b[k] {
                key(ARROWS[k], b[k]);
            }
        }
    }

    /// The direction from `origin` to `at`: 0 within the dead zone, else 1 to 8 (eight equal
    /// sectors from the right, clockwise on the screen).
    fn direction(origin: (f32, f32), at: (f32, f32)) -> u8 {
        let (dx, dy) = (at.0 - origin.0, at.1 - origin.1);
        if dx * dx + dy * dy < DPAD_DEAD * DPAD_DEAD {
            return 0;
        }
        let sector = (dy.atan2(dx) / std::f32::consts::FRAC_PI_4).round() as i32;
        (sector.rem_euclid(8) + 1) as u8
    }

    /// Whether something drawn over the game takes a finger (which, its phase, where).
    pub type Catch = fn(u64, Phase, f32, f32) -> bool;

    static CATCH: std::sync::OnceLock<Catch> = std::sync::OnceLock::new();

    /// What is asked first about each finger (a keyboard on the screen).
    pub fn set_catch(f: Catch) {
        let _ = CATCH.set(f);
    }

    /// A finger on the touch screen, at `(x, y)` of the game's screen (`width` wide, margins
    /// included). While the buttons are shown (the game is played): a finger put down on a
    /// button holds it, on the left half the directional pad (it appears where the finger is put
    /// down, eight directions as the arrows, and follows a finger going past its edge), on the
    /// right half's free part the action (held while it lies). Returns whether the layout took
    /// the finger; the others are the mouse's (the menus). A game that has the fingers make
    /// gestures (`gestures::set`) has them all there.
    pub fn finger(id: u64, phase: Phase, x: f32, y: f32, width: f32) -> bool {
        if crate::capture::finger(id, phase, x, y) {
            return true;
        }
        if CATCH.get().is_some_and(|f| f(id, phase, x, y)) {
            return true;
        }
        if crate::gestures::on() {
            crate::gestures::finger(id, phase, x, y);
            return true;
        }
        let mut l = LAYOUT.lock().expect("touch layout");
        let held_bits = |l: &Layout| l.on_buttons.iter().fold(0, |m, (_, b)| m | 1 << b);
        match phase {
            Phase::Start => {
                if let Some(b) = hit(x, y) {
                    l.on_buttons.push((id, b));
                    set_held(held_bits(&l));
                    return true;
                }
                if !pad_layout() || BUTTONS.lock().expect("touch buttons").is_empty() {
                    return false;
                }
                let pad_here = match mode() {
                    Mode::Play => x < width / 2.0,
                    Mode::Dialog | Mode::Menu => {
                        x < width * DIALOG_PAD_WIDTH && y >= DIALOG_PAD_TOP
                    }
                };
                if !pad_here && mode() != Mode::Play {
                    return false;
                }
                if pad_here {
                    // A new finger takes the pad over: one whose lifting was lost (a system
                    // gesture took it) held its direction, and the hero walked on.
                    if let Some(old) = l.dpad.take() {
                        press(old.dir, 0);
                    }
                    l.dpad = Some(DPad {
                        id,
                        origin: (x, y),
                        at: (x, y),
                        dir: 0,
                    });
                } else if l.action.is_none() {
                    l.action = Some(id);
                    key(ACTION_KEY, true);
                }
                true
            }
            Phase::Move => {
                if l.on_buttons.iter().any(|(f, _)| *f == id) || l.action == Some(id) {
                    return true;
                }
                let Some(d) = l.dpad.as_mut().filter(|d| d.id == id) else {
                    return false;
                };
                d.at = (x, y);
                let (dx, dy) = (x - d.origin.0, y - d.origin.1);
                let far = (dx * dx + dy * dy).sqrt();
                if far > DPAD_RADIUS {
                    let k = (far - DPAD_RADIUS) / far;
                    d.origin = (d.origin.0 + dx * k, d.origin.1 + dy * k);
                }
                let dir = direction(d.origin, d.at);
                if dir != d.dir {
                    press(d.dir, dir);
                    d.dir = dir;
                }
                true
            }
            Phase::End | Phase::Cancel => {
                if let Some(i) = l.on_buttons.iter().position(|(f, _)| *f == id) {
                    l.on_buttons.remove(i);
                    set_held(held_bits(&l));
                    return true;
                }
                if l.dpad.is_some_and(|d| d.id == id) {
                    let d = l.dpad.take().expect("checked");
                    press(d.dir, 0);
                    return true;
                }
                if l.action == Some(id) {
                    l.action = None;
                    key(ACTION_KEY, false);
                    return true;
                }
                false
            }
        }
    }

    /// The directional pad while a finger holds it.
    pub fn dpad() -> Option<DPad> {
        LAYOUT.lock().expect("touch layout").dpad
    }

    /// Whether a finger holds the action.
    pub fn action_held() -> bool {
        LAYOUT.lock().expect("touch layout").action.is_some()
    }

    /// The button at a point, if any.
    pub fn hit(x: f32, y: f32) -> Option<u8> {
        BUTTONS
            .lock()
            .expect("touch buttons")
            .iter()
            .position(|[bx, by, w, h]| (*bx..bx + w).contains(&x) && (*by..by + h).contains(&y))
            .map(|i| i as u8)
    }

    /// Touch used last (a finger) rather than the keyboard, the mouse or a gamepad.
    pub fn set_in_use(on: bool) {
        IN_USE.store(on, Ordering::Relaxed);
    }

    /// Whether touch is used (`RC_TOUCH=1` says so from the start, for scripted runs).
    pub fn in_use() -> bool {
        static FORCED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *FORCED.get_or_init(|| std::env::var_os("RC_TOUCH").is_some()) {
            IN_USE.store(true, Ordering::Relaxed);
        }
        IN_USE.load(Ordering::Relaxed)
    }

    /// The buttons held (bit `k`: button `k`), as the backend last said.
    pub fn set_held(bits: u32) {
        HELD.store(bits, Ordering::Relaxed);
        crate::input(crate::Input::TouchButtons { held: bits });
    }

    pub fn held() -> u32 {
        HELD.load(Ordering::Relaxed)
    }
}

/// Milliseconds of the wall clock (for lapses: the rumble's, the pointer's idle time).
#[cfg(not(target_family = "wasm"))]
pub(crate) fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The page's clock (`std` has none in a browser).
#[cfg(target_family = "wasm")]
pub(crate) fn now_ms() -> u64 {
    #[link(wasm_import_module = "rc_js")]
    unsafe extern "C" {
        fn now_ms() -> f64;
    }
    // SAFETY: a plain call.
    unsafe { now_ms() as u64 }
}

/// The gamepads' vibration, as the game asks for it (its force feedback): a strength from 0 to 1
/// that the backends follow (Bevy's gamepads, Android's through JNI, the browser's). It lapses
/// a quarter of a second after the game last set it, so a game that stops asking stops it.
pub mod rumble {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    static STRENGTH: AtomicU32 = AtomicU32::new(0);
    static SET_AT: AtomicU64 = AtomicU64::new(0);
    const LAPSE_MS: u64 = 250;

    use crate::now_ms;

    /// The game's force (0 to 1).
    pub fn set(strength: f32) {
        STRENGTH.store(strength.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        SET_AT.store(now_ms(), Ordering::Relaxed);
    }

    /// The strength to vibrate with now.
    pub fn strength() -> f32 {
        if now_ms().saturating_sub(SET_AT.load(Ordering::Relaxed)) > LAPSE_MS {
            return 0.0;
        }
        f32::from_bits(STRENGTH.load(Ordering::Relaxed))
    }
}

/// A gamepad's buttons as the PlayStation pad has them, in the order the game's DirectInput
/// joystick reports them (bit `n` is the joystick's button `n`; the game's own default table
/// numbers the first eight so).
pub mod pad {
    pub const SQUARE: u16 = 1 << 0;
    pub const TRIANGLE: u16 = 1 << 1;
    pub const CROSS: u16 = 1 << 2;
    pub const CIRCLE: u16 = 1 << 3;
    pub const L2: u16 = 1 << 4;
    pub const L1: u16 = 1 << 5;
    pub const R2: u16 = 1 << 6;
    pub const R1: u16 = 1 << 7;
    pub const SELECT: u16 = 1 << 8;
    pub const START: u16 = 1 << 9;
    pub const L3: u16 = 1 << 10;
    pub const R3: u16 = 1 << 11;
    /// How many buttons the joystick has.
    pub const BUTTONS: u32 = 12;

    /// The directional buttons, which are none of the joystick's (its direction has them).
    pub const UP: u16 = 1 << 12;
    pub const RIGHT: u16 = 1 << 13;
    pub const DOWN: u16 = 1 << 14;
    pub const LEFT: u16 = 1 << 15;

    /// The gamepads' state as one: each axis -32767 to 32767, y down; the triggers 0 to 255.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub struct PadState {
        /// The bits above.
        pub buttons: u16,
        pub stick: [i16; 2],
        pub right: [i16; 2],
        /// Left, right.
        pub triggers: [u8; 2],
    }

    impl PadState {
        pub const NONE: PadState = PadState {
            buttons: 0,
            stick: [0; 2],
            right: [0; 2],
            triggers: [0; 2],
        };

        /// From sticks (each -1 to 1, y down) and triggers (0 to 1) as the systems have them. A
        /// trigger pressed past half is a button too.
        pub fn new(
            buttons: u16,
            stick: (f32, f32),
            right: (f32, f32),
            triggers: (f32, f32),
        ) -> PadState {
            let axis = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0) as i16;
            let of = |b: u16, t: f32| if t > 0.5 { b } else { 0 };
            // (A system that has them as buttons only: pressed or not.)
            let trigger = |b: u16, t: f32| {
                let t = if buttons & b != 0 { t.max(1.0) } else { t };
                (t.clamp(0.0, 1.0) * 255.0) as u8
            };
            PadState {
                buttons: buttons | of(L2, triggers.0) | of(R2, triggers.1),
                stick: [axis(stick.0), axis(stick.1)],
                right: [axis(right.0), axis(right.1)],
                triggers: [trigger(L2, triggers.0), trigger(R2, triggers.1)],
            }
        }

        /// The joystick's direction: the directional buttons, which push all the way, else the
        /// left stick.
        pub fn direction(&self) -> (i16, i16) {
            let on = |b: u16| i16::from(self.buttons & b != 0) * 32767;
            match (on(RIGHT) - on(LEFT), on(DOWN) - on(UP)) {
                (0, 0) => (self.stick[0], self.stick[1]),
                way => way,
            }
        }
    }

    /// Whose buttons the gamepad has (what its face buttons are labelled).
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Style {
        PlayStation,
        Xbox,
        Nintendo,
    }

    static STYLE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(1);

    /// The gamepad's style, by its maker's USB vendor id (Sony, Microsoft, Nintendo); others
    /// are taken for Xbox-like (most are).
    pub fn style_of_vendor(vendor: u16) -> Style {
        match vendor {
            0x054c => Style::PlayStation,
            0x057e => Style::Nintendo,
            _ => Style::Xbox,
        }
    }

    pub fn set_style(s: Style) {
        STYLE.store(s as u8, std::sync::atomic::Ordering::Relaxed);
    }

    /// The style of the gamepad used last (Xbox until one says otherwise; `RC_PAD_STYLE`
    /// `playstation`, `xbox` or `nintendo` for scripted runs).
    pub fn style() -> Style {
        static FORCED: std::sync::OnceLock<Option<Style>> = std::sync::OnceLock::new();
        let forced = FORCED.get_or_init(|| match std::env::var("RC_PAD_STYLE").ok().as_deref() {
            Some("playstation") => Some(Style::PlayStation),
            Some("xbox") => Some(Style::Xbox),
            Some("nintendo") => Some(Style::Nintendo),
            _ => None,
        });
        if let Some(s) = forced {
            return *s;
        }
        match STYLE.load(std::sync::atomic::Ordering::Relaxed) {
            0 => Style::PlayStation,
            2 => Style::Nintendo,
            _ => Style::Xbox,
        }
    }
}

static INPUT_SINK: OnceLock<fn(Input)> = OnceLock::new();

/// Where input goes (the HLE layer registers it).
pub fn set_input_sink(f: fn(Input)) {
    let _ = INPUT_SINK.set(f);
}

/// Input from the system, for the HLE layer, or for what is shown over the game ([`capture`]).
pub fn input(i: Input) {
    if let Some(i) = capture::pass(i) {
        to_game(i);
    }
}

/// Input for the game.
fn to_game(i: Input) {
    gamepad::other(&i);
    hand_on(i);
}

/// Hand input to the HLE layer.
fn hand_on(i: Input) {
    if let Some(f) = INPUT_SINK.get() {
        f(i);
    }
}

/// The audio mixer's connection: the HLE layer registers a function that fills interleaved
/// stereo samples at [`audio::RATE`]; the backend calls it from its audio thread.
pub mod audio {
    use std::sync::OnceLock;

    pub const RATE: u32 = 44_100;

    static MIXER: OnceLock<fn(&mut [f32])> = OnceLock::new();

    pub fn set_mixer(f: fn(&mut [f32])) {
        let _ = MIXER.set(f);
    }

    /// Fill `out` (interleaved stereo); silence without a mixer.
    pub fn mix(out: &mut [f32]) {
        match MIXER.get() {
            Some(f) => f(out),
            None => out.fill(0.0),
        }
    }
}

/// Which host backend a program runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    /// The Bevy app.
    #[default]
    Bevy,
    /// Headless: frames are kept for screenshots, audio is discarded.
    Null,
}

/// The game's mouse pointer as a hardware cursor: the project's patches render the pointer the
/// game draws into an image in each frame it draws one ([`cursor::show`]); a backend with a window
/// shows it in place of the system's, scaled as the frame is ([`cursor::current`]).
pub mod cursor {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    /// A cursor image: RGBA8 with straight alpha, `width * height * 4` bytes, the point the
    /// pointer points with, and how many of its pixels make one of the game's (1, or more for an
    /// enlarged, smoothed one): a backend shows it as large as the game's pixels are.
    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    pub struct Image {
        pub width: u32,
        pub height: u32,
        pub hotspot: (u32, u32),
        pub rgba: Vec<u8>,
        pub scale: u32,
    }

    struct Shown {
        /// The image as the game drew it, and as shown (`set_finish`, made from it once, when
        /// first asked for: by the backend, not on the game's thread).
        raw: Option<Arc<Image>>,
        image: Option<Arc<Image>>,
        /// The frame it was last drawn in.
        frame: u64,
        /// Changes with the image.
        generation: u64,
        /// Whether the game playing with the mouse keeps the pointer shown when it draws none
        /// (`set_hold`).
        hold: bool,
    }

    static SHOWN: Mutex<Shown> = Mutex::new(Shown {
        raw: None,
        image: None,
        frame: 0,
        generation: 0,
        hold: false,
    });
    static FINISH: std::sync::OnceLock<fn(Image) -> Image> = std::sync::OnceLock::new();

    /// What makes the image shown from the one drawn (a game's smoothing), done when the backend
    /// first asks for it.
    pub fn set_finish(f: fn(Image) -> Image) {
        let _ = FINISH.set(f);
    }

    /// The pointer stays shown while the game draws none (it hides its own while the keyboard
    /// walks the hero; the mouse is still there), until the keyboard was used last and the mouse
    /// has lain still for five seconds: set per frame by the game.
    pub fn set_hold(on: bool) {
        SHOWN.lock().expect("cursor").hold = on;
    }

    /// The last use of the mouse (milliseconds, `now_ms`), and whether a key was used after it.
    static MOUSE_AT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static KEY_LAST: AtomicBool = AtomicBool::new(false);

    /// How long the mouse lies still after a key was used before the held pointer goes.
    const IDLE_MS: u64 = 5000;

    /// The mouse was used (moved, a button, the wheel).
    pub fn mouse_used() {
        MOUSE_AT.store(crate::now_ms(), Ordering::Relaxed);
        KEY_LAST.store(false, Ordering::Relaxed);
    }

    /// A key was used.
    pub fn key_used() {
        KEY_LAST.store(true, Ordering::Relaxed);
    }

    /// Whether the keyboard plays: a key used after the mouse, which has lain still a while.
    fn mouse_idle() -> bool {
        KEY_LAST.load(Ordering::Relaxed)
            && crate::now_ms().saturating_sub(MOUSE_AT.load(Ordering::Relaxed)) >= IDLE_MS
    }

    /// The pointer drawn in this frame is the one before (the game drew it alike).
    pub fn still() {
        SHOWN.lock().expect("cursor").frame = crate::frame_number();
    }
    static ENABLED: AtomicBool = AtomicBool::new(false);

    /// Frames a pointer stays shown without being drawn again (the game draws it every frame).
    const KEEP: u64 = 2;

    /// Whether a backend shows hardware cursors (the window); without one the game keeps drawing
    /// its own pointer.
    pub fn enabled() -> bool {
        ENABLED.load(Ordering::Relaxed)
    }

    pub fn set_enabled(on: bool) {
        ENABLED.store(on, Ordering::Relaxed);
    }

    static SCREEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// The game's pictures of the pointer are made for a screen this many pixels high: on a
    /// higher one they are shown larger, as big as there.
    pub fn made_for(height: u32) {
        SCREEN.store(height, Ordering::Relaxed);
    }

    /// How much larger the pointer is shown than its pixels on a game's screen `height` high.
    pub fn enlarged(height: u32) -> f32 {
        match SCREEN.load(Ordering::Relaxed) {
            0 => 1.0,
            made => height as f32 / made as f32,
        }
    }

    /// The pointer drawn in the frame being made.
    pub fn show(image: Image) {
        let frame = crate::frame_number();
        let mut s = SHOWN.lock().expect("cursor");
        s.frame = frame;
        if s.raw.as_deref() != Some(&image) {
            s.raw = Some(Arc::new(image));
            s.image = None;
            s.generation += 1;
        }
    }

    /// Where the game put the pointer itself, until the backend has moved the cursor there.
    static PLACE: Mutex<Option<(i32, i32)>> = Mutex::new(None);

    /// The game put the pointer at (`x`, `y`) of its screen, margins included (after looking
    /// around with the mouse, say): the cursor has to go there, or it points elsewhere than the
    /// game clicks until the mouse moves.
    pub fn place(x: i32, y: i32) {
        if enabled() {
            *PLACE.lock().expect("cursor") = Some((x, y));
        }
    }

    /// The place the cursor has to go to, once.
    pub fn take_place() -> Option<(i32, i32)> {
        PLACE.lock().expect("cursor").take()
    }

    /// The pointer to show (None: the game draws none now) and a number that changes with it.
    pub fn current() -> (u64, Option<Arc<Image>>) {
        current_at(crate::frame_number())
    }

    /// [`current`] at frame `frame` (for a present hook, which runs while the frame is locked).
    pub fn current_at(frame: u64) -> (u64, Option<Arc<Image>>) {
        let mut s = SHOWN.lock().expect("cursor");
        if frame > s.frame + KEEP && !(s.hold && !mouse_idle()) {
            return (s.generation, None);
        }
        if s.image.is_none() {
            let raw = s.raw.clone();
            s.image = raw.map(|r| match FINISH.get() {
                Some(f) => Arc::new(f((*r).clone())),
                None => r,
            });
        }
        (s.generation, s.image.clone())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn held_pointer_goes_after_the_keyboard() {
            mouse_used();
            key_used();
            assert!(!mouse_idle(), "the mouse just moved");
            MOUSE_AT.store(crate::now_ms() - IDLE_MS, Ordering::Relaxed);
            assert!(mouse_idle(), "keys, the mouse still for five seconds");
            mouse_used();
            assert!(!mouse_idle(), "the mouse used again");
        }
    }
}

/// The program's window as it was left: the game project keeps it (`on_change`) and says at the
/// next start how it was (`start_as`).
pub mod window {
    use std::sync::{Mutex, OnceLock};

    /// The size in pixels, of the window when it fills no screen, and whether it is maximized or in
    /// full screen.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct State {
        pub width: u32,
        pub height: u32,
        pub maximized: bool,
        pub fullscreen: bool,
    }

    static START: Mutex<State> = Mutex::new(State {
        width: 1280,
        height: 960,
        maximized: false,
        fullscreen: false,
    });
    static CHANGED: OnceLock<fn(State)> = OnceLock::new();

    /// How the window opens. A size no window has (a file edited by hand) is not taken.
    pub fn start_as(s: State) {
        let sane = (320..=16384).contains(&s.width) && (240..=16384).contains(&s.height);
        let mut start = START.lock().expect("window");
        *start = State {
            maximized: s.maximized,
            fullscreen: s.fullscreen,
            ..if sane { s } else { *start }
        };
    }

    pub fn start() -> State {
        *START.lock().expect("window")
    }

    static EXPECTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// The program has a window (the backend says so before the game runs).
    pub fn expect() {
        EXPECTED.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// The size the picture is shown at, also before the window is open: the one it opens with,
    /// or the screen's, which is known once the window has filled it for a moment.
    pub fn size() -> (u32, u32) {
        let now = crate::render::output;
        let s = start();
        if !EXPECTED.load(std::sync::atomic::Ordering::Relaxed) {
            return now();
        }
        let filled = s.fullscreen || s.maximized;
        if !filled && now().0 == 0 {
            return (s.width, s.height);
        }
        #[cfg(not(target_family = "wasm"))]
        if filled {
            let (mut size, mut same) = (now(), 0);
            for _ in 0..1000 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                same = if now() == size && size.0 != 0 {
                    same + 1
                } else {
                    0
                };
                size = now();
                if same >= 20 {
                    break;
                }
            }
        }
        now()
    }

    /// Who hears of a change (a size the window was given, full screen or back), once it has
    /// stayed for a moment.
    pub fn on_change(f: fn(State)) {
        let _ = CHANGED.set(f);
    }

    pub fn changed(s: State) {
        if let Some(f) = CHANGED.get() {
            f(s);
        }
    }
}

/// The graphics page's settings. The render resolution: with "native resolution" on, Direct3D
/// draws at the largest size of the game's proportions that fits the window (the screen in full
/// screen); the backend tells its size. Antialiasing, and the frame rate shown.
pub mod render {
    use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

    static RESOLUTION: AtomicU32 = AtomicU32::new(0);
    static OUTPUT: AtomicU64 = AtomicU64::new(0);

    /// The resolutions to render at (`size_for`): the game's (original), 1.5, 2, 2.5 and 3 times
    /// it, and native (as large as the output shows).
    pub const RESOLUTIONS: u8 = 6;
    const NATIVE: u8 = 5;

    pub fn set_resolution(level: u8) {
        RESOLUTION.store(u32::from(level.min(RESOLUTIONS - 1)), Ordering::Relaxed);
    }

    pub fn resolution() -> u8 {
        RESOLUTION.load(Ordering::Relaxed) as u8
    }

    static TOGGLE_FULLSCREEN: AtomicBool = AtomicBool::new(false);

    /// Switch between the window and full screen as F11 does (scripted runs: `fullscreen`).
    pub fn toggle_fullscreen() {
        TOGGLE_FULLSCREEN.store(true, Ordering::Relaxed);
    }

    /// Whether a switch was asked for since the last call (the window's side).
    pub fn take_fullscreen_toggle() -> bool {
        TOGGLE_FULLSCREEN.swap(false, Ordering::Relaxed)
    }

    static WIDESCREEN: AtomicBool = AtomicBool::new(false);

    /// Widescreen: the screen is as wide as the output's proportions ask, the game's picture in
    /// its middle (the HLE's `ddraw::margin`); a game patched for it draws its world into the
    /// sides. Never wider than 32:9, never narrower than the game's screen.
    pub fn set_widescreen(on: bool) {
        WIDESCREEN.store(on, Ordering::Relaxed);
    }

    pub fn widescreen() -> bool {
        WIDESCREEN.load(Ordering::Relaxed)
    }

    /// The margin on each side of a `width` × `height` screen with widescreen on, or while the
    /// touch screen is used (its buttons go into the margins beside the 4:3 picture, which the
    /// game then leaves black); 0 otherwise or without an output: even, so the picture stays on
    /// whole pixels when it is halved.
    pub fn margin_for(width: u32, height: u32) -> u32 {
        let (ow, oh) = output();
        let buttons = crate::touch::in_use() && !crate::gestures::on();
        let wanted = widescreen() || buttons;
        if !wanted || width == 0 || height == 0 || ow == 0 || oh == 0 {
            return 0;
        }
        let wide = (u64::from(height) * u64::from(ow) / u64::from(oh))
            .min(u64::from(height) * 32 / 9) as u32;
        (wide.saturating_sub(width) / 2) & !1
    }

    static ANTIALIAS: AtomicBool = AtomicBool::new(false);
    static SHOW_FPS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
    static SMOOTH_TEXTURES: AtomicBool = AtomicBool::new(false);

    /// Textures enlarged and smoothed before the GPU draws them (an edge-directed scaler).
    pub fn set_smooth_textures(on: bool) {
        SMOOTH_TEXTURES.store(on, Ordering::Relaxed);
    }

    pub fn smooth_textures() -> bool {
        SMOOTH_TEXTURES.load(Ordering::Relaxed)
    }

    static SMOOTH_FONTS: AtomicBool = AtomicBool::new(false);

    /// The game's bitmap fonts redrawn from outline fonts, sharp at any size.
    pub fn set_smooth_fonts(on: bool) {
        SMOOTH_FONTS.store(on, Ordering::Relaxed);
    }

    pub fn smooth_fonts() -> bool {
        SMOOTH_FONTS.load(Ordering::Relaxed)
    }

    /// Antialiasing: the GPU renderer draws with several samples per pixel (multisampling).
    pub fn set_antialias(on: bool) {
        ANTIALIAS.store(on, Ordering::Relaxed);
    }

    pub fn antialias() -> bool {
        ANTIALIAS.load(Ordering::Relaxed)
    }

    static ANISOTROPIC: AtomicBool = AtomicBool::new(false);

    /// Anisotropic filtering: the GPU renderer samples the world's textures along the way they
    /// run from the eye, from smaller pictures of them (mipmaps) in the distance.
    pub fn set_anisotropic(on: bool) {
        ANISOTROPIC.store(on, Ordering::Relaxed);
    }

    pub fn anisotropic() -> bool {
        ANISOTROPIC.load(Ordering::Relaxed)
    }

    static OPENGL: AtomicBool = AtomicBool::new(false);

    /// The window drawn with OpenGL rather than the system's primary graphics (Vulkan, Direct3D
    /// 12, Metal): the settings' `renderer=opengl`, read before the window opens (`WGPU_BACKEND`
    /// still decides when set).
    pub fn set_opengl(on: bool) {
        OPENGL.store(on, Ordering::Relaxed);
    }

    pub fn opengl() -> bool {
        OPENGL.load(Ordering::Relaxed)
    }

    /// The frame rate shown in a corner of the picture: 0 not, 1 the frame rate, 2 with where a
    /// frame's time goes below it (`fps::set_details`).
    pub fn set_show_fps(mode: u8) {
        SHOW_FPS.store(mode.min(2), Ordering::Relaxed);
    }

    pub fn show_fps() -> u8 {
        SHOW_FPS.load(Ordering::Relaxed)
    }

    static FRAME_LIMIT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

    /// The frame rate's limit: 0 none, 1 to 4 at 30, 60, 90, 120 frames a second
    /// (`crate::pace`), 5 the display's (vsync: the window waits for it).
    pub fn set_frame_limit(v: u8) {
        FRAME_LIMIT.store(v.min(5), Ordering::Relaxed);
    }

    pub fn frame_limit() -> u8 {
        FRAME_LIMIT.load(Ordering::Relaxed)
    }

    /// The frames a second the game is held to, if a number.
    pub fn frame_rate_cap() -> Option<u32> {
        [None, Some(30), Some(60), Some(90), Some(120)]
            .get(usize::from(frame_limit()))
            .copied()
            .flatten()
    }

    /// Whether the window shows frames with the display's refresh (vsync).
    pub fn vsync() -> bool {
        frame_limit() == 5
    }

    /// The size the picture is shown at (window pixels; 0 × 0 without a window).
    pub fn set_output(width: u32, height: u32) {
        OUTPUT.store(
            u64::from(width) << 32 | u64::from(height),
            Ordering::Relaxed,
        );
    }

    /// The output size; without a window `RC_RENDER_OUTPUT=WxH` stands in (scripted runs).
    pub fn output() -> (u32, u32) {
        let v = OUTPUT.load(Ordering::Relaxed);
        if v == 0 {
            if let Some((w, h)) = std::env::var("RC_RENDER_OUTPUT")
                .ok()
                .and_then(|s| s.split_once('x').map(|(a, b)| (a.parse(), b.parse())))
                .and_then(|(a, b)| Some((a.ok()?, b.ok()?)))
            {
                return (w, h);
            }
        }
        ((v >> 32) as u32, v as u32)
    }

    /// The GPU's largest texture side; until a renderer tells it, the least every GPU offers.
    static MAX_TEXTURE: AtomicU32 = AtomicU32::new(2048);

    pub fn set_max_texture(side: u32) {
        MAX_TEXTURE.store(side.max(1), Ordering::Relaxed);
    }

    pub fn max_texture() -> u32 {
        MAX_TEXTURE.load(Ordering::Relaxed)
    }

    /// The size to render a `width` × `height` screen at (`resolution`): itself, 1.5 to 3 times
    /// it, or natively the largest multiple of it that fits the output; within the GPU's
    /// textures, proportions kept.
    pub fn size_for(width: u32, height: u32) -> (u32, u32) {
        let level = resolution();
        if level == 0 || width == 0 || height == 0 {
            return (width, height);
        }
        let s = if level == NATIVE {
            let (ow, oh) = output();
            if ow == 0 || oh == 0 {
                return (width, height);
            }
            (ow as f32 / width as f32).min(oh as f32 / height as f32)
        } else {
            1.0 + 0.5 * f32::from(level)
        };
        let max = max_texture() as f32;
        let s = s.min(max / width as f32).min(max / height as f32);
        if s <= 1.0 {
            return (width, height);
        }
        (
            ((width as f32 * s).round() as u32).min(max as u32),
            ((height as f32 * s).round() as u32).min(max as u32),
        )
    }
}

/// The frame rate shown with `render::show_fps` (the HLE measures it, frames are drawn with it).
pub mod fps {
    use std::sync::atomic::{AtomicU32, Ordering};

    static FPS: AtomicU32 = AtomicU32::new(0);

    /// The latest measurement, in frames per second.
    pub fn set(fps: f32) {
        FPS.store(fps.to_bits(), Ordering::Relaxed);
    }

    pub fn get() -> f32 {
        f32::from_bits(FPS.load(Ordering::Relaxed))
    }

    /// Where a frame's time goes, as lines under the frame rate with `render::show_fps` 2 (the
    /// HLE measures it).
    static DETAILS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    pub fn set_details(lines: Vec<String>) {
        *DETAILS.lock().expect("fps details") = lines;
    }

    /// The lines shown: the frame rate, and with mode 2 the details.
    fn lines() -> Vec<String> {
        let mut out = vec![format!("{:.0} FPS", get())];
        if crate::render::show_fps() >= 2 {
            out.extend(DETAILS.lock().expect("fps details").iter().cloned());
        }
        out
    }

    /// 3 × 5 glyphs, a row per byte, the high of three bits left.
    fn glyph(ch: u8) -> [u8; 5] {
        match ch {
            b'0' => [7, 5, 5, 5, 7],
            b'1' => [2, 6, 2, 2, 7],
            b'2' => [7, 1, 7, 4, 7],
            b'3' => [7, 1, 3, 1, 7],
            b'4' => [5, 5, 7, 1, 1],
            b'5' => [7, 4, 7, 1, 7],
            b'6' => [7, 4, 7, 5, 7],
            b'7' => [7, 1, 2, 2, 2],
            b'8' => [7, 5, 7, 5, 7],
            b'9' => [7, 5, 7, 1, 7],
            b'.' => [0, 0, 0, 0, 2],
            b'A' => [2, 5, 7, 5, 5],
            b'C' => [7, 4, 4, 4, 7],
            b'D' => [6, 5, 5, 5, 6],
            b'E' => [7, 4, 6, 4, 7],
            b'F' => [7, 4, 6, 4, 4],
            b'G' => [7, 4, 5, 5, 7],
            b'H' => [5, 5, 7, 5, 5],
            b'I' => [7, 2, 2, 2, 7],
            b'M' => [5, 7, 7, 5, 5],
            b'N' => [6, 5, 5, 5, 5],
            b'O' => [7, 5, 5, 5, 7],
            b'P' => [7, 5, 7, 4, 4],
            b'R' => [6, 5, 6, 5, 5],
            b'S' => [7, 4, 7, 1, 7],
            b'T' => [7, 2, 2, 2, 2],
            b'U' => [5, 5, 5, 5, 7],
            b'W' => [5, 5, 7, 7, 5],
            _ => [0; 5],
        }
    }

    /// The text into the top left corner of a `width` × `height` RGBA8 picture: white on a
    /// dark box, a glyph pixel as large as the picture is tall in multiples of 240.
    pub fn draw_text(rgba: &mut [u8], width: u32, height: u32, text: &str) {
        draw_lines(
            rgba,
            width,
            height,
            &[text.to_string()],
            (height / 240).max(1) as usize,
        );
    }

    /// Lines into the top left corner (the right one has the touch screen's buttons), one under
    /// another, glyph pixels `px` large.
    /// The frame rate's distance from the top left corner (in its font's pixels): clear of a
    /// phone screen's rounded corner.
    const INSET: usize = 5;

    fn draw_lines(rgba: &mut [u8], width: u32, height: u32, lines: &[String], px: usize) {
        let (w, h) = (width as usize, height as usize);
        if rgba.len() < 4 * w * h || lines.is_empty() {
            return;
        }
        let n = lines.iter().map(String::len).max().unwrap_or(0);
        let box_w = (4 * n + 1) * px;
        let box_h = (6 * lines.len() + 1) * px;
        let (x0, y0) = (INSET * px, INSET * px);
        let mut put = |x: usize, y: usize, c: [u8; 3], keep: u32| {
            if x < w && y < h {
                let i = 4 * (y * w + x);
                for k in 0..3 {
                    let v = u32::from(rgba[i + k]) * keep / 256 + u32::from(c[k]);
                    rgba[i + k] = v.min(255) as u8;
                }
            }
        };
        for y in 0..box_h {
            for x in 0..box_w {
                put(x0 + x, y0 + y, [0, 0, 0], 80);
            }
        }
        for (l, text) in lines.iter().enumerate() {
            // Left-aligned, at the left edge.
            let pad = 0;
            for (k, ch) in text.bytes().enumerate() {
                let g = glyph(ch);
                for (row, bits) in g.iter().enumerate() {
                    for col in 0..3 {
                        if bits >> (2 - col) & 1 == 0 {
                            continue;
                        }
                        for dy in 0..px {
                            for dx in 0..px {
                                let x = x0 + (1 + 4 * (pad + k) + col) * px + dx;
                                let y = y0 + (1 + 6 * l + row) * px + dy;
                                put(x, y, [255, 255, 255], 0);
                            }
                        }
                    }
                }
            }
        }
    }

    /// The frame rate into a frame, if it is to be shown.
    pub(crate) fn overlay(rgba: &mut [u8], width: u32, height: u32) {
        if crate::render::show_fps() > 0 {
            draw_lines(
                rgba,
                width,
                height,
                &lines(),
                (height / 240).max(1) as usize,
            );
        }
    }

    /// The frame rate as a picture over a `width` × `height` frame (the GPU's), if shown.
    pub fn overlay_image(_width: u32, height: u32) -> Option<crate::overlay::OverlayImage> {
        if crate::render::show_fps() == 0 {
            return None;
        }
        let lines = lines();
        let px = (height / 240).max(1) as usize;
        let n = lines.iter().map(String::len).max().unwrap_or(0);
        let (bw, bh) = ((4 * n + 1 + INSET) * px, (6 * lines.len() + 1 + INSET) * px);
        let x = 0;
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            ("fps", &lines, px).hash(&mut h);
            h.finish()
        };
        Some(crate::overlay::OverlayImage::make(
            key,
            (x, 0),
            (bw as u32, bh as u32),
            None,
            |rgba, w, h| draw_lines(rgba, w, h, &lines, px),
        ))
    }
}

/// A finished frame: RGBA8, `width * height * 4` bytes; or on the GPU (`gpu`, `rgba` empty).
#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    #[cfg(feature = "gpu")]
    pub gpu: Option<gpu::GpuPicture>,
    /// Frames submitted so far, this one included.
    pub number: u64,
    /// The game's screen size (the frame may be rendered larger: [`render`]); input and the
    /// cursor are in its coordinates.
    pub game: (u32, u32),
}

static FRAME: Mutex<Frame> = Mutex::new(Frame {
    width: 0,
    height: 0,
    rgba: Vec::new(),
    #[cfg(feature = "gpu")]
    gpu: None,
    number: 0,
    game: (0, 0),
});
#[cfg(not(target_family = "wasm"))]
static NEW_FRAME: Condvar = Condvar::new();

/// Wait until a frame after number `shown` is handed over, at most `timeout`; whether one is.
#[cfg(not(target_family = "wasm"))]
pub fn wait_for_frame(shown: u64, timeout: std::time::Duration) -> bool {
    let frame = FRAME.lock().expect("frame");
    let (frame, _) = NEW_FRAME
        .wait_timeout_while(frame, timeout, |f| f.number <= shown)
        .expect("frame");
    frame.number > shown
}

static PRESENT: OnceLock<fn(&Frame)> = OnceLock::new();

/// Hold the game to `render::frame_rate_cap` (at its flip): wait until a frame's time has
/// passed since the last one's turn (late frames do not make the next ones come sooner).
#[cfg(not(target_family = "wasm"))]
pub fn pace() {
    use std::time::{Duration, Instant};
    static DUE: Mutex<Option<Instant>> = Mutex::new(None);
    let mut due = DUE.lock().expect("pace");
    let Some(fps) = render::frame_rate_cap() else {
        *due = None;
        return;
    };
    let interval = Duration::from_secs_f64(1.0 / f64::from(fps));
    let now = Instant::now();
    let at = match *due {
        Some(t) => (t + interval).max(now.checked_sub(interval).unwrap_or(now)),
        None => now,
    };
    loop {
        let now = Instant::now();
        if now >= at {
            break;
        }
        let left = at - now;
        if left > Duration::from_millis(2) {
            std::thread::sleep(left - Duration::from_millis(1));
        } else {
            std::thread::yield_now();
        }
    }
    *due = Some(at);
}

/// The browser paces its frames itself.
#[cfg(target_family = "wasm")]
pub fn pace() {}

/// Told of each frame handed over (the window, to draw it: it draws only then, `bevy_app`).
static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// Have `f` called for each frame handed over.
pub fn set_wake(f: Box<dyn Fn() + Send + Sync>) {
    let _ = WAKE.set(f);
}

/// A backend that shows frames as they come (the browser player) instead of reading the latest.
pub fn set_present_hook(f: fn(&Frame)) {
    let _ = PRESENT.set(f);
}

/// Hand over a finished frame (the game's `Flip`).
pub fn submit_frame(width: u32, height: u32, rgba: Vec<u8>) {
    submit_frame_scaled((width, height), width, height, rgba);
}

/// Hand over a finished frame of the `game`-sized screen, rendered at `width` × `height`.
pub fn submit_frame_scaled(game: (u32, u32), width: u32, height: u32, mut rgba: Vec<u8>) {
    fps::overlay(&mut rgba, width, height);
    let mut f = FRAME.lock().expect("frame");
    f.width = width;
    f.height = height;
    f.game = game;
    f.rgba = rgba;
    #[cfg(feature = "gpu")]
    {
        f.gpu = None;
    }
    let n = next_frame();
    f.number = n;
    if let Some(p) = PRESENT.get() {
        p(&f);
    }
    drop(f);
    #[cfg(not(target_family = "wasm"))]
    NEW_FRAME.notify_all();
    if let Some(w) = WAKE.get() {
        w();
    }
    screenshot_if_asked(n);
    hash_if_asked(n);
}

/// The frames counted: those submitted, and one that is still being drawn (`next_frame`).
static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A frame's number, before it is drawn: for one drawn on another thread while the game goes on
/// (`submit_gpu_frame_as`).
pub fn next_frame() -> u64 {
    FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

/// `RC_FRAME_HASHES=file`: each frame's size and a hash of its pixels, a line a frame (to compare
/// whole scripted runs before and after a change). `RC_FRAME_HASHES_OF=a-b/step`: of those frames
/// only (`frame_asked`), as reading one back takes ten times as long as drawing it.
fn hash_if_asked(n: u64) {
    use std::io::Write;
    static OUT: Mutex<Option<std::fs::File>> = Mutex::new(None);
    let Ok(path) = std::env::var("RC_FRAME_HASHES") else {
        return;
    };
    if std::env::var("RC_FRAME_HASHES_OF").is_ok_and(|of| !frame_asked(&of, n)) {
        return;
    }
    let f = latest_frame();
    let rgba = pixels(&f);
    // FNV-1a over the pixels, 8 bytes at a time.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for c in rgba.as_chunks::<8>().0 {
        h ^= u64::from_le_bytes(*c);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let mut out = OUT.lock().expect("hashes");
    if out.is_none() {
        *out = std::fs::File::create(&path).ok();
    }
    if let Some(o) = out.as_mut() {
        let _ = writeln!(o, "{n} {}x{} {h:016x}", f.width, f.height);
    }
}

/// Hand over a finished frame drawn on the GPU (the renderer's, on the window's device; in a
/// browser on the player's canvas): shown without its pixels leaving the GPU (read back only
/// for a screenshot).
#[cfg(feature = "gpu")]
pub fn submit_gpu_frame(picture: gpu::GpuPicture) {
    submit_gpu_frame_as(next_frame(), picture);
}

/// The same for the frame that got number `n` before.
#[cfg(feature = "gpu")]
pub fn submit_gpu_frame_as(n: u64, picture: gpu::GpuPicture) {
    let mut f = FRAME.lock().expect("frame");
    f.width = picture.width;
    f.height = picture.height;
    f.game = picture.game;
    f.rgba = Vec::new();
    f.gpu = Some(picture);
    f.number = n;
    if let Some(p) = PRESENT.get() {
        p(&f);
    }
    drop(f);
    #[cfg(not(target_family = "wasm"))]
    NEW_FRAME.notify_all();
    if let Some(w) = WAKE.get() {
        w();
    }
    screenshot_if_asked(n);
    hash_if_asked(n);
}

/// The pixels of a frame (RGBA8): read back from the GPU if it is there.
fn pixels(f: &Frame) -> std::borrow::Cow<'_, [u8]> {
    #[cfg(all(feature = "gpu", not(target_family = "wasm")))]
    if let Some(p) = &f.gpu {
        if let Some(s) = gpu::device_of_frames() {
            return std::borrow::Cow::Owned(gpu::read(&s.0, &s.1, &p.texture));
        }
    }
    #[cfg(all(feature = "gpu", target_family = "wasm"))]
    if let Some(p) = &f.gpu {
        return std::borrow::Cow::Owned(gpu::read_present(p.width, p.height));
    }
    std::borrow::Cow::Borrowed(&f.rgba)
}

/// The number of the last frame the game finished.
pub fn frame_number() -> u64 {
    FRAMES.load(std::sync::atomic::Ordering::Relaxed)
}

/// The latest frame.
pub fn latest_frame() -> Frame {
    FRAME.lock().expect("frame").clone()
}

/// Whether frame `n` is one of `frames`: "1700", or a series "1700-2900/50" (each fiftieth of them).
fn frame_asked(frames: &str, n: u64) -> bool {
    let (range, step) = frames.split_once('/').unwrap_or((frames, "1"));
    let (from, to) = range.split_once('-').unwrap_or((range, range));
    match (from.parse::<u64>(), to.parse::<u64>(), step.parse::<u64>()) {
        (Ok(a), Ok(b), Ok(s)) => (a..=b).contains(&n) && (n - a).is_multiple_of(s.max(1)),
        _ => false,
    }
}

/// `RC_SCREENSHOT=path` with `RC_SCREENSHOT_FRAME=n` (default 1): frame `n` as a PPM file; with a
/// series of frames (`frame_asked`) each in a file of its own, its number at the name's end.
fn screenshot_if_asked(n: u64) {
    let Ok(path) = std::env::var("RC_SCREENSHOT") else {
        return;
    };
    let frames = std::env::var("RC_SCREENSHOT_FRAME").unwrap_or_else(|_| "1".into());
    if !frame_asked(&frames, n) {
        return;
    }
    let path = match frames.contains('-') {
        true => format!("{path}.{n}.ppm"),
        false => path,
    };
    let f = latest_frame();
    let rgba = pixels(&f);
    let mut out = format!("P6\n{} {}\n255\n", f.width, f.height).into_bytes();
    for px in rgba.as_chunks::<4>().0 {
        out.extend_from_slice(&px[..3]);
    }
    if let Err(e) = std::fs::write(&path, out) {
        eprintln!("screenshot {path}: {e}");
    } else {
        eprintln!("screenshot of frame {n} in {path}");
    }
    // The hardware cursor shown then, beside it (RGBA as a PAM file).
    if let (_, Some(c)) = cursor::current() {
        let cpath = format!("{path}.cursor.pam");
        let mut out = format!(
            "P7\nWIDTH {}\nHEIGHT {}\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n",
            c.width, c.height
        )
        .into_bytes();
        out.extend_from_slice(&c.rgba);
        if std::fs::write(&cpath, out).is_ok() {
            eprintln!(
                "cursor {}x{} (hotspot {:?}) in {cpath}",
                c.width, c.height, c.hotspot
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn widescreen_margins() {
        render::set_output(1920, 1080);
        assert_eq!(render::margin_for(640, 480), 0, "off");
        render::set_widescreen(true);
        assert_eq!(render::margin_for(640, 480), 106); // 853 wide
        render::set_output(1280, 1024);
        assert_eq!(render::margin_for(640, 480), 0, "narrower than 4:3");
        render::set_output(5120, 1080);
        assert_eq!(render::margin_for(640, 480), 532, "at most 32:9");
        render::set_widescreen(false);
        render::set_output(0, 0);
    }

    #[test]
    fn screenshots_of_a_frame_or_a_series() {
        assert!(frame_asked("7", 7) && !frame_asked("7", 8));
        let taken: Vec<u64> = (0..40).filter(|&n| frame_asked("10-30/10", n)).collect();
        assert_eq!(taken, [10, 20, 30]);
        assert!(frame_asked("10-12", 11) && !frame_asked("no number", 1));
    }

    #[test]
    fn frames_are_counted() {
        submit_frame(2, 1, vec![0; 8]);
        let f = latest_frame();
        assert_eq!((f.width, f.height), (2, 1));
        assert!(f.number >= 1);
    }
}
