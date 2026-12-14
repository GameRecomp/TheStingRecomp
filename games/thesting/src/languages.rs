// SPDX-License-Identifier: MIT
//! Several languages in one package. The releases differ in their executable and in most of their
//! files, so each language is an install of its own, `lang/<language>/` (what their files have in
//! common is there once: `rc_runtime::pieces`); `recomp-languages.txt`
//! (`rc_convert::install::Multi`) names them, a line each: the language, and the name of its
//! executable's native code. While developing, `orig/thesting` with its `cd-<language>` folders is such a package too.
//!
//! The language is the player's choice (the options menu, `patches`), else the system's, else
//! English. Another one is another program: it begins with the next start.

use rc_hle::config;
use rc_runtime::host;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// `rc_convert::install::LANGUAGES_FILE`.
const FILE: &str = "recomp-languages.txt";
/// The releases' languages, in the order of `docs/TARGETS.md`.
const KNOWN: [&str; 7] = ["de", "en", "fr", "es", "pl", "hu", "ru"];
const SECTION: &str = "game";
const LANGUAGE: &str = "language";

/// The package's languages, and which of them runs.
pub struct Languages {
    pub list: Vec<String>,
    pub running: usize,
}

static LANGUAGES: OnceLock<Languages> = OnceLock::new();

/// The languages, if the package has several.
pub fn get() -> Option<&'static Languages> {
    LANGUAGES.get().filter(|l| l.list.len() > 1)
}

/// Where the game is: its folder, the name of its executable's code, and the folder below the
/// user's that its saved games are kept in (each language's own: the releases are different
/// builds).
pub struct Place {
    pub dir: PathBuf,
    /// (A browser's page has loaded the code already.)
    #[cfg_attr(target_family = "wasm", allow(dead_code))]
    pub code: Option<String>,
    pub user: Option<String>,
}

/// The game in `root`: itself, or of a package of several languages the one to run.
pub fn find(root: &Path) -> Place {
    let text = host::read_to_string(&root.join(FILE)).unwrap_or_default();
    rc_runtime::pieces::load(root);
    let mut found: Vec<(String, PathBuf, Option<String>)> = text
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            let language = words.next()?.to_string();
            let dir = root.join("lang").join(&language);
            Some((language, dir, words.next().map(str::to_string)))
        })
        .collect();
    if found.is_empty() {
        found = KNOWN
            .iter()
            .map(|l| (l.to_string(), root.join(format!("cd-{l}")), None))
            .filter(|(_, dir, _)| host::is_file(&dir.join("recomp-variant.txt")))
            .collect();
    }
    if found.is_empty() {
        return Place {
            dir: root.to_path_buf(),
            code: None,
            user: None,
        };
    }
    let list: Vec<String> = found.iter().map(|f| f.0.clone()).collect();
    // (In a browser the page has chosen, as this would: it brings the language's code.)
    let wanted = host::env("RC_LANGUAGE").or_else(chosen);
    let running = choose(&list, wanted.as_deref(), system().as_deref());
    let (language, dir, code) = found.swap_remove(running);
    rc_runtime::log!("thesting: {} languages, {language} runs", list.len());
    let _ = LANGUAGES.set(Languages { list, running });
    Place {
        dir,
        code,
        user: Some(language),
    }
}

/// The player's choice.
pub fn chosen() -> Option<String> {
    Some(config::get(SECTION, LANGUAGE)?.as_str()?.to_string())
}

/// The player chose a language, for the next start.
pub fn choose_next(language: &str) {
    config::set(SECTION, LANGUAGE, language);
    config::save();
}

/// The system's language (`de`).
pub fn system() -> Option<String> {
    let tag = host::env("RC_SYSTEM_LANGUAGE").or_else(rc_platform::system_language);
    tag.as_deref().map(primary)
}

/// The language of a tag: `de` of `de_AT.UTF-8`, `en` of `en-GB`.
fn primary(tag: &str) -> String {
    let end = tag.find(|c: char| !c.is_ascii_alphabetic());
    tag[..end.unwrap_or(tag.len())].to_ascii_lowercase()
}

/// Which of `list`: the player's choice, the system's language (a tag: `de_AT.UTF-8`, `en-GB`),
/// English, the first.
fn choose(list: &[String], chosen: Option<&str>, system: Option<&str>) -> usize {
    let system = system.map(primary);
    let found = [chosen, system.as_deref(), Some("en")]
        .into_iter()
        .flatten()
        .find_map(|want| list.iter().position(|l| l == want));
    found.unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_players_choice_then_the_systems() {
        let list: Vec<String> = ["de", "en", "ru"].map(String::from).to_vec();
        assert_eq!(choose(&list, Some("ru"), Some("de_DE")), 2);
        assert_eq!(choose(&list, None, Some("de_AT.UTF-8")), 0);
        assert_eq!(choose(&list, None, Some("ru-RU")), 2);
        assert_eq!(choose(&list, Some("fr"), Some("it")), 1, "English");
        assert_eq!(choose(&list[..1], None, None), 0);
    }
}
