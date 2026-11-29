// SPDX-License-Identifier: MIT
//! shlwapi's path helpers (six) and shell32's drag and drop and folder browser (refused: the
//! game's developer tools ask for folders).

#![allow(non_snake_case)]

use crate::msvcrt::{bytes, put_bytes};
use rc_runtime::cpu::Cpu;
use rc_runtime::imports::{self, ret_stdcall};

fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

/// `PathAppendA(path, more)`: joined with one backslash.
fn PathAppendA(c: &mut Cpu) {
    let m = c.mem();
    let (p, more) = (arg(c, 0), arg(c, 1));
    let mut a = bytes(m, p);
    let b = bytes(m, more);
    let b = b.strip_prefix(b"\\").unwrap_or(&b);
    if !a.is_empty() && !matches!(a.last(), Some(b'\\')) {
        a.push(b'\\');
    }
    a.extend_from_slice(b);
    put_bytes(m, p, &a);
    ret_stdcall(c, 1, 2);
}

fn name_start(s: &[u8]) -> usize {
    s.iter()
        .rposition(|&b| b == b'\\' || b == b'/' || b == b':')
        .map_or(0, |i| i + 1)
}

fn ext_start(s: &[u8]) -> Option<usize> {
    let n = name_start(s);
    s[n..].iter().rposition(|&b| b == b'.').map(|i| n + i)
}

fn PathFindFileNameA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let n = name_start(&bytes(m, p)) as u32;
    ret_stdcall(c, p + n, 1);
}

fn PathRemoveExtensionA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let s = bytes(m, p);
    if let Some(e) = ext_start(&s) {
        m.st8(p + e as u32, 0);
    }
    ret_stdcall(c, 0, 1);
}

fn PathRenameExtensionA(c: &mut Cpu) {
    let m = c.mem();
    let (p, ext) = (arg(c, 0), arg(c, 1));
    let mut s = bytes(m, p);
    if let Some(e) = ext_start(&s) {
        s.truncate(e);
    }
    s.extend(bytes(m, ext));
    put_bytes(m, p, &s);
    ret_stdcall(c, 1, 2);
}

/// `PathRemoveFileSpecA`: the last component goes (a root's backslash stays).
fn PathRemoveFileSpecA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let s = bytes(m, p);
    let cut = s.iter().rposition(|&b| b == b'\\' || b == b'/');
    let r = match cut {
        Some(i) => {
            let keep = if i == 2 && s.get(1) == Some(&b':') || i == 0 {
                i + 1
            } else {
                i
            };
            m.st8(p + keep as u32, 0);
            u32::from(keep < s.len())
        }
        None => {
            let had = !s.is_empty();
            m.st8(p, 0);
            u32::from(had)
        }
    };
    ret_stdcall(c, r, 1);
}

/// `StrFormatByteSizeA(n, buffer, size)`: "123 Bytes", "1,23 KB" as Explorer writes it.
fn StrFormatByteSizeA(c: &mut Cpu) {
    let m = c.mem();
    let (n, buf, cap) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let f = f64::from(n);
    let s = if n < 1024 {
        format!("{n} Bytes")
    } else if n < 1 << 20 {
        format!("{:.2} KB", f / 1024.0)
    } else if n < 1 << 30 {
        format!("{:.2} MB", f / f64::from(1u32 << 20))
    } else {
        format!("{:.2} GB", f / f64::from(1u32 << 30))
    };
    let b: Vec<u8> = s.bytes().take(cap.saturating_sub(1) as usize).collect();
    if cap > 0 {
        put_bytes(m, buf, &b);
    }
    ret_stdcall(c, buf, 3);
}

fn DragQueryFileA(c: &mut Cpu) {
    ret_stdcall(c, 0, 4);
}

fn DragFinish(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn SHBrowseForFolderA(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn SHGetPathFromIDListA(c: &mut Cpu) {
    let buf = arg(c, 1);
    if buf != 0 {
        c.mem().st8(buf, 0);
    }
    ret_stdcall(c, 0, 2);
}

fn SHGetMalloc(c: &mut Cpu) {
    let out = arg(c, 0);
    if out != 0 {
        c.mem().st32(out, 0);
    }
    ret_stdcall(c, 0x8000_4005, 1); // E_FAIL
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register(
        "shlwapi.dll",
        table![
            PathAppendA,
            PathFindFileNameA,
            PathRemoveExtensionA,
            PathRenameExtensionA,
            PathRemoveFileSpecA,
            StrFormatByteSizeA
        ],
    );
    imports::register(
        "shell32.dll",
        table![
            DragQueryFileA,
            DragFinish,
            SHBrowseForFolderA,
            SHGetPathFromIDListA,
            SHGetMalloc
        ],
    );
}
