// SPDX-License-Identifier: MIT
//! The project's changes to the game: hooks and points at guest addresses, listed in `game.toml`
//! (`[binary.patch]`) and installed here into the dispatcher. Also compiled into the browser
//! player.
//!
//! The video options: the game's three switches (shadow maps, mipmaps, high-resolution
//! textures) are always on (their registry values are fixed), and its page shows three of ours
//! in their places, in the release's language and kept in our settings: widescreen, antialiasing
//! and anisotropic filtering. The note under them is hidden. Two lines more are elements we have
//! the game's menu make (`add_rows`), sliders as the resolution's: the frame rate's limit, and the
//! frame rate shown (off, on, with details). All eight lines are equally far apart (`row_y`).
//!
//! Widescreen (`rc_platform::render::set_widescreen`, at once when the page is applied): the
//! game has Direct3D transform its world, so the shared margins do it all; the world runs on
//! into them, the interface and videos stay 4:3 (docs/PLAN.md, decision log). The game cuts its
//! pointer to the 4:3 screen: on a margin it is drawn there by us.
//!
//! The menu's information page is in `information.rs`, the choice of the language in
//! `language_slider.rs`.
//!
//! With a window (or a page) the pointer is a hardware cursor instead (`pointer`): the game's
//! picture of it becomes the system's mouse cursor, and the game's blit of it is left out.

use rc_hle::config;
use rc_runtime::cpu::{EAX, EBP, ECX, ESI};
use rc_runtime::dispatch::{call_guest, call_original, hook, on_point};
use rc_runtime::imports::ret_cdecl;
use rc_runtime::mem::Mem;
use rc_runtime::Cpu;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[path = "action_menu.rs"]
mod action_menu;
#[path = "fingers.rs"]
mod fingers;
#[path = "gloss.rs"]
mod gloss;
#[path = "information.rs"]
mod information;
#[path = "language_slider.rs"]
mod language_slider;
#[path = "manual.rs"]
mod manual;
#[path = "typing.rs"]
mod typing;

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

/// Textures enlarged and smoothed (`rc_platform::render::set_smooth_textures`): a switch in a line
/// we add below the three, off at first.
const SMOOTH: Switch = Switch {
    setting: "smooth_textures",
    set: rc_platform::render::set_smooth_textures,
    get: rc_platform::render::smooth_textures,
    labels: &SMOOTH_LABELS,
};

/// A setting of several values in a line we add to the page: a slider as the game's own, with
/// the value's name beside it.
struct Stepped {
    setting: &'static str,
    /// The values in `config.json`, in the order of the renderer's levels: the first is the
    /// default.
    values: &'static [&'static str],
    set: fn(u8),
    get: fn() -> u8,
    /// The text before the slider, and the values'.
    labels: &'static Labels,
    names: &'static [Name],
}

/// A value's name: in each release's language, or the same in all.
enum Name {
    In(&'static Labels),
    Same(&'static [u8]),
}

const STEPPED: [Stepped; 2] = [
    Stepped {
        setting: "frame_limit",
        values: &["unlimited", "30", "60", "90", "120", "vsync"],
        set: rc_platform::render::set_frame_limit,
        get: rc_platform::render::frame_limit,
        labels: &LIMIT_LABELS,
        names: &[
            Name::In(&UNLIMITED_LABELS),
            Name::Same(b"30 FPS"),
            Name::Same(b"60 FPS"),
            Name::Same(b"90 FPS"),
            Name::Same(b"120 FPS"),
            Name::Same(b"VSync"),
        ],
    },
    // The frame rate in the picture's corner, and with where a frame's time goes below it.
    Stepped {
        setting: "show_fps",
        values: &["off", "on", "details"],
        set: rc_platform::render::set_show_fps,
        get: rc_platform::render::show_fps,
        labels: &FPS_LABELS,
        names: &[
            Name::In(&OFF_LABELS),
            Name::In(&ON_LABELS),
            Name::In(&DETAILS_LABELS),
        ],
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
    version: &'static str,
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
    /// The menu's functions that make a line of text, a switch's box and a slider and return its index
    /// (`this` in ecx; `add_rows` has their arguments). The page's builder calls them.
    make_line: u32,
    make_box: u32,
    make_slider: u32,
    /// Puts a slider's knob where its value is (`this` in ecx: the slider).
    move_slider: u32,
    /// The game's sprite blit onto the screen, cut to the screen (its pointer, the bar's
    /// pictures): cdecl `(surface, x, y, source x, source y, width, height)`.
    sprite: u32,
    /// Draws the action menu while the mouse button is held on something, and tells which action
    /// the mouse is at; the globals with the mouse's place (x, then y).
    action_menu: u32,
    action_mouse: u32,
    /// The global with the time it began to open.
    action_since: u32,
    /// Where a frame has drawn the object under the mouse once more, lit up, the function that does
    /// it (`this` in ecx: the object), and the globals with that object and the player's own; with
    /// the list of what is on the screen (20 bytes each, the object at 8), how many after it; with
    /// the thing of the inventory the pointer carries.
    lit: u32,
    light: u32,
    hovered: u32,
    own: u32,
    visible: u32,
    carried: u32,
    /// Where a window has drawn its elements (`this` in esi), the function that draws one which is
    /// a picture (`this`, and how near), and the globals with the round buttons' textures: the ball
    /// and the gloss over it.
    listed: u32,
    element: u32,
    ball: u32,
    gloss: u32,
    /// The global with the list of the interface's rectangles (left, top, right, bottom in the
    /// screen's pixels), how many there are after it; the globals that are not 0 while a window is
    /// open.
    interface: u32,
    windows: [u32; 2],
    /// The byte that is not 0 while the game asks for a text (a saved game's, a plan's name).
    typing: u32,
    /// The global with the surface it draws onto (the screen's back buffer).
    screen: u32,
    /// The global with the table of the world's objects, by their numbers; how many there are
    /// follows it.
    objects: u32,
    /// The loading screen, called after each little step of loading; the time loading began
    /// (milliseconds), and the tenth of a second since then in which it was drawn last.
    loading: u32,
    loading_start: u32,
    loading_drawn: u32,
}

/// How far into the frame the menu has found out what was clicked (the same in every build).
const CLICK_AT: u32 = 0x9c;

/// The builds (docs/TARGETS.md): German V1.0d, French V2.0j (also English and Spanish),
/// Hungarian V2.0h, Polish V2.0f, Russian.
const BUILDS: [Build; 5] = [
    Build {
        stamp: 0x3ab4_afc2,
        version: "V1.0d",
        frame: 0x44e440,
        label: 0x44cae8,
        load_done: 0x44e77b,
        apply: 0x44ecb2,
        lines: [0xd0, 0xdc, 0xe8],
        note: 0xd8,
        boxes: [0xd4, 0xe0, 0xec],
        make_line: 0x4300e0,
        make_box: 0x430380,
        make_slider: 0x430260,
        move_slider: 0x4469a0,
        sprite: 0x49f010,
        action_menu: 0x482db0,
        action_mouse: 0x578bb8,
        action_since: 0x579968,
        lit: 0x47fde7,
        light: 0x4bd280,
        hovered: 0x577328,
        own: 0x579910,
        visible: 0x5796f8,
        carried: 0x579290,
        listed: 0x42eece,
        element: 0x43fce0,
        ball: 0x575fcc,
        gloss: 0x575fd4,
        interface: 0x5793b0,
        windows: [0x579a40, 0x576ec8],
        typing: 0x576ece,
        loading: 0x48d920,
        loading_start: 0x579418,
        loading_drawn: 0x579a64,
        screen: 0x579a90,
        objects: 0x5797f8,
    },
    Build {
        stamp: 0x3b86_76b4,
        version: "V2.0j",
        frame: 0x44f820,
        label: 0x44ded1,
        load_done: 0x44fba8,
        apply: 0x4500d0,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        make_line: 0x430a00,
        make_box: 0x430ca0,
        make_slider: 0x430b80,
        move_slider: 0x447ce0,
        sprite: 0x4a2f20,
        action_menu: 0x4863f0,
        action_mouse: 0x57e370,
        action_since: 0x57f158,
        lit: 0x483355,
        light: 0x4c13b0,
        hovered: 0x57cad0,
        own: 0x57f100,
        visible: 0x57eec8,
        carried: 0x57ea5c,
        listed: 0x42f84e,
        element: 0x440fc0,
        ball: 0x57b654,
        gloss: 0x57b65c,
        interface: 0x57eb80,
        windows: [0x57f234, 0x57c664],
        typing: 0x57c66b,
        loading: 0x491480,
        loading_start: 0x57ebe8,
        loading_drawn: 0x57f260,
        screen: 0x57f288,
        objects: 0x57efc8,
    },
    Build {
        stamp: 0x3b9e_23e8,
        version: "V2.0h",
        frame: 0x44f7f0,
        label: 0x44dea1,
        load_done: 0x44fb78,
        apply: 0x4500a0,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        make_line: 0x4309d0,
        make_box: 0x430c70,
        make_slider: 0x430b50,
        move_slider: 0x447cb0,
        sprite: 0x4a2e80,
        action_menu: 0x486390,
        action_mouse: 0x57e370,
        action_since: 0x57f158,
        lit: 0x4832f5,
        light: 0x4c1310,
        hovered: 0x57cad0,
        own: 0x57f100,
        visible: 0x57eec8,
        carried: 0x57ea5c,
        listed: 0x42f81e,
        element: 0x440f90,
        ball: 0x57b654,
        gloss: 0x57b65c,
        interface: 0x57eb80,
        windows: [0x57f234, 0x57c664],
        typing: 0x57c66b,
        loading: 0x491420,
        loading_start: 0x57ebe8,
        loading_drawn: 0x57f260,
        screen: 0x57f288,
        objects: 0x57efc8,
    },
    Build {
        stamp: 0x3b5c_4e60,
        version: "V2.0f",
        frame: 0x44f8a0,
        label: 0x44df51,
        load_done: 0x44fc28,
        apply: 0x450150,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        make_line: 0x430a80,
        make_box: 0x430d20,
        make_slider: 0x430c00,
        move_slider: 0x447ce0,
        sprite: 0x4a2f60,
        action_menu: 0x486480,
        action_mouse: 0x57e220,
        action_since: 0x57f008,
        lit: 0x4833e5,
        light: 0x4c13f0,
        hovered: 0x57c980,
        own: 0x57efb0,
        visible: 0x57ed78,
        carried: 0x57e90c,
        listed: 0x42f8ce,
        element: 0x440fc0,
        ball: 0x57b504,
        gloss: 0x57b50c,
        interface: 0x57ea30,
        windows: [0x57f0e4, 0x57c514],
        typing: 0x57c51b,
        loading: 0x491510,
        loading_start: 0x57ea98,
        loading_drawn: 0x57f110,
        screen: 0x57f138,
        objects: 0x57ee78,
    },
    Build {
        stamp: 0x3b6e_87b3,
        version: "V2.0k",
        frame: 0x44f8a0,
        label: 0x44df51,
        load_done: 0x44fc28,
        apply: 0x450150,
        lines: [0xd4, 0xe0, 0xec],
        note: 0xdc,
        boxes: [0xd8, 0xe4, 0xf0],
        make_line: 0x430a80,
        make_box: 0x430d20,
        make_slider: 0x430c00,
        move_slider: 0x447ce0,
        sprite: 0x4a2fb0,
        action_menu: 0x486480,
        action_mouse: 0x57e380,
        action_since: 0x57f168,
        lit: 0x4833e5,
        light: 0x4c1440,
        hovered: 0x57cae0,
        own: 0x57f110,
        visible: 0x57eed8,
        carried: 0x57ea6c,
        listed: 0x42f8ce,
        element: 0x440fc0,
        ball: 0x57b664,
        gloss: 0x57b66c,
        interface: 0x57eb90,
        windows: [0x57f244, 0x57c674],
        typing: 0x57c67b,
        loading: 0x491510,
        loading_start: 0x57ebf8,
        loading_drawn: 0x57f270,
        screen: 0x57f298,
        objects: 0x57efd8,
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
    ("es", b"Panor\xe1mica"),
    ("pl", b"Panoramiczny"),
    ("hu", b"Sz\xe9lesv\xe1szn\xfa"),
    ("ru", b"\xd8\xe8\xf0\xee\xea\xe8\xe9 \xfd\xea\xf0\xe0\xed"),
];

const SMOOTH_LABELS: Labels = [
    ("de", b"Glatte Texturen"),
    ("en", b"Smooth textures"),
    ("fr", b"Textures liss\xe9es"),
    ("es", b"Texturas suaves"),
    ("pl", b"G\xb3adkie tekstury"),
    ("hu", b"Sima text\xfar\xe1k"),
    (
        "ru",
        b"\xd1\xe3\xeb\xe0\xe6\xe8\xe2\xe0\xed\xe8\xe5 \xf2\xe5\xea\xf1\xf2\xf3\xf0",
    ),
];

const FPS_LABELS: Labels = [
    ("de", b"FPS-Anzeige"),
    ("en", b"FPS display"),
    ("fr", b"Affichage FPS"),
    ("es", b"Mostrar FPS"),
    ("pl", b"Licznik FPS"),
    ("hu", b"FPS kijelz\xe9se"),
    ("ru", b"\xd1\xf7\xb8\xf2\xf7\xe8\xea FPS"),
];

const OFF_LABELS: Labels = [
    ("de", b"Aus"),
    ("en", b"Off"),
    ("fr", b"Non"),
    ("es", b"No"),
    ("pl", b"Wy\xb3."),
    ("hu", b"Ki"),
    ("ru", b"\xc2\xfb\xea\xeb."),
];

const ON_LABELS: Labels = [
    ("de", b"An"),
    ("en", b"On"),
    ("fr", b"Oui"),
    ("es", b"S\xed"),
    ("pl", b"W\xb3."),
    ("hu", b"Be"),
    ("ru", b"\xc2\xea\xeb."),
];

const DETAILS_LABELS: Labels = [
    ("de", b"Detailliert"),
    ("en", b"Detailed"),
    ("fr", b"D\xe9taill\xe9"),
    ("es", b"Detallado"),
    ("pl", b"Szczeg\xf3\xb3y"),
    ("hu", b"R\xe9szletes"),
    ("ru", b"\xcf\xee\xe4\xf0\xee\xe1\xed\xee"),
];

const LIMIT_LABELS: Labels = [
    ("de", b"Bildrate"),
    ("en", b"Frame limit"),
    ("fr", b"Limite FPS"),
    ("es", b"L\xedmite FPS"),
    ("pl", b"Limit FPS"),
    ("hu", b"FPS-korl\xe1t"),
    ("ru", b"\xcb\xe8\xec\xe8\xf2 FPS"),
];

const UNLIMITED_LABELS: Labels = [
    ("de", b"Unbegrenzt"),
    ("en", b"Unlimited"),
    ("fr", b"Illimit\xe9e"),
    ("es", b"Sin l\xedmite"),
    ("pl", b"Bez limitu"),
    ("hu", b"Nincs"),
    ("ru", b"\xcd\xe5\xf2"),
];

/// The game's texts before its sliders that take two lines, for which the page has no room any
/// more: the language, the slider, a shorter one.
const SHORTER: [(&str, usize, &[u8]); 3] = [
    ("fr", 1, b"Visibilit\xe9"),
    ("es", 2, b"Retardo de info"),
    ("hu", 2, b"Tippek k\xe9s\xe9se"),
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

/// Whether antialiasing and the like are on until the player says otherwise: not on the Switch,
/// whose GPU has enough to do.
const COSTLY: bool = !cfg!(target_os = "horizon");

/// The game's switches that stay on: its registry values under `...\Settings`.
const ALWAYS_ON: [&str; 3] = ["SHADOWMAPS", "MIPMAP", "HIGHRESTEXTURES"];

static BUILD: OnceLock<&'static Build> = OnceLock::new();
/// The frame wrote the switches (all on): its first box shows ours again after it.
static APPLIED: AtomicBool = AtomicBool::new(false);
/// The second and third switch have our texts (else they stay hidden).
static NAMED: AtomicBool = AtomicBool::new(false);
/// The lines we added to the menu made last.
static ROWS: Mutex<Option<Rows>> = Mutex::new(None);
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
        let on = s.setting == WIDESCREEN || COSTLY;
        (s.set)(config::flag(GRAPHICS, s.setting, on));
    }
    (SMOOTH.set)(config::flag(GRAPHICS, SMOOTH.setting, false));
    for s in &STEPPED {
        let v = config::get(GRAPHICS, s.setting);
        (s.set)(level(s, v.as_ref().and_then(|v| v.as_str())));
    }
}

/// The level a setting's value means (the first for none or an unknown one).
fn level(s: &Stepped, value: Option<&str>) -> u8 {
    let at = s.values.iter().position(|&v| Some(v) == value);
    at.unwrap_or(0) as u8
}

/// Our switches into the settings.
fn save_settings() {
    for s in SWITCHES.iter().chain([&SMOOTH]) {
        config::set(GRAPHICS, s.setting, (s.get)());
    }
    for s in &STEPPED {
        config::set(GRAPHICS, s.setting, s.values[usize::from((s.get)())]);
    }
    config::save();
}

/// The release's language (`recomp-variant.txt` in the install: `cd-de`, ...).
fn language() -> String {
    let dir = rc_runtime::vfs::get().game_dir;
    let v = rc_runtime::host::read_to_string(&dir.join("recomp-variant.txt")).unwrap_or_default();
    v.trim().rsplit('-').next().unwrap_or("en").to_string()
}

/// The code page of a release's texts.
pub fn code_page(language: &str) -> u16 {
    match language {
        "pl" | "hu" => 1250,
        "ru" => 1251,
        _ => 1252,
    }
}

pub fn this_language() -> &'static str {
    static LANGUAGE: OnceLock<String> = OnceLock::new();
    LANGUAGE.get_or_init(language)
}

/// The text of `labels` in the release's language (English otherwise, the second).
fn in_language(labels: &Labels) -> &'static [u8] {
    let lang = this_language();
    let found = labels.iter().find(|(l, _)| *l == lang);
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

/// What an installer writes into the registry, for an install without it (the Polish and the Russian
/// release's are no Wise installers): where the CD is. Without it the game asks for the CD and ends.
const INSTALL: [(&str, &str, &str); 2] = [
    (
        "HKLM\\SOFTWARE\\neoSoftware\\TheSting!",
        "CdPath",
        "D:\\Game",
    ),
    (
        "HKLM\\SOFTWARE\\neoSoftware\\DerClou!2",
        "CdPath",
        "D:\\Game",
    ),
];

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
    element_at(m, this, m.ld32(this + off))
}

/// The menu's element with the index `id`.
fn element_at(m: Mem, this: u32, id: u32) -> Option<u32> {
    let list = m.ld32(this + 0x48);
    if list == 0 || id == 0 || id >= m.ld32(list - 0x10) {
        return None;
    }
    Some(m.ld32(list + 4 * id)).filter(|&e| e != 0)
}

/// What can be chosen on the menu's page, as parts of the screen from its middle (left, top, right,
/// bottom).
#[derive(Default)]
pub struct Shown {
    pub lines: Vec<[f32; 4]>,
    /// With their arrows, and how far the bar is from each end.
    pub sliders: Vec<([f32; 4], f32)>,
}

/// An element tells what it is at 8, and has its place elsewhere for each kind.
fn shown(m: Mem, this: u32) -> Shown {
    const LINE: u32 = 5;
    const SLIDER: u32 = 6;
    const BOX: u32 = 7;
    let mut out = Shown::default();
    let mut boxes = Vec::new();
    let list = m.ld32(this + 0x48);
    let n = if list == 0 {
        0
    } else {
        m.ld32(list - 0x10).min(200)
    };
    for e in (1..n).map(|i| m.ld32(list + 4 * i)) {
        if e == 0 || m.ld8(e + 0x10) == 0 {
            continue;
        }
        let f = |k: u32| f32::from_bits(m.ld32(e + k));
        let there = |[l, t, r, b]: &[f32; 4]| l < r && t < b && *l >= -1.0 && *r <= 1.0;
        match m.ld32(e + 8) {
            LINE => out
                .lines
                .extend(Some([0x60, 0x5c, 0x68, 0x6c].map(f)).filter(there)),
            SLIDER => {
                let place = Some([0x4c, 0x50, 0x54, 0x58].map(f)).filter(there);
                out.sliders.extend(place.map(|p| (p, f(0x5c) - f(0x4c))));
            }
            BOX => boxes.extend(Some([0x2c, 0x30, 0x34, 0x38].map(f)).filter(there)),
            _ => {}
        }
    }
    // (Beside sliders and switches the lines only say what those are.)
    if !boxes.is_empty() || !out.sliders.is_empty() {
        out.lines = boxes;
    }
    out
}

/// The menu's frame: after it, the note about the game's switches stays hidden (the page shows
/// its elements anew when it opens), and after it wrote the switches, the boxes are ours again.
fn frame(c: &mut Cpu) {
    let (m, this) = (c.mem(), c.r[ECX]);
    MEMORY.get_or_init(|| m);
    let w = build();
    IN_MENU.store(true, Ordering::Relaxed);
    call_original(c, w.frame);
    IN_MENU.store(false, Ordering::Relaxed);
    fingers::menu_shown(m.ld32(this + language_slider::SHOWN), shown(m, this));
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
    read_sliders(m, this);
    language_slider::read(m, this);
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

// --- The lines we add ---------------------------------------------------------------------------

/// The lines we added to the menu `menu`, as `STEPPED`.
#[derive(Clone, Copy)]
struct Rows {
    menu: u32,
    rows: [Row; STEPPED.len()],
    /// The box of `SMOOTH`.
    smooth: u32,
}

/// A line's elements (their indices), and the level it shows: the player's choice until the page
/// is applied.
#[derive(Clone, Copy)]
struct Row {
    value: u32,
    slider: u32,
    level: u8,
}

/// The height of the page's line `row`, all equally far apart: the game's three sliders, ours
/// (`STEPPED`), the three switches and ours. (The game has its own further apart, its title above them and
/// its buttons close below.)
fn row_y(row: usize) -> f32 {
    -0.675 + 0.1 * row as f32
}

/// The page's first line of ours, and its first switch.
const OUR_ROWS: usize = 3;
const SWITCH_ROWS: usize = OUR_ROWS + STEPPED.len();

/// The game's lines for its sliders: where the menu keeps the text's index, counted back from the
/// first switch's line, and the texts' beside it (the second slider has two).
const SLIDER_LINES: [(u32, &[u32]); 3] = [(0x28, &[0x24]), (0x1c, &[0x18, 0x14]), (0x0c, &[0x08])];

/// How many of the page's sliders and then boxes the game made since the page's first switch's
/// text (more than these: another page's).
static MADE: AtomicU32 = AtomicU32::new(u32::MAX);

/// A box's upper and lower edge in the line at `y`, as the game has them.
fn box_y(y: f32) -> [f32; 2] {
    [y + 0.005, y + 0.08]
}

/// Gives the element a menu function makes next the edges `top` and `bottom` (its first two
/// arguments are its corners).
fn set_edges(c: &Cpu, top: f32, bottom: f32) {
    let m = c.mem();
    m.st32(c.arg(0) + 4, top.to_bits());
    m.st32(c.arg(1) + 4, bottom.to_bits());
}

/// Moves a line of text by `by`.
fn move_line(m: Mem, e: u32, by: f32) {
    m.st32(e + 0x5c, (f32::from_bits(m.ld32(e + 0x5c)) + by).to_bits());
}

/// The menu makes a slider (`this` in ecx, its two corners first): the page's three go to our
/// places, with their texts, made before.
fn make_slider(c: &mut Cpu) {
    let (m, this, b) = (c.mem(), c.r[ECX], build());
    let n = MADE.load(Ordering::Relaxed) as usize;
    if let Some((text, values)) = SLIDER_LINES.get(n) {
        MADE.store(n as u32 + 1, Ordering::Relaxed);
        let y = row_y(n);
        set_edges(c, y, y + 0.08);
        if let Some(e) = element(m, this, b.lines[0] - text) {
            let by = y - f32::from_bits(m.ld32(e + 0x5c));
            move_line(m, e, by);
            for v in *values {
                if let Some(e) = element(m, this, b.lines[0] - v) {
                    move_line(m, e, by);
                }
            }
            let shorter = SHORTER.iter().find(|s| (s.0, s.1) == (this_language(), n));
            if let Some((_, _, text)) = shorter {
                set_text(m, e, text);
            }
        }
    }
    call_original(c, b.make_slider);
}

/// The menu makes a box (`this` in ecx, its two corners): the page's three likewise.
fn make_box(c: &mut Cpu) {
    let (m, this, b) = (c.mem(), c.r[ECX], build());
    let n = MADE.load(Ordering::Relaxed) as usize;
    let switch = n.wrapping_sub(SLIDER_LINES.len());
    if switch < b.lines.len() {
        MADE.store(n as u32 + 1, Ordering::Relaxed);
        let y = row_y(SWITCH_ROWS + switch);
        let [top, bottom] = box_y(y);
        set_edges(c, top, bottom);
        if let Some(e) = element(m, this, b.lines[switch]) {
            m.st32(e + 0x5c, y.to_bits());
        }
    }
    call_original(c, b.make_box);
}

/// Where a menu's element makes its text stand at its place.
const LEFT: u32 = 0;
const RIGHT: u32 = 1;
const CENTRED: u32 = 2;

/// Has the menu being built make a line: its text (copied), its place, how it stands there, its
/// letters' size (1: as the menu's own). Its index.
type Line<'a> = dyn Fn(&mut Cpu, &[u8], f32, f32, u32, f32) -> u32 + 'a;

/// Calls a member function of the game for the object `this`, all registers as before after it.
fn call_member(c: &mut Cpu, f: u32, this: u32, args: &[u32]) -> u32 {
    let saved = c.r;
    c.r[ECX] = this;
    let v = call_guest(c, f, args);
    if c.unwind == 0 {
        c.r = saved;
    }
    v
}

/// The page's builder runs (`this` in ebp, the page's mask in esi): our lines made as it makes
/// its sliders' own.
fn add_rows(c: &mut Cpu) {
    let (m, this, mask, b) = (c.mem(), c.r[EBP], c.r[ESI], build());
    let at = rc_runtime::vm::heap_alloc(m, 16, true);
    let points = |v: [f32; 4]| {
        for (i, v) in v.into_iter().enumerate() {
            m.st32(at + 4 * i as u32, v.to_bits());
        }
    };
    let line = |c: &mut Cpu, text: &[u8], x: f32, y: f32, stands: u32, size: f32| {
        points([x, y, 0.0, 0.0]);
        let guest = guest_text(m, text);
        let [big, small, wide] = [0.07f32, 0.05, 0.09].map(|s| (s * size).to_bits());
        let args = [guest, at, stands, big, wide, small, big];
        let id = call_member(c, b.make_line, this, &args);
        rc_runtime::vm::heap_free(guest);
        id
    };
    let rows = std::array::from_fn(|i| {
        let s = &STEPPED[i];
        let (y, level) = (row_y(OUR_ROWS + i), (s.get)());
        let text = line(c, in_language(s.labels), -0.08, y, RIGHT, 1.0);
        let value = line(c, level_name(s, level), 0.38, y, LEFT, 1.0);
        points([-0.05, y, 0.35, y + 0.08]);
        // Its corners, the least and the greatest value, how many there are, level (not upright).
        let n = s.values.len() as u32;
        let args = [at, at + 8, 0, (n as f32 - 1.0).to_bits(), n, 1, 0];
        let slider = call_member(c, b.make_slider, this, &args);
        for id in [text, value, slider] {
            if let Some(e) = element_at(m, this, id) {
                m.st8(e + 0x15, 0);
                m.st32(e + 0x0c, mask);
            }
        }
        Row {
            value,
            slider,
            level,
        }
    });
    let y = row_y(SWITCH_ROWS + SWITCHES.len());
    let text = line(c, in_language(SMOOTH.labels), 0.52, y, RIGHT, 1.0);
    let [top, bottom] = box_y(y);
    points([0.595, top, 0.655, bottom]);
    let smooth = call_member(c, b.make_box, this, &[at, at + 8]);
    for id in [text, smooth] {
        if let Some(e) = element_at(m, this, id) {
            m.st8(e + 0x15, 0);
            m.st32(e + 0x0c, mask);
        }
    }
    information::add(c, this, &line);
    language_slider::add(c, this, &line, at);
    rc_runtime::vm::heap_free(at);
    MADE.store(0, Ordering::Relaxed);
    *ROWS.lock().expect("rows") = Some(Rows {
        menu: this,
        rows,
        smooth,
    });
}

/// Our lines of the menu `this`, if it has them.
fn rows(this: u32) -> Option<Rows> {
    ROWS.lock().expect("rows").filter(|r| r.menu == this)
}

fn level_name(s: &Stepped, level: u8) -> &'static [u8] {
    match &s.names[usize::from(level)] {
        Name::In(labels) => in_language(labels),
        Name::Same(text) => text,
    }
}

/// A line's text: its length, and the game's own memory.
fn set_text(m: Mem, e: u32, text: &[u8]) {
    let old = m.ld32(e + 0x74);
    m.st32(e + 0x74, guest_text(m, text));
    m.st32(e + 0x70, text.len() as u32);
    if old != 0 {
        rc_runtime::vm::heap_free(old);
    }
}

/// Our line `i` of the menu `this` names `level`.
fn name_level(m: Mem, this: u32, i: usize, level: u8) {
    let Some(mut r) = rows(this) else {
        return;
    };
    r.rows[i].level = level;
    *ROWS.lock().expect("rows") = Some(r);
    if let Some(e) = element_at(m, this, r.rows[i].value) {
        set_text(m, e, level_name(&STEPPED[i], level));
    }
}

/// The player moved one of our sliders (its value is at `+0x2c`): its line names the new level.
fn read_sliders(m: Mem, this: u32) {
    let Some(r) = rows(this) else {
        return;
    };
    for (i, (row, s)) in r.rows.iter().zip(&STEPPED).enumerate() {
        let Some(e) = element_at(m, this, row.slider) else {
            continue;
        };
        let at = f32::from_bits(m.ld32(e + 0x2c)).round();
        let level = at.clamp(0.0, s.values.len() as f32 - 1.0) as u8;
        if level != row.level {
            name_level(m, this, i, level);
        }
    }
}

/// The first switch's line gets our text; the two after it take theirs from the game's
/// dictionary, where ours go first.
fn label(c: &mut Cpu) {
    let m = c.mem();
    add_rows(c);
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

/// The menu found out what was clicked in this frame (`this` in esi).
fn clicked(c: &mut Cpu) {
    let this = c.r[ESI];
    information::clicked(c, this);
    language_slider::clicked(c, this);
}

/// The page opened: its boxes show our switches, not the game's, and our sliders their settings.
fn load_done(c: &mut Cpu) {
    let (m, this) = (c.mem(), c.r[ESI]);
    show_switches(m, this);
    if let Some(e) = rows(this).and_then(|r| element_at(m, this, r.smooth)) {
        m.st32(e + 0x28, u32::from((SMOOTH.get)()));
    }
    for (i, s) in STEPPED.iter().enumerate() {
        let level = (s.get)();
        name_level(m, this, i, level);
        let slider = rows(this).and_then(|r| element_at(m, this, r.rows[i].slider));
        if let Some(e) = slider {
            m.st32(e + 0x2c, f32::from(level).to_bits());
            let knob = m.ld32(e + 0xb0);
            call_member(c, build().move_slider, e, &[knob]);
        }
    }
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
    if let Some(r) = rows(this) {
        if let Some(e) = element_at(m, this, r.smooth) {
            (SMOOTH.set)(m.ld32(e + 0x28) != 0);
        }
        for (row, s) in r.rows.iter().zip(&STEPPED) {
            (s.set)(row.level);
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

/// How many times larger the pointer is made each way before the backend brings it to its size.
const POINTER_SMOOTH: u32 = 8;

/// The pointer shown: the game's 17 by 19 pixels with smooth slopes (`rc_hle::upscale`), larger
/// than any window needs it. What scales it down to its size averages the pixels, which makes the
/// outline soft too: the scaler leaves a pixel there or not.
fn smooth_pointer(i: rc_platform::cursor::Image) -> rc_platform::cursor::Image {
    use rc_hle::upscale::{scale2x, scale4x};
    let (w, h) = (i.width as usize, i.height as usize);
    let four = scale4x(i.rgba.as_chunks::<4>().0, w, h);
    let k = POINTER_SMOOTH;
    rc_platform::cursor::Image {
        width: i.width * k,
        height: i.height * k,
        hotspot: (i.hotspot.0 * k, i.hotspot.1 * k),
        rgba: scale2x(&four, 4 * w, 4 * h).into_flattened(),
        scale: i.scale * k,
    }
}

/// The sprite blit's pointer taken as the hardware cursor, if this is it (`a`: the blit's
/// arguments). While the game draws none (videos, looking around) there is no cursor either.
fn pointer(m: Mem, a: &[i32; 7]) -> bool {
    // (A touch screen has none, whoever draws it.)
    let touch = rc_platform::touch::in_use();
    // (A gamepad's is laid over the frame where it leads it: `action_menu::pad_pointer`.)
    let pad = rc_platform::gamepad::in_use();
    if !(rc_platform::cursor::enabled() || touch || pad) || a[3] != 0 || a[4] != 0 {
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
    if yes && !touch && !rc_hle::dinput::mouse_button_down(2) {
        if pad {
            action_menu::pad_pointer(image);
        } else {
            rc_platform::cursor::show(image);
        }
    }
    yes
}

/// The game's sprite blit: the pointer becomes the hardware cursor; one that reaches past the 4:3 area onto a margin is cut to the wide
/// screen, not the game's (the pointer over the world there); any other is the game's own.
fn sprite(c: &mut Cpu) {
    let (m, b) = (c.mem(), build());
    let dst = m.ld32(b.screen);
    let a: [i32; 7] = std::array::from_fn(|i| c.arg(i as u32) as i32);
    if action_menu::piece(&a) || pointer(m, &a) {
        return ret_cdecl(c, 0);
    }
    action_menu::under_pointer(&a, rc_hle::user32::cursor());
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

// --- The loading screen -----------------------------------------------------------------------

/// When the loading screen may be drawn again (the guest's clock).
static LOADING_NEXT: AtomicU64 = AtomicU64::new(0);

/// The loading screen: the game draws it when a new tenth of a second has begun, but notes the time
/// before it draws. Where that takes longer than a tenth (a slow phone, software rendering) it is
/// due again at once, after every one of thousands of tiny steps, and loading takes for ever. So
/// at least four times as long as it took is left for loading.
fn loading(c: &mut Cpu) {
    let (m, b) = (c.mem(), build());
    MEMORY.get_or_init(|| m);
    let before = rc_runtime::clock::ticks_ms();
    if before < LOADING_NEXT.load(Ordering::Relaxed) {
        // As if this tenth's had been drawn.
        let since = (before as u32).wrapping_sub(m.ld32(b.loading_start));
        m.st32(b.loading_drawn, since / 100);
    }
    call_original(c, b.loading);
    let after = rc_runtime::clock::ticks_ms();
    // (Most calls draw nothing: they leave the time as it is.)
    LOADING_NEXT.fetch_max(after + 4 * (after - before), Ordering::Relaxed);
}

/// The game's memory, for what is asked for outside a hook.
static MEMORY: OnceLock<Mem> = OnceLock::new();

/// What an object of the world that is loaded is called, if it has a name.
pub fn object_name(number: u32) -> Option<Vec<u8>> {
    let (m, b) = (*MEMORY.get()?, BUILD.get()?);
    let there = |p: u32| (p != 0).then_some(p);
    if number >= m.ld32(b.objects + 4) {
        return None;
    }
    let object = there(m.ld32(there(m.ld32(b.objects))? + 4 * number))?;
    let model = there(m.ld32(object + 0x7c))?;
    let options = there(m.ld32(model + 0x5c))?;
    let name = m.cstr(there(m.ld32(options + 8))?, 64);
    (!name.is_empty()).then_some(name)
}

/// Before a frame is shown: what the fingers find on it, and the action menu over it.
fn over_frame(
    m: Mem,
    list: &mut Vec<rc_platform::overlay::OverlayImage>,
    w: u32,
    h: u32,
    scale: f32,
) {
    fingers::scene(m);
    action_menu::over(m, list, w, h, scale);
    typing::update(m);
    rc_hle::screen_keyboard::over(list, scale);
    action_menu::pointer_over(list, scale);
}

/// Installs the hooks for the executable `exe`. Called once before the game's entry point runs.
pub fn register(exe: &[u8]) {
    load_settings();
    // The still picture of the world behind the menu is such a copy.
    rc_hle::ddraw::set_wide_copies(true);
    rc_hle::advapi32::set_fixed(fixed);
    rc_hle::advapi32::set_defaults(default);
    // The 2.x releases find no settings at their first start: they would begin with 640x480.
    rc_hle::advapi32::set_there(is_settings);
    rc_hle::advapi32::set_install(&INSTALL);
    rc_hle::ddraw::set_modes(rc_hle::ddraw::Modes {
        offered: modes,
        set: mode_set,
    });
    // With such a card the original draws the figures' shadows all over the street
    // (docs/ORIGINAL-BUGS.md, 14).
    rc_hle::d3d::set_transform_light(false);
    // Half a box's longest side is what the original takes for its sphere's radius; half its
    // diagonal is at most the root of three times that (15).
    rc_hle::d3d::set_sphere_scale(3f32.sqrt());
    rc_hle::d3d::set_wide_fades(true);
    rc_hle::raster::set_still_layers(true);
    rc_platform::cursor::made_for(480);
    rc_platform::cursor::set_finish(smooth_pointer);
    let Some(w) = stamp(exe).and_then(|s| BUILDS.iter().find(|w| w.stamp == s)) else {
        return;
    };
    BUILD.get_or_init(|| w);
    hook(w.frame, frame);
    on_point(w.label, label);
    on_point(w.frame + CLICK_AT, clicked);
    on_point(w.load_done, load_done);
    on_point(w.apply, apply);
    hook(w.make_box, make_box);
    hook(w.make_slider, make_slider);
    hook(w.sprite, sprite);
    hook(w.action_menu, action_menu::draw);
    on_point(w.lit, fingers::light_up);
    on_point(w.listed, gloss::after_list);
    rc_hle::ddraw::set_overlay_fn(over_frame);
    fingers::register();
    hook(w.loading, loading);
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
    fn levels_come_back_from_the_settings() {
        for s in &STEPPED {
            assert_eq!(s.values.len(), s.names.len());
            for (i, v) in s.values.iter().enumerate() {
                assert_eq!(level(s, Some(v)), i as u8);
            }
            assert_eq!(level(s, Some("75")), 0);
            assert_eq!(level(s, None), 0);
        }
    }

    #[test]
    fn the_smoothed_pointer_is_as_large_and_points_where_it_did() {
        // A slope of white over nothing.
        let rgba = (0..8 * 8)
            .flat_map(|i| [if i % 8 <= i / 8 { 255 } else { 0 }; 4])
            .collect();
        let s = smooth_pointer(rc_platform::cursor::Image {
            width: 8,
            height: 8,
            hotspot: (0, 3),
            rgba,
            scale: 1,
        });
        assert_eq!((s.width / s.scale, s.height / s.scale), (8, 8));
        assert_eq!((s.hotspot.0 / s.scale, s.hotspot.1 / s.scale), (0, 3));
        assert_eq!(s.rgba.len() as u32, 4 * s.width * s.height);
        // The steps' corners are cut: a pixel row in the middle of a step ends elsewhere than the
        // step's first.
        let end = |y: usize| {
            let row = &s.rgba[4 * 64 * y..4 * 64 * (y + 1)];
            row.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).count()
        };
        assert_ne!(end(32), end(39));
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
