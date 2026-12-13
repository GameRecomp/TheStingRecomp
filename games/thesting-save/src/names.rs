// SPDX-License-Identifier: MIT
//! Readable names for the numbers in a saved game.

use crate::{Kind, BURGLARIES};

/// The burglaries in the game's order (its menu's texts `MENU_BURG_1` to `_18`).
pub const BURGLARY: [&str; BURGLARIES] = [
    "gas_station",
    "corner_shop",
    "cinema",
    "hotel",
    "greenhouse",
    "boxing_club",
    "printing_house",
    "morgue",
    "mausoleum",
    "cannery",
    "westend_villa",
    "neo_office",
    "museum",
    "bank",
    "barracks",
    "harbour",
    "power_station",
    "ministry_of_light",
];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Item => "item",
            Kind::Loot => "loot",
            Kind::Tool => "tool",
            Kind::Immobile => "immobile",
            Kind::CharacterA => "character_a",
            Kind::CharacterB => "character_b",
            Kind::CharacterC => "character_c",
            Kind::Door => "door",
            Kind::Window => "window",
            Kind::Car => "car",
        }
    }
    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// What tools work on, in the order of their values.
pub const MATERIALS: [&str; 4] = ["glass", "wood", "steel", "high_tech"];

const DAY: i32 = 86_400_000;

/// A time of day in milliseconds as `17:49:25.120`.
pub fn clock(ms: i32) -> Option<String> {
    (0..DAY).contains(&ms).then(|| {
        let s = ms / 1000;
        format!(
            "{:02}:{:02}:{:02}.{:03}",
            s / 3600,
            s / 60 % 60,
            s % 60,
            ms % 1000
        )
    })
}

/// [`clock`] undone; seconds and their fraction may be left out.
pub fn from_clock(text: &str) -> Option<i32> {
    let (whole, part) = text.split_once('.').unwrap_or((text, "0"));
    let mut n = [0i32; 3];
    let fields: Vec<&str> = whole.split(':').collect();
    if !(2..=3).contains(&fields.len()) || part.len() > 3 {
        return None;
    }
    for (n, f) in n.iter_mut().zip(&fields) {
        *n = f.parse::<u8>().ok()?.into();
    }
    let part: i32 = format!("{part:0<3}").parse::<u16>().ok()?.into();
    let ok = n[0] < 24 && n[1] < 60 && n[2] < 60;
    ok.then(|| ((n[0] * 60 + n[1]) * 60 + n[2]) * 1000 + part)
}

/// When it was saved, as the game writes it (`(29/11/2026  06:18)`), as `2026-11-29 06:18`, if
/// it can be turned back.
pub fn saved_at(text: &str) -> Option<String> {
    let part = |a: usize, b: usize| text.get(a..b);
    let date = format!(
        "{}-{}-{} {}",
        part(7, 11)?,
        part(4, 6)?,
        part(1, 3)?,
        part(13, 18)?
    );
    (from_saved_at(&date).as_deref() == Some(text)).then_some(date)
}

/// [`saved_at`] undone.
pub fn from_saved_at(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let form = b.len() == 16
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b' ',
            13 => *c == b':',
            _ => c.is_ascii_digit(),
        });
    form.then(|| {
        format!(
            "({}/{}/{}  {})",
            &text[8..10],
            &text[5..7],
            &text[..4],
            &text[11..]
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        assert_eq!(clock(64_165).as_deref(), Some("00:01:04.165"));
        for ms in [0, 64_165, DAY - 1] {
            assert_eq!(from_clock(&clock(ms).unwrap()), Some(ms));
        }
        assert_eq!(from_clock("17:30"), Some(63_000_000));
        assert_eq!(from_clock("17:30:00.5"), Some(63_000_500));
        assert_eq!((clock(-1), clock(DAY)), (None, None));
        for wrong in ["24:00", "1", "1:2:3:4", "a:b", ""] {
            assert_eq!(from_clock(wrong), None, "{wrong}");
        }
        let game = "(29/11/2026  06:18)";
        assert_eq!(saved_at(game).as_deref(), Some("2026-11-29 06:18"));
        assert_eq!(from_saved_at("2026-11-29 06:18").as_deref(), Some(game));
        assert_eq!(saved_at("(29/11/2026 06:18)"), None);
        assert_eq!(saved_at("Börse"), None);
    }
}
