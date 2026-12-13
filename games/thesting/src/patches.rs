// SPDX-License-Identifier: MIT
//! The project's changes to the game: hooks and points at guest addresses, listed in `game.toml`
//! (`[binary.patch]`) and installed here into the dispatcher. Also compiled into the browser
//! player.
//!
//! The video options: the game's three switches (shadow maps, mipmaps, high-resolution
//! textures) are always on (their registry values are fixed), and its page shows one switch of
//! ours instead, "Widescreen" in the release's language, kept in our settings file. The first
//! switch's line and box are ours; the other two and the note under them are hidden.
//!
//! Widescreen (`rc_platform::render::set_widescreen`, at once when the page is applied): the
//! game has Direct3D transform its world, so the shared margins do it all; the world runs on
//! into them, the interface and videos stay 4:3 (docs/PLAN.md, decision log). The game cuts its
//! pointer to the 4:3 screen: on a margin it is drawn there by us.
//!
//! With a window (or a page) the pointer is a hardware cursor instead (`pointer`): the game's
//! picture of it becomes the system's mouse cursor, and the game's blit of it is left out.

use rc_hle::config;
use rc_runtime::cpu::{EAX, ECX, ESI};
use rc_runtime::dispatch::{call_guest, call_original, hook, on_point};
use rc_runtime::imports::ret_cdecl;
use rc_runtime::mem::Mem;
use rc_runtime::Cpu;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

/// Our section of the settings (`config.json` in the user directory, `rc_hle::config`; the game's
/// own settings are its section `registry`): `renderer` ("auto" or "opengl", the window's
/// graphics) and the switches.
pub const GRAPHICS: &str = "graphics";
pub const RENDERER: &str = "renderer";
const WIDESCREEN: &str = "widescreen";

/// Our settings before `config.json`, a line each (`widescreen=1`).
const OLD_SETTINGS: &str = "TheStingRecomp.cfg";

/// Opens the settings of the user directory `dir`; the first time with the ones kept before.
pub fn open_settings(dir: &std::path::Path) {
    if config::open(dir) {
        return;
    }
    let old = rc_runtime::host::read_to_string(&dir.join(OLD_SETTINGS));
    for (k, v) in old
        .iter()
        .flat_map(|t| t.lines())
        .filter_map(|l| l.split_once('='))
    {
        match (k.trim(), v.trim()) {
            (RENDERER, v) => config::set(GRAPHICS, RENDERER, v),
            (WIDESCREEN, v) => config::set(GRAPHICS, WIDESCREEN, v == "1"),
            _ => {}
        }
    }
    config::save();
}

/// Where a build keeps what we change. In the options menu's video page, element ids are dwords
/// of the menu object (an index into its element array at `+0x48`); an element is visible while
/// its byte `+0x10` is set, and the page shows and hides the ones whose mask (`+0x0c`) has its
/// bit; a switch's state is the dword `+0x28`.
struct Build {
    /// The executable's link time (its PE header's), which tells the builds apart.
    stamp: u32,
    /// The menu's frame (a virtual function, `this` in ecx): loads and applies the pages.
    frame: u32,
    /// Where the page's builder has the first switch's text (eax) and makes its line.
    label: u32,
    /// After the frame set the three switches from the game's settings (`this` in esi).
    load_done: u32,
    /// Before the frame writes the three switches to the game's settings (`this` in esi).
    apply: u32,
    /// The three switches' lines, the note under them, the three switches' boxes.
    lines: [u32; 3],
    note: u32,
    boxes: [u32; 3],
    /// The game's sprite blit onto the screen, cut to the screen (its pointer, the bar's
    /// pictures): cdecl `(surface, x, y, source x, source y, width, height)`.
    sprite: u32,
    /// The global with the surface it draws onto (the screen's back buffer).
    screen: u32,
}

/// The builds (docs/TARGETS.md): German V1.0d, French V2.0j (also English and Spanish),
/// Hungarian V2.0h, Polish V2.0f, Russian.
const BUILDS: [Build; 5] = [
    Build {
        stamp: 0x3ab4_afc2,
        frame: 0x44e440,
        label: 0x44cae8,
        load_done: 0x44e77b,
        apply: 0x44ecb2,
        lines: [0xd0, 0xdc, 0xe8],
        note: 0xd8,
        boxes: [0xd4, 0xe0, 0xec],
        sprite: 0x49f010,
        screen: 0x579a90,
    },
    Build {
        stamp: 0x3b86_76b4,
        frame: 0x44f820,
        label: 0x44ded1,
        load_done: 0x44fba8,
        apply: 0x4500d0,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        sprite: 0x4a2f20,
        screen: 0x57f288,
    },
    Build {
        stamp: 0x3b9e_23e8,
        frame: 0x44f7f0,
        label: 0x44dea1,
        load_done: 0x44fb78,
        apply: 0x4500a0,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        sprite: 0x4a2e80,
        screen: 0x57f288,
    },
    Build {
        stamp: 0x3b5c_4e60,
        frame: 0x44f8a0,
        label: 0x44df51,
        load_done: 0x44fc28,
        apply: 0x450150,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        sprite: 0x4a2f60,
        screen: 0x57f138,
    },
    Build {
        stamp: 0x3b6e_87b3,
        frame: 0x44f8a0,
        label: 0x44df51,
        load_done: 0x44fc28,
        apply: 0x450150,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        sprite: 0x4a2fb0,
        screen: 0x57f298,
    },
];

/// "Widescreen" in each release's language, in its code page (Russian: Windows-1251).
const LABELS: [(&str, &[u8]); 7] = [
    ("de", b"Breitbild"),
    ("en", b"Widescreen"),
    ("fr", b"\xc9cran large"),
    ("es", b"Pantalla panor\xe1mica"),
    ("pl", b"Panoramiczny"),
    ("hu", b"Sz\xe9lesv\xe1szn\xfa"),
    ("ru", b"\xd8\xe8\xf0\xee\xea\xe8\xe9 \xfd\xea\xf0\xe0\xed"),
];

/// The game's switches that stay on: its registry values under `...\Settings`.
const ALWAYS_ON: [&str; 3] = ["SHADOWMAPS", "MIPMAP", "HIGHRESTEXTURES"];

static BUILD: OnceLock<&'static Build> = OnceLock::new();
static ON: AtomicBool = AtomicBool::new(false);
/// The frame wrote the switches (all on): its first box shows ours again after it.
static APPLIED: AtomicBool = AtomicBool::new(false);
/// Our switch's text in guest memory (0: not yet).
static LABEL: AtomicU32 = AtomicU32::new(0);
/// Two rectangles in guest memory for the sprite blit (0: not yet).
static RECTS: AtomicU32 = AtomicU32::new(0);

/// Whether our widescreen switch is on.
pub fn widescreen() -> bool {
    ON.load(Ordering::Relaxed)
}

fn build() -> &'static Build {
    BUILD.get().expect("hooks only installed for a known build")
}

/// The PE header's link time of an executable.
fn stamp(exe: &[u8]) -> Option<u32> {
    let at = |o: usize| Some(u32::from_le_bytes(exe.get(o..o + 4)?.try_into().ok()?));
    at(at(0x3c)? as usize + 8)
}

fn load_settings() {
    ON.store(config::flag(GRAPHICS, WIDESCREEN, true), Ordering::Relaxed);
}

/// Our switches into the settings.
fn save_settings() {
    config::set(GRAPHICS, WIDESCREEN, widescreen());
    config::save();
}

/// The release's language (`recomp-variant.txt` in the install: `cd-de`, ...).
fn language() -> String {
    let dir = rc_runtime::vfs::get().game_dir;
    let v = rc_runtime::host::read_to_string(&dir.join("recomp-variant.txt")).unwrap_or_default();
    v.trim().rsplit('-').next().unwrap_or("en").to_string()
}

/// Whether a registry key is the game's settings (`...\DerClou!2\Settings`, another name in
/// each release).
fn is_settings(key: &str) -> bool {
    key.starts_with("HKCU\\SOFTWARE\\NEOSOFTWARE\\") && key.ends_with("\\SETTINGS")
}

/// The registry values the game may not change (rc_hle::advapi32::set_fixed).
fn fixed(key: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    (is_settings(key) && ALWAYS_ON.contains(&name)).then(|| (4, 1u32.to_le_bytes().to_vec()))
}

/// The game's settings as they are until the player changes them: the view distance at its
/// farthest ("very far": the fog's begin and end, text), where the game has it near.
fn default(key: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let text = match name {
        _ if !is_settings(key) => return None,
        "FOGSTART" => "3.000000",
        "FOGEND" => "8.500000",
        _ => return None,
    };
    Some((1, [text.as_bytes(), b"\0"].concat()))
}

/// The element a menu's id field `off` names, if the menu has made it.
fn element(m: Mem, this: u32, off: u32) -> Option<u32> {
    let list = m.ld32(this + 0x48);
    let id = m.ld32(this + off);
    if list == 0 || id == 0 || id >= m.ld32(list - 0x10) {
        return None;
    }
    Some(m.ld32(list + 4 * id)).filter(|&e| e != 0)
}

/// The menu's frame: after it, the game's other two switches and their note stay hidden (the
/// page shows its elements anew when it opens), and after it wrote the switches, the first box
/// is ours again.
fn frame(c: &mut Cpu) {
    let (m, this) = (c.mem(), c.r[ECX]);
    let w = build();
    call_original(c, w.frame);
    for off in [w.lines[1], w.lines[2], w.note, w.boxes[1], w.boxes[2]] {
        if let Some(e) = element(m, this, off) {
            m.st32(e + 0x0c, 0);
            m.st8(e + 0x10, 0);
        }
    }
    if APPLIED.swap(false, Ordering::Relaxed) {
        if let Some(e) = element(m, this, w.boxes[0]) {
            m.st32(e + 0x28, u32::from(widescreen()));
        }
    }
}

/// The first switch's line gets our text.
fn label(c: &mut Cpu) {
    let m = c.mem();
    let mut at = LABEL.load(Ordering::Relaxed);
    if at == 0 {
        let lang = language();
        let text = LABELS
            .iter()
            .find(|(l, _)| *l == lang)
            .map_or(LABELS[1].1, |(_, t)| *t);
        at = rc_runtime::vm::heap_alloc(m, text.len() as u32 + 1, true);
        m.write(at, text);
        LABEL.store(at, Ordering::Relaxed);
    }
    c.r[EAX] = at;
}

/// The page opened: its first box shows our switch, not the game's shadow maps.
fn load_done(c: &mut Cpu) {
    let m = c.mem();
    if let Some(e) = element(m, c.r[ESI], build().boxes[0]) {
        m.st32(e + 0x28, u32::from(widescreen()));
    }
}

/// The page is applied: our switch from the first box, and the game's three all on.
fn apply(c: &mut Cpu) {
    let (m, this, w) = (c.mem(), c.r[ESI], build());
    if let Some(e) = element(m, this, w.boxes[0]) {
        let on = m.ld32(e + 0x28) != 0;
        if on != widescreen() {
            ON.store(on, Ordering::Relaxed);
            rc_platform::render::set_widescreen(on);
            save_settings();
        }
    }
    for off in w.boxes {
        if let Some(e) = element(m, this, off) {
            m.st32(e + 0x28, 1);
        }
    }
    APPLIED.store(true, Ordering::Relaxed);
}

// --- The mouse pointer as a hardware cursor ---------------------------------------------------

/// The largest pointer (the game's is 17 by 19 pixels).
const POINTER_MAX: u32 = 64;

/// A sprite that may be the pointer: its picture, where the mouse was when it was drawn there, and
/// whether it is the pointer.
struct Pointer {
    image: rc_platform::cursor::Image,
    at: (i32, i32),
    known: bool,
}

static POINTER: Mutex<Option<Pointer>> = Mutex::new(None);

/// Whether a sprite with this picture, drawn whole at `at`, is the pointer. The game has one
/// picture of it, drawn last in a frame with its tip (the top left corner) at the mouse, through
/// the blit that draws the interface's pictures too. No build's address is needed to tell it from
/// them: it is the picture that was drawn right at the mouse in two different places.
fn is_pointer(
    known: &mut Option<Pointer>,
    image: &rc_platform::cursor::Image,
    at: (i32, i32),
    mouse: (i32, i32),
) -> bool {
    match known {
        Some(p) if p.image == *image => {
            p.known |= at == mouse && at != p.at;
            p.known
        }
        Some(p) if p.known => false,
        _ => {
            if at == mouse {
                *known = Some(Pointer {
                    image: image.clone(),
                    at,
                    known: false,
                });
            }
            false
        }
    }
}

/// The sprite blit's pointer taken as the hardware cursor, if this is it (`a`: the blit's
/// arguments). While the game draws none (videos, looking around) there is no cursor either.
fn pointer(m: Mem, a: &[i32; 7]) -> bool {
    if !rc_platform::cursor::enabled() || a[3] != 0 || a[4] != 0 {
        return false;
    }
    let Some(s) = rc_hle::ddraw::info(m, a[0] as u32) else {
        return false;
    };
    let whole = a[5] >= s.width as i32 && a[6] >= s.height as i32;
    if !whole || s.width.max(s.height) > POINTER_MAX {
        return false;
    }
    let image = rc_platform::cursor::Image {
        width: s.width,
        height: s.height,
        hotspot: (0, 0),
        rgba: rc_hle::ddraw::keyed_rgba8(m, &s),
        scale: 1,
    };
    let mut known = POINTER.lock().expect("pointer");
    let yes = is_pointer(&mut known, &image, (a[1], a[2]), rc_hle::user32::cursor());
    // None while the middle button holds the hero's view.
    if yes && !rc_hle::dinput::mouse_button_down(2) {
        rc_platform::cursor::show(image);
    }
    yes
}

/// The game's sprite blit: the pointer becomes the hardware cursor; one that reaches past the 4:3 area onto a margin is cut to the wide
/// screen, not the game's (the pointer over the world there); any other is the game's own.
fn sprite(c: &mut Cpu) {
    let (m, b) = (c.mem(), build());
    let dst = m.ld32(b.screen);
    let a: [i32; 7] = std::array::from_fn(|i| c.arg(i as u32) as i32);
    if pointer(m, &a) {
        return ret_cdecl(c, 0);
    }
    let src = a[0] as u32;
    let ox = rc_hle::ddraw::margin_of(m, dst) as i32;
    let sizes = rc_hle::ddraw::surface_of(m, src).zip(rc_hle::ddraw::surface_of(m, dst));
    let Some(((_, sw, sh, _, _), (_, dw, dh, _, _))) = sizes.filter(|_| ox > 0) else {
        return call_original(c, b.sprite);
    };
    let sw = (sw - 2 * rc_hle::ddraw::margin_of(m, src)) as i32;
    let (sh, gw, gh) = (sh as i32, dw as i32 - 2 * ox, dh as i32);
    // The source's part, as the game cuts it.
    let (mut sx, mut sy) = (a[3].clamp(0, sw - 1), a[4].clamp(0, sh - 1));
    let (mut w, mut h) = (a[5].min(sw - sx), a[6].min(sh - sy));
    let (mut x, mut y) = (a[1], a[2]);
    if x >= 0 && x + w <= gw {
        return call_original(c, b.sprite);
    }
    if x < -ox {
        (sx, w, x) = (sx - ox - x, w + ox + x, -ox);
    }
    w = w.min(gw + ox - x);
    if y < 0 {
        (sy, h, y) = (sy - y, h + y, 0);
    }
    h = h.min(gh - y);
    if w > 0 && h > 0 {
        let mut r = RECTS.load(Ordering::Relaxed);
        if r == 0 {
            r = rc_runtime::vm::heap_alloc(m, 32, true);
            RECTS.store(r, Ordering::Relaxed);
        }
        for (i, v) in [x, y, x + w, y + h, sx, sy, sx + w, sy + h]
            .into_iter()
            .enumerate()
        {
            m.st32(r + 4 * i as u32, v as u32);
        }
        // IDirectDrawSurface7::Blt with the source's colour key, waiting.
        let blt = m.ld32(m.ld32(dst) + 0x14);
        call_guest(c, blt, &[dst, r, src, r + 16, 0x0100_8000, 0]);
    }
    ret_cdecl(c, 0);
}

/// Installs the hooks for the executable `exe`. Called once before the game's entry point runs.
pub fn register(exe: &[u8]) {
    load_settings();
    rc_platform::render::set_widescreen(widescreen());
    // The still picture of the world behind the menu is such a copy.
    rc_hle::ddraw::set_wide_copies(true);
    rc_hle::advapi32::set_fixed(fixed);
    rc_hle::advapi32::set_defaults(default);
    let Some(w) = stamp(exe).and_then(|s| BUILDS.iter().find(|w| w.stamp == s)) else {
        return;
    };
    BUILD.get_or_init(|| w);
    hook(w.frame, frame);
    on_point(w.label, label);
    on_point(w.load_done, load_done);
    on_point(w.apply, apply);
    hook(w.sprite, sprite);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(v: u8) -> rc_platform::cursor::Image {
        rc_platform::cursor::Image {
            width: 1,
            height: 1,
            hotspot: (0, 0),
            rgba: vec![v; 4],
            scale: 1,
        }
    }

    #[test]
    fn the_pointer_is_what_follows_the_mouse() {
        let (arrow, button) = (picture(1), picture(2));
        let mut p = None;
        // A picture of the interface under the mouse by chance, and again: it does not move.
        assert!(!is_pointer(&mut p, &button, (5, 5), (5, 5)));
        assert!(!is_pointer(&mut p, &button, (5, 5), (5, 5)));
        // The pointer, at rest and then elsewhere.
        assert!(!is_pointer(&mut p, &arrow, (5, 5), (5, 5)));
        assert!(!is_pointer(&mut p, &arrow, (5, 5), (5, 5)));
        assert!(is_pointer(&mut p, &arrow, (9, 7), (9, 7)));
        // From then on wherever it is (the mouse has moved on since the game asked).
        assert!(is_pointer(&mut p, &arrow, (9, 7), (12, 8)));
        assert!(!is_pointer(&mut p, &button, (12, 8), (12, 8)));
        assert!(is_pointer(&mut p, &arrow, (12, 8), (12, 8)));
    }
}
