// SPDX-License-Identifier: MIT
//! OLE as MFC's control containment needs it: class ids from strings, class objects for the
//! COM classes the HLE provides (`small::register_class`), and the few oleaut32 helpers
//! (`BSTR`s, `VARIANT`s) its `IDispatch` calls use.

#![allow(non_snake_case)]

use crate::com::{self, Interface, E_NOINTERFACE, S_OK};
use rc_runtime::cpu::Cpu;
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use std::sync::Mutex;

const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
const CO_E_CLASSSTRING: u32 = 0x8004_01f3;

/// IUnknown {00000000-0000-0000-C000-000000000046}
pub const IID_IUNKNOWN: [u8; 16] = com::guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);
/// IClassFactory {00000001-0000-0000-C000-000000000046}
pub const IID_ICLASSFACTORY: [u8; 16] = com::guid(1, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);

/// A GUID as text, `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
pub fn guid_text(g: &[u8; 16]) -> String {
    let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    let d2 = u16::from_le_bytes([g[4], g[5]]);
    let d3 = u16::from_le_bytes([g[6], g[7]]);
    format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
    )
}

/// The GUID a `{…}` string names.
pub fn parse_guid(s: &str) -> Option<[u8; 16]> {
    let s = s.trim().strip_prefix('{')?.strip_suffix('}')?;
    let p: Vec<&str> = s.split('-').collect();
    let [a, b, c, d, e] = p.as_slice() else {
        return None;
    };
    if (a.len(), b.len(), c.len(), d.len(), e.len()) != (8, 4, 4, 4, 12) {
        return None;
    }
    let d1 = u32::from_str_radix(a, 16).ok()?;
    let d2 = u16::from_str_radix(b, 16).ok()?;
    let d3 = u16::from_str_radix(c, 16).ok()?;
    let tail = format!("{d}{e}");
    let mut d4 = [0u8; 8];
    for (i, v) in d4.iter_mut().enumerate() {
        *v = u8::from_str_radix(&tail[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(com::guid(d1, d2, d3, d4))
}

/// A wide (UTF-16) guest string.
pub fn wide(m: Mem, a: u32) -> String {
    let mut v = Vec::new();
    let mut p = a;
    while v.len() < 4096 {
        let ch = m.ld16(p);
        if ch == 0 {
            break;
        }
        v.push(ch);
        p += 2;
    }
    String::from_utf16_lossy(&v)
}

/// `CLSIDFromString(text, &clsid)`.
fn CLSIDFromString(c: &mut Cpu) {
    let m = c.mem();
    let (text, out) = (c.arg(0), c.arg(1));
    match parse_guid(&wide(m, text)) {
        Some(g) => {
            m.write(out, &g);
            ret_stdcall(c, S_OK, 2)
        }
        None => ret_stdcall(c, CO_E_CLASSSTRING, 2),
    }
}

/// `CLSIDFromProgID(name, &clsid)`: no program ids are registered.
fn CLSIDFromProgID(c: &mut Cpu) {
    ret_stdcall(c, CO_E_CLASSSTRING, 2);
}

// --- Class objects -------------------------------------------------------------------------------

static FACTORIES: Mutex<Vec<crate::small::ComFactory>> = Mutex::new(Vec::new());

/// `CoGetClassObject(clsid, context, server info, iid, &object)`: an IClassFactory for the
/// classes the HLE provides.
fn CoGetClassObject(c: &mut Cpu) {
    let m = c.mem();
    let (clsid, iid, out) = (
        com::read_guid(m, c.arg(0)),
        com::read_guid(m, c.arg(3)),
        c.arg(4),
    );
    m.st32(out, 0);
    let Some(f) = crate::small::class(clsid) else {
        rc_runtime::log!(
            "[ole32] CoGetClassObject: class {} not provided",
            guid_text(&clsid)
        );
        return ret_stdcall(c, REGDB_E_CLASSNOTREG, 5);
    };
    if iid != IID_ICLASSFACTORY && iid != IID_IUNKNOWN {
        return ret_stdcall(c, E_NOINTERFACE, 5);
    }
    let id = {
        let mut v = FACTORIES.lock().expect("ole");
        v.push(f);
        v.len() as u32 - 1
    };
    m.st32(out, com::new_object(m, &CLASS_FACTORY, id));
    ret_stdcall(c, S_OK, 5);
}

fn cf_QueryInterface(c: &mut Cpu) {
    let m = c.mem();
    let (this, iid, out) = (c.arg(0), com::read_guid(m, c.arg(1)), c.arg(2));
    if iid == IID_ICLASSFACTORY || iid == IID_IUNKNOWN {
        com::add_ref_raw(m, this);
        m.st32(out, this);
        ret_stdcall(c, S_OK, 3)
    } else {
        m.st32(out, 0);
        ret_stdcall(c, E_NOINTERFACE, 3)
    }
}

/// `CreateInstance(this, outer, iid, &object)`.
fn cf_CreateInstance(c: &mut Cpu) {
    let m = c.mem();
    let (this, iid, out) = (c.arg(0), com::read_guid(m, c.arg(2)), c.arg(3));
    let f = FACTORIES.lock().expect("ole")[com::id_of(m, this) as usize];
    let obj = f(c, iid);
    m.st32(out, obj);
    ret_stdcall(c, if obj != 0 { S_OK } else { E_NOINTERFACE }, 4);
}

fn cf_LockServer(c: &mut Cpu) {
    ret_stdcall(c, S_OK, 2);
}

static CLASS_FACTORY: Interface = Interface {
    dll: "ole32.dll",
    name: "IClassFactory",
    methods: &[
        ("QueryInterface", Some(cf_QueryInterface)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("CreateInstance", Some(cf_CreateInstance)),
        ("LockServer", Some(cf_LockServer)),
    ],
};

// --- oleaut32: BSTRs ---------------------------------------------------------------------------

/// A BSTR of `units` UTF-16 units copied from `src` (none: zeroed): its address (after the
/// length prefix).
pub fn alloc_bstr(m: Mem, src: u32, units: u32) -> u32 {
    let bytes = units * 2;
    let p = rc_runtime::vm::heap_alloc(m, bytes + 6, true);
    if p == 0 {
        return 0;
    }
    m.st32(p, bytes);
    if src != 0 {
        for i in 0..units {
            m.st16(p + 4 + 2 * i, m.ld16(src + 2 * i));
        }
    }
    m.st16(p + 4 + bytes, 0);
    p + 4
}

/// The text of a BSTR.
pub fn bstr_text(m: Mem, b: u32) -> String {
    if b == 0 {
        return String::new();
    }
    let n = m.ld32(b - 4) / 2;
    let v: Vec<u16> = (0..n.min(65536)).map(|i| m.ld16(b + 2 * i)).collect();
    String::from_utf16_lossy(&v)
}

fn SysAllocString(c: &mut Cpu) {
    let m = c.mem();
    let s = c.arg(0);
    if s == 0 {
        return ret_stdcall(c, 0, 1);
    }
    let mut n = 0;
    while m.ld16(s + 2 * n) != 0 {
        n += 1;
    }
    let b = alloc_bstr(m, s, n);
    ret_stdcall(c, b, 1);
}

fn SysAllocStringLen(c: &mut Cpu) {
    let b = alloc_bstr(c.mem(), c.arg(0), c.arg(1));
    ret_stdcall(c, b, 2);
}

/// `SysAllocStringByteLen(bytes, n)`: `n` bytes, as they are (MFC's ANSI strings).
fn SysAllocStringByteLen(c: &mut Cpu) {
    let m = c.mem();
    let (src, n) = (c.arg(0), c.arg(1));
    let p = rc_runtime::vm::heap_alloc(m, n + 6, true);
    if p == 0 {
        return ret_stdcall(c, 0, 2);
    }
    m.st32(p, n);
    if src != 0 {
        for i in 0..n {
            m.st8(p + 4 + i, m.ld8(src + i));
        }
    }
    m.st16(p + 4 + n, 0);
    ret_stdcall(c, p + 4, 2);
}

fn SysFreeString(c: &mut Cpu) {
    let b = c.arg(0);
    if b != 0 {
        rc_runtime::vm::heap_free(b - 4);
    }
    ret_stdcall(c, 0, 1);
}

fn SysStringLen(c: &mut Cpu) {
    let b = c.arg(0);
    let n = if b == 0 { 0 } else { c.mem().ld32(b - 4) / 2 };
    ret_stdcall(c, n, 1);
}

fn SysStringByteLen(c: &mut Cpu) {
    let b = c.arg(0);
    let n = if b == 0 { 0 } else { c.mem().ld32(b - 4) };
    ret_stdcall(c, n, 1);
}

// --- oleaut32: VARIANTs (16 bytes: type, three reserved words, the value) ------------------------

const VT_EMPTY: u16 = 0;
const VT_BSTR: u16 = 8;
const VT_DISPATCH: u16 = 9;
const VT_UNKNOWN: u16 = 13;
const VT_BYREF: u16 = 0x4000;

fn VariantInit(c: &mut Cpu) {
    let m = c.mem();
    let v = c.arg(0);
    for i in (0..16).step_by(4) {
        m.st32(v + i, 0);
    }
    ret_stdcall(c, 0, 1);
}

fn clear(c: &mut Cpu, v: u32) {
    let m = c.mem();
    let vt = m.ld16(v);
    if vt & VT_BYREF == 0 {
        match vt {
            VT_BSTR => {
                let b = m.ld32(v + 8);
                if b != 0 {
                    rc_runtime::vm::heap_free(b - 4);
                }
            }
            VT_DISPATCH | VT_UNKNOWN => {
                let o = m.ld32(v + 8);
                if o != 0 {
                    let release = m.ld32(m.ld32(o) + 8);
                    rc_runtime::dispatch::call_guest(c, release, &[o]);
                }
            }
            _ => {}
        }
    }
    m.st16(v, VT_EMPTY);
    m.st32(v + 8, 0);
    m.st32(v + 12, 0);
}

fn VariantClear(c: &mut Cpu) {
    let v = c.arg(0);
    clear(c, v);
    ret_stdcall(c, S_OK, 1);
}

/// `VariantCopy(dst, src)`: BSTRs copied, interfaces with a reference more.
fn VariantCopy(c: &mut Cpu) {
    let (dst, src) = (c.arg(0), c.arg(1));
    clear(c, dst);
    let m = c.mem();
    let mut b = [0u8; 16];
    m.read(src, &mut b);
    m.write(dst, &b);
    let vt = m.ld16(src);
    if vt & VT_BYREF == 0 {
        match vt {
            VT_BSTR => {
                let s = m.ld32(src + 8);
                if s != 0 {
                    let n = m.ld32(s - 4);
                    let p = rc_runtime::vm::heap_alloc(m, n + 6, true);
                    for i in 0..n + 6 {
                        m.st8(p + i, m.ld8(s - 4 + i));
                    }
                    m.st32(dst + 8, p + 4);
                }
            }
            VT_DISPATCH | VT_UNKNOWN => {
                let o = m.ld32(src + 8);
                if o != 0 {
                    let add_ref = m.ld32(m.ld32(o) + 4);
                    rc_runtime::dispatch::call_guest(c, add_ref, &[o]);
                }
            }
            _ => {}
        }
    }
    ret_stdcall(c, S_OK, 2);
}

/// `VariantChangeType(dst, src, flags, type)`: only to the same type (a copy).
fn VariantChangeType(c: &mut Cpu) {
    let m = c.mem();
    let (dst, src, vt) = (c.arg(0), c.arg(1), c.arg(3) as u16);
    if m.ld16(src) != vt {
        rc_runtime::log!(
            "[oleaut32] VariantChangeType {} -> {vt}: not provided",
            m.ld16(src)
        );
        return ret_stdcall(c, 0x8002_0005, 4); // DISP_E_TYPEMISMATCH
    }
    if dst != src {
        let mut b = [0u8; 16];
        m.read(src, &mut b);
        m.write(dst, &b);
    }
    ret_stdcall(c, S_OK, 4);
}

pub fn register() {
    imports::register(
        "ole32.dll",
        &[
            (
                "CLSIDFromString",
                CLSIDFromString as rc_runtime::dispatch::GuestFn,
            ),
            ("CLSIDFromProgID", CLSIDFromProgID),
            ("CoGetClassObject", CoGetClassObject),
        ],
    );
    // By name and by the ordinals oleaut32 has always had (MFC asks by ordinal).
    let funcs: &[(&str, u32, rc_runtime::dispatch::GuestFn)] = &[
        ("SysAllocString", 2, SysAllocString),
        ("SysAllocStringLen", 4, SysAllocStringLen),
        ("SysFreeString", 6, SysFreeString),
        ("SysStringLen", 7, SysStringLen),
        ("VariantInit", 8, VariantInit),
        ("VariantClear", 9, VariantClear),
        ("VariantCopy", 10, VariantCopy),
        ("VariantChangeType", 12, VariantChangeType),
        ("SysStringByteLen", 149, SysStringByteLen),
        ("SysAllocStringByteLen", 150, SysAllocStringByteLen),
    ];
    let names: Vec<(String, rc_runtime::dispatch::GuestFn)> = funcs
        .iter()
        .flat_map(|&(n, o, f)| [(n.to_string(), f), (format!("#{o}"), f)])
        .collect();
    let leaked: Vec<(&'static str, rc_runtime::dispatch::GuestFn)> = names
        .into_iter()
        .map(|(n, f)| (&*Box::leak(n.into_boxed_str()), f))
        .collect();
    imports::register("oleaut32.dll", &leaked);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_read_and_written_as_text() {
        let t = "{8856F961-340A-11D0-A96B-00C04FD705A2}";
        let g = parse_guid(t).unwrap();
        assert_eq!(
            g,
            com::guid(
                0x8856_f961,
                0x340a,
                0x11d0,
                [0xa9, 0x6b, 0x00, 0xc0, 0x4f, 0xd7, 0x05, 0xa2]
            )
        );
        assert_eq!(guid_text(&g), t);
        assert!(parse_guid("8856F961").is_none());
    }
}
