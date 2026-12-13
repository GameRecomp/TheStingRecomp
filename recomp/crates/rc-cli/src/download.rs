// SPDX-License-Identifier: MIT
//! `recomp download GAME LANGUAGE`: the game's medium for that language from where the manifest
//! says it is archived (archive.org: the games are abandonware), checked by size and SHA-256.
//! Nothing is downloaded before the user has read the converter page's notice and accepted it.
//! The transfer is curl's, which Linux, macOS and Windows 10 and later have.

use rc_convert::rc_manifest::{self, Manifest};
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

/// What the user accepts before a download: the converter page's notice (`risk` in web/i18n.js).
const RISK: &str =
    "The game is abandonware: no longer sold, but still under copyright. Its copies on \
    archive.org were put there by others, and whether you may download and use them depends \
    on the law where you live. Downloading them is at your own risk.";

/// Show the notice and have the user accept it by typing "yes", once in a run. Anything else, or
/// no input at all (a script without one), is a refusal.
fn accept_risk(accepted: &AtomicBool, input: &mut impl BufRead) -> Result<(), String> {
    if accepted.load(Ordering::Relaxed) {
        return Ok(());
    }
    print!("\n{RISK}\n\nType \"yes\" to accept this and download: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    input
        .read_line(&mut line)
        .map_err(|e| format!("reading the answer: {e}"))?;
    if !line.trim().eq_ignore_ascii_case("yes") {
        println!();
        return Err("not accepted, nothing downloaded".into());
    }
    accepted.store(true, Ordering::Relaxed);
    Ok(())
}

/// The manifests: from the games folder when there is one (a checkout), else the converter's own.
fn manifests(games: &Path) -> Result<Vec<Manifest>, String> {
    match rc_manifest::load_dir(games) {
        Ok(ms) if !ms.is_empty() => Ok(ms),
        _ => rc_convert::lift::manifests(),
    }
}

/// The languages a game is offered in, for messages.
fn languages(m: &Manifest) -> String {
    m.variants
        .iter()
        .map(|v| v.language.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Download `game`'s medium for `language` into `dest` (a folder); its path. Several languages
/// (`de,en`, or `all`): each one's. A file already there with the right hash is kept.
pub fn download(
    games: &Path,
    game: &str,
    language: &str,
    dest: &Path,
) -> Result<Vec<PathBuf>, String> {
    let ms = manifests(games)?;
    let m = ms.iter().find(|m| m.game.id == game).ok_or_else(|| {
        let ids: Vec<_> = ms.iter().map(|m| m.game.id.as_str()).collect();
        format!("unknown game {game:?} (known: {})", ids.join(", "))
    })?;
    let all: Vec<&str> = m.variants.iter().map(|v| v.language.as_str()).collect();
    let wanted = match language {
        "all" => all,
        l => l.split(',').collect(),
    };
    let each = wanted.into_iter().map(|l| download_one(m, l, dest));
    each.collect()
}

fn download_one(m: &Manifest, language: &str, dest: &Path) -> Result<PathBuf, String> {
    let game = &m.game.id;
    let v = m
        .variants
        .iter()
        .find(|v| v.language == language || v.id == language)
        .ok_or_else(|| {
            format!(
                "{} is not offered in {language:?} (languages: {})",
                m.game.title,
                languages(m)
            )
        })?;
    let what = format!("{} ({})", m.game.title, v.language);
    // The medium, and the parts or slices beside it.
    let mut path = None;
    for media in &v.media {
        let p = fetch(&what, media, dest)?;
        path.get_or_insert(p);
    }
    let path = path.ok_or_else(|| format!("{game}/{}: no media", v.id))?;
    // Media that supply files the main one lacks or holds damaged, beside it.
    for s in &v.supplements {
        for md in &s.media {
            fetch(&format!("{what}, supplement"), md, dest)?;
        }
    }
    Ok(path)
}

/// Download one medium into `dest` unless a file with its hash is there; its path.
fn fetch(what: &str, media: &rc_manifest::Media, dest: &Path) -> Result<PathBuf, String> {
    let url = media
        .url
        .as_deref()
        .ok_or_else(|| format!("{}: no download address", media.file))?;
    fs::create_dir_all(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let path = dest.join(&media.file);
    if path.is_file()
        && rc_manifest::sha256_file(&path).ok().as_deref() == Some(media.sha256.as_str())
    {
        println!("{}: already there", path.display());
        return Ok(path);
    }
    static ACCEPTED: AtomicBool = AtomicBool::new(false);
    accept_risk(&ACCEPTED, &mut std::io::stdin().lock())?;
    let part = dest.join(format!("{}.part", media.file));
    println!(
        "download    {what}: {} ({} MiB) from {url}",
        media.file,
        media.size >> 20
    );
    let st = Command::new("curl")
        .args([
            "--fail",
            "--location",
            "--retry",
            "3",
            "--progress-bar",
            "--continue-at",
            "-",
            "--output",
        ])
        .arg(&part)
        .arg(url)
        .status()
        .map_err(|e| format!("curl: {e} (curl is needed to download)"))?;
    if !st.success() {
        return Err(format!("downloading {url} failed ({st})"));
    }
    let size = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    let sha = rc_manifest::sha256_file(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    if size != media.size || sha != media.sha256 {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "{url}: {size} bytes, SHA-256 {sha}; expected {} bytes, {} (the archived file changed?)",
            media.size, media.sha256
        ));
    }
    fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("verified    {}", path.display());
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_yes_accepts_the_risk() {
        for (answer, ok) in [
            ("yes\n", true),
            (" YES \r\n", true),
            ("y\n", false),
            ("no\n", false),
            ("\n", false),
            ("", false),
        ] {
            let accepted = AtomicBool::new(false);
            let r = accept_risk(&accepted, &mut answer.as_bytes());
            assert_eq!(r.is_ok(), ok, "{answer:?}");
            // Accepted once, it is not asked again; refused, it is.
            assert_eq!(accept_risk(&accepted, &mut "".as_bytes()).is_ok(), ok);
        }
    }

    /// The command line shows the same notice as the converter page.
    #[test]
    fn the_notice_is_the_pages() {
        assert!(include_str!("../../../../web/i18n.js").contains(&format!("risk: '{RISK}'")));
    }
}
