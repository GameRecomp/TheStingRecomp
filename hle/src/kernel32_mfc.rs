// SPDX-License-Identifier: MIT
//! kernel32 beyond what TechnoMage needed: what MFC 4.2, MSVCIRT and The Sting import (84
//! functions). Movable memory (`Global*`, `Local*`) is plain heap memory whose handle is its
//! address; critical sections are the guest's own structure, waited for cooperatively; thread
//! local storage is per guest thread; resources are looked up in the mapped images.

#![allow(non_snake_case)]

use crate::kernel32::{filetime, guest_str, put_str, set_error, try_take, ERROR_INVALID_HANDLE};
use crate::msvcrt::{bytes, put_bytes};
use rc_runtime::cpu::Cpu;
use rc_runtime::handles::{self, Object};
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use rc_runtime::{clock, host, vfs, vm};
use std::collections::BTreeMap;
use std::io::SeekFrom;
use std::sync::Mutex;

fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

// --- strings ----------------------------------------------------------------------------------

fn lstrlenA(c: &mut Cpu) {
    let n = bytes(c.mem(), arg(c, 0)).len() as u32;
    ret_stdcall(c, n, 1);
}

fn lstrcpyA(c: &mut Cpu) {
    let m = c.mem();
    let (d, s) = (arg(c, 0), arg(c, 1));
    put_bytes(m, d, &bytes(m, s));
    ret_stdcall(c, d, 2);
}

fn lstrcpynA(c: &mut Cpu) {
    let m = c.mem();
    let (d, s, n) = (arg(c, 0), arg(c, 1), arg(c, 2) as usize);
    if n > 0 {
        let b = m.cstr(s, n - 1);
        put_bytes(m, d, &b);
    }
    ret_stdcall(c, d, 3);
}

fn lstrcatA(c: &mut Cpu) {
    let m = c.mem();
    let (d, s) = (arg(c, 0), arg(c, 1));
    let mut b = bytes(m, d);
    b.extend(bytes(m, s));
    put_bytes(m, d, &b);
    ret_stdcall(c, d, 2);
}

fn compare(a: &[u8], b: &[u8], fold: bool) -> u32 {
    let f = |x: &u8| if fold { x.to_ascii_lowercase() } else { *x };
    match a.iter().map(f).cmp(b.iter().map(f)) {
        std::cmp::Ordering::Less => u32::MAX,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn lstrcmpA(c: &mut Cpu) {
    let m = c.mem();
    let r = compare(&bytes(m, arg(c, 0)), &bytes(m, arg(c, 1)), false);
    ret_stdcall(c, r, 2);
}

fn lstrcmpiA(c: &mut Cpu) {
    let m = c.mem();
    let r = compare(&bytes(m, arg(c, 0)), &bytes(m, arg(c, 1)), true);
    ret_stdcall(c, r, 2);
}

fn wide(m: Mem, a: u32) -> Vec<u16> {
    let mut v = Vec::new();
    let mut p = a;
    loop {
        let ch = m.ld16(p);
        if ch == 0 || v.len() > 0x8000 {
            break;
        }
        v.push(ch);
        p += 2;
    }
    v
}

fn lstrlenW(c: &mut Cpu) {
    let n = if arg(c, 0) == 0 {
        0
    } else {
        wide(c.mem(), arg(c, 0)).len() as u32
    };
    ret_stdcall(c, n, 1);
}

fn lstrcpyW(c: &mut Cpu) {
    let m = c.mem();
    let (d, s) = (arg(c, 0), arg(c, 1));
    let w = wide(m, s);
    for (i, ch) in w.iter().chain(std::iter::once(&0)).enumerate() {
        m.st16(d + 2 * i as u32, *ch);
    }
    ret_stdcall(c, d, 2);
}

/// `GetStringTypeExA(locale, CT_CTYPE1, text, n, types)`: the "C" classes of each byte.
fn GetStringTypeExA(c: &mut Cpu) {
    let m = c.mem();
    let (s, n, out) = (arg(c, 2), arg(c, 3) as i32, arg(c, 4));
    let b = if n < 0 {
        bytes(m, s)
    } else {
        m.cstr(s, n as usize)
    };
    for (i, &ch) in b.iter().enumerate() {
        let ch_c = ch as char;
        let mut t = 0u16;
        if ch_c.is_ascii_uppercase() || (0xc0..=0xde).contains(&ch) && ch != 0xd7 {
            t |= 0x1 | 0x100;
        }
        if ch_c.is_ascii_lowercase() || (0xdf..=0xff).contains(&ch) && ch != 0xf7 {
            t |= 0x2 | 0x100;
        }
        if ch_c.is_ascii_digit() {
            t |= 0x4;
        }
        if matches!(ch, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
            t |= 0x8;
        }
        if ch_c.is_ascii_punctuation() {
            t |= 0x10;
        }
        if ch < 0x20 || ch == 0x7f {
            t |= 0x20;
        }
        if matches!(ch, b' ' | b'\t') {
            t |= 0x40;
        }
        if ch_c.is_ascii_hexdigit() {
            t |= 0x80;
        }
        m.st16(out + 2 * i as u32, t);
    }
    ret_stdcall(c, 1, 5);
}

/// The locale: German for the German executable, English otherwise.
fn lcid() -> u32 {
    if vfs::exe_name().eq_ignore_ascii_case("Clou2.exe") {
        0x0407
    } else {
        0x0409
    }
}

fn GetThreadLocale(c: &mut Cpu) {
    ret_stdcall(c, lcid(), 0);
}

fn GetUserDefaultLCID(c: &mut Cpu) {
    ret_stdcall(c, lcid(), 0);
}

fn IsDBCSLeadByte(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn MulDiv(c: &mut Cpu) {
    let (a, b, d) = (
        i64::from(arg(c, 0) as i32),
        i64::from(arg(c, 1) as i32),
        i64::from(arg(c, 2) as i32),
    );
    let r = if d == 0 {
        -1
    } else {
        let p = a * b;
        let half = d.abs() / 2;
        let q = if (p < 0) != (d < 0) {
            (p - half * p.signum()) / d
        } else {
            (p + half * p.signum()) / d
        };
        q.clamp(i64::from(i32::MIN), i64::from(i32::MAX))
    };
    ret_stdcall(c, r as i32 as u32, 3);
}

fn FormatMessageA(c: &mut Cpu) {
    // No message texts: callers fall back to their own.
    ret_stdcall(c, 0, 7);
}

fn SetLastError(c: &mut Cpu) {
    set_error(arg(c, 0));
    ret_stdcall(c, 0, 1);
}

fn IsBadReadPtr(c: &mut Cpu) {
    ret_stdcall(c, u32::from(arg(c, 0) == 0), 2);
}

fn IsBadStringPtrA(c: &mut Cpu) {
    ret_stdcall(c, u32::from(arg(c, 0) == 0), 2);
}

fn IsBadStringPtrW(c: &mut Cpu) {
    IsBadStringPtrA(c)
}

// --- movable memory -----------------------------------------------------------------------------

const GMEM_ZEROINIT: u32 = 0x40;

fn global_alloc(c: &mut Cpu) {
    let (flags, size) = (arg(c, 0), arg(c, 1));
    let a = vm::heap_alloc(c.mem(), size, flags & GMEM_ZEROINIT != 0);
    ret_stdcall(c, a, 2);
}

fn GlobalAlloc(c: &mut Cpu) {
    global_alloc(c)
}

fn LocalAlloc(c: &mut Cpu) {
    global_alloc(c)
}

fn global_realloc(c: &mut Cpu) {
    let (h, size, flags) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let a = if h == 0 {
        vm::heap_alloc(c.mem(), size, flags & GMEM_ZEROINIT != 0)
    } else {
        vm::heap_realloc(c.mem(), h, size.max(1), flags & GMEM_ZEROINIT != 0)
    };
    ret_stdcall(c, a, 3);
}

fn GlobalReAlloc(c: &mut Cpu) {
    global_realloc(c)
}

fn LocalReAlloc(c: &mut Cpu) {
    global_realloc(c)
}

fn global_free(c: &mut Cpu) {
    let h = arg(c, 0);
    if h != 0 {
        vm::heap_free(h);
    }
    ret_stdcall(c, 0, 1);
}

fn GlobalFree(c: &mut Cpu) {
    global_free(c)
}

fn LocalFree(c: &mut Cpu) {
    global_free(c)
}

fn same(c: &mut Cpu) {
    let h = arg(c, 0);
    ret_stdcall(c, h, 1);
}

fn GlobalLock(c: &mut Cpu) {
    same(c)
}

fn LocalLock(c: &mut Cpu) {
    same(c)
}

fn GlobalHandle(c: &mut Cpu) {
    same(c)
}

fn unlock(c: &mut Cpu) {
    set_error(0);
    ret_stdcall(c, 0, 1);
}

fn GlobalUnlock(c: &mut Cpu) {
    unlock(c)
}

fn LocalUnlock(c: &mut Cpu) {
    unlock(c)
}

fn GlobalSize(c: &mut Cpu) {
    let n = vm::heap_size(arg(c, 0)).unwrap_or(0);
    ret_stdcall(c, n, 1);
}

fn GlobalFlags(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn VirtualProtect(c: &mut Cpu) {
    let old = arg(c, 3);
    if old != 0 {
        c.mem().st32(old, 0x04);
    }
    ret_stdcall(c, 1, 4);
}

// --- interlocked, critical sections, thread local storage ------------------------------------

fn InterlockedIncrement(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let v = m.ld32(p).wrapping_add(1);
    m.st32(p, v);
    ret_stdcall(c, v, 1);
}

fn InterlockedDecrement(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let v = m.ld32(p).wrapping_sub(1);
    m.st32(p, v);
    ret_stdcall(c, v, 1);
}

fn InterlockedExchange(c: &mut Cpu) {
    let m = c.mem();
    let (p, v) = (arg(c, 0), arg(c, 1));
    let old = m.ld32(p);
    m.st32(p, v);
    ret_stdcall(c, old, 2);
}

// CRITICAL_SECTION: DebugInfo, LockCount, RecursionCount, OwningThread, LockSemaphore,
// SpinCount. Guest threads run one at a time, so a section another thread holds is waited
// for by letting the others run.

fn InitializeCriticalSection(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    for i in (0..24).step_by(4) {
        m.st32(p + i, 0);
    }
    m.st32(p + 4, u32::MAX);
    ret_stdcall(c, 0, 1);
}

fn DeleteCriticalSection(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn EnterCriticalSection(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let me = rc_runtime::threads::current();
    let mut spins = 0u32;
    loop {
        let owner = m.ld32(p + 12);
        if owner == 0 || owner == me {
            m.st32(p + 12, me);
            m.st32(p + 8, m.ld32(p + 8) + 1);
            m.st32(p + 4, m.ld32(p + 4).wrapping_add(1));
            break;
        }
        spins += 1;
        if spins > 1_000_000 {
            rc_runtime::dispatch::fatal(&format!(
                "EnterCriticalSection({p:#x}): held by thread {owner} for good"
            ));
        }
        crate::yield_waiting(c);
    }
    ret_stdcall(c, 0, 1);
}

fn LeaveCriticalSection(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let n = m.ld32(p + 8).saturating_sub(1);
    m.st32(p + 8, n);
    m.st32(p + 4, m.ld32(p + 4).wrapping_sub(1));
    if n == 0 {
        m.st32(p + 12, 0);
    }
    ret_stdcall(c, 0, 1);
}

struct Tls {
    used: Vec<bool>,
    values: BTreeMap<(u32, u32), u32>,
}

static TLS: Mutex<Tls> = Mutex::new(Tls {
    used: Vec::new(),
    values: BTreeMap::new(),
});

fn with_tls<R>(f: impl FnOnce(&mut Tls) -> R) -> R {
    let mut t = TLS.lock().expect("tls");
    if t.used.is_empty() {
        t.used = vec![false; 64];
    }
    f(&mut t)
}

fn TlsAlloc(c: &mut Cpu) {
    let i = with_tls(|t| {
        let i = t.used.iter().position(|u| !u)?;
        t.used[i] = true;
        Some(i as u32)
    });
    ret_stdcall(c, i.unwrap_or(u32::MAX), 0);
}

fn TlsFree(c: &mut Cpu) {
    let i = arg(c, 0);
    with_tls(|t| {
        if let Some(u) = t.used.get_mut(i as usize) {
            *u = false;
        }
        t.values.retain(|k, _| k.1 != i);
    });
    ret_stdcall(c, 1, 1);
}

fn TlsSetValue(c: &mut Cpu) {
    let (i, v) = (arg(c, 0), arg(c, 1));
    let me = rc_runtime::threads::current();
    with_tls(|t| t.values.insert((me, i), v));
    ret_stdcall(c, 1, 2);
}

fn TlsGetValue(c: &mut Cpu) {
    let i = arg(c, 0);
    let me = rc_runtime::threads::current();
    let v = with_tls(|t| t.values.get(&(me, i)).copied().unwrap_or(0));
    set_error(0);
    ret_stdcall(c, v, 1);
}

fn DisableThreadLibraryCalls(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

// --- events, mutexes, waiting, threads -------------------------------------------------------

fn CreateEventA(c: &mut Cpu) {
    let (manual, initial) = (arg(c, 1) != 0, arg(c, 2) != 0);
    let h = handles::insert(Object::Event {
        set: initial,
        manual,
    });
    ret_stdcall(c, h, 4);
}

fn set_event(h: u32, to: bool) -> bool {
    handles::with(h, |o| match o {
        Object::Event { set, .. } => {
            *set = to;
            true
        }
        _ => false,
    })
    .unwrap_or(false)
}

fn SetEvent(c: &mut Cpu) {
    let ok = set_event(arg(c, 0), true);
    ret_stdcall(c, u32::from(ok), 1);
}

fn ResetEvent(c: &mut Cpu) {
    let ok = set_event(arg(c, 0), false);
    ret_stdcall(c, u32::from(ok), 1);
}

fn ReleaseMutex(c: &mut Cpu) {
    let ok = handles::with(arg(c, 0), |o| match o {
        Object::Mutex { owned } if *owned > 0 => {
            *owned -= 1;
            true
        }
        _ => false,
    })
    .unwrap_or(false);
    ret_stdcall(c, u32::from(ok), 1);
}

/// `WaitForMultipleObjects(n, handles, all, timeout)`: the others run until one (or all) of the
/// objects is signalled; a finite timeout gives up after one round.
fn WaitForMultipleObjects(c: &mut Cpu) {
    let m = c.mem();
    let (n, hs, all, timeout) = (arg(c, 0), arg(c, 1), arg(c, 2) != 0, arg(c, 3));
    let list: Vec<u32> = (0..n).map(|i| m.ld32(hs + 4 * i)).collect();
    for round in 0.. {
        if all {
            let ready: Vec<bool> = list.iter().map(|&h| try_take(h).unwrap_or(false)).collect();
            if ready.iter().all(|&r| r) {
                return ret_stdcall(c, 0, 4);
            }
        } else if let Some(i) = list.iter().position(|&h| try_take(h).unwrap_or(false)) {
            return ret_stdcall(c, i as u32, 4);
        }
        if timeout != u32::MAX && round > 0 {
            return ret_stdcall(c, 0x102, 4); // WAIT_TIMEOUT
        }
        if round > 1_000_000 {
            rc_runtime::dispatch::fatal("WaitForMultipleObjects would never return");
        }
        crate::yield_waiting(c);
    }
    unreachable!()
}

fn ResumeThread(c: &mut Cpu) {
    ret_stdcall(c, 1, 1);
}

fn SuspendThread(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

fn SetThreadAffinityMask(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

fn GetProcessAffinityMask(c: &mut Cpu) {
    let m = c.mem();
    let (p, s) = (arg(c, 1), arg(c, 2));
    m.st32(p, 1);
    m.st32(s, 1);
    ret_stdcall(c, 1, 3);
}

fn DuplicateHandle(c: &mut Cpu) {
    let (src, out) = (arg(c, 1), arg(c, 3));
    if out != 0 {
        c.mem().st32(out, src);
    }
    ret_stdcall(c, 1, 7);
}

fn GetProcessVersion(c: &mut Cpu) {
    ret_stdcall(c, 0x0004_0000, 1);
}

fn GetTickCount(c: &mut Cpu) {
    let ms = (clock::ticks_ns() / 1_000_000) as u32;
    ret_stdcall(c, ms, 0);
}

fn Beep(c: &mut Cpu) {
    ret_stdcall(c, 1, 2);
}

// --- atoms ------------------------------------------------------------------------------------

static ATOMS: Mutex<Vec<Option<String>>> = Mutex::new(Vec::new());

fn atom_of(name: &str) -> Option<u32> {
    ATOMS
        .lock()
        .expect("atoms")
        .iter()
        .position(|a| a.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(name)))
        .map(|i| 0xc000 + i as u32)
}

fn GlobalAddAtomA(c: &mut Cpu) {
    let name = guest_str(c.mem(), arg(c, 0));
    let a = atom_of(&name).unwrap_or_else(|| {
        let mut t = ATOMS.lock().expect("atoms");
        t.push(Some(name));
        0xc000 + t.len() as u32 - 1
    });
    ret_stdcall(c, a, 1);
}

fn GlobalFindAtomA(c: &mut Cpu) {
    let name = guest_str(c.mem(), arg(c, 0));
    ret_stdcall(c, atom_of(&name).unwrap_or(0), 1);
}

fn GlobalDeleteAtom(c: &mut Cpu) {
    let a = arg(c, 0);
    if let Some(i) = a.checked_sub(0xc000) {
        if let Some(e) = ATOMS.lock().expect("atoms").get_mut(i as usize) {
            *e = None;
        }
    }
    ret_stdcall(c, 0, 1);
}

fn GlobalGetAtomNameA(c: &mut Cpu) {
    let m = c.mem();
    let (a, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let name = a.checked_sub(0xc000).and_then(|i| {
        ATOMS
            .lock()
            .expect("atoms")
            .get(i as usize)
            .cloned()
            .flatten()
    });
    let r = match name {
        Some(s) => put_str(m, buf, n, &s),
        None => 0,
    };
    ret_stdcall(c, r, 3);
}

// --- resources ----------------------------------------------------------------------------------

/// A resource name or type as `FindResourceA` takes it: an integer id or a string.
#[derive(Debug, PartialEq)]
enum ResName {
    Id(u32),
    Name(String),
}

fn res_name(m: Mem, p: u32) -> ResName {
    if p < 0x1_0000 {
        return ResName::Id(p);
    }
    let s = guest_str(m, p);
    match s.strip_prefix('#').and_then(|n| n.parse().ok()) {
        Some(id) => ResName::Id(id),
        None => ResName::Name(s.to_ascii_uppercase()),
    }
}

/// The entry of a resource directory at `dir` that matches `want` (`None`: the first one).
fn res_entry(m: Mem, root: u32, dir: u32, want: Option<&ResName>) -> Option<u32> {
    let named = u32::from(m.ld16(dir + 12));
    let ids = u32::from(m.ld16(dir + 14));
    for i in 0..named + ids {
        let e = dir + 16 + 8 * i;
        let (name, off) = (m.ld32(e), m.ld32(e + 4));
        let matches = match want {
            None => true,
            Some(ResName::Id(id)) => name & 0x8000_0000 == 0 && name == *id,
            Some(ResName::Name(n)) => {
                name & 0x8000_0000 != 0 && {
                    let s = root + (name & 0x7fff_ffff);
                    let len = u32::from(m.ld16(s));
                    let text: String = (0..len)
                        .map(|k| char::from_u32(u32::from(m.ld16(s + 2 + 2 * k))).unwrap_or('?'))
                        .collect();
                    text.eq_ignore_ascii_case(n)
                }
            }
        };
        if matches {
            return Some(off);
        }
    }
    None
}

/// The resource data entry of `type`/`name` in the module at `base` (first language).
fn find_resource(m: Mem, base: u32, ty: &ResName, name: &ResName) -> Option<u32> {
    if m.ld16(base) != 0x5a4d {
        return None;
    }
    let pe = base + m.ld32(base + 0x3c);
    let rva = m.ld32(pe + 24 + 96 + 8 * 2);
    if rva == 0 {
        return None;
    }
    let root = base + rva;
    let t = res_entry(m, root, root, Some(ty))?;
    let n = res_entry(m, root, root + (t & 0x7fff_ffff), Some(name))?;
    let l = res_entry(m, root, root + (n & 0x7fff_ffff), None)?;
    (l & 0x8000_0000 == 0).then_some(root + l)
}

/// Another executable whose resources come before the executable's own (the English CD's
/// executable for the English data on the French build): its base and size in guest memory.
static DONOR: Mutex<Option<(u32, u32)>> = Mutex::new(None);

/// Map `pe`'s headers and resource section into guest memory as a resource donor for the
/// executable. False if it is no PE with resources.
pub fn set_resource_donor(m: Mem, pe: &[u8]) -> bool {
    let le32 = |o: usize| {
        pe.get(o..o + 4)
            .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
    };
    let le16 = |o: usize| {
        pe.get(o..o + 2)
            .map(|b| u16::from_le_bytes(b.try_into().unwrap()))
    };
    let Some(h) = le32(0x3c).map(|x| x as usize) else {
        return false;
    };
    if pe.get(h..h + 4) != Some(b"PE\0\0") {
        return false;
    }
    let (Some(n), Some(opt), Some(rsrc)) = (le16(h + 6), le16(h + 20), le32(h + 24 + 96 + 16))
    else {
        return false;
    };
    let Some((va, raw, size)) = (0..usize::from(n)).find_map(|i| {
        let s = h + 24 + usize::from(opt) + 40 * i;
        let (vs, va, rs, raw) = (le32(s + 8)?, le32(s + 12)?, le32(s + 16)?, le32(s + 20)?);
        (va <= rsrc && rsrc < va + vs.max(rs)).then_some((va, raw, rs))
    }) else {
        return false;
    };
    let headers = pe.len().min(0x1000);
    let base = vm::heap_alloc(m, va + size, true);
    if base == 0 || pe.len() < (raw + size) as usize {
        return false;
    }
    m.write(base, &pe[..headers]);
    m.write(base + va, &pe[raw as usize..(raw + size) as usize]);
    *DONOR.lock().expect("donor") = Some((base, va + size));
    true
}

fn exe_base() -> u32 {
    rc_runtime::process::module_base(&vfs::exe_name()).unwrap_or(0x40_0000)
}

/// The module holding the resource data entry `entry` (the donor's or `fallback`).
pub(crate) fn owner_of(entry: u32, fallback: u32) -> u32 {
    match *DONOR.lock().expect("donor") {
        Some((b, n)) if (b..b + n).contains(&entry) => b,
        _ => fallback,
    }
}

/// Resources of the executable read under another id: (type, from, to).
static RESOURCE_MAP: Mutex<Vec<(ResName, u32, u32)>> = Mutex::new(Vec::new());

/// Set the executable's resource map from `resource-map.txt` (a line a resource: type, from
/// id, to id; the type a number or a name).
pub fn set_resource_map(text: &str) {
    let mut v = RESOURCE_MAP.lock().expect("resource map");
    v.clear();
    for line in text.lines() {
        let p: Vec<&str> = line.split_whitespace().collect();
        let [ty, from, to] = p.as_slice() else {
            continue;
        };
        let (Ok(from), Ok(to)) = (from.parse(), to.parse()) else {
            continue;
        };
        let ty = match ty.parse::<u32>() {
            Ok(n) => ResName::Id(n),
            Err(_) => ResName::Name(ty.to_ascii_uppercase()),
        };
        v.push((ty, from, to));
    }
}

/// The resource data entry of `ty`/`name` (ids or guest strings, as `FindResourceA` takes them)
/// in the module at `base` (for the executable: the donor's first).
pub(crate) fn find(m: Mem, base: u32, ty: u32, name: u32) -> Option<u32> {
    let (ty, mut name) = (res_name(m, ty), res_name(m, name));
    if base == exe_base() {
        if let ResName::Id(id) = name {
            if let Some(&(_, _, to)) = RESOURCE_MAP
                .lock()
                .expect("resource map")
                .iter()
                .find(|(t, from, _)| *t == ty && *from == id)
            {
                name = ResName::Id(to);
            }
        }
    }
    let donor = (base == exe_base())
        .then(|| DONOR.lock().expect("donor").map(|d| d.0))
        .flatten();
    donor
        .and_then(|d| find_resource(m, d, &ty, &name))
        .or_else(|| find_resource(m, base, &ty, &name))
}

fn module_base(h: u32) -> u32 {
    if h == 0 {
        rc_runtime::process::module_base(&vfs::exe_name()).unwrap_or(0x40_0000)
    } else {
        h
    }
}

fn FindResourceA(c: &mut Cpu) {
    let m = c.mem();
    let base = module_base(arg(c, 0));
    let r = find(m, base, arg(c, 2), arg(c, 1)).unwrap_or(0);
    if r == 0 {
        set_error(1814); // ERROR_RESOURCE_NAME_NOT_FOUND
    }
    if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("res")) {
        rc_runtime::log!(
            "[res] FindResourceA({base:#x}, {:?}, {:?}) = {r:#x}",
            res_name(m, arg(c, 1)),
            res_name(m, arg(c, 2))
        );
    }
    ret_stdcall(c, r, 3);
}

fn LoadResource(c: &mut Cpu) {
    let m = c.mem();
    let (h, r) = (arg(c, 0), arg(c, 1));
    let a = if r == 0 {
        0
    } else {
        owner_of(r, module_base(h)) + m.ld32(r)
    };
    ret_stdcall(c, a, 2);
}

fn LockResource(c: &mut Cpu) {
    same(c)
}

fn SizeofResource(c: &mut Cpu) {
    let r = arg(c, 1);
    let n = if r == 0 { 0 } else { c.mem().ld32(r + 4) };
    ret_stdcall(c, n, 2);
}

// --- files -------------------------------------------------------------------------------------

fn GetFileAttributesA(c: &mut Cpu) {
    let name = guest_str(c.mem(), arg(c, 0));
    let r = match vfs::host_path(&name).and_then(|p| host::metadata(&p)) {
        Some(meta) if meta.is_dir => 0x10,
        Some(_) => 0x20,
        None => {
            set_error(2);
            u32::MAX
        }
    };
    ret_stdcall(c, r, 1);
}

fn GetFileSize(c: &mut Cpu) {
    let (h, hi) = (arg(c, 0), arg(c, 1));
    let size = handles::with(h, |o| match o {
        Object::File { file, .. } => {
            let here = file.seek(SeekFrom::Current(0)).ok()?;
            let end = file.seek(SeekFrom::End(0)).ok()?;
            file.seek(SeekFrom::Start(here)).ok()?;
            Some(end)
        }
        _ => None,
    })
    .flatten();
    match size {
        Some(n) => {
            if hi != 0 {
                c.mem().st32(hi, (n >> 32) as u32);
            }
            ret_stdcall(c, n as u32, 2)
        }
        None => {
            set_error(ERROR_INVALID_HANDLE);
            ret_stdcall(c, u32::MAX, 2)
        }
    }
}

fn GetFileTime(c: &mut Cpu) {
    let m = c.mem();
    let h = arg(c, 0);
    let ms = handles::with(h, |o| match o {
        Object::File { path, .. } => host::metadata(path).map(|md| md.modified_ms),
        _ => None,
    })
    .flatten()
    .unwrap_or(0);
    let ft = filetime(if ms == 0 { host::wall_ms() } else { ms });
    for k in 1..4 {
        let p = arg(c, k);
        if p != 0 {
            m.st64(p, ft);
        }
    }
    ret_stdcall(c, 1, 4);
}

fn SetFileTime(c: &mut Cpu) {
    ret_stdcall(c, 1, 4);
}

fn LocalFileTimeToFileTime(c: &mut Cpu) {
    let m = c.mem();
    let v = m.ld64(arg(c, 0));
    m.st64(arg(c, 1), v);
    ret_stdcall(c, 1, 2);
}

fn SystemTimeToFileTime(c: &mut Cpu) {
    let m = c.mem();
    let (st, out) = (arg(c, 0), arg(c, 1));
    let f = |i: u32| i64::from(m.ld16(st + 2 * i));
    let (y, mo, d, h, mi, s, ms) = (f(0), f(1), f(3), f(4), f(5), f(6), f(7));
    let days = {
        let y = if mo <= 2 { y - 1 } else { y };
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let doy = (153 * ((mo + 9) % 12) + 2) / 5 + d - 1;
        era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
    };
    let t = ((days * 86_400 + h * 3600 + mi * 60 + s) * 1000 + ms).max(0) as u64;
    m.st64(out, filetime(t));
    ret_stdcall(c, 1, 2);
}

fn GetShortPathNameA(c: &mut Cpu) {
    let m = c.mem();
    let (src, dst, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let s = guest_str(m, src);
    let r = put_str(m, dst, n, &s);
    ret_stdcall(c, r, 3);
}

fn CopyFileA(c: &mut Cpu) {
    crate::msvcrt_io::flush_all();
    let m = c.mem();
    let (from, to, fail_if_exists) = (
        guest_str(m, arg(c, 0)),
        guest_str(m, arg(c, 1)),
        arg(c, 2) != 0,
    );
    let ok = match (vfs::host_path(&from), vfs::host_path_for_write(&to)) {
        (Some(a), Some(b)) if !(fail_if_exists && host::exists(&b)) => host::copy(&a, &b),
        _ => false,
    };
    if !ok {
        set_error(2);
    }
    ret_stdcall(c, u32::from(ok), 3);
}

fn MoveFileA(c: &mut Cpu) {
    crate::msvcrt_io::flush_all();
    let m = c.mem();
    let (from, to) = (guest_str(m, arg(c, 0)), guest_str(m, arg(c, 1)));
    let ok = match (vfs::host_path(&from), vfs::host_path_for_write(&to)) {
        (Some(a), Some(b)) => {
            host::copy(&a, &b)
                && vfs::host_path_for_write(&from).is_none_or(|w| host::remove_file(&w) || true)
        }
        _ => false,
    };
    if !ok {
        set_error(2);
    }
    ret_stdcall(c, u32::from(ok), 2);
}

fn LockFile(c: &mut Cpu) {
    ret_stdcall(c, 1, 5);
}

fn UnlockFile(c: &mut Cpu) {
    ret_stdcall(c, 1, 5);
}

fn temp_dir() -> String {
    format!("{}\\TEMP\\", vfs::GAME_ROOT)
}

fn GetTempPathA(c: &mut Cpu) {
    let m = c.mem();
    let (n, buf) = (arg(c, 0), arg(c, 1));
    if let Some(p) = vfs::host_path_for_write(&temp_dir()) {
        host::create_dir_all(&p);
    }
    let r = put_str(m, buf, n, &temp_dir());
    ret_stdcall(c, r, 2);
}

fn GetTempFileNameA(c: &mut Cpu) {
    static NEXT: Mutex<u32> = Mutex::new(1);
    let m = c.mem();
    let (dir, prefix, unique, out) = (
        guest_str(m, arg(c, 0)),
        guest_str(m, arg(c, 1)),
        arg(c, 2),
        arg(c, 3),
    );
    let n = if unique != 0 {
        unique
    } else {
        let mut k = NEXT.lock().expect("temp");
        *k += 1;
        *k
    };
    let pre: String = prefix.chars().take(3).collect();
    let name = format!("{}\\{pre}{:X}.TMP", dir.trim_end_matches('\\'), n & 0xffff);
    put_bytes(m, out, name.as_bytes());
    ret_stdcall(c, n & 0xffff, 4);
}

fn GetDiskFreeSpaceA(c: &mut Cpu) {
    let m = c.mem();
    for (k, v) in [(1, 8u32), (2, 512), (3, 0x0010_0000), (4, 0x0020_0000)] {
        let p = arg(c, k);
        if p != 0 {
            m.st32(p, v);
        }
    }
    ret_stdcall(c, 1, 5);
}

/// `SearchPathA(path, file, ext, n, buf, &part)`: the file in the install (or the given path).
fn SearchPathA(c: &mut Cpu) {
    let m = c.mem();
    let (path, file, ext, n, buf, part) = (
        arg(c, 0),
        arg(c, 1),
        arg(c, 2),
        arg(c, 3),
        arg(c, 4),
        arg(c, 5),
    );
    let mut name = guest_str(m, file);
    if ext != 0 && !name.contains('.') {
        name.push_str(&guest_str(m, ext));
    }
    let dirs: Vec<String> = if path != 0 {
        guest_str(m, path).split(';').map(str::to_string).collect()
    } else {
        vec![vfs::get().cwd.clone(), vfs::GAME_ROOT.to_string()]
    };
    for d in dirs {
        let full = vfs::absolute(&format!("{}\\{name}", d.trim_end_matches('\\')));
        if vfs::host_path(&full).is_some_and(|p| host::is_file(&p)) {
            let r = put_str(m, buf, n, &full);
            if part != 0 && r < n {
                let cut = full.rfind('\\').map_or(0, |i| i + 1) as u32;
                m.st32(part, buf + cut);
            }
            return ret_stdcall(c, r, 6);
        }
    }
    set_error(2);
    ret_stdcall(c, 0, 6);
}

// --- profile (INI) files ---------------------------------------------------------------------------

fn ini_path(m: Mem, file: u32) -> String {
    let name = if file == 0 {
        "WIN.INI".to_string()
    } else {
        guest_str(m, file)
    };
    if name.contains('\\') || name.contains(':') {
        name
    } else {
        format!("{}\\{name}", vfs::GAME_ROOT)
    }
}

fn ini_read(path: &str) -> String {
    vfs::host_path(path)
        .and_then(|p| host::read_to_string(&p))
        .unwrap_or_default()
}

/// The value of `key` in `[section]`.
fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let l = line.trim();
        if let Some(s) = l.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            inside = s.trim().eq_ignore_ascii_case(section);
        } else if inside {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

/// `text` with `key` in `[section]` set to `value` (`None` removes it).
fn ini_set(text: &str, section: &str, key: &str, value: Option<&str>) -> String {
    let mut out = Vec::new();
    let mut inside = false;
    let mut done = false;
    let mut found_section = false;
    for line in text.lines() {
        let l = line.trim();
        if let Some(s) = l.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if inside && !done {
                if let Some(v) = value {
                    out.push(format!("{key}={v}"));
                }
                done = true;
            }
            inside = s.trim().eq_ignore_ascii_case(section);
            found_section |= inside;
            out.push(line.to_string());
            continue;
        }
        if inside {
            if let Some((k, _)) = l.split_once('=') {
                if k.trim().eq_ignore_ascii_case(key) {
                    if let Some(v) = value {
                        out.push(format!("{key}={v}"));
                    }
                    done = true;
                    continue;
                }
            }
        }
        out.push(line.to_string());
    }
    if !done {
        if let Some(v) = value {
            if !found_section {
                out.push(format!("[{section}]"));
            }
            out.push(format!("{key}={v}"));
        }
    }
    let mut s = out.join("\r\n");
    s.push_str("\r\n");
    s
}

fn GetProfileIntA(c: &mut Cpu) {
    let d = arg(c, 2);
    ret_stdcall(c, d, 3);
}

fn GetPrivateProfileIntA(c: &mut Cpu) {
    let m = c.mem();
    let (sec, key, default, file) = (
        guest_str(m, arg(c, 0)),
        guest_str(m, arg(c, 1)),
        arg(c, 2),
        arg(c, 3),
    );
    let text = ini_read(&ini_path(m, file));
    let v = ini_get(&text, &sec, &key)
        .and_then(|v| {
            crate::msvcrt::parse_int(v.as_bytes(), 10)
                .2
                .ne(&0)
                .then(|| crate::msvcrt::parse_int(v.as_bytes(), 10).0 as u32)
        })
        .unwrap_or(default);
    ret_stdcall(c, v, 4);
}

fn GetPrivateProfileStringA(c: &mut Cpu) {
    let m = c.mem();
    let (sec, key, default, buf, n, file) = (
        arg(c, 0),
        arg(c, 1),
        arg(c, 2),
        arg(c, 3),
        arg(c, 4),
        arg(c, 5),
    );
    let text = ini_read(&ini_path(m, file));
    let v = if sec == 0 || key == 0 {
        String::new() // lists of sections or keys: none
    } else {
        ini_get(&text, &guest_str(m, sec), &guest_str(m, key))
            .unwrap_or_else(|| guest_str(m, default))
    };
    if n == 0 {
        return ret_stdcall(c, 0, 6);
    }
    let b: Vec<u8> = v.bytes().take(n as usize - 1).collect();
    put_bytes(m, buf, &b);
    ret_stdcall(c, b.len() as u32, 6);
}

fn WritePrivateProfileStringA(c: &mut Cpu) {
    let m = c.mem();
    let (sec, key, value, file) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let path = ini_path(m, file);
    let ok = sec != 0 && key != 0 && {
        let text = ini_read(&path);
        let v = (value != 0).then(|| guest_str(m, value));
        let new = ini_set(&text, &guest_str(m, sec), &guest_str(m, key), v.as_deref());
        vfs::host_path_for_write(&path).is_some_and(|p| host::write(&p, new.as_bytes()))
    };
    ret_stdcall(c, u32::from(ok), 4);
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register(
        "kernel32.dll",
        table![
            lstrlenA,
            lstrcpyA,
            lstrcpynA,
            lstrcatA,
            lstrcmpA,
            lstrcmpiA,
            lstrlenW,
            lstrcpyW,
            GetStringTypeExA,
            GetThreadLocale,
            GetUserDefaultLCID,
            IsDBCSLeadByte,
            MulDiv,
            FormatMessageA,
            SetLastError,
            IsBadReadPtr,
            IsBadStringPtrA,
            IsBadStringPtrW,
            GlobalAlloc,
            LocalAlloc,
            GlobalReAlloc,
            LocalReAlloc,
            GlobalFree,
            LocalFree,
            GlobalLock,
            LocalLock,
            GlobalHandle,
            GlobalUnlock,
            LocalUnlock,
            GlobalSize,
            GlobalFlags,
            VirtualProtect,
            InterlockedIncrement,
            InterlockedDecrement,
            InterlockedExchange,
            InitializeCriticalSection,
            DeleteCriticalSection,
            EnterCriticalSection,
            LeaveCriticalSection,
            TlsAlloc,
            TlsFree,
            TlsSetValue,
            TlsGetValue,
            DisableThreadLibraryCalls,
            CreateEventA,
            SetEvent,
            ResetEvent,
            ReleaseMutex,
            WaitForMultipleObjects,
            ResumeThread,
            SuspendThread,
            SetThreadAffinityMask,
            GetProcessAffinityMask,
            DuplicateHandle,
            GetProcessVersion,
            GetTickCount,
            Beep,
            GlobalAddAtomA,
            GlobalFindAtomA,
            GlobalDeleteAtom,
            GlobalGetAtomNameA,
            FindResourceA,
            LoadResource,
            LockResource,
            SizeofResource,
            GetFileAttributesA,
            GetFileSize,
            GetFileTime,
            SetFileTime,
            LocalFileTimeToFileTime,
            SystemTimeToFileTime,
            GetShortPathNameA,
            CopyFileA,
            MoveFileA,
            LockFile,
            UnlockFile,
            GetTempPathA,
            GetTempFileNameA,
            GetDiskFreeSpaceA,
            SearchPathA,
            GetProfileIntA,
            GetPrivateProfileIntA,
            GetPrivateProfileStringA,
            WritePrivateProfileStringA,
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_files() {
        let t = "[Video]\r\nMip=1\r\n[Sound]\r\nVol = 80\r\n";
        assert_eq!(ini_get(t, "sound", "vol").as_deref(), Some("80"));
        assert_eq!(ini_get(t, "Video", "Vol"), None);
        let u = ini_set(t, "Video", "Mip", Some("0"));
        assert_eq!(ini_get(&u, "Video", "Mip").as_deref(), Some("0"));
        let u = ini_set(&u, "New", "K", Some("v"));
        assert_eq!(ini_get(&u, "New", "K").as_deref(), Some("v"));
        assert_eq!(ini_get(&u, "Sound", "Vol").as_deref(), Some("80"));
    }
}
