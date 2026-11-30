// SPDX-License-Identifier: MIT
//! advapi32: the registry. Keys and values live in memory; the installer's values
//! (`registry-install.txt` in the install, written by `recomp extract`) are the defaults, the
//! game's own changes go to `registry.txt` in the user directory, which is read over them. Both
//! files have a line a value: `KEY<TAB>NAME<TAB>TYPE<TAB>HEX` (an empty key: `KEY<TAB><TAB>-`).
//! In values, Inno's `{app}` is the install (`C:\GAME`) and `{src}` the CD drive.

#![allow(non_snake_case)]

use rc_runtime::cpu::Cpu;
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use rc_runtime::{host, vfs};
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

#[derive(Default)]
struct Registry {
    loaded: bool,
    /// Keys (upper case, `HKLM\SOFTWARE\...`) and their values by name (upper case): the name as
    /// written, the type, the bytes.
    keys: BTreeMap<String, BTreeMap<String, Value>>,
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

const USER_FILE: &str = "registry.txt";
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

fn parse_into(reg: &mut Registry, text: &str, expand_vars: bool) {
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        let [key, name, kind, hex] = parts.as_slice() else {
            continue;
        };
        let k = reg.keys.entry(key.to_ascii_uppercase()).or_default();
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
            parse_into(&mut r, &t, true);
        }
        if let Some(t) = v
            .user_dir
            .as_ref()
            .and_then(|d| host::read_to_string(&d.join(USER_FILE)))
        {
            parse_into(&mut r, &t, false);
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
    let Some(dir) = vfs::get().user_dir else {
        return;
    };
    let mut out = String::new();
    for (key, values) in &r.keys {
        if values.is_empty() {
            out.push_str(&format!("{key}\t\t-\t\n"));
        }
        for (name, kind, data) in values.values() {
            let hex: String = data.iter().map(|b| format!("{b:02x}")).collect();
            out.push_str(&format!("{key}\t{name}\t{kind}\t{hex}\n"));
        }
    }
    host::write(&dir.join(USER_FILE), out.as_bytes());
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
        if !create {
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
            r.keys.get(&k)?.get(&name.to_ascii_uppercase()).cloned()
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
        parse_into(&mut r, "HKLM\\SOFTWARE\\neoSoftware\\DerClou!2\tCdPath\t1\t7b7372637d5c47616d6500\nHKCU\\X\t\t-\t\n", true);
        let v = &r.keys["HKLM\\SOFTWARE\\NEOSOFTWARE\\DERCLOU!2"]["CDPATH"];
        assert_eq!(v.1, 1);
        assert_eq!(v.2, b"D:\\Game\0");
        assert!(r.keys["HKCU\\X"].is_empty());
    }
}
