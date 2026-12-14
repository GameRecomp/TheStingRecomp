// SPDX-License-Identifier: MIT
//! High-level emulation of everything TechnoMage imports, one module per DLL.
//!
//! | Module      | Backed by                         | Imported by |
//! |-------------|-----------------------------------|-------------|
//! | `kernel32`  | runtime (files, heap, threads)    | game, binkw32, mss32 |
//! | `user32`    | platform window and input         | game, binkw32 |
//! | `gdi32`     | platform (gamma ramp only)        | game, binkw32 |
//! | `ole32`     | runtime COM registry              | game |
//! | `winmm`     | runtime clock                     | game, binkw32 |
//! | `ddraw`     | platform (Bevy, wgpu)             | game (`LoadLibrary`), binkw32 |
//! | `d3d`       | platform (Bevy, wgpu): Direct3D 7 | game, through `IDirectDraw7::QueryInterface` |
//! | `dinput`    | platform input                    | game (`LoadLibrary`) |
//! | `dsound`    | platform audio (Bevy)             | binkw32 (`BinkOpenDirectSound`) |
//! | `mss32`     | platform audio: a mixer with 3D   | game (45 `AIL_*` functions) |
//!
//! `binkw32.dll` is lifted, not emulated (as in HoMM4Recomp). Every HLE function has the
//! signature of lifted code, `fn(&mut Cpu)`, reads its arguments from the guest stack and pops
//! them (`stdcall`). See docs/ARCHITECTURE.md.
//!
//! Done: `kernel32`, `user32`, `gdi32`, `ole32`, `winmm` (`small`), `mss32` (state, no mixer),
//! `ddraw` (software surfaces, frames to the platform). `dinput` (keyboard and mouse state). `dsound` (streaming buffers for Bink), `d3d` (state, recorded draws, the software rasterizer). The others follow in M4–M6
//! (docs/PLAN.md).

pub mod advapi32;
pub mod amstream;
pub mod codepage;
pub mod com;
pub mod config;
pub mod crtfmt;
pub mod cxx;
pub mod d3d;
pub mod ddraw;
pub mod dinput;
pub mod dmusic;
pub mod dsound;
#[cfg(feature = "gpu")]
mod enlarging;
pub mod gdi;
pub mod glyphs;
mod kept;
pub mod kernel32;
pub mod kernel32_mfc;
#[cfg(feature = "gpu")]
mod layers;
mod lights;
pub mod mci;
pub mod mfcdelay;
pub mod mixer;
pub mod mss32;
pub mod msvcrt;
pub mod msvcrt_io;
pub mod ole;
pub mod profile;
pub mod raster;
pub mod screen_keyboard;
pub mod shell;
pub mod small;
mod table;
pub mod upscale;
pub mod user32;
pub mod user32_ui;
pub mod webbrowser;
pub mod winmm;

pub use rc_platform as platform;
pub use rc_runtime as runtime;

use rc_runtime::cpu::Cpu;

static CURSOR_MAP: std::sync::OnceLock<fn(i32) -> i32> = std::sync::OnceLock::new();

/// Where a point of the screen (its x, margins included) is in the game's pixels, when a game
/// patch moves parts of the interface on a wider screen (otherwise: one margin to the left).
pub fn set_cursor_map(f: fn(i32) -> i32) {
    let _ = CURSOR_MAP.set(f);
}

/// The game moved its pointer to (`x`, `y`) of its screen: a hardware cursor goes there too. Not
/// where a game patch maps the pointer (`set_cursor_map`, which has no inverse).
fn place_cursor(x: i32, y: i32) {
    if CURSOR_MAP.get().is_none() {
        rc_platform::cursor::place(x + ddraw::margin() as i32, y);
    }
}

/// Whether `RC_TRACE` asks for `what`: for what is asked often, as the environment is read once.
pub(crate) fn traced(what: &str) -> bool {
    static TRACE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TRACE
        .get_or_init(|| rc_runtime::host::env("RC_TRACE").unwrap_or_default())
        .contains(what)
}

/// A gamepad's button as a key, for a game that knows no gamepad: the button (`rc_platform::pad`),
/// the key's DirectInput scan code and Windows virtual key.
pub type PadKey = (u16, u8, u32);

static PAD_KEYS: std::sync::OnceLock<&'static [PadKey]> = std::sync::OnceLock::new();

/// Sets the buttons that are keys (a game project's, before the game runs).
pub fn set_pad_keys(keys: &'static [PadKey]) {
    let _ = PAD_KEYS.set(keys);
}

/// The gamepad's state: the pointer's (`rc_platform::gamepad`) for a game played so, unless the
/// keyboard on the screen has it; else the joystick's, and the keys of the buttons that are some.
fn pad(state: rc_platform::pad::PadState) {
    if rc_platform::gamepad::on() {
        let taken = screen_keyboard::pad(state);
        let none = rc_platform::pad::PadState::NONE;
        return rc_platform::gamepad::changed(if taken { none } else { state });
    }
    let buttons = state.buttons & ((1 << rc_platform::pad::BUTTONS) - 1);
    let (x, y) = state.direction();
    pad_keys(buttons);
    dinput::pad(buttons, x, y);
}

/// A gamepad's button by its name in a script (`RC_INPUT`).
fn pad_button(name: &str) -> Option<u16> {
    use rc_platform::pad;
    Some(match name {
        "square" => pad::SQUARE,
        "triangle" => pad::TRIANGLE,
        "cross" => pad::CROSS,
        "circle" => pad::CIRCLE,
        "l1" => pad::L1,
        "l2" => pad::L2,
        "l3" => pad::L3,
        "r1" => pad::R1,
        "r2" => pad::R2,
        "r3" => pad::R3,
        "select" => pad::SELECT,
        "start" => pad::START,
        "left" => pad::LEFT,
        "right" => pad::RIGHT,
        "up" => pad::UP,
        "down" => pad::DOWN,
        _ => return None,
    })
}

/// The gamepad's buttons held now: the keys of those that changed.
fn pad_keys(buttons: u16) {
    static HELD: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);
    let before = HELD.swap(buttons, std::sync::atomic::Ordering::Relaxed);
    for &(button, scan, vk) in PAD_KEYS.get().copied().unwrap_or(&[]) {
        if (before ^ buttons) & button != 0 {
            let down = buttons & button != 0;
            on_input(rc_platform::Input::Key { scan, vk, down });
        }
    }
}

/// Host input into DirectInput's state and the window's messages.
fn on_input(i: rc_platform::Input) {
    use rc_platform::Input;
    const HWND: u32 = 0x10010;
    match i {
        Input::Key { scan, vk, down } => {
            // A repeat (held already) says so, as Windows does (bit 30, the previous state).
            let repeat = down && dinput::key_down(scan);
            rc_platform::cursor::key_used();
            dinput::key(scan, down);
            let msg = if down {
                user32::WM_KEYDOWN
            } else {
                user32::WM_KEYUP
            };
            let lp = (u32::from(scan) << 16)
                | 1
                | if down {
                    if repeat {
                        0x4000_0000
                    } else {
                        0
                    }
                } else {
                    0xc000_0000
                };
            user32::post_input(user32::Msg {
                hwnd: HWND,
                msg,
                wparam: vk,
                lparam: lp,
            });
        }
        Input::MouseMotion { dx, dy } => {
            if dx != 0 || dy != 0 {
                rc_platform::cursor::mouse_used();
            }
            dinput::mouse_motion(dx, dy, 0)
        }
        Input::Wheel { dz } => {
            rc_platform::cursor::mouse_used();
            // Over a WebBrowser control of ours it scrolls the page.
            let (x, y) = user32::cursor();
            let wp = u32::from(dz.clamp(-32768, 32767) as i16 as u16) << 16;
            if !webbrowser::input(user32::WM_MOUSEWHEEL, wp, x, y) {
                dinput::mouse_motion(0, 0, dz);
                user32::post_input(user32::Msg {
                    hwnd: HWND,
                    msg: user32::WM_MOUSEWHEEL,
                    wparam: wp,
                    lparam: 0,
                });
            }
        }
        Input::MouseButton { button, down } => {
            rc_platform::cursor::mouse_used();
            // A click ends a video as Escape does (the game asks for the key only).
            static FOR_VIDEO: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
            let bit = 1u8 << (button & 7);
            let before = if down && amstream::playing() {
                FOR_VIDEO.fetch_or(bit, std::sync::atomic::Ordering::Relaxed) | bit
            } else {
                FOR_VIDEO.load(std::sync::atomic::Ordering::Relaxed)
            };
            if before & bit != 0 {
                if !down {
                    FOR_VIDEO.fetch_and(!bit, std::sync::atomic::Ordering::Relaxed);
                }
                return on_input(Input::Key {
                    scan: 0x01,
                    vk: 0x1b,
                    down,
                });
            }
            dinput::mouse_button(usize::from(button), down);
            let msg = match (button, down) {
                (0, true) => user32::WM_LBUTTONDOWN,
                (0, false) => user32::WM_LBUTTONUP,
                (1, true) => user32::WM_RBUTTONDOWN,
                (1, false) => user32::WM_RBUTTONUP,
                (2, true) => user32::WM_MBUTTONDOWN,
                (2, false) => user32::WM_MBUTTONUP,
                _ => return,
            };
            let (x, y) = user32::cursor();
            let lp = ((y as u32) << 16) | (x as u32 & 0xffff);
            user32::post_input(user32::Msg {
                hwnd: HWND,
                msg,
                wparam: u32::from(down),
                lparam: lp,
            });
        }
        // For what is over the game (`rc_platform::capture`).
        Input::Scroll { .. } | Input::Finger { .. } => {}
        Input::Close => user32::close(),
        Input::Pad(state) => pad(state),
        Input::TouchButtons { held } => dinput::touch_buttons(held),
        Input::Cursor { x, y } => {
            // Widescreen: the game's screen is the middle of the frame; on a margin the pointer
            // is left or right of it (the message's coordinates are signed). A game patch that
            // moves parts of its interface to the edges says where its pixels are.
            let x = match CURSOR_MAP.get() {
                Some(f) => f(x),
                None => x - ddraw::margin() as i32,
            };
            let lp = ((y as u32) << 16) | (x as u32 & 0xffff);
            user32::post_input(user32::Msg {
                hwnd: HWND,
                msg: user32::WM_MOUSEMOVE,
                wparam: 0,
                lparam: lp,
            });
        }
    }
}

/// Register every HLE module with the runtime's import table.
pub fn register_all() {
    rc_platform::set_input_sink(on_input);
    rc_platform::touch::set_catch(screen_keyboard::finger);
    rc_platform::audio::set_mixer(mixer::mix);
    kernel32::register();
    kernel32_mfc::register();
    user32::register();
    small::register();
    gdi::register();
    advapi32::register();
    shell::register();
    mfcdelay::register();
    winmm::register();
    mss32::register();
    msvcrt::register();
    ddraw::register();
    dinput::register();
    dmusic::register();
    amstream::register();
    ole::register();
    webbrowser::register();
    dsound::register();
    rc_runtime::dispatch::set_import_resolver(rc_runtime::imports::resolve);
}

/// The base of a lifted DLL the process mapped (`binkw32.dll`).
pub(crate) fn lifted_module_base(name: &str) -> Option<u32> {
    rc_runtime::process::module_base(name)
}

/// An export of a lifted DLL, by its module handle (its base).
pub(crate) fn lifted_export(base: u32, name: &str) -> Option<u32> {
    rc_runtime::process::module_export(base, name)
}

/// Time spent in the software rasterizer, in nanoseconds (`RC_TRACE=fps`).
pub(crate) static RASTER_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn fps_trace(n: u64) {
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;
    static LAST: Mutex<Option<rc_runtime::host::Stamp>> = Mutex::new(None);
    if !n.is_multiple_of(100)
        || !rc_runtime::host::env("RC_TRACE").is_some_and(|v| v.contains("fps"))
    {
        return;
    }
    let mut last = LAST.lock().expect("fps");
    if let Some(t) = *last {
        let secs = t.elapsed_secs();
        let raster = RASTER_NS.swap(0, Ordering::Relaxed) as f64 / 1e9;
        rc_runtime::log!(
            "[fps] frame {n}: {:.1} frames/s, rasterizer {:.0} %",
            100.0 / secs,
            100.0 * raster / secs
        );
    }
    *last = Some(rc_runtime::host::Stamp::now());
}

/// The frame rate for `rc_platform::fps`: frames shown over about half a second.
fn measure_fps() {
    use std::sync::Mutex;
    static SINCE: Mutex<Option<(rc_runtime::host::Stamp, u32)>> = Mutex::new(None);
    let mut s = SINCE.lock().expect("fps");
    match s.as_mut() {
        Some((t, frames)) => {
            *frames += 1;
            let secs = t.elapsed_secs();
            if secs >= 0.5 {
                rc_platform::fps::set((f64::from(*frames) / secs) as f32);
                *s = Some((rc_runtime::host::Stamp::now(), 0));
            }
        }
        None => *s = Some((rc_runtime::host::Stamp::now(), 0)),
    }
}

/// `RC_AUDIO_DUMP=file.wav`: the mixer pulled at each frame for the time the guest's clock moved
/// on, written as a 16-bit stereo WAV when the run ends (scripted runs hear nothing otherwise).
mod audio_dump {
    use std::sync::Mutex;

    static DUMP: Mutex<Option<(u64, Vec<i16>)>> = Mutex::new(None);

    pub fn frame() {
        let Some(path) = rc_runtime::host::env("RC_AUDIO_DUMP") else {
            return;
        };
        let now = rc_runtime::clock::ticks_ms();
        let mut d = DUMP.lock().expect("dump");
        let (last, samples) = d.get_or_insert((now, Vec::new()));
        let rate = u64::from(rc_platform::audio::RATE);
        let frames = ((now - *last) * rate / 1000) as usize;
        *last += frames as u64 * 1000 / rate;
        let mut buf = vec![0f32; 2 * frames];
        rc_platform::audio::mix(&mut buf);
        samples.extend(buf.iter().map(|x| (x.clamp(-1.0, 1.0) * 32767.0) as i16));
        // Written every frame: the run may end anywhere (a few MB at most).
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut wav = Vec::with_capacity(44 + data.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        for v in [
            16u32,
            0x0002_0001,
            rc_platform::audio::RATE,
            rc_platform::audio::RATE * 4,
            0x0010_0004,
        ] {
            wav.extend_from_slice(&v.to_le_bytes());
        }
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
        wav.extend_from_slice(&data);
        if samples.len() % (2 * 44_100) < 2 * 1500 {
            rc_runtime::host::write(std::path::Path::new(&path), &wav);
        }
    }
}

/// After each frame shown, the game's (`Flip`) or one over it: the virtual clock moves on a frame,
/// a scripted run ends after `RC_FRAMES` frames, and the other guest threads get their turn.
pub fn frame_done(c: &mut Cpu) {
    msvcrt_io::flush_all();
    if rc_runtime::clock::is_virtual() {
        rc_runtime::clock::advance_ms(16);
    }
    amstream::frame_shown();
    audio_dump::frame();
    let n = rc_platform::frame_number();
    measure_fps();
    fps_trace(n);
    profile::frame_end(n);
    scripted_input(n);
    rc_platform::gestures::tick();
    rc_platform::gamepad::tick();
    if let Some(limit) = rc_runtime::host::env("RC_FRAMES").and_then(|v| v.parse::<u64>().ok()) {
        if n >= limit {
            rc_runtime::log!("[hle] {n} frames shown: the scripted run ends");
            crate::d3d::settle();
            rc_runtime::host::exit(0);
        }
    }
    #[cfg(feature = "gpu")]
    enlarging::pump();
    profile::time(profile::Section::Yield, rc_runtime::host::frame_yield);
    #[cfg(feature = "gpu")]
    enlarging::frame_started();
    yield_point(c);
}

/// `RC_INPUT="150:esc 400:enter 450:click@320,240 500:pad-cross"`: at the given frames, a key
/// is pressed for one frame (DirectInput and window messages; `a-b:key` held between, `a-b:key+`
/// with the window's repeats), the left button clicked at a
/// position, or a button of the gamepad (`pad-square` … `pad-start`, `pad-l1` …, a direction
/// `pad-left` …) held for four frames, or the touch screen's on-screen button at `tap@x,y`;
/// `fullscreen` switches the window to full screen and back (F11); `point@x,y` moves the pointer
/// to a point of the screen, margins included (`move@x,y` takes the game's coordinates).
fn scripted_input(frame: u64) {
    use std::sync::Mutex;
    static RELEASE: Mutex<Vec<(u64, u8, u32)>> = Mutex::new(Vec::new());
    let Some(script) = rc_runtime::host::env("RC_INPUT") else {
        return;
    };
    static PAD_RELEASE: Mutex<Option<u64>> = Mutex::new(None);
    {
        let mut p = PAD_RELEASE.lock().expect("input");
        if p.is_some_and(|f| f <= frame) {
            *p = None;
            rc_platform::input(rc_platform::Input::Pad(rc_platform::pad::PadState::NONE));
            rc_platform::touch::set_held(0);
        }
    }
    let mut rel = RELEASE.lock().expect("input");
    rel.retain(|&(f, scan, vk)| {
        if f <= frame {
            if scan == 0 {
                dinput::mouse_button(0, false);
                user32::post_input(user32::Msg {
                    hwnd: 0x10010,
                    msg: user32::WM_LBUTTONUP,
                    wparam: 0,
                    lparam: vk,
                });
            } else {
                dinput::key(scan, false);
                user32::post_input(user32::Msg {
                    hwnd: 0x10010,
                    msg: user32::WM_KEYUP,
                    wparam: vk,
                    lparam: u32::from(scan) << 16,
                });
            }
            false
        } else {
            true
        }
    });
    if rc_platform::capture::on() {
        scripted_over(&script, frame);
        return;
    }
    for item in script.split_whitespace() {
        let Some((f, what)) = item.split_once(':') else {
            continue;
        };
        // `a-b:key`: the key held from frame a to frame b.
        if let Some((a, b)) = f.split_once('-') {
            let (a, b) = (a.parse::<u64>().unwrap_or(0), b.parse::<u64>().unwrap_or(0));
            // `a-b:key+`: with the window's repeats each frame between (a held key as the
            // platform's keyboard reports it).
            if let Some(what) = what.strip_suffix('+') {
                if (a..=b).contains(&frame) {
                    if let Some((scan, vk)) = scripted_key(what) {
                        on_input(rc_platform::Input::Key {
                            scan,
                            vk,
                            down: frame < b,
                        });
                    }
                }
                continue;
            }
            if frame == a || frame == b {
                if let Some((scan, vk)) = scripted_key(what) {
                    let down = frame == a;
                    dinput::key(scan, down);
                    user32::post_input(user32::Msg {
                        hwnd: 0x10010,
                        msg: if down {
                            user32::WM_KEYDOWN
                        } else {
                            user32::WM_KEYUP
                        },
                        wparam: vk,
                        lparam: u32::from(scan) << 16 | if down { 1 } else { 0xc000_0001 },
                    });
                }
            }
            continue;
        }
        if f.parse::<u64>().ok() != Some(frame) {
            continue;
        }
        if let Some(b) = what.strip_prefix("pad-") {
            use rc_platform::pad;
            let Some(buttons) = pad_button(b) else {
                continue;
            };
            rc_platform::input(rc_platform::Input::Pad(pad::PadState {
                buttons,
                ..pad::PadState::NONE
            }));
            *PAD_RELEASE.lock().expect("input") = Some(frame + 4);
            continue;
        }
        // The gamepad's state until the next: `pad@cross+l1,x,y,rx,ry,l,r` (no buttons: `pad@`; the
        // sticks -1 to 1, the triggers 0 to 1, what is left out 0).
        if let Some(state) = what.strip_prefix("pad@") {
            rc_platform::input(rc_platform::Input::Pad(scripted_pad(state)));
            continue;
        }
        if let Some(pos) = what.strip_prefix("point@") {
            // A point of the screen (margins included), as a window or a finger gives it.
            let (x, y) = pos.split_once(',').unwrap_or(("0", "0"));
            let (x, y): (i32, i32) = (x.parse().unwrap_or(0), y.parse().unwrap_or(0));
            // And moved there (DirectInput), as a finger or a mouse does.
            static AT: Mutex<(i32, i32)> = Mutex::new((0, 0));
            let (px, py) = std::mem::replace(&mut *AT.lock().expect("point"), (x, y));
            on_input(rc_platform::Input::MouseMotion {
                dx: x - px,
                dy: y - py,
            });
            on_input(rc_platform::Input::Cursor { x, y });
            continue;
        }
        if what == "close" {
            on_input(rc_platform::Input::Close);
            continue;
        }
        if what == "fullscreen" {
            rc_platform::render::toggle_fullscreen();
            continue;
        }
        if let Some(pos) = what.strip_prefix("tap@") {
            // A finger on the on-screen button there (the game's screen, margins included).
            let (x, y) = pos.split_once(',').unwrap_or(("0", "0"));
            let (x, y): (f32, f32) = (x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
            if let Some(b) = rc_platform::touch::hit(x, y) {
                rc_platform::touch::set_held(1 << b);
                *PAD_RELEASE.lock().expect("input") = Some(frame + 4);
            }
            continue;
        }
        // A finger of the touch screen: `finger@id,x,y` put down, `fmove@id,x,y` moved,
        // `fup@id,x,y` lifted (the game's screen, margins included; `rc_platform::touch`).
        for (prefix, phase) in [
            ("finger@", rc_platform::touch::Phase::Start),
            ("fmove@", rc_platform::touch::Phase::Move),
            ("fup@", rc_platform::touch::Phase::End),
        ] {
            if let Some(args) = what.strip_prefix(prefix) {
                let v: Vec<f32> = args.split(',').map(|a| a.parse().unwrap_or(0.0)).collect();
                if let [id, x, y] = v[..] {
                    rc_platform::touch::set_in_use(true);
                    let width = crate::ddraw::screen_size().0 as f32;
                    rc_platform::touch::finger(id as u64, phase, x, y, width);
                }
            }
        }
        if what.starts_with("finger@") || what.starts_with("fmove@") || what.starts_with("fup@") {
            continue;
        }
        if let Some(pos) = what.strip_prefix("move@") {
            let (x, y) = pos.split_once(',').unwrap_or(("0", "0"));
            let (x, y): (u32, u32) = (x.parse().unwrap_or(0), y.parse().unwrap_or(0));
            user32::post_input(user32::Msg {
                hwnd: 0x10010,
                msg: user32::WM_MOUSEMOVE,
                wparam: 0,
                lparam: (y << 16) | (x & 0xffff),
            });
            continue;
        }
        // The mouse as the window tells of it: `press@b` and `release@b` (0 left, 1 right, 2
        // middle), `wheel@n` (120 a notch, towards the screen positive), `turn@dx,dy` (a raw
        // movement; the pointer stays).
        if let Some((kind, args)) = what.split_once('@') {
            let v: Vec<i32> = args.split(',').map(|a| a.parse().unwrap_or(0)).collect();
            let event = match (kind, v[..].as_ref()) {
                ("press" | "release", &[b]) => Some(rc_platform::Input::MouseButton {
                    button: b as u8,
                    down: kind == "press",
                }),
                ("wheel", &[dz]) => Some(rc_platform::Input::Wheel { dz }),
                ("turn", &[dx, dy]) => Some(rc_platform::Input::MouseMotion { dx, dy }),
                _ => None,
            };
            if let Some(event) = event {
                on_input(event);
                continue;
            }
        }
        if let Some(pos) = what.strip_prefix("click@") {
            let (x, y) = pos.split_once(',').unwrap_or(("0", "0"));
            let (x, y): (u32, u32) = (x.parse().unwrap_or(0), y.parse().unwrap_or(0));
            let lp = (y << 16) | (x & 0xffff);
            user32::post_input(user32::Msg {
                hwnd: 0x10010,
                msg: user32::WM_MOUSEMOVE,
                wparam: 0,
                lparam: lp,
            });
            user32::post_input(user32::Msg {
                hwnd: 0x10010,
                msg: user32::WM_LBUTTONDOWN,
                wparam: 1,
                lparam: lp,
            });
            dinput::mouse_button(0, true);
            rel.push((frame + 2, 0, lp));
            continue;
        }
        let Some((scan, vk)) = scripted_key(what) else {
            continue;
        };
        dinput::key(scan, true);
        user32::post_input(user32::Msg {
            hwnd: 0x10010,
            msg: user32::WM_KEYDOWN,
            wparam: vk,
            lparam: u32::from(scan) << 16 | 1,
        });
        rel.push((frame + 2, scan, vk));
    }
}

/// [`scripted_input`] while something is shown over the game (`rc_platform::capture`): the same
/// script as the platform would report it.
fn scripted_over(script: &str, frame: u64) {
    use rc_platform::{input, pad::PadState, touch, Input};
    static LATER: std::sync::Mutex<Vec<(u64, Input)>> = std::sync::Mutex::new(Vec::new());
    let mut later = LATER.lock().expect("input");
    later.retain(|&(f, i)| {
        if f <= frame {
            input(i);
        }
        f > frame
    });
    for item in script.split_whitespace() {
        let Some((f, what)) = item.split_once(':') else {
            continue;
        };
        let (a, b) = f.split_once('-').unwrap_or((f, ""));
        let (a, b) = (a.parse::<u64>().ok(), b.parse::<u64>().ok());
        if a != Some(frame) {
            continue;
        }
        if let Some((scan, vk)) = scripted_key(what) {
            let key = |down| Input::Key { scan, vk, down };
            input(key(true));
            later.push((b.unwrap_or(frame + 2), key(false)));
            continue;
        }
        if what == "close" {
            input(Input::Close);
            continue;
        }
        if let Some(buttons) = what.strip_prefix("pad-").and_then(pad_button) {
            let state = |buttons| {
                Input::Pad(PadState {
                    buttons,
                    ..PadState::NONE
                })
            };
            input(state(buttons));
            later.push((b.unwrap_or(frame + 4), state(0)));
            continue;
        }
        let Some((kind, args)) = what.split_once('@') else {
            continue;
        };
        if kind == "pad" {
            input(Input::Pad(scripted_pad(args)));
            continue;
        }
        let v: Vec<f32> = args.split(',').map(|a| a.parse().unwrap_or(0.0)).collect();
        let button = |down| Input::MouseButton {
            button: if kind == "click" { 0 } else { v[0] as u8 },
            down,
        };
        let phase = match kind {
            "finger" => Some(touch::Phase::Start),
            "fmove" => Some(touch::Phase::Move),
            "fup" => Some(touch::Phase::End),
            _ => None,
        };
        match (kind, &v[..]) {
            ("finger" | "fmove" | "fup", &[id, x, y]) => {
                touch::set_in_use(true);
                touch::finger(id as u64, phase.expect("a finger's"), x, y, 0.0);
            }
            ("wheel", &[dz]) => input(Input::Scroll {
                dx: 0.0,
                dy: -dz / 120.0,
                zoom: false,
            }),
            ("press" | "release", _) => input(button(kind == "press")),
            ("point" | "move" | "click", &[x, y]) => {
                let (x, y) = (x as i32, y as i32);
                input(Input::Cursor { x, y });
                if kind == "click" {
                    input(button(true));
                    later.push((frame + 2, button(false)));
                }
            }
            _ => {}
        }
    }
}

/// A scripted gamepad's state, what is behind `pad@`.
fn scripted_pad(state: &str) -> rc_platform::pad::PadState {
    let (names, axes) = state.split_once(',').unwrap_or((state, ""));
    let buttons = names
        .split('+')
        .filter_map(pad_button)
        .fold(0, |a, b| a | b);
    let mut v = axes.split(',').map(|a| a.parse::<f32>().unwrap_or(0.0));
    let mut next = || v.next().unwrap_or(0.0);
    let [x, y, rx, ry, l, r]: [f32; 6] = std::array::from_fn(|_| next());
    rc_platform::pad::PadState::new(buttons, (x, y), (rx, ry), (l, r))
}

/// A scripted key's DirectInput scan code and virtual key.
fn scripted_key(what: &str) -> Option<(u8, u32)> {
    Some(match what {
        "esc" => (0x01, 0x1b),
        "enter" => (0x1c, 0x0d),
        "space" => (0x39, 0x20),
        "ctrl" => (0x1d, 0x11),
        "z" => (0x2c, 0x5a),
        "x" => (0x2d, 0x58),
        "up" => (0xc8, 0x26),
        "down" => (0xd0, 0x28),
        "left" => (0xcb, 0x25),
        "right" => (0xcd, 0x27),
        "pageup" => (0xc9, 0x21),
        "pagedown" => (0xd1, 0x22),
        "home" => (0xc7, 0x24),
        "end" => (0xcf, 0x23),
        "plus" => (0x4e, 0x6b),
        "minus" => (0x4a, 0x6d),
        "m" => (0x32, 0x4d),
        "i" => (0x17, 0x49),
        "tab" => (0x0f, 0x09),
        "f11" => (0x57, 0x7a),
        "f12" => (0x58, 0x7b),
        "alt" => (0x38, 0x12),
        "s" => (0x1f, 0x53),
        "q" => (0x10, 0x51),
        "shift" => (0x2a, 0x10),
        "backspace" => (0x0e, 0x08),
        // F1 to F10 (scan codes 0x3b..0x44), the digits 0 to 9, the letters A to Z.
        k if k.len() >= 2
            && k.starts_with('f')
            && k[1..].parse::<u8>().is_ok_and(|n| (1..=10).contains(&n)) =>
        {
            let n: u8 = k[1..].parse().ok()?;
            (0x3a + n, 0x6f + u32::from(n))
        }
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_digit() => {
            let d = k.as_bytes()[0] - b'0';
            (if d == 0 { 0x0b } else { 0x01 + d }, u32::from(b'0' + d))
        }
        k if k.len() == 1 && k.as_bytes()[0].is_ascii_lowercase() => {
            const SCAN: &[u8; 26] = b"\x1e\x30\x2e\x20\x12\x21\x22\x23\x17\x24\x25\x26\x32\x31\x18\x19\x10\x13\x1f\x14\x16\x2f\x11\x2d\x15\x2c";
            let i = k.as_bytes()[0] - b'a';
            (SCAN[usize::from(i)], u32::from(b'A' + i))
        }
        _ => return None,
    })
}

/// While something over the game has nothing new to show: the page's input comes in (in a browser)
/// and the other guest threads get their turn, for a few milliseconds.
pub fn idle(c: &mut Cpu) {
    if cfg!(target_family = "wasm") {
        rc_runtime::host::frame_yield();
    } else {
        rc_runtime::host::sleep_ms(4);
    }
    yield_point(c);
}

/// Where a guest thread may give way to another (`Sleep`, waits, the message loop).
pub(crate) fn yield_point(c: &mut Cpu) {
    mci::pump(c.mem());
    profile::time(profile::Section::Yield, || {
        rc_runtime::threads::yield_now();
    });
}

/// The same in a loop that waits for what another guest thread does.
pub(crate) fn yield_waiting(c: &mut Cpu) {
    mci::pump(c.mem());
    profile::time(profile::Section::Yield, rc_runtime::threads::yield_waiting);
}
