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
//! into them, the interface and videos stay 4:3 (docs/PLAN.md, decision log).

use rc_runtime::cpu::{EAX, ECX, ESI};
use rc_runtime::dispatch::{call_original, hook, on_point};
use rc_runtime::mem::Mem;
use rc_runtime::Cpu;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::OnceLock;

/// The program's own settings file in the user directory (the window's renderer, the switches
/// of ours). The game keeps its own settings in the registry.
pub const SETTINGS: &str = "TheStingRecomp.cfg";

/// The settings' line that picks the window's graphics (`renderer=auto` or `renderer=opengl`).
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub const RENDERER: &str = "renderer";

/// The settings' line of our widescreen switch (`widescreen=0` or `1`).
pub const WIDESCREEN: &str = "widescreen";

/// Where a build keeps its options menu's video page. Element ids are dwords of the menu object
/// (an index into its element array at `+0x48`); an element is visible while its byte `+0x10`
/// is set, and the page shows and hides the ones whose mask (`+0x0c`) has its bit; a switch's
/// state is the dword `+0x28`.
struct Menu {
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
}

/// The builds (docs/TARGETS.md): German V1.0d, French V2.0j (also English and Spanish),
/// Hungarian V2.0h, Polish V2.0f, Russian.
const MENUS: [Menu; 5] = [
    Menu {
        stamp: 0x3ab4_afc2,
        frame: 0x44e440,
        label: 0x44cae8,
        load_done: 0x44e77b,
        apply: 0x44ecb2,
        lines: [0xd0, 0xdc, 0xe8],
        note: 0xd8,
        boxes: [0xd4, 0xe0, 0xec],
    },
    Menu {
        stamp: 0x3b86_76b4,
        frame: 0x44f820,
        label: 0x44ded1,
        load_done: 0x44fba8,
        apply: 0x4500d0,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
    },
    Menu {
        stamp: 0x3b9e_23e8,
        frame: 0x44f7f0,
        label: 0x44dea1,
        load_done: 0x44fb78,
        apply: 0x4500a0,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
    },
    Menu {
        stamp: 0x3b5c_4e60,
        frame: 0x44f8a0,
        label: 0x44df51,
        load_done: 0x44fc28,
        apply: 0x450150,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
    },
    Menu {
        stamp: 0x3b6e_87b3,
        frame: 0x44f8a0,
        label: 0x44df51,
        load_done: 0x44fc28,
        apply: 0x450150,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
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

static MENU: OnceLock<&'static Menu> = OnceLock::new();
static ON: AtomicBool = AtomicBool::new(false);
/// The frame wrote the switches (all on): its first box shows ours again after it.
static APPLIED: AtomicBool = AtomicBool::new(false);
/// Our switch's text in guest memory (0: not yet).
static LABEL: AtomicU32 = AtomicU32::new(0);

/// Whether our widescreen switch is on.
pub fn widescreen() -> bool {
    ON.load(Ordering::Relaxed)
}

fn menu() -> &'static Menu {
    MENU.get().expect("hooks only installed with a menu")
}

/// The PE header's link time of an executable.
fn stamp(exe: &[u8]) -> Option<u32> {
    let at = |o: usize| Some(u32::from_le_bytes(exe.get(o..o + 4)?.try_into().ok()?));
    at(at(0x3c)? as usize + 8)
}

fn settings_path() -> Option<std::path::PathBuf> {
    rc_runtime::vfs::get().user_dir.map(|d| d.join(SETTINGS))
}

fn load_settings() {
    let text = settings_path().and_then(|p| rc_runtime::host::read_to_string(&p));
    for line in text.unwrap_or_default().lines() {
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == WIDESCREEN {
                ON.store(v.trim() == "1", Ordering::Relaxed);
            }
        }
    }
}

/// Writes our switch into the settings file, keeping its other lines.
fn save_settings() {
    let Some(p) = settings_path() else {
        return;
    };
    let old = rc_runtime::host::read_to_string(&p).unwrap_or_default();
    let mut text: String = old
        .lines()
        .filter(|l| {
            l.split_once('=')
                .is_none_or(|(k, _)| k.trim() != WIDESCREEN)
        })
        .map(|l| format!("{l}\n"))
        .collect();
    text += &format!("{WIDESCREEN}={}\n", u8::from(widescreen()));
    if let Some(dir) = p.parent() {
        rc_runtime::host::create_dir_all(dir);
    }
    rc_runtime::host::write(&p, text.as_bytes());
}

/// The release's language (`recomp-variant.txt` in the install: `cd-de`, ...).
fn language() -> String {
    let dir = rc_runtime::vfs::get().game_dir;
    let v = rc_runtime::host::read_to_string(&dir.join("recomp-variant.txt")).unwrap_or_default();
    v.trim().rsplit('-').next().unwrap_or("en").to_string()
}

/// The registry values the game may not change (rc_hle::advapi32::set_fixed).
fn fixed(key: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let ours = key.starts_with("HKCU\\SOFTWARE\\NEOSOFTWARE\\") && key.ends_with("\\SETTINGS");
    (ours && ALWAYS_ON.contains(&name)).then(|| (4, 1u32.to_le_bytes().to_vec()))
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
    let w = menu();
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
    if let Some(e) = element(m, c.r[ESI], menu().boxes[0]) {
        m.st32(e + 0x28, u32::from(widescreen()));
    }
}

/// The page is applied: our switch from the first box, and the game's three all on.
fn apply(c: &mut Cpu) {
    let (m, this, w) = (c.mem(), c.r[ESI], menu());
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

/// Installs the hooks for the executable `exe`. Called once before the game's entry point runs.
pub fn register(exe: &[u8]) {
    load_settings();
    rc_platform::render::set_widescreen(widescreen());
    // The still picture of the world behind the menu is such a copy.
    rc_hle::ddraw::set_wide_copies(true);
    rc_hle::advapi32::set_fixed(fixed);
    let Some(w) = stamp(exe).and_then(|s| MENUS.iter().find(|w| w.stamp == s)) else {
        return;
    };
    MENU.get_or_init(|| w);
    hook(w.frame, frame);
    on_point(w.label, label);
    on_point(w.load_done, load_done);
    on_point(w.apply, apply);
}
