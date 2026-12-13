// SPDX-License-Identifier: MIT
//! The program's settings: `config.json` in the user directory, one object with a section (an
//! object) for each part. The game project keeps its own there (the window, the graphics), and the
//! registry the game's (`advapi32`, section `registry`). What a newer version put in it stays.

use rc_runtime::host;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE: &str = "config.json";

struct Config {
    path: PathBuf,
    root: Map<String, Value>,
    dirty: bool,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);

/// Reads the settings of the user directory `dir`; whether there were any. A file that is no JSON
/// (edited by hand) is kept as `config.json.bad` and begun anew.
pub fn open(dir: &Path) -> bool {
    let path = dir.join(FILE);
    let text = host::read_to_string(&path);
    let root = text.as_deref().and_then(|t| match serde_json::from_str(t) {
        Ok(Value::Object(m)) => Some(m),
        _ => {
            rc_runtime::log!("[config] {}: not an object of JSON", path.display());
            host::write(&dir.join(format!("{FILE}.bad")), t.as_bytes());
            None
        }
    });
    let found = root.is_some();
    *CONFIG.lock().expect("config") = Some(Config {
        path,
        root: root.unwrap_or_default(),
        dirty: false,
    });
    found
}

/// The setting `name` of `section`, if it is set.
pub fn get(section: &str, name: &str) -> Option<Value> {
    let c = CONFIG.lock().expect("config");
    c.as_ref()?.root.get(section)?.get(name).cloned()
}

/// A switch, `default` unless it is set to true or false.
pub fn flag(section: &str, name: &str, default: bool) -> bool {
    get(section, name)
        .and_then(|v| v.as_bool())
        .unwrap_or(default)
}

/// Sets `name` of `section` (written by `save`).
pub fn set(section: &str, name: &str, value: impl Into<Value>) {
    let value = value.into();
    let mut c = CONFIG.lock().expect("config");
    let Some(c) = c.as_mut() else {
        return;
    };
    let s = c.root.entry(section).or_insert_with(|| Map::new().into());
    if !s.is_object() {
        *s = Map::new().into();
    }
    let s = s.as_object_mut().expect("made one");
    if s.get(name) != Some(&value) {
        s.insert(name.to_string(), value);
        c.dirty = true;
    }
}

/// A whole section, and putting one in its place.
pub fn section(name: &str) -> Option<Map<String, Value>> {
    let c = CONFIG.lock().expect("config");
    c.as_ref()?.root.get(name)?.as_object().cloned()
}

pub fn set_section(name: &str, value: Map<String, Value>) {
    let mut c = CONFIG.lock().expect("config");
    if let Some(c) = c.as_mut() {
        let value = Value::Object(value);
        if c.root.get(name) != Some(&value) {
            c.root.insert(name.to_string(), value);
            c.dirty = true;
        }
    }
}

/// Writes the file if anything changed.
pub fn save() {
    let mut c = CONFIG.lock().expect("config");
    let Some(c) = c.as_mut().filter(|c| c.dirty) else {
        return;
    };
    c.dirty = false;
    if let Ok(text) = serde_json::to_string_pretty(&c.root) {
        host::write(&c.path, (text + "\n").as_bytes());
    }
}

/// The tests that use the one open file, one at a time.
#[cfg(test)]
pub(crate) static TESTS: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back() {
        let _one = TESTS.lock();
        let dir = std::env::temp_dir().join(format!("rc-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!open(&dir));
        assert!(flag("graphics", "widescreen", true));
        set("graphics", "widescreen", false);
        set("window", "width", 1280);
        save();
        assert!(open(&dir));
        assert!(!flag("graphics", "widescreen", true));
        assert_eq!(get("window", "width"), Some(1280.into()));
        assert_eq!(get("window", "height"), None);
        // Not JSON: kept beside, begun anew.
        std::fs::write(dir.join(FILE), "{ widescreen").unwrap();
        assert!(!open(&dir));
        assert!(dir.join("config.json.bad").is_file());
        *CONFIG.lock().unwrap() = None;
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
