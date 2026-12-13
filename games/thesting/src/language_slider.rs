// SPDX-License-Identifier: MIT
//! The game's language, of a package of several (`languages`): a slider of ours on the options
//! menu's page of the game's settings. The choice is kept when the page is applied, for the next
//! start.

use super::*;
use crate::languages;

/// The menu's dwords this needs, the same in every build: the element of a page's "apply" button,
/// the one clicked in this frame, the page shown and the main page's entry for the game's settings.
const APPLY: u32 = 0x60;
const CLICKED: u32 = 0x6c;
pub const SHOWN: u32 = 0x74;
const GAME_ENTRY: u32 = 0x84;
/// The page of the game's settings: its number and its mask.
const GAME_PAGE: u32 = 3;
const GAME_MASK: u32 = 0x40;

/// Our elements of the menu `menu`, and the language the line names.
#[derive(Clone, Copy)]
struct Slider {
    menu: u32,
    value: u32,
    slider: u32,
    at: usize,
}

static SLIDER: Mutex<Option<Slider>> = Mutex::new(None);

/// The slider's text.
const LANGUAGE_LABELS: Labels = [
    ("de", b"Sprache"),
    ("en", b"Language"),
    ("fr", b"Langue"),
    ("es", b"Idioma"),
    ("pl", b"J\xeazyk"),
    ("hu", b"Nyelv"),
    ("ru", b"\xdf\xe7\xfb\xea"),
];

/// What is below it.
const NEXT_LABELS: Labels = [
    ("de", b"(ab dem n\xe4chsten Start)"),
    ("en", b"(from the next start)"),
    ("fr", b"(au prochain d\xe9marrage)"),
    ("es", b"(desde el pr\xf3ximo inicio)"),
    ("pl", b"(od nast\xeapnego startu)"),
    ("hu", b"(a k\xf6vetkez\xf5 ind\xedt\xe1st\xf3l)"),
    (
        "ru",
        b"(\xf1\xee \xf1\xeb\xe5\xe4\xf3\xfe\xf9\xe5\xe3\xee \xe7\xe0\xef\xf3\xf1\xea\xe0)",
    ),
];

/// The languages' own names: in the release of that language, and in the others, whose letters
/// may lack its own.
const LANGUAGE_NAMES: [(&str, &[u8], &[u8]); 7] = [
    ("de", b"Deutsch", b"Deutsch"),
    ("en", b"English", b"English"),
    ("fr", b"Fran\xe7ais", b"Francais"),
    ("es", b"Espa\xf1ol", b"Espanol"),
    ("pl", b"Polski", b"Polski"),
    ("hu", b"Magyar", b"Magyar"),
    ("ru", b"\xd0\xf3\xf1\xf1\xea\xe8\xe9", b"Russkij"),
];

fn name(language: &str) -> Vec<u8> {
    let found = LANGUAGE_NAMES.iter().find(|n| n.0 == language);
    let Some((_, own, elsewhere)) = found else {
        return language.as_bytes().to_vec();
    };
    let name = if this_language() == language {
        own
    } else {
        elsewhere
    };
    name.to_vec()
}

/// The one to run next: the player's choice, else the one that runs.
fn next(l: &languages::Languages) -> usize {
    let chosen = languages::chosen();
    let at = chosen.and_then(|c| l.list.iter().position(|x| *x == c));
    at.unwrap_or(l.running)
}

/// The menu `this` is being built: the slider, if there is a choice. `at`: 16 bytes for places.
pub(super) fn add(c: &mut Cpu, this: u32, line: &Line, at: u32) {
    let Some(l) = languages::get() else {
        return;
    };
    let m = c.mem();
    const Y: f32 = 0.02;
    let text = line(c, in_language(&LANGUAGE_LABELS), -0.08, Y, RIGHT, 1.0);
    let value = line(c, &name(&l.list[next(l)]), 0.38, Y, LEFT, 1.0);
    let note = line(c, in_language(&NEXT_LABELS), 0.0, Y + 0.11, CENTRED, 0.6);
    for (i, v) in [-0.05, Y, 0.35, Y + 0.08].into_iter().enumerate() {
        m.st32(at + 4 * i as u32, f32::to_bits(v));
    }
    let n = l.list.len() as u32;
    let args = [at, at + 8, 0, (n as f32 - 1.0).to_bits(), n, 1, 0];
    let slider = call_member(c, build().make_slider, this, &args);
    for id in [text, value, note, slider] {
        if let Some(e) = element_at(m, this, id) {
            m.st8(e + 0x15, 0);
            m.st32(e + 0x0c, GAME_MASK);
        }
    }
    *SLIDER.lock().expect("slider") = Some(Slider {
        menu: this,
        value,
        slider,
        at: next(l),
    });
}

/// Our slider of the menu `this`, and its element.
fn ours(m: Mem, this: u32) -> Option<(Slider, u32)> {
    let s = SLIDER.lock().expect("slider").filter(|s| s.menu == this)?;
    Some((s, element_at(m, this, s.slider)?))
}

/// The line names the language `at`.
fn show(m: Mem, l: &languages::Languages, mut s: Slider, at: usize) {
    s.at = at;
    *SLIDER.lock().expect("slider") = Some(s);
    if let Some(e) = element_at(m, s.menu, s.value) {
        set_text(m, e, &name(&l.list[at]));
    }
}

/// The menu found out what was clicked: the page opens with the language as it is, or is applied.
pub(super) fn clicked(c: &mut Cpu, this: u32) {
    let m = c.mem();
    let (Some(l), Some((s, e))) = (languages::get(), ours(m, this)) else {
        return;
    };
    let (id, page) = (m.ld32(this + CLICKED), m.ld32(this + SHOWN));
    if page == GAME_PAGE && id == m.ld32(this + APPLY) {
        if s.at != next(l) {
            languages::choose_next(&l.list[s.at]);
        }
    } else if page != GAME_PAGE && id == m.ld32(this + GAME_ENTRY) {
        let at = next(l);
        show(m, l, s, at);
        m.st32(e + 0x2c, (at as f32).to_bits());
        let knob = m.ld32(e + 0xb0);
        call_member(c, build().move_slider, e, &[knob]);
    }
}

/// After the menu's frame: the player may have moved the slider.
pub(super) fn read(m: Mem, this: u32) {
    let (Some(l), Some((s, e))) = (languages::get(), ours(m, this)) else {
        return;
    };
    let at = f32::from_bits(m.ld32(e + 0x2c)).round();
    let at = at.clamp(0.0, l.list.len() as f32 - 1.0) as usize;
    if at != s.at {
        show(m, l, s, at);
    }
}
