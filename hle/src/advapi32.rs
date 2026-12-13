// SPDX-License-Identifier: MIT
//! advapi32: the registry. Keys and values live in memory; the installer's values
//! (`registry-install.txt` in the install, written by `recomp extract`: a line a value,
//! `KEY<TAB>NAME<TAB>TYPE<TAB>HEX`, an empty key `KEY<TAB><TAB>-`) are the defaults, the game's
//! own go over them, into the section `registry` of `config.json` ([`crate::config`]): an object
//! for each key, a number for a REG_DWORD, text for a REG_SZ, `{"type": 3, "hex": "..."}` for the
//! others. In the install's values, `{app}` is the install (`C:\GAME`) and `{src}` the CD drive.

#![allow(non_snake_case)]

use crate::config;
use rc_runtime::cpu::Cpu;
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use rc_runtime::{host, vfs};
use serde_json::{json, Map, Value as Json};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

const ERROR_SUCCESS: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_MORE_DATA: u32 = 234;
const ERROR_NO_MORE_ITEMS: u32 = 259;

/// A value: its name as written, its type, its bytes.
type Value = (String, u32, Vec<u8>);

/// Keys (upper case) and their values by name (upper case).
type Keys = BTreeMap<String, BTreeMap<String, Value>>;

#[derive(Default)]
struct Registry {
    loaded: bool,
    /// Keys (upper case, `HKLM\SOFTWARE\...`) and their values by name (upper case): the name as
    /// written, the type, the bytes.
    keys: Keys,
    /// Those of the install: not the user's, not written back.
    install: Keys,
    /// Open handles: their key.
    handles: BTreeMap<u32, String>,
    next: u32,
    /// The user's changes since loading (to write back).
    dirty: bool,
}

static REG: Mutex<Option<Registry>> = Mutex::new(None);

/// A game project's fixed values: by key (upper case, `HKCU\SOFTWARE\...`) and value name
/// (upper case), the type and bytes a read gets whatever is stored. Writing one stores nothing.
pub type Fixed = fn(key: &str, name: &str) -> Option<(u32, Vec<u8>)>;

static FIXED: Mutex<Option<Fixed>> = Mutex::new(None);

/// Sets the game project's fixed values (settings it keeps as it wants them).
pub fn set_fixed(f: Fixed) {
    *FIXED.lock().expect("fixed values") = Some(f);
}

fn fixed(key: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let f = *FIXED.lock().expect("fixed values");
    f.and_then(|f| f(key, &name.to_ascii_uppercase()))
}

static DEFAULTS: Mutex<Option<Fixed>> = Mutex::new(None);

/// Sets the game project's defaults: what a read gets of a value that nothing set.
pub fn set_defaults(f: Fixed) {
    *DEFAULTS.lock().expect("defaults") = Some(f);
}

fn default(key: &str, name: &str) -> Option<(u32, Vec<u8>)> {
    let f = *DEFAULTS.lock().expect("defaults");
    f.and_then(|f| f(key, &name.to_ascii_uppercase()))
}

/// Whether a key (upper case) is there.
pub type There = fn(key: &str) -> bool;

static THERE: Mutex<Option<There>> = Mutex::new(None);

/// Sets which keys (upper case) are there before anything was stored in them: those the fixed
/// values and defaults are for. A game that finds no key does not ask for the values in it.
pub fn set_there(f: There) {
    *THERE.lock().expect("keys") = Some(f);
}

static INSTALL: Mutex<&[(&str, &str, &str)]> = Mutex::new(&[]);

/// Sets what stands in for the installer's entries when the install has none: keys, names and texts.
pub fn set_install(entries: &'static [(&'static str, &'static str, &'static str)]) {
    *INSTALL.lock().expect("install") = entries;
}

/// The user's values before `config.json`: read once, into it.
const OLD_USER_FILE: &str = "registry.txt";
const SECTION: &str = "registry";
const INSTALL_FILE: &str = "registry-install.txt";

fn root_name(h: u32) -> Option<&'static str> {
    Some(match h {
        0x8000_0000 => "HKCR",
        0x8000_0001 => "HKCU",
        0x8000_0002 => "HKLM",
        0x8000_0003 => "HKU",
        0x8000_0005 => "HKCC",
        _ => return None,
    })
}

fn expand(v: &[u8]) -> Vec<u8> {
    let s = String::from_utf8_lossy(v);
    let cd = format!("{}:", vfs::CD_DRIVE);
    s.replace("{app}", vfs::GAME_ROOT)
        .replace("{src}", &cd)
        .into_bytes()
}

fn parse_into(keys: &mut Keys, text: &str, expand_vars: bool) {
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let [key, name, kind, hex] = parts.as_slice() else {
            continue;
        };
        let k = keys.entry(key.to_ascii_uppercase()).or_default();
        if *kind == "-" {
            continue;
        }
        let mut data: Vec<u8> = (0..hex.len() / 2)
            .filter_map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok())
            .collect();
        let kind: u32 = kind.parse().unwrap_or(1);
        if expand_vars && matches!(kind, 1 | 2) {
            data = expand(&data);
        }
        k.insert(name.to_ascii_uppercase(), (name.to_string(), kind, data));
    }
}

fn reg() -> MutexGuard<'static, Option<Registry>> {
    let mut g = REG.lock().expect("registry");
    if g.as_ref().is_none_or(|r| !r.loaded) {
        let mut r = Registry {
            loaded: true,
            next: 0x0000_0e00,
            ..Registry::default()
        };
        let v = vfs::get();
        if let Some(t) = host::read_to_string(&v.game_dir.join(INSTALL_FILE)) {
            parse_into(&mut r.install, &t, true);
        } else {
            for (key, name, text) in *INSTALL.lock().expect("install") {
                let k = r.install.entry(key.to_ascii_uppercase()).or_default();
                let data = [text.as_bytes(), b"\0"].concat();
                k.insert(name.to_ascii_uppercase(), (name.to_string(), 1, data));
            }
        }
        r.keys = r.install.clone();
        // The keys every Windows has: MFC opens HKCU's Software before its own below, and
        // without it keeps no setting at all.
        for root in ["HKCU", "HKLM"] {
            r.keys.entry(format!("{root}\\SOFTWARE")).or_default();
        }
        if let Some(s) = config::section(SECTION) {
            from_json(&mut r.keys, &s);
        } else if let Some(t) = v
            .user_dir
            .as_ref()
            .and_then(|d| host::read_to_string(&d.join(OLD_USER_FILE)))
        {
            parse_into(&mut r.keys, &t, false);
            r.dirty = true;
            save(&mut r);
        }
        *g = Some(r);
    }
    g
}

fn save(r: &mut Registry) {
    if !r.dirty {
        return;
    }
    r.dirty = false;
    config::set_section(SECTION, to_json(&r.keys, &r.install));
    config::save();
}

/// The values of `keys` that `install` has not got so, as the section's JSON.
fn to_json(keys: &Keys, install: &Keys) -> Map<String, Json> {
    let mut out = Map::new();
    for (key, values) in keys {
        let mut section = Map::new();
        for (id, v) in values {
            if install.get(key).and_then(|k| k.get(id)) == Some(v) {
                continue;
            }
            let (name, kind, data) = v;
            let value = match (kind, data.as_slice()) {
                (4, &[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]).into(),
                // Text with its NUL and nothing after it, as it is written back.
                (1, [text @ .., 0]) if !text.contains(&0) => crate::codepage::decode(text).into(),
                _ => {
                    let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
                    json!({ "type": kind, "hex": hex })
                }
            };
            section.insert(name.clone(), value);
        }
        if !section.is_empty() {
            out.insert(key.clone(), section.into());
        }
    }
    out
}

fn from_json(keys: &mut Keys, section: &Map<String, Json>) {
    for (key, values) in section {
        let k = keys.entry(key.to_ascii_uppercase()).or_default();
        for (name, v) in values.as_object().into_iter().flatten() {
            let value = match v {
                Json::Number(n) => {
                    let n = n.as_i64().unwrap_or(0) as u32;
                    Some((4, n.to_le_bytes().to_vec()))
                }
                Json::Bool(b) => Some((4, u32::from(*b).to_le_bytes().to_vec())),
                Json::String(s) => Some((1, crate::codepage::encode(s))),
                _ => v["hex"].as_str().map(|hex| {
                    let data = (0..hex.len() / 2)
                        .filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok());
                    (v["type"].as_u64().unwrap_or(3) as u32, data.collect())
                }),
            };
            if let Some((kind, mut data)) = value {
                if v.is_string() {
                    data.push(0);
                }
                k.insert(name.to_ascii_uppercase(), (name.clone(), kind, data));
            }
        }
    }
}

/// The full key name of `parent` and `sub`.
fn full_key(r: &Registry, parent: u32, sub: &str) -> Option<String> {
    let base = match root_name(parent) {
        Some(n) => n.to_string(),
        None => r.handles.get(&parent)?.clone(),
    };
    let sub = sub.trim_matches('\\');
    Some(if sub.is_empty() {
        base
    } else {
        format!("{base}\\{}", sub.to_ascii_uppercase())
    })
}

fn sub_str(m: Mem, p: u32) -> String {
    if p == 0 {
        String::new()
    } else {
        crate::codepage::decode(&m.cstr(p, 512))
    }
}

fn open(c: &mut Cpu, parent: u32, sub: u32, out: u32, create: bool) -> u32 {
    let m = c.mem();
    let sub = sub_str(m, sub);
    let mut g = reg();
    let r = g.as_mut().expect("loaded");
    let Some(key) = full_key(r, parent, &sub) else {
        return 6; // ERROR_INVALID_HANDLE
    };
    if !r.keys.contains_key(&key) {
        let there = *THERE.lock().expect("keys");
        if !create && !there.is_some_and(|f| f(&key)) {
            return ERROR_FILE_NOT_FOUND;
        }
        // The key and its parents.
        let mut k = String::new();
        for part in key.split('\\') {
            if !k.is_empty() {
                k.push('\\');
            }
            k.push_str(part);
            r.keys.entry(k.clone()).or_default();
        }
        r.dirty = true;
        save(r);
    }
    let h = r.next;
    r.next += 4;
    r.handles.insert(h, key);
    m.st32(out, h);
    ERROR_SUCCESS
}

fn RegOpenKeyExA(c: &mut Cpu) {
    let (p, sub, out) = (arg(c, 0), arg(c, 1), arg(c, 4));
    let e = open(c, p, sub, out, false);
    ret_stdcall(c, e, 5);
}

fn RegOpenKeyA(c: &mut Cpu) {
    let (p, sub, out) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let e = open(c, p, sub, out, false);
    ret_stdcall(c, e, 3);
}

fn RegCreateKeyExA(c: &mut Cpu) {
    let (p, sub, out, disp) = (arg(c, 0), arg(c, 1), arg(c, 7), arg(c, 8));
    let e = open(c, p, sub, out, true);
    if disp != 0 {
        c.mem().st32(disp, 2); // REG_OPENED_EXISTING_KEY
    }
    ret_stdcall(c, e, 9);
}

fn RegCreateKeyA(c: &mut Cpu) {
    let (p, sub, out) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let e = open(c, p, sub, out, true);
    ret_stdcall(c, e, 3);
}

fn RegCloseKey(c: &mut Cpu) {
    let h = arg(c, 0);
    if let Some(r) = reg().as_mut() {
        r.handles.remove(&h);
    }
    ret_stdcall(c, ERROR_SUCCESS, 1);
}

fn RegFlushKey(c: &mut Cpu) {
    if let Some(r) = reg().as_mut() {
        save(r);
    }
    ret_stdcall(c, ERROR_SUCCESS, 1);
}

/// `RegQueryValueExA(key, name, reserved, &type, data, &size)`.
fn RegQueryValueExA(c: &mut Cpu) {
    let m = c.mem();
    let (h, name, ty, data, size) = (
        arg(c, 0),
        sub_str(m, arg(c, 1)),
        arg(c, 3),
        arg(c, 4),
        arg(c, 5),
    );
    let v = {
        let g = reg();
        let r = g.as_ref().expect("loaded");
        full_key(r, h, "").and_then(|k| {
            if let Some((kind, bytes)) = fixed(&k, &name) {
                return Some((name.clone(), kind, bytes));
            }
            let set = r
                .keys
                .get(&k)
                .and_then(|k| k.get(&name.to_ascii_uppercase()));
            set.cloned()
                .or_else(|| default(&k, &name).map(|(kind, bytes)| (name.clone(), kind, bytes)))
        })
    };
    let e = match v {
        None => ERROR_FILE_NOT_FOUND,
        Some((_, kind, bytes)) => {
            if ty != 0 {
                m.st32(ty, kind);
            }
            let cap = if size != 0 { m.ld32(size) } else { 0 };
            let e = if data != 0 && cap < bytes.len() as u32 {
                ERROR_MORE_DATA
            } else {
                if data != 0 {
                    m.write(data, &bytes);
                }
                ERROR_SUCCESS
            };
            if size != 0 {
                m.st32(size, bytes.len() as u32);
            }
            e
        }
    };
    ret_stdcall(c, e, 6);
}

/// `RegQueryValueA(key, sub, data, &size)`: the default value of a subkey.
fn RegQueryValueA(c: &mut Cpu) {
    let m = c.mem();
    let (h, sub, data, size) = (arg(c, 0), sub_str(m, arg(c, 1)), arg(c, 2), arg(c, 3));
    let v = {
        let g = reg();
        let r = g.as_ref().expect("loaded");
        full_key(r, h, &sub).and_then(|k| r.keys.get(&k)?.get("").cloned())
    };
    let bytes = v.map(|x| x.2).unwrap_or_else(|| vec![0]);
    if data != 0 {
        let cap = if size != 0 { m.ld32(size) } else { 0 };
        if cap >= bytes.len() as u32 {
            m.write(data, &bytes);
        }
    }
    if size != 0 {
        m.st32(size, bytes.len() as u32);
    }
    ret_stdcall(c, ERROR_SUCCESS, 4);
}

fn set_value(m: Mem, h: u32, sub: &str, name: &str, kind: u32, data: u32, n: u32) -> u32 {
    let mut bytes = vec![0u8; n as usize];
    m.read(data, &mut bytes);
    let mut g = reg();
    let r = g.as_mut().expect("loaded");
    let Some(key) = full_key(r, h, sub) else {
        return 6;
    };
    if fixed(&key, name).is_some() {
        return ERROR_SUCCESS;
    }
    r.keys
        .entry(key)
        .or_default()
        .insert(name.to_ascii_uppercase(), (name.to_string(), kind, bytes));
    r.dirty = true;
    save(r);
    ERROR_SUCCESS
}

fn RegSetValueExA(c: &mut Cpu) {
    let m = c.mem();
    let (h, name, kind, data, n) = (
        arg(c, 0),
        sub_str(m, arg(c, 1)),
        arg(c, 3),
        arg(c, 4),
        arg(c, 5),
    );
    let e = set_value(m, h, "", &name, kind, data, n);
    ret_stdcall(c, e, 6);
}

/// `RegSetValueA(key, sub, REG_SZ, text, n)`: the default value of a subkey.
fn RegSetValueA(c: &mut Cpu) {
    let m = c.mem();
    let (h, sub, data) = (arg(c, 0), sub_str(m, arg(c, 1)), arg(c, 3));
    let n = m.cstr(data, 4096).len() as u32 + 1;
    let e = set_value(m, h, &sub, "", 1, data, n);
    ret_stdcall(c, e, 5);
}

fn RegDeleteValueA(c: &mut Cpu) {
    let m = c.mem();
    let (h, name) = (arg(c, 0), sub_str(m, arg(c, 1)).to_ascii_uppercase());
    let mut g = reg();
    let r = g.as_mut().expect("loaded");
    let found = full_key(r, h, "")
        .and_then(|k| r.keys.get_mut(&k)?.remove(&name))
        .is_some();
    if found {
        r.dirty = true;
        save(r);
    }
    drop(g);
    ret_stdcall(
        c,
        if found {
            ERROR_SUCCESS
        } else {
            ERROR_FILE_NOT_FOUND
        },
        2,
    );
}

fn RegDeleteKeyA(c: &mut Cpu) {
    let m = c.mem();
    let (h, sub) = (arg(c, 0), sub_str(m, arg(c, 1)));
    let mut g = reg();
    let r = g.as_mut().expect("loaded");
    let found = full_key(r, h, &sub).is_some_and(|k| {
        let prefix = format!("{k}\\");
        r.keys.retain(|x, _| *x != k && !x.starts_with(&prefix));
        true
    });
    r.dirty = true;
    save(r);
    drop(g);
    ret_stdcall(
        c,
        if found {
            ERROR_SUCCESS
        } else {
            ERROR_FILE_NOT_FOUND
        },
        2,
    );
}

/// `RegEnumKeyA(key, index, name, size)`: the subkeys one level below.
fn RegEnumKeyA(c: &mut Cpu) {
    let m = c.mem();
    let (h, i, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let name = {
        let g = reg();
        let r = g.as_ref().expect("loaded");
        full_key(r, h, "").and_then(|k| {
            let prefix = format!("{k}\\");
            r.keys
                .keys()
                .filter_map(|x| x.strip_prefix(&prefix))
                .filter(|rest| !rest.contains('\\'))
                .nth(i as usize)
                .map(str::to_string)
        })
    };
    let e = match name {
        Some(s) if (s.len() as u32) < n => {
            crate::msvcrt::put_bytes(m, buf, s.as_bytes());
            ERROR_SUCCESS
        }
        Some(_) => ERROR_MORE_DATA,
        None => ERROR_NO_MORE_ITEMS,
    };
    ret_stdcall(c, e, 4);
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register(
        "advapi32.dll",
        table![
            RegOpenKeyExA,
            RegOpenKeyA,
            RegCreateKeyExA,
            RegCreateKeyA,
            RegCloseKey,
            RegFlushKey,
            RegQueryValueExA,
            RegQueryValueA,
            RegSetValueExA,
            RegSetValueA,
            RegDeleteValueA,
            RegDeleteKeyA,
            RegEnumKeyA,
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_parse() {
        let mut r = Registry::default();
        parse_into(&mut r.keys, "HKLM\\SOFTWARE\\neoSoftware\\DerClou!2\tCdPath\t1\t7b7372637d5c47616d6500\nHKCU\\X\t\t-\t\n", true);
        let v = &r.keys["HKLM\\SOFTWARE\\NEOSOFTWARE\\DERCLOU!2"]["CDPATH"];
        assert_eq!(v.1, 1);
        assert_eq!(v.2, b"D:\\Game\0");
        assert!(r.keys["HKCU\\X"].is_empty());
    }

    #[test]
    fn the_users_values_as_json() {
        let mut keys = Keys::new();
        let k = keys.entry("HKCU\\SOFTWARE\\GAME".into()).or_default();
        let mut put = |name: &str, kind: u32, data: &[u8]| {
            k.insert(name.to_uppercase(), (name.into(), kind, data.to_vec()));
        };
        put("Volume", 4, &[100, 0, 0, 0]);
        put("Negative", 4, &[255, 255, 255, 255]);
        put("Name", 1, b"R\xfcckkehr\0");
        put("Empty", 1, b"\0");
        put("Unfinished", 1, b"abc");
        put("Two", 1, b"a\0b\0");
        put("Bytes", 3, &[1, 2, 0xff]);
        let mut install = Keys::new();
        install.insert("HKLM\\SOFTWARE\\GAME".into(), {
            BTreeMap::from([("PATH".into(), ("Path".into(), 1, b"C:\0".to_vec()))])
        });
        let mut all = keys.clone();
        all.extend(install.clone());
        let json = to_json(&all, &install);
        assert_eq!(json.len(), 1, "the install's are not the user's");
        let game = &json["HKCU\\SOFTWARE\\GAME"];
        assert_eq!(game["Volume"], 100);
        assert_eq!(game["Name"], "R\u{fc}ckkehr");
        let mut back = Keys::new();
        from_json(&mut back, &json);
        assert_eq!(back, keys);
    }
}
