// SPDX-License-Identifier: MIT
//! The project's changes to the game: hooks and points at guest addresses, listed in `game.toml`
//! (`[binary.patch]`) and installed here into the dispatcher. Also compiled into the browser
//! player.
//!
//! The video options: the game's three switches (shadow maps, mipmaps, high-resolution
//! textures) are always on (their registry values are fixed), and its page shows three of ours
//! in their places, in the release's language and kept in our settings: widescreen, antialiasing
//! and anisotropic filtering. The note under them is hidden.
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
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

/// Our section of the settings (`config.json` in the user directory, `rc_hle::config`; the game's
/// own settings are its section `registry`): `renderer` ("auto" or "opengl", the window's
/// graphics) and the switches.
pub const GRAPHICS: &str = "graphics";
pub const RENDERER: &str = "renderer";
const WIDESCREEN: &str = "widescreen";
const ANTIALIASING: &str = "antialiasing";
const ANISOTROPIC: &str = "anisotropic";

/// Our switches, in the page's order: the setting, how it is told, and its line's text.
struct Switch {
    setting: &'static str,
    set: fn(bool),
    get: fn() -> bool,
    labels: &'static Labels,
}

const SWITCHES: [Switch; 3] = [
    Switch {
        setting: WIDESCREEN,
        set: rc_platform::render::set_widescreen,
        get: rc_platform::render::widescreen,
        labels: &WIDESCREEN_LABELS,
    },
    Switch {
        setting: ANTIALIASING,
        set: rc_platform::render::set_antialias,
        get: rc_platform::render::antialias,
        labels: &ANTIALIASING_LABELS,
    },
    Switch {
        setting: ANISOTROPIC,
        set: rc_platform::render::set_anisotropic,
        get: rc_platform::render::anisotropic,
        labels: &ANISOTROPIC_LABELS,
    },
];
/// "native" (the window's size) or one of `RESOLUTIONS` ("1280x960").
const RESOLUTION: &str = "resolution";
const NATIVE: &str = "native";

/// The resolutions the game's slider offers, before the native one. The game has its own
/// interface grow with them.
const RESOLUTIONS: [(u32, u32); 6] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 960),
    (1440, 1080),
    (1600, 1200),
];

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

/// A text in each release's language, in its code page (Russian: Windows-1251).
type Labels = [(&'static str, &'static [u8]); 7];

const ANTIALIASING_LABELS: Labels = [
    ("de", b"Antialiasing"),
    ("en", b"Antialiasing"),
    ("fr", b"Anticr\xe9nelage"),
    ("es", b"Antialiasing"),
    ("pl", b"Antyaliasing"),
    ("hu", b"\xc9lsim\xedt\xe1s"),
    ("ru", b"\xd1\xe3\xeb\xe0\xe6\xe8\xe2\xe0\xed\xe8\xe5"),
];

const ANISOTROPIC_LABELS: Labels = [
    ("de", b"Anisotrope Filterung"),
    ("en", b"Anisotropic filtering"),
    ("fr", b"Filtrage anisotrope"),
    ("es", b"Filtrado anisotr\xf3pico"),
    ("pl", b"Filtrowanie anizotropowe"),
    ("hu", b"Anizotr\xf3p sz\xfbr\xe9s"),
    (
        "ru",
        b"\xc0\xed\xe8\xe7\xee\xf2\xf0\xee\xef\xed\xe0\xff \xf4\xe8\xeb\xfc\xf2\xf0\xe0\xf6\xe8\xff",
    ),
];

const WIDESCREEN_LABELS: Labels = [
    ("de", b"Breitbild"),
    ("en", b"Widescreen"),
    ("fr", b"\xc9cran large"),
    ("es", b"Pantalla panor\xe1mica"),
    ("pl", b"Panoramiczny"),
    ("hu", b"Sz\xe9lesv\xe1szn\xfa"),
    ("ru", b"\xd8\xe8\xf0\xee\xea\xe8\xe9 \xfd\xea\xf0\xe0\xed"),
];

/// The native resolution's name in the slider, in each release's language (at most as long as
/// "640x480", whose place it takes).
const NATIVE_LABELS: Labels = [
    ("de", b"Nativ"),
    ("en", b"Native"),
    ("fr", b"Native"),
    ("es", b"Nativa"),
    ("pl", b"Natywna"),
    ("hu", b"Nat\xedv"),
    ("ru", b"\xd0\xee\xe4\xed\xe0\xff"),
];

/// The game's switches that stay on: its registry values under `...\Settings`.
const ALWAYS_ON: [&str; 3] = ["SHADOWMAPS", "MIPMAP", "HIGHRESTEXTURES"];

static BUILD: OnceLock<&'static Build> = OnceLock::new();
/// The frame wrote the switches (all on): its first box shows ours again after it.
static APPLIED: AtomicBool = AtomicBool::new(false);
/// The second and third switch have our texts (else they stay hidden).
static NAMED: AtomicBool = AtomicBool::new(false);
/// Two rectangles in guest memory for the sprite blit (0: not yet).
static RECTS: AtomicU32 = AtomicU32::new(0);

fn build() -> &'static Build {
    BUILD.get().expect("hooks only installed for a known build")
}

/// The PE header's link time of an executable.
fn stamp(exe: &[u8]) -> Option<u32> {
    let at = |o: usize| Some(u32::from_le_bytes(exe.get(o..o + 4)?.try_into().ok()?));
    at(at(0x3c)? as usize + 8)
}

fn load_settings() {
    for s in &SWITCHES {
        (s.set)(config::flag(GRAPHICS, s.setting, true));
    }
}

/// Our switches into the settings.
fn save_settings() {
    for s in &SWITCHES {
        config::set(GRAPHICS, s.setting, (s.get)());
    }
    config::save();
}

/// The release's language (`recomp-variant.txt` in the install: `cd-de`, ...).
fn language() -> String {
    let dir = rc_runtime::vfs::get().game_dir;
    let v = rc_runtime::host::read_to_string(&dir.join("recomp-variant.txt")).unwrap_or_default();
    v.trim().rsplit('-').next().unwrap_or("en").to_string()
}

/// The text of `labels` in the release's language (English otherwise, the second).
fn in_language(labels: &Labels) -> &'static [u8] {
    static LANGUAGE: OnceLock<String> = OnceLock::new();
    let lang = LANGUAGE.get_or_init(language);
    let found = labels.iter().find(|(l, _)| l == lang);
    found.unwrap_or(&labels[1]).1
}

/// Whether a registry key is the game's settings (`...\DerClou!2\Settings`, another name in
/// each release).
fn is_settings(key: &str) -> bool {
    key.starts_with("HKCU\\SOFTWARE\\NEOSOFTWARE\\") && key.ends_with("\\SETTINGS")
}

/// The registry values the game may not change (rc_hle::advapi32::set_fixed), and its
/// resolution, which is ours.
fn fixed(key: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let number = |v: u32| Some((4, v.to_le_bytes().to_vec()));
    match name {
        "MAINWND-W" if is_settings(key) => return number(resolution().0),
        "MAINWND-H" if is_settings(key) => return number(resolution().1),
        _ => {}
    }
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

// --- The resolution -------------------------------------------------------------------------------

/// What the native resolution is in this run (the game asks for the modes once, at its start),
/// width << 32 | height.
static NATIVE_MODE: AtomicU64 = AtomicU64::new(0);
/// The menu's frame runs: a mode set now is the player's choice.
static IN_MENU: AtomicBool = AtomicBool::new(false);

/// The largest 4:3 screen in the window: the game's screen there, widescreen's margins beside
/// it. No larger than the largest of the others: from there on the renderer alone draws finer
/// (`render::set_resolution`), as it does when the window grows later.
fn native_mode() -> (u32, u32) {
    let v = NATIVE_MODE.load(Ordering::Relaxed);
    if v != 0 {
        return ((v >> 32) as u32, v as u32);
    }
    let (w, h) = rc_platform::window::size();
    let third = (h / 3).min(w / 4).clamp(160, 400);
    let (w, h) = (4 * third, 3 * third);
    NATIVE_MODE.store(u64::from(w) << 32 | u64::from(h), Ordering::Relaxed);
    (w, h)
}

/// The resolution chosen: `None` for the native one.
fn chosen() -> Option<(u32, u32)> {
    let v = config::get(GRAPHICS, RESOLUTION)?;
    let (w, h) = v.as_str()?.split_once('x')?;
    let mode = (w.parse().ok()?, h.parse().ok()?);
    RESOLUTIONS.contains(&mode).then_some(mode)
}

fn resolution() -> (u32, u32) {
    chosen().unwrap_or_else(native_mode)
}

/// The modes the game finds: ours, and the native one last (in place of one of the same size).
fn modes() -> Vec<(u32, u32)> {
    let native = native_mode();
    let mut v = RESOLUTIONS.to_vec();
    v.retain(|&m| m != native);
    v.push(native);
    v
}

/// The game set a mode: from its menu, the player's choice. The native one is drawn as large as
/// the window is, whatever it becomes; the others as they are.
fn mode_set(w: u32, h: u32) {
    let native = (w, h) == native_mode();
    if IN_MENU.load(Ordering::Relaxed) {
        let name = if native {
            NATIVE.to_string()
        } else {
            format!("{w}x{h}")
        };
        config::set(GRAPHICS, RESOLUTION, name);
        config::save();
    }
    let level = if native {
        rc_platform::render::RESOLUTIONS - 1
    } else {
        0
    };
    rc_platform::render::set_resolution(level);
}

/// The menu's list of the resolutions' names gets ours for the native one. It is an array of the
/// game's strings (length, text), the count 16 bytes before it, somewhere in the menu object: the
/// one that names the modes in their order.
fn name_native(m: Mem, this: u32) {
    let modes = modes();
    let top = rc_runtime::mem::GUEST_TOP - 0x1000;
    let readable = |a: u32| (0x1_0000..top).contains(&a);
    for off in (0x100..0x180).step_by(4) {
        let list = m.ld32(this + off);
        if !readable(list) || m.ld32(list - 0x10) != modes.len() as u32 {
            continue;
        }
        let is = |i: usize, name: &[u8]| {
            let at = list + 8 * i as u32;
            let (len, text) = (m.ld32(at), m.ld32(at + 4));
            len == name.len() as u32 && readable(text) && m.cstr(text, 16) == name
        };
        let all = modes
            .iter()
            .enumerate()
            .all(|(i, (w, h))| is(i, format!("{w}x{h}").as_bytes()));
        if all {
            let name = in_language(&NATIVE_LABELS);
            let last = list + 8 * (modes.len() as u32 - 1);
            let text = m.ld32(last + 4);
            m.write(text, name);
            m.st8(text + name.len() as u32, 0);
            m.st32(last, name.len() as u32);
        }
    }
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

/// The menu's frame: after it, the note about the game's switches stays hidden (the page shows
/// its elements anew when it opens), and after it wrote the switches, the boxes are ours again.
fn frame(c: &mut Cpu) {
    let (m, this) = (c.mem(), c.r[ECX]);
    let w = build();
    IN_MENU.store(true, Ordering::Relaxed);
    call_original(c, w.frame);
    IN_MENU.store(false, Ordering::Relaxed);
    name_native(m, this);
    let hide = |off: u32| {
        if let Some(e) = element(m, this, off) {
            m.st32(e + 0x0c, 0);
            m.st8(e + 0x10, 0);
        }
    };
    hide(w.note);
    if !NAMED.load(Ordering::Relaxed) {
        for off in [w.lines[1], w.lines[2], w.boxes[1], w.boxes[2]] {
            hide(off);
        }
    }
    if APPLIED.swap(false, Ordering::Relaxed) {
        show_switches(m, this);
    }
}

/// The page's boxes as our switches are.
fn show_switches(m: Mem, this: u32) {
    for (off, s) in build().boxes.into_iter().zip(&SWITCHES) {
        if let Some(e) = element(m, this, off) {
            m.st32(e + 0x28, u32::from((s.get)()));
        }
    }
}

/// A text for the game, in memory it may free.
fn guest_text(m: Mem, text: &[u8]) -> u32 {
    let at = rc_runtime::vm::heap_alloc(m, text.len() as u32 + 1, true);
    m.write(at, text);
    at
}

/// The first switch's line gets our text; the two after it take theirs from the game's
/// dictionary, where ours go first.
fn label(c: &mut Cpu) {
    let m = c.mem();
    let named = name_in_dictionary(m);
    NAMED.store(named, Ordering::Relaxed);
    c.r[EAX] = guest_text(m, in_language(SWITCHES[0].labels));
}

/// Our texts for the second and third switch into the game's dictionary of its texts, in place of
/// the mipmaps' and the high-resolution textures'; whether both were there. The code before this
/// place asks it for the first switch's: `push key; mov ecx, dictionary; call`. It is a tree: the
/// root first, a node's key at `+4`, its text at `+0xc`, the nodes before and after it at `+0x10`
/// and `+0x14`.
fn name_in_dictionary(m: Mem) -> bool {
    let at = build().label;
    let code = [m.ld8(at - 15), m.ld8(at - 10), m.ld8(at - 5)];
    if code != [0x68, 0xb9, 0xe8] || m.cstr(m.ld32(at - 14), 32) != b"MENU_OP_SHADOWMAPS" {
        return false;
    }
    let root = m.ld32(m.ld32(at - 9));
    let find = |key: &[u8]| {
        let mut node = root;
        for _ in 0..64 {
            if !(0x1_0000..rc_runtime::mem::GUEST_TOP - 0x1000).contains(&node) {
                return None;
            }
            let here = m.cstr(m.ld32(node + 4), 64).to_ascii_uppercase();
            node = match key.cmp(here.as_slice()) {
                std::cmp::Ordering::Equal => return Some(node),
                std::cmp::Ordering::Less => m.ld32(node + 0x10),
                std::cmp::Ordering::Greater => m.ld32(node + 0x14),
            };
        }
        None
    };
    let nodes = find(b"MENU_OP_MIPMAP").zip(find(b"MENU_OP_HIGHRES"));
    if let Some((a, b)) = nodes {
        for (node, s) in [(a, &SWITCHES[1]), (b, &SWITCHES[2])] {
            m.st32(node + 0x0c, guest_text(m, in_language(s.labels)));
        }
    }
    nodes.is_some()
}

/// The page opened: its boxes show our switches, not the game's.
fn load_done(c: &mut Cpu) {
    show_switches(c.mem(), c.r[ESI]);
}

/// The page is applied: our switches from the boxes, and the game's three all on.
fn apply(c: &mut Cpu) {
    let (m, this, w) = (c.mem(), c.r[ESI], build());
    for (i, (off, s)) in w.boxes.into_iter().zip(&SWITCHES).enumerate() {
        if let Some(e) = element(m, this, off) {
            // One that is hidden has nothing to say.
            if i == 0 || NAMED.load(Ordering::Relaxed) {
                (s.set)(m.ld32(e + 0x28) != 0);
            }
            m.st32(e + 0x28, 1);
        }
    }
    save_settings();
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
    // The still picture of the world behind the menu is such a copy.
    rc_hle::ddraw::set_wide_copies(true);
    rc_hle::advapi32::set_fixed(fixed);
    rc_hle::advapi32::set_defaults(default);
    rc_hle::ddraw::set_modes(rc_hle::ddraw::Modes {
        offered: modes,
        set: mode_set,
    });
    rc_platform::cursor::made_for(480);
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
