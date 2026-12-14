// SPDX-License-Identifier: MIT
//! The game's one window that asks for a text (the name of a saved game, of a plan): with fingers or a
//! gamepad a keyboard on the screen, in the release's language and code page.

use super::*;
use rc_hle::screen_keyboard::{self, Layout};
use thesting_save::charset;

/// The letters of each release, as its language's keyboards have them, accents in a row of their
/// own where there are many.
const ROWS: [(&str, &[&str]); 7] = [
    (
        "de",
        &["1234567890", "qwertzuiopü", "asdfghjklöä", "yxcvbnmß,.-"],
    ),
    (
        "en",
        &["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm,.-!"],
    ),
    (
        "fr",
        &[
            "1234567890",
            "azertyuiop",
            "qsdfghjklm",
            "wxcvbn,.-'",
            "éèêàâçùîôû",
        ],
    ),
    (
        "es",
        &[
            "1234567890",
            "qwertyuiop",
            "asdfghjklñ",
            "zxcvbnm,.-",
            "áéíóúü¡!¿?",
        ],
    ),
    (
        "pl",
        &[
            "1234567890",
            "qwertyuiop",
            "asdfghjkl'",
            "zxcvbnm,.-",
            "ąćęłńóśźż!",
        ],
    ),
    (
        "hu",
        &[
            "1234567890",
            "qwertzuiop",
            "asdfghjklé",
            "yxcvbnm,.-",
            "áíóöőúüű!?",
        ],
    ),
    (
        "ru",
        &["1234567890", "йцукенгшщзхъ", "фывапролджэё", "ячсмитьбю,.-"],
    ),
];

fn rows(language: &str) -> &'static [&'static str] {
    let found = ROWS.iter().find(|(l, _)| *l == language);
    found.unwrap_or(&ROWS[1]).1
}

fn encode(c: char) -> Option<u8> {
    let mut text = [0; 4];
    let code = charset::encode(c.encode_utf8(&mut text), code_page(this_language()))?;
    code.first().copied()
}

/// The keyboard while the game asks and the player uses fingers, else none: not with a keyboard, a
/// mouse or a gamepad, which take over as soon as they are used.
pub fn update(m: Mem) {
    let asked = m.ld8(build().typing) != 0;
    let wanted = rc_platform::touch::in_use() || rc_platform::gamepad::in_use();
    let screen = action_menu::screen(m).filter(|_| asked && wanted);
    let Some(((w, h), margin)) = screen else {
        return screen_keyboard::hide();
    };
    let layout = Layout {
        rows: rows(this_language()),
        encode,
    };
    screen_keyboard::show(layout, ((w as i32 + 2 * margin) as f32, h as f32));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each release's letters are in its code page, the large ones too.
    #[test]
    fn every_letter_can_be_written() {
        for (language, rows) in ROWS {
            let page = code_page(language);
            for c in rows.iter().flat_map(|r| r.chars()) {
                let large: String = c.to_uppercase().collect();
                assert!(charset::encode(&c.to_string(), page).is_some(), "{c}");
                assert!(charset::encode(&large, page).is_some(), "{large}");
                assert!(large.chars().chain([c]).all(screen_keyboard::has), "{c}");
            }
        }
        assert_eq!(rows("de")[1], "qwertzuiopü");
        assert_eq!(rows("xx"), rows("en"));
    }
}
