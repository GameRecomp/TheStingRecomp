// SPDX-License-Identifier: MIT
//! The saved games and the plans of burglaries as JSON (`Savegame/gameNNN.json`,
//! `Savegame/CurrentPlans/planNNN.json` and `Savegame/gameNNN_plans/planNNN.json`, the forms:
//! `thesting_save`). The game goes on reading, listing, copying and writing its `.gam` and `.pln`;
//! the file system hands it the bytes it knows and takes them (`vfs::Keeper`). A file in the
//! original's form is read as ever; written again, the JSON takes its place.

use rc_runtime::{host, vfs};
use std::path::{Path, PathBuf};
use thesting_save::{charset, File};

struct Saves;

pub fn register() {
    vfs::set_keeper(&Saves);
}

/// The original's ending of what the game keeps in this folder: its saved games, the plans.
fn ending(folder: &str) -> Option<&'static str> {
    let folder = folder.to_ascii_lowercase();
    let mut parts = folder.trim_end_matches('\\').rsplit('\\');
    let (last, above) = (parts.next()?, parts.next()?);
    if last == "savegame" {
        return Some(".gam");
    }
    let plans = last == "currentplans" || last.strip_suffix("_plans").is_some_and(is_game);
    (above == "savegame" && plans).then_some(".pln")
}

/// `name` without `ending` (whatever its case).
fn stem<'a>(name: &'a str, ending: &str) -> Option<&'a str> {
    let at = name.len().checked_sub(ending.len())?;
    let there = name.get(at..)?.eq_ignore_ascii_case(ending);
    there.then(|| &name[..at])
}

fn numbered(name: &str, what: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let number = name.strip_prefix(what);
    number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_game(name: &str) -> bool {
    numbered(name, "game")
}

/// Whether the game calls a file of this kind so (without its ending).
fn is_ours(stem: &str, ending: &str) -> bool {
    numbered(stem, if ending == ".gam" { "game" } else { "plan" })
}

/// The JSON's path beside the original's.
fn json_path(path: &str) -> String {
    format!("{}.json", &path[..path.len() - 4])
}

/// What the JSON file `p` holds, the names in it that mean nothing told in the log.
fn read_json(p: &Path) -> Result<File, String> {
    let text = host::read_to_string(p).ok_or("cannot be read")?;
    let (file, unknown) = File::import(&text)?;
    for name in unknown {
        rc_runtime::log!("[saves] {}: {name}: no such name, left out", p.display());
    }
    Ok(file)
}

/// The code page of the release's texts.
fn code_page() -> u16 {
    match crate::patches::this_language() {
        "pl" | "hu" => 1250,
        "ru" => 1251,
        _ => 1252,
    }
}

impl vfs::Keeper for Saves {
    fn keeps(&self, path: &str) -> bool {
        let Some((folder, name)) = path.rsplit_once('\\') else {
            return false;
        };
        ending(folder).is_some_and(|e| stem(name, e).is_some_and(|s| is_ours(s, e)))
    }

    fn file(&self, path: &str) -> Option<PathBuf> {
        vfs::host_path(&json_path(path)).or_else(|| vfs::host_path(path))
    }

    fn listed(&self, folder: &str, name: &str) -> Option<String> {
        let ours = ending(folder).and_then(|e| {
            let stem = stem(name, ".json").filter(|s| is_ours(s, e))?;
            Some(format!("{stem}{e}"))
        });
        Some(ours.unwrap_or_else(|| name.to_string()))
    }

    fn read(&self, path: &str) -> Option<Vec<u8>> {
        let Some(p) = vfs::host_path(&json_path(path)) else {
            // The original's, as it is.
            return host::read(&vfs::host_path(path)?).ok();
        };
        match read_json(&p) {
            Ok(s) => Some(s.to_bytes()),
            Err(e) => {
                rc_runtime::log!("[saves] {}: {e}", p.display());
                None
            }
        }
    }

    fn write(&self, path: &str, data: &[u8]) {
        if let Err(e) = write(path, data) {
            rc_runtime::log!("[saves] {path}: {e}");
        }
    }

    fn remove(&self, path: &str) -> bool {
        // Both: else the older one came back.
        [json_path(path), path.to_owned()]
            .iter()
            .filter_map(|p| vfs::host_path_for_write(p))
            .filter(|p| host::remove_file(p))
            .count()
            > 0
    }
}

/// Writes a whole file or none: the old one stays until the new one is there.
fn put(target: &Path, data: &[u8]) -> Result<(), String> {
    let mut new = target.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    let how = host::Open {
        write: true,
        create: true,
        truncate: true,
        ..host::Open::default()
    };
    let written = host::File::open(&new, how).and_then(|mut f| {
        f.write_all(data)?;
        f.flush()
    });
    if let Err(e) = written {
        host::remove_file(&new);
        return Err(format!("{}: {e}", target.display()));
    }
    if !host::rename(&new, target) {
        return Err(format!("{} cannot be written", target.display()));
    }
    Ok(())
}

fn write(path: &str, data: &[u8]) -> Result<(), String> {
    let place = |p: &str| vfs::host_path_for_write(p).ok_or("no place for it");
    let (target, original) = (place(&json_path(path))?, place(path)?);
    // A file somebody changed and that cannot be read is not written over.
    if host::is_file(&target) && read_json(&target).is_err() {
        host::rename(&target, &target.with_extension("unreadable.json"));
    }
    let file = match File::from_bytes(data) {
        // (What comes back must be what the game wrote, to the byte.)
        Ok(f) if f.to_bytes() == data => f,
        other => {
            // Something in it we do not know: better the original's form than a lost file.
            put(&original, data)?;
            host::remove_file(&target);
            let why = other.err().unwrap_or_else(|| "not the same again".into());
            return Err(format!("{why}; kept in the original's form"));
        }
    };
    let page = code_page();
    let name = |n: u32| Some(charset::decode(&crate::patches::object_name(n)?, page));
    let text = file.export(page, &name);
    put(&target, text.as_bytes())?;
    if host::is_file(&original) {
        host::remove_file(&original);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rc_runtime::vfs::Keeper;

    fn game(money: i32) -> Vec<u8> {
        let text = format!(
            "{{\"format\": \"thesting-save\", \"version\": 1, \"name\": \"Börse\",
            \"saved_at\": \"2026-12-13 17:00\", \"game\": {{\"money\": {money}}}}}"
        );
        File::import(&text).unwrap().0.to_bytes()
    }

    /// The game writes, lists and reads its file; on the host there is the JSON.
    #[test]
    fn the_json_takes_the_place_of_the_original() {
        let dir = std::env::temp_dir().join(format!("thesting-saves-{}", std::process::id()));
        let saves = dir.join("user/Savegame");
        std::fs::create_dir_all(&saves).unwrap();
        std::fs::create_dir_all(dir.join("game")).unwrap();
        vfs::init(&dir.join("game"), Some(dir.join("user")));
        register();
        let path = vfs::absolute("Savegame\\game001.gam");
        let (gam, json) = (saves.join("game001.gam"), saves.join("game001.json"));
        assert!(Saves.keeps(&path) && Saves.keeps(&path.to_lowercase()));
        for other in [
            "Savegame\\game001.json",
            "Savegame\\game.gam",
            "Savegame\\gamexyz.gam",
            "Data\\game001.gam",
        ] {
            assert!(!Saves.keeps(&vfs::absolute(other)), "{other}");
        }
        let listed = || -> Vec<String> {
            let all = vfs::list("Savegame").unwrap();
            all.into_iter().map(|f| f.1).collect()
        };
        assert_eq!(Saves.read(&path), None);
        assert!(!Saves.remove(&path));

        // The original's is read as it is, and nothing is written for it.
        std::fs::write(&gam, game(7)).unwrap();
        assert_eq!(Saves.read(&path), Some(game(7)));
        assert!(!json.exists());

        // Saved, it is JSON, and the other one is gone.
        Saves.write(&path, &game(1234));
        assert!(!gam.exists());
        let text = std::fs::read_to_string(&json).unwrap();
        assert!(text.contains("\"money\": 1234") && text.contains("\"name\": \"Börse\""));
        assert_eq!(Saves.read(&path), Some(game(1234)));
        assert_eq!(vfs::behind(&path), Some(json.clone()));
        assert_eq!(listed(), ["game001.gam"]);

        // With both there the JSON counts, and there is one in the list.
        std::fs::write(&gam, game(7)).unwrap();
        assert_eq!(Saves.read(&path), Some(game(1234)));
        assert_eq!(listed(), ["game001.gam"]);

        // Copied to another place, also from a file of another name.
        assert!(vfs::copy("Savegame\\game001.gam", "Savegame\\game002.gam"));
        assert!(saves.join("game002.json").is_file());
        assert!(vfs::copy("Savegame\\game002.gam", "temp.tmp"));
        assert_eq!(
            std::fs::read(dir.join("user/temp.tmp")).unwrap(),
            game(1234)
        );
        assert!(vfs::remove("Savegame\\game002.gam"));
        assert!(!saves.join("game002.json").exists());

        // The plans beside it are of the same kind.
        let plan = "{\"format\": \"thesting-plan\", \"version\": 1, \"burglary\": \"bank\"}";
        let plan = File::import(plan).unwrap().0.to_bytes();
        let current = vfs::absolute("Savegame\\CurrentPlans\\plan000.pln");
        assert!(Saves.keeps(&current));
        assert!(!Saves.keeps(&vfs::absolute("Savegame\\plan000.pln")));
        Saves.write(&current, &plan);
        assert!(vfs::copy(&current, "Savegame\\game001_plans\\plan000.pln"));
        let copied = saves.join("game001_plans/plan000.json");
        assert!(std::fs::read_to_string(copied).unwrap().contains("bank"));
        let all = vfs::list("Savegame\\game001_plans").unwrap();
        assert_eq!(all[0].1, "plan000.pln");

        // What we do not know stays in the original's form, and that counts.
        let mut strange = game(5);
        strange.push(1);
        Saves.write(&path, &strange);
        assert!(!json.exists());
        assert_eq!(Saves.read(&path), Some(strange));

        // One that cannot be read is kept aside when its place is used again.
        std::fs::write(&json, &text[..text.len() / 2]).unwrap();
        assert_eq!(Saves.read(&path), None);
        Saves.write(&path, &game(9));
        assert_eq!(Saves.read(&path), Some(game(9)));
        let aside = std::fs::read_to_string(saves.join("game001.unreadable.json")).unwrap();
        assert_eq!(aside, text[..text.len() / 2]);

        // Deleted, neither comes back.
        std::fs::write(&gam, game(7)).unwrap();
        assert!(Saves.remove(&path));
        assert!(!gam.exists() && !json.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
