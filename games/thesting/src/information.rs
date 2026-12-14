// SPDX-License-Identifier: MIT
//! The information page of the game's options menu: an entry of ours on the menu's main page, and
//! a page with the program's version, when it was built and from which commit, the system, the
//! game's version and language, and the picture's size.
//!
//! The menu knows no more pages than its own. Ours is its page of the game's settings (the
//! simplest: two switches) with other elements: a click on our entry is handed to the game as one
//! on "Game settings", and for that visit the elements of that page are masked out and ours in
//! (`clicked`). Its buttons then close ours, the settings they apply being as they were.

use super::*;

/// The menu's dwords this needs, the same in every build: the element under the mouse, which is the
/// one clicked while the byte [`CLICK`] is set, and the main page's entries for the game's and the
/// sound's settings.
const CLICKED: u32 = 0x6c;
const CLICK: u32 = 0x37;
const GAME_ENTRY: u32 = 0x84;
const SOUND_ENTRY: u32 = 0x7c;

/// The masks of the main page and of the page of the game's settings.
const MAIN_PAGE: u32 = 0x01;
const GAME_PAGE: u32 = 0x40;
/// No page's.
const NO_PAGE: u32 = 0;

const LINES: usize = 5;

/// Our elements of the menu `menu` (their indices).
#[derive(Clone, Copy)]
struct Page {
    menu: u32,
    entry: u32,
    /// The entry of the manual (`manual`), where there is one.
    manual: Option<u32>,
    title: u32,
    /// What a line is about, and what there is to say.
    names: [u32; LINES],
    values: [u32; LINES],
    /// It is shown in the place of the page of the game's settings.
    shown: bool,
}

static PAGE: Mutex<Option<Page>> = Mutex::new(None);

/// The entry of the main page, and the page's title.
const INFORMATION_LABELS: Labels = [
    ("de", b"Information"),
    ("en", b"Information"),
    ("fr", b"Informations"),
    ("es", b"Informaci\xf3n"),
    ("pl", b"Informacje"),
    ("hu", b"Inform\xe1ci\xf3"),
    ("ru", b"\xc8\xed\xf4\xee\xf0\xec\xe0\xf6\xe8\xff"),
];

const VERSION_LABELS: Labels = [
    ("de", b"Version"),
    ("en", b"Version"),
    ("fr", b"Version"),
    ("es", b"Versi\xf3n"),
    ("pl", b"Wersja"),
    ("hu", b"Verzi\xf3"),
    ("ru", b"\xc2\xe5\xf0\xf1\xe8\xff"),
];

const BUILT_LABELS: Labels = [
    ("de", b"Gebaut"),
    ("en", b"Built"),
    ("fr", b"Compil\xe9"),
    ("es", b"Compilado"),
    ("pl", b"Zbudowano"),
    ("hu", b"K\xe9sz\xfclt"),
    ("ru", b"\xd1\xee\xe1\xf0\xe0\xed\xee"),
];

const PLATFORM_LABELS: Labels = [
    ("de", b"System"),
    ("en", b"System"),
    ("fr", b"Syst\xe8me"),
    ("es", b"Sistema"),
    ("pl", b"System"),
    ("hu", b"Rendszer"),
    ("ru", b"\xd1\xe8\xf1\xf2\xe5\xec\xe0"),
];

const GAME_LABELS: Labels = [
    ("de", b"Spiel"),
    ("en", b"Game"),
    ("fr", b"Jeu"),
    ("es", b"Juego"),
    ("pl", b"Gra"),
    ("hu", b"J\xe1t\xe9k"),
    ("ru", b"\xc8\xe3\xf0\xe0"),
];

const SCREEN_LABELS: Labels = [
    ("de", b"Bild"),
    ("en", b"Picture"),
    ("fr", b"Image"),
    ("es", b"Imagen"),
    ("pl", b"Obraz"),
    ("hu", b"K\xe9p"),
    ("ru", b"\xdd\xea\xf0\xe0\xed"),
];

fn page(menu: u32) -> Option<Page> {
    PAGE.lock().expect("page").filter(|p| p.menu == menu)
}

/// The system the program runs on.
fn system() -> String {
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        "android" => "Android",
        "ios" => "iOS",
        "horizon" => "Nintendo Switch",
        _ if cfg!(target_family = "wasm") => "Browser",
        other => other,
    };
    match std::env::consts::ARCH {
        "x86_64" => format!("{os}, x86-64"),
        "aarch64" => format!("{os}, ARM64"),
        _ => os.to_string(),
    }
}

/// The page's lines, as things are now.
fn lines() -> [(&'static Labels, String); LINES] {
    let (w, h) = rc_hle::d3d::screen_render_size();
    let commit = option_env!("RC_COMMIT").unwrap_or("?");
    [
        (
            &VERSION_LABELS,
            format!("{} ({commit})", env!("CARGO_PKG_VERSION")),
        ),
        (
            &BUILT_LABELS,
            option_env!("RC_BUILD_TIME").unwrap_or("?").to_string(),
        ),
        (&PLATFORM_LABELS, system()),
        (
            &GAME_LABELS,
            format!(
                "{} ({}), {}",
                build().version,
                day(build().stamp),
                this_language()
            ),
        ),
        (&SCREEN_LABELS, format!("{w}x{h}")),
    ]
}

/// The main page's lines (the elements made so far that its sound settings' entry is like), top
/// to bottom: which, and their heights.
fn main_lines(m: Mem, menu: u32) -> Vec<(u32, f32)> {
    let Some(like) = element(m, menu, SOUND_ENTRY) else {
        return Vec::new();
    };
    let count = m.ld32(m.ld32(menu + 0x48) - 0x10);
    let mut out: Vec<(u32, f32)> = (0..count)
        .filter_map(|id| element_at(m, menu, id))
        .filter(|&e| m.ld32(e) == m.ld32(like) && m.ld32(e + 0x0c) == MAIN_PAGE)
        // In the middle: the game's version, in the corner, is no entry ([`take_version`]).
        .filter(|&e| m.ld32(e + 0x58) == m.ld32(like + 0x58))
        .map(|e| (e, f32::from_bits(m.ld32(e + 0x5c))))
        .collect();
    out.sort_by(|a, b| a.1.total_cmp(&b.1));
    out
}

/// The day of a time in seconds since 1970, as `2001-03-18`.
fn day(time: u32) -> String {
    // Counted from 1 March 2000, which begins a cycle of 400 years.
    let days = i64::from(time) / 86400 - 11017;
    let cycle = days.div_euclid(146_097);
    let d = days.rem_euclid(146_097);
    let y = (d - d / 1460 + d / 36524 - d / 146_096) / 365;
    let d = d - (365 * y + y / 4 - y / 100);
    let k = (5 * d + 2) / 153;
    let (month, d) = ((k + 2) % 12 + 1, d - (153 * k + 2) / 5 + 1);
    let year = 2000 + 400 * cycle + y + i64::from(month < 3);
    format!("{year}-{month:02}-{d:02}")
}

/// The line in the corner of the main page with the game's version ("V1.0d (Mar 18 2001
/// 13:52:24)") goes: our page tells it.
fn take_version(m: Mem, menu: u32) {
    let Some(like) = element(m, menu, SOUND_ENTRY) else {
        return;
    };
    let count = m.ld32(m.ld32(menu + 0x48) - 0x10);
    for e in (0..count).filter_map(|id| element_at(m, menu, id)) {
        if m.ld32(e) != m.ld32(like) || m.ld32(e + 0x0c) != MAIN_PAGE {
            continue;
        }
        let (len, text) = (m.ld32(e + 0x70), m.ld32(e + 0x74));
        if text == 0 || !(1..64).contains(&len) {
            continue;
        }
        if m.cstr(text, 64).starts_with(build().version.as_bytes()) {
            m.st32(e + 0x0c, NO_PAGE);
            m.st8(e + 0x10, 0);
        }
    }
}

/// The menu is being built (`this`: the menu): our entries after the sound's settings, the main
/// page's lines a little closer together for them, and the page's elements.
pub(super) fn add(c: &mut Cpu, this: u32, line: &Line) {
    let m = c.mem();
    take_version(m, this);
    let before = main_lines(m, this);
    let sound = element(m, this, SOUND_ENTRY);
    let Some(at) = before.iter().position(|l| Some(l.0) == sound) else {
        return;
    };
    let mut order = before.clone();
    let mut entry = |c: &mut Cpu, labels: &Labels, place: usize| {
        let id = line(c, in_language(labels), 0.0, 0.0, CENTRED, 1.0);
        let e = element_at(m, this, id)?;
        m.st8(e + 0x15, 0);
        m.st32(e + 0x0c, MAIN_PAGE);
        order.insert(place, (e, before[at].1));
        Some(id)
    };
    let manual = manual::file().and_then(|_| entry(c, &manual::LABELS, at + 1));
    let place = at + 1 + usize::from(manual.is_some());
    let Some(entry) = entry(c, &INFORMATION_LABELS, place) else {
        return;
    };
    // The same groups (a wider step begins one), within the same two ends.
    let (first, last) = (before[0].1, before[before.len() - 1].1);
    let steps: Vec<f32> = before.windows(2).map(|w| w[1].1 - w[0].1).collect();
    let least = steps.iter().copied().fold(f32::MAX, f32::min);
    let mut gaps: Vec<f32> = steps
        .iter()
        .map(|&s| if s > 1.2 * least { 1.4 } else { 1.0 })
        .collect();
    for _ in before.len()..order.len() {
        gaps.insert(at, 1.0);
    }
    let unit = (last - first) / gaps.iter().sum::<f32>();
    let mut y = first;
    for (k, (e, _)) in order.iter().enumerate() {
        m.st32(e + 0x5c, y.to_bits());
        y += unit * gaps.get(k).copied().unwrap_or(0.0);
    }
    let title = line(
        c,
        in_language(&INFORMATION_LABELS),
        0.0,
        -0.87,
        CENTRED,
        1.0,
    );
    let (mut names, mut values) = ([0; LINES], [0; LINES]);
    for (k, (label, value)) in lines().iter().enumerate() {
        let y = -0.6 + 0.15 * k as f32;
        names[k] = line(c, in_language(label), -0.3, y, RIGHT, 0.8);
        values[k] = line(c, value.as_bytes(), -0.2, y, LEFT, 0.8);
    }
    let p = Page {
        menu: this,
        entry,
        manual,
        title,
        names,
        values,
        shown: false,
    };
    for e in elements(m, &p) {
        m.st8(e + 0x15, 0);
        m.st32(e + 0x0c, NO_PAGE);
        m.st8(e + 0x10, 0);
    }
    *PAGE.lock().expect("page") = Some(p);
}

/// The elements of our page.
fn elements(m: Mem, p: &Page) -> Vec<u32> {
    let ids = [p.title].into_iter().chain(p.names).chain(p.values);
    ids.filter_map(|id| element_at(m, p.menu, id)).collect()
}

/// The elements whose mask is `mask`, but ours.
fn masked(m: Mem, p: &Page, mask: u32) -> Vec<u32> {
    let ours = elements(m, p);
    let count = m.ld32(m.ld32(p.menu + 0x48) - 0x10);
    (0..count)
        .filter_map(|id| element_at(m, p.menu, id))
        .filter(|e| m.ld32(e + 0x0c) == mask && !ours.contains(e))
        .collect()
}

/// A mask of our own for the page of the game's settings while ours is shown: none of the menu's
/// pages has this bit.
const PUT_AWAY: u32 = 0x4000_0000;

/// The menu found out what was clicked: our entry is taken as the one of the game's settings, and
/// the two pages change places when the other of them is opened.
pub(super) fn clicked(c: &mut Cpu, this: u32) {
    let m = c.mem();
    let Some(mut p) = page(this) else {
        return;
    };
    let id = m.ld32(this + CLICKED);
    if Some(id) == p.manual {
        if m.ld8(this + CLICK) != 0 {
            manual::show(c);
            // The click is done with.
            m.st8(this + CLICK, 0);
        }
        return;
    }
    let ours = id == p.entry;
    if !ours && id != m.ld32(this + GAME_ENTRY) {
        return;
    }
    if ours {
        m.st32(this + CLICKED, m.ld32(this + GAME_ENTRY));
        for (id, (_, text)) in p.values.iter().zip(lines()) {
            if let Some(e) = element_at(m, this, *id) {
                set_text(m, e, text.as_bytes());
            }
        }
    }
    if ours == p.shown {
        return;
    }
    let (from, to) = if ours {
        (GAME_PAGE, PUT_AWAY)
    } else {
        (PUT_AWAY, GAME_PAGE)
    };
    for e in masked(m, &p, from) {
        m.st32(e + 0x0c, to);
        m.st8(e + 0x10, 0);
    }
    for e in elements(m, &p) {
        m.st32(e + 0x0c, if ours { GAME_PAGE } else { NO_PAGE });
        m.st8(e + 0x10, 0);
    }
    p.shown = ours;
    *PAGE.lock().expect("page") = Some(p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_of_the_builds() {
        assert_eq!(day(0x3ab4_afc2), "2001-03-18");
        assert_eq!(day(0x3b86_76b4), "2001-08-24");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_704_067_199), "2023-12-31");
        assert_eq!(day(0), "1970-01-01");
    }
}
