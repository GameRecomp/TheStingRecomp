// SPDX-License-Identifier: MIT
//! msvcrt: the C runtime DLL of Visual C++ 6 (`MSVCRT.DLL`), which the game, the lifted
//! `MFC42.DLL` and `MSVCIRT.DLL` import (151 functions and variables). The game does not ship
//! it, so it is HLE. Its parts:
//!
//! - this module: start-up and exit, the heap, memory and strings (the "C" locale: ASCII case
//!   and classes), multibyte strings in a single-byte code page, conversions, math (doubles on
//!   the x87 stack), time, random numbers, threads, `qsort`;
//! - [`crate::msvcrt_io`]: `FILE` streams and the low-level file descriptors;
//! - [`crate::cxx`]: structured and C++ exception handling (`_except_handler3`,
//!   `__CxxFrameHandler`, `_CxxThrowException`);
//! - [`crate::crtfmt`]: `printf` and `scanf`.
//!
//! Every function is cdecl. Names that are no Rust identifiers (`??2@YAPAXI@Z`, operator new)
//! are registered by their decorated names.

#![allow(non_snake_case)]

use rc_runtime::cpu::{Cpu, ECX, EDX, ESP};
use rc_runtime::imports::{self, ret_cdecl};
use rc_runtime::mem::Mem;
use rc_runtime::{dispatch, host, vfs, vm, x87};
use std::sync::Mutex;

pub(crate) fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

/// A NUL-terminated byte string at `a` (at most 64 KiB).
pub(crate) fn bytes(m: Mem, a: u32) -> Vec<u8> {
    if a == 0 {
        Vec::new()
    } else {
        m.cstr(a, 0x1_0000)
    }
}

/// `s` with a NUL at `a`.
pub(crate) fn put_bytes(m: Mem, a: u32, s: &[u8]) {
    m.write(a, s);
    m.st8(a + s.len() as u32, 0);
}

fn arg_f64(c: &Cpu, n: u32) -> f64 {
    let lo = u64::from(arg(c, n));
    let hi = u64::from(arg(c, n + 1));
    f64::from_bits(lo | (hi << 32))
}

/// Return a `double` (on the x87 stack, as cdecl does).
fn ret_f64(c: &mut Cpu, v: f64) {
    x87::fpush(c, v);
    ret_cdecl(c, 0);
}

/// The process's runtime variables in guest memory, made on first use.
struct Globals {
    base: u32,
}

const G_FMODE: u32 = 0;
const G_COMMODE: u32 = 4;
const G_ERRNO: u32 = 8;
const G_DOSERRNO: u32 = 12;
const G_ARGC: u32 = 16;
const G_ARGV: u32 = 20;
const G_ENVP: u32 = 24;
const G_TM: u32 = 64; // struct tm, 36 bytes
const G_SIZE: u32 = 128;

static GLOBALS: Mutex<Option<Globals>> = Mutex::new(None);

pub(crate) fn globals(m: Mem) -> u32 {
    let mut g = GLOBALS.lock().expect("msvcrt");
    if let Some(g) = &*g {
        return g.base;
    }
    let base = vm::heap_alloc(m, G_SIZE, true);
    *g = Some(Globals { base });
    base
}

pub(crate) fn set_errno(m: Mem, e: u32) {
    m.st32(globals(m) + G_ERRNO, e);
}

pub(crate) const ENOENT: u32 = 2;
pub(crate) const EBADF: u32 = 9;
pub(crate) const EACCES: u32 = 13;
pub(crate) const EINVAL: u32 = 22;

// --- start-up and exit ------------------------------------------------------------------------

fn __set_app_type(c: &mut Cpu) {
    ret_cdecl(c, 0);
}

fn __p__fmode(c: &mut Cpu) {
    let g = globals(c.mem());
    ret_cdecl(c, g + G_FMODE);
}

fn __p__commode(c: &mut Cpu) {
    let g = globals(c.mem());
    ret_cdecl(c, g + G_COMMODE);
}

fn __setusermatherr(c: &mut Cpu) {
    ret_cdecl(c, 0);
}

fn _adjust_fdiv_init(_m: Mem, _a: u32) {}

/// `_controlfp(new, mask)`: the x87 control word's bits as the CRT names them; the lifted code
/// computes in double precision with round to nearest whatever is asked (x87 fast mode).
fn _controlfp(c: &mut Cpu) {
    static CW: Mutex<u32> = Mutex::new(0x0009_001f);
    let (new, mask) = (arg(c, 0), arg(c, 1));
    let mut cw = CW.lock().expect("controlfp");
    *cw = (*cw & !mask) | (new & mask);
    let v = *cw;
    drop(cw);
    ret_cdecl(c, v);
}

/// `_initterm(begin, end)`: call each non-null function pointer in `[begin, end)`.
fn _initterm(c: &mut Cpu) {
    let m = c.mem();
    let (mut p, end) = (arg(c, 0), arg(c, 1));
    while p < end {
        let f = m.ld32(p);
        if f != 0 {
            dispatch::call_guest(c, f, &[]);
        }
        p += 4;
    }
    ret_cdecl(c, 0);
}

/// `argv` from the command line (the program's name only: the game takes no arguments).
fn main_args(m: Mem) -> (u32, u32, u32) {
    let g = globals(m);
    if m.ld32(g + G_ARGV) == 0 {
        let exe = vfs::exe_path();
        let s = vm::heap_alloc(m, exe.len() as u32 + 1, true);
        put_bytes(m, s, exe.as_bytes());
        let argv = vm::heap_alloc(m, 8, true);
        m.st32(argv, s);
        let envp = vm::heap_alloc(m, 4, true);
        m.st32(g + G_ARGC, 1);
        m.st32(g + G_ARGV, argv);
        m.st32(g + G_ENVP, envp);
    }
    (m.ld32(g + G_ARGC), m.ld32(g + G_ARGV), m.ld32(g + G_ENVP))
}

fn __getmainargs(c: &mut Cpu) {
    let m = c.mem();
    let (pargc, pargv, penv) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let (argc, argv, envp) = main_args(m);
    m.st32(pargc, argc);
    m.st32(pargv, argv);
    m.st32(penv, envp);
    ret_cdecl(c, 0);
}

fn __p___argc(c: &mut Cpu) {
    let m = c.mem();
    main_args(m);
    ret_cdecl(c, globals(m) + G_ARGC);
}

fn __p___argv(c: &mut Cpu) {
    let m = c.mem();
    main_args(m);
    ret_cdecl(c, globals(m) + G_ARGV);
}

/// `_acmdln`: a pointer to the command line (kernel32's).
fn acmdln_init(m: Mem, a: u32) {
    let s = format!("\"{}\"", vfs::exe_path());
    let p = vm::heap_alloc(m, s.len() as u32 + 1, true);
    put_bytes(m, p, s.as_bytes());
    m.st32(a, p);
}

/// The functions `_onexit` registered (the executable's), called in reverse at `exit`.
static ONEXIT: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn _onexit(c: &mut Cpu) {
    let f = arg(c, 0);
    ONEXIT.lock().expect("onexit").push(f);
    ret_cdecl(c, f);
}

/// `__dllonexit(f, &begin, &end)`: a DLL's own table, in guest memory, grown by 16 entries.
fn __dllonexit(c: &mut Cpu) {
    let m = c.mem();
    let (f, pbegin, pend) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let (begin, end) = (m.ld32(pbegin), m.ld32(pend));
    let used = end.wrapping_sub(begin);
    let cap = if begin == 0 {
        0
    } else {
        vm::heap_size(begin).unwrap_or(used)
    };
    let begin = if begin == 0 || used + 4 > cap {
        let b = vm::heap_realloc(m, begin, used + 64, true);
        if b == 0 {
            return ret_cdecl(c, 0);
        }
        b
    } else {
        begin
    };
    m.st32(begin + used, f);
    m.st32(pbegin, begin);
    m.st32(pend, begin + used + 4);
    ret_cdecl(c, f);
}

fn run_onexit(c: &mut Cpu) {
    let fs: Vec<u32> = std::mem::take(&mut *ONEXIT.lock().expect("onexit"));
    for f in fs.into_iter().rev() {
        dispatch::call_guest(c, f, &[]);
    }
}

fn exit(c: &mut Cpu) {
    let code = arg(c, 0);
    run_onexit(c);
    crate::msvcrt_io::flush_all();
    crate::kernel32::log::info(&format!("exit({code})"));
    crate::d3d::settle();
    host::exit(code as i32);
}

fn _exit(c: &mut Cpu) {
    let code = arg(c, 0);
    crate::kernel32::log::info(&format!("_exit({code})"));
    crate::d3d::settle();
    host::exit(code as i32);
}

fn abort(_c: &mut Cpu) {
    dispatch::fatal("abort() called");
}

fn _purecall(_c: &mut Cpu) {
    dispatch::fatal("a pure virtual function was called");
}

fn terminate(_c: &mut Cpu) {
    dispatch::fatal("terminate() called: a C++ exception nobody catches");
}

/// `_XcptFilter`: the start-up code's filter around `main`: not handled here, the search goes on.
fn _XcptFilter(c: &mut Cpu) {
    ret_cdecl(c, 0);
}

fn _errno(c: &mut Cpu) {
    let g = globals(c.mem());
    ret_cdecl(c, g + G_ERRNO);
}

fn __doserrno(c: &mut Cpu) {
    let g = globals(c.mem());
    ret_cdecl(c, g + G_DOSERRNO);
}

// --- heap ----------------------------------------------------------------------------------

fn malloc(c: &mut Cpu) {
    let a = vm::heap_alloc(c.mem(), arg(c, 0), false);
    ret_cdecl(c, a);
}

fn calloc(c: &mut Cpu) {
    let n = arg(c, 0).saturating_mul(arg(c, 1));
    let a = vm::heap_alloc(c.mem(), n, true);
    ret_cdecl(c, a);
}

fn free(c: &mut Cpu) {
    let p = arg(c, 0);
    if p != 0 {
        vm::heap_free(p);
    }
    ret_cdecl(c, 0);
}

fn realloc(c: &mut Cpu) {
    let (p, n) = (arg(c, 0), arg(c, 1));
    let a = if p == 0 {
        vm::heap_alloc(c.mem(), n, false)
    } else if n == 0 {
        vm::heap_free(p);
        0
    } else {
        vm::heap_realloc(c.mem(), p, n, false)
    };
    ret_cdecl(c, a);
}

fn _msize(c: &mut Cpu) {
    let n = vm::heap_size(arg(c, 0)).unwrap_or(u32::MAX);
    ret_cdecl(c, n);
}

/// `_expand`: grow or shrink in place; only shrinking (or a block already large enough) works.
fn _expand(c: &mut Cpu) {
    let (p, n) = (arg(c, 0), arg(c, 1));
    let ok = vm::heap_size(p).is_some_and(|s| s >= n);
    ret_cdecl(c, if ok { p } else { 0 });
}

fn operator_new(c: &mut Cpu) {
    let a = vm::heap_alloc(c.mem(), arg(c, 0), false);
    ret_cdecl(c, a);
}

fn operator_delete(c: &mut Cpu) {
    free(c)
}

/// `type_info::~type_info` (thiscall): nothing to free.
fn type_info_dtor(c: &mut Cpu) {
    ret_cdecl(c, 0);
}

// --- memory and strings ---------------------------------------------------------------------

fn copy_guest(m: Mem, dst: u32, src: u32, n: u32) {
    let mut buf = vec![0u8; n as usize];
    m.read(src, &mut buf);
    m.write(dst, &buf);
}

fn memcpy(c: &mut Cpu) {
    let (d, s, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    copy_guest(c.mem(), d, s, n);
    ret_cdecl(c, d);
}

fn memmove(c: &mut Cpu) {
    memcpy(c)
}

fn memset(c: &mut Cpu) {
    let (d, v, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    c.mem().write(d, &vec![v as u8; n as usize]);
    ret_cdecl(c, d);
}

fn memcmp(c: &mut Cpu) {
    let m = c.mem();
    let (a, b, n) = (arg(c, 0), arg(c, 1), arg(c, 2) as usize);
    let (mut x, mut y) = (vec![0u8; n], vec![0u8; n]);
    m.read(a, &mut x);
    m.read(b, &mut y);
    ret_cdecl(c, ord(x.cmp(&y)));
}

fn ord(o: std::cmp::Ordering) -> u32 {
    match o {
        std::cmp::Ordering::Less => u32::MAX,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

fn strlen(c: &mut Cpu) {
    let n = bytes(c.mem(), arg(c, 0)).len() as u32;
    ret_cdecl(c, n);
}

fn strcpy(c: &mut Cpu) {
    let m = c.mem();
    let (d, s) = (arg(c, 0), arg(c, 1));
    put_bytes(m, d, &bytes(m, s));
    ret_cdecl(c, d);
}

fn strncpy(c: &mut Cpu) {
    let m = c.mem();
    let (d, s, n) = (arg(c, 0), arg(c, 1), arg(c, 2) as usize);
    let mut src = m.cstr(s, n);
    src.resize(n, 0);
    m.write(d, &src);
    ret_cdecl(c, d);
}

fn strchr(c: &mut Cpu) {
    let m = c.mem();
    let (s, ch) = (arg(c, 0), arg(c, 1) as u8);
    let b = bytes(m, s);
    let r = if ch == 0 {
        s + b.len() as u32
    } else {
        b.iter().position(|&x| x == ch).map_or(0, |i| s + i as u32)
    };
    ret_cdecl(c, r);
}

fn strrchr(c: &mut Cpu) {
    let m = c.mem();
    let (s, ch) = (arg(c, 0), arg(c, 1) as u8);
    let b = bytes(m, s);
    let r = if ch == 0 {
        s + b.len() as u32
    } else {
        b.iter().rposition(|&x| x == ch).map_or(0, |i| s + i as u32)
    };
    ret_cdecl(c, r);
}

fn strstr(c: &mut Cpu) {
    let m = c.mem();
    let (s, t) = (arg(c, 0), arg(c, 1));
    let (h, n) = (bytes(m, s), bytes(m, t));
    let r = if n.is_empty() {
        s
    } else {
        h.windows(n.len())
            .position(|w| w == n.as_slice())
            .map_or(0, |i| s + i as u32)
    };
    ret_cdecl(c, r);
}

fn cmp_bytes(a: &[u8], b: &[u8], fold: bool) -> u32 {
    let f = |x: &u8| if fold { x.to_ascii_lowercase() } else { *x };
    ord(a.iter().map(f).cmp(b.iter().map(f)))
}

/// Two strings in guest memory compared, at most `n` bytes of them, where they are: games look through
/// lists of names with it, thousands a frame.
fn compare(m: Mem, (a, b): (u32, u32), n: u32, fold: bool) -> u32 {
    let at = |s: u32, i: u32| {
        let x = m.ld8(s.wrapping_add(i));
        if fold {
            x.to_ascii_lowercase()
        } else {
            x
        }
    };
    for i in 0..n {
        let (x, y) = (at(a, i), at(b, i));
        if x != y || x == 0 {
            return ord(x.cmp(&y));
        }
    }
    0
}

fn strncmp(c: &mut Cpu) {
    let v = compare(c.mem(), (arg(c, 0), arg(c, 1)), arg(c, 2), false);
    ret_cdecl(c, v);
}

fn _stricmp(c: &mut Cpu) {
    let v = compare(c.mem(), (arg(c, 0), arg(c, 1)), u32::MAX, true);
    ret_cdecl(c, v);
}

fn _strnicmp(c: &mut Cpu) {
    let v = compare(c.mem(), (arg(c, 0), arg(c, 1)), arg(c, 2), true);
    ret_cdecl(c, v);
}

fn map_in_place(c: &mut Cpu, f: fn(u8) -> u8) {
    let m = c.mem();
    let s = arg(c, 0);
    let b: Vec<u8> = bytes(m, s).into_iter().map(f).collect();
    m.write(s, &b);
    ret_cdecl(c, s);
}

fn _strlwr(c: &mut Cpu) {
    map_in_place(c, |b| b.to_ascii_lowercase())
}

fn _strupr(c: &mut Cpu) {
    map_in_place(c, |b| b.to_ascii_uppercase())
}

fn _strdup(c: &mut Cpu) {
    let m = c.mem();
    let b = bytes(m, arg(c, 0));
    let a = vm::heap_alloc(m, b.len() as u32 + 1, false);
    if a != 0 {
        put_bytes(m, a, &b);
    }
    ret_cdecl(c, a);
}

fn _swab(c: &mut Cpu) {
    let m = c.mem();
    let (s, d, n) = (arg(c, 0), arg(c, 1), arg(c, 2) & !1);
    let mut b = vec![0u8; n as usize];
    m.read(s, &mut b);
    for p in b.as_chunks_mut::<2>().0 {
        p.swap(0, 1);
    }
    m.write(d, &b);
    ret_cdecl(c, 0);
}

fn toupper(c: &mut Cpu) {
    let v = arg(c, 0);
    let r = if (u32::from(b'a')..=u32::from(b'z')).contains(&v) {
        v - 32
    } else {
        v
    };
    ret_cdecl(c, r);
}

fn class(c: &mut Cpu, f: fn(u8) -> bool) {
    let v = arg(c, 0);
    let r = v < 128 && f(v as u8);
    ret_cdecl(c, u32::from(r));
}

fn isdigit(c: &mut Cpu) {
    class(c, |b| b.is_ascii_digit())
}

fn isspace(c: &mut Cpu) {
    class(c, |b| {
        matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
    })
}

fn isxdigit(c: &mut Cpu) {
    class(c, |b| b.is_ascii_hexdigit())
}

// Wide strings (MFC's OLE helpers).

fn wbytes(m: Mem, a: u32, max: usize) -> Vec<u16> {
    let mut v = Vec::new();
    let mut p = a;
    while v.len() < max {
        let ch = m.ld16(p);
        if ch == 0 {
            break;
        }
        v.push(ch);
        p += 2;
    }
    v
}

fn wcslen(c: &mut Cpu) {
    let n = wbytes(c.mem(), arg(c, 0), usize::MAX).len() as u32;
    ret_cdecl(c, n);
}

fn wcscpy(c: &mut Cpu) {
    let m = c.mem();
    let (d, s) = (arg(c, 0), arg(c, 1));
    let w = wbytes(m, s, usize::MAX);
    for (i, ch) in w.iter().chain(std::iter::once(&0)).enumerate() {
        m.st16(d + 2 * i as u32, *ch);
    }
    ret_cdecl(c, d);
}

fn wcsncpy(c: &mut Cpu) {
    let m = c.mem();
    let (d, s, n) = (arg(c, 0), arg(c, 1), arg(c, 2) as usize);
    let mut w = wbytes(m, s, n);
    w.resize(n, 0);
    for (i, ch) in w.iter().enumerate() {
        m.st16(d + 2 * i as u32, *ch);
    }
    ret_cdecl(c, d);
}

// Multibyte strings: the code page is single-byte (`_setmbcp` asks for the system's, 1252), so
// they are byte strings.

/// `_mbctype`: 257 bytes, no lead bytes.
fn mbctype_init(_m: Mem, _a: u32) {}

fn _setmbcp(c: &mut Cpu) {
    ret_cdecl(c, 0);
}

fn _mbsinc(c: &mut Cpu) {
    let p = arg(c, 0);
    ret_cdecl(c, p + 1);
}

fn _mbsdec(c: &mut Cpu) {
    let (start, p) = (arg(c, 0), arg(c, 1));
    ret_cdecl(c, if p > start { p - 1 } else { 0 });
}

fn _mbclen(c: &mut Cpu) {
    ret_cdecl(c, 1);
}

fn _ismbcdigit(c: &mut Cpu) {
    isdigit(c)
}

fn _ismbcspace(c: &mut Cpu) {
    isspace(c)
}

fn _mbsnbcmp(c: &mut Cpu) {
    strncmp(c)
}

fn _mbsnbicmp(c: &mut Cpu) {
    _strnicmp(c)
}

fn _mbscmp(c: &mut Cpu) {
    let m = c.mem();
    let (a, b) = (bytes(m, arg(c, 0)), bytes(m, arg(c, 1)));
    ret_cdecl(c, cmp_bytes(&a, &b, false));
}

fn _mbschr(c: &mut Cpu) {
    strchr(c)
}

fn _mbsrchr(c: &mut Cpu) {
    strrchr(c)
}

fn _mbsstr(c: &mut Cpu) {
    strstr(c)
}

fn _mbslwr(c: &mut Cpu) {
    _strlwr(c)
}

fn _mbsupr(c: &mut Cpu) {
    _strupr(c)
}

fn _mbsrev(c: &mut Cpu) {
    let m = c.mem();
    let s = arg(c, 0);
    let mut b = bytes(m, s);
    b.reverse();
    m.write(s, &b);
    ret_cdecl(c, s);
}

fn span(c: &mut Cpu, want: bool) {
    let m = c.mem();
    let (s, set) = (bytes(m, arg(c, 0)), bytes(m, arg(c, 1)));
    let n = s
        .iter()
        .position(|b| set.contains(b) != want)
        .unwrap_or(s.len());
    ret_cdecl(c, n as u32);
}

fn _mbsspn(c: &mut Cpu) {
    span(c, true)
}

fn _mbscspn(c: &mut Cpu) {
    span(c, false)
}

fn _mbspbrk(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let (s, set) = (bytes(m, p), bytes(m, arg(c, 1)));
    let r = s
        .iter()
        .position(|b| set.contains(b))
        .map_or(0, |i| p + i as u32);
    ret_cdecl(c, r);
}

// --- conversions ------------------------------------------------------------------------------

/// `strtol` and friends on bytes: the value, and how many bytes it took (0 if none).
pub(crate) fn parse_int(s: &[u8], radix: u32) -> (i64, bool, usize) {
    let mut i = s.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let neg = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let mut radix = radix;
    if (radix == 0 || radix == 16)
        && s.get(i) == Some(&b'0')
        && matches!(s.get(i + 1), Some(b'x' | b'X'))
    {
        radix = 16;
        i += 2;
    } else if radix == 0 && s.get(i) == Some(&b'0') {
        radix = 8;
    } else if radix == 0 {
        radix = 10;
    }
    let start = i;
    let mut v: i64 = 0;
    let mut overflow = false;
    while let Some(d) = s.get(i).and_then(|&b| (b as char).to_digit(radix)) {
        v = match v
            .checked_mul(i64::from(radix))
            .and_then(|x| x.checked_add(i64::from(d)))
        {
            Some(x) => x,
            None => {
                overflow = true;
                v
            }
        };
        i += 1;
    }
    if i == start {
        return (0, false, 0);
    }
    (if neg { -v } else { v }, overflow, i)
}

fn atoi(c: &mut Cpu) {
    let (v, _, _) = parse_int(&bytes(c.mem(), arg(c, 0)), 10);
    ret_cdecl(c, v as i32 as u32);
}

fn atol(c: &mut Cpu) {
    atoi(c)
}

fn strtol(c: &mut Cpu) {
    let m = c.mem();
    let (s, end, radix) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let (v, overflow, n) = parse_int(&bytes(m, s), radix);
    if end != 0 {
        m.st32(end, s + n as u32);
    }
    let r = if overflow || v > i64::from(i32::MAX) {
        i32::MAX as u32
    } else if v < i64::from(i32::MIN) {
        i32::MIN as u32
    } else {
        v as i32 as u32
    };
    ret_cdecl(c, r);
}

fn strtoul(c: &mut Cpu) {
    let m = c.mem();
    let (s, end, radix) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let (v, overflow, n) = parse_int(&bytes(m, s), radix);
    if end != 0 {
        m.st32(end, s + n as u32);
    }
    let r = if overflow || v.unsigned_abs() > u64::from(u32::MAX) {
        u32::MAX
    } else {
        v as u32
    };
    ret_cdecl(c, r);
}

/// `strtod` on bytes: the value and the bytes it took.
pub(crate) fn parse_f64(s: &[u8]) -> (f64, usize) {
    let ws = s.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let t = &s[ws..];
    let (_, n) =
        crate::crtfmt::scanf(t, b"%lf%n")
            .0
            .iter()
            .fold((0.0, 0usize), |(v, n), x| match x {
                crate::crtfmt::Scanned::Float { value, .. } => (*value, n),
                crate::crtfmt::Scanned::Int { value, .. } => (v, *value as usize),
                _ => (v, n),
            });
    if n == 0 {
        return (0.0, 0);
    }
    let text = std::str::from_utf8(&t[..n]).unwrap_or("0");
    (text.parse().unwrap_or(0.0), ws + n)
}

fn atof(c: &mut Cpu) {
    let (v, _) = parse_f64(&bytes(c.mem(), arg(c, 0)));
    ret_f64(c, v);
}

fn strtod(c: &mut Cpu) {
    let m = c.mem();
    let (s, end) = (arg(c, 0), arg(c, 1));
    let (v, n) = parse_f64(&bytes(m, s));
    if end != 0 {
        m.st32(end, s + n as u32);
    }
    ret_f64(c, v);
}

fn to_radix(mut v: u64, neg: bool, radix: u32) -> Vec<u8> {
    let radix = u64::from(radix.clamp(2, 36));
    let mut d = Vec::new();
    loop {
        let k = (v % radix) as u8;
        d.push(if k < 10 { b'0' + k } else { b'a' + k - 10 });
        v /= radix;
        if v == 0 {
            break;
        }
    }
    if neg {
        d.push(b'-');
    }
    d.reverse();
    d
}

fn _itoa(c: &mut Cpu) {
    let m = c.mem();
    let (v, buf, radix) = (arg(c, 0) as i32, arg(c, 1), arg(c, 2));
    let s = if radix == 10 {
        to_radix(u64::from(v.unsigned_abs()), v < 0, 10)
    } else {
        to_radix(u64::from(v as u32), false, radix)
    };
    put_bytes(m, buf, &s);
    ret_cdecl(c, buf);
}

fn _ltoa(c: &mut Cpu) {
    _itoa(c)
}

fn _ultoa(c: &mut Cpu) {
    let m = c.mem();
    let (v, buf, radix) = (arg(c, 0), arg(c, 1), arg(c, 2));
    put_bytes(m, buf, &to_radix(u64::from(v), false, radix));
    ret_cdecl(c, buf);
}

fn abs(c: &mut Cpu) {
    let v = arg(c, 0) as i32;
    ret_cdecl(c, v.wrapping_abs() as u32);
}

fn labs(c: &mut Cpu) {
    abs(c)
}

// --- math -----------------------------------------------------------------------------------

macro_rules! unary {
    ($($name:ident = $f:expr),* $(,)?) => {$(
        fn $name(c: &mut Cpu) {
            let x = arg_f64(c, 0);
            let f: fn(f64) -> f64 = $f;
            ret_f64(c, f(x));
        }
    )*};
}

unary! {
    sin = f64::sin, cos = f64::cos, sqrt = f64::sqrt, atan = f64::atan, asin = f64::asin,
    acos = f64::acos, log = f64::ln, ceil = f64::ceil, floor = f64::floor, fabs = f64::abs,
}

fn atan2(c: &mut Cpu) {
    let (y, x) = (arg_f64(c, 0), arg_f64(c, 2));
    ret_f64(c, y.atan2(x));
}

fn pow(c: &mut Cpu) {
    let (x, y) = (arg_f64(c, 0), arg_f64(c, 2));
    ret_f64(c, x.powf(y));
}

fn fmod(c: &mut Cpu) {
    let (x, y) = (arg_f64(c, 0), arg_f64(c, 2));
    ret_f64(c, x % y);
}

/// `modf(x, &int)`: the fraction, the integer part stored.
fn modf(c: &mut Cpu) {
    let (x, p) = (arg_f64(c, 0), arg(c, 2));
    let i = x.trunc();
    c.mem().st64(p, i.to_bits());
    ret_f64(c, x - i);
}

/// `_CIpow`: x in st(1), y in st(0); both popped, the result pushed.
fn _CIpow(c: &mut Cpu) {
    let y = x87::st(c, 0);
    let x = x87::st(c, 1);
    x87::fpop(c);
    x87::set_st(c, 0, x.powf(y));
    ret_cdecl(c, 0);
}

/// `_CIacos`: st(0) replaced by its arc cosine.
fn _CIacos(c: &mut Cpu) {
    let x = x87::st(c, 0);
    x87::set_st(c, 0, x.acos());
    ret_cdecl(c, 0);
}

/// `_ftol`: st(0) popped, truncated, into edx:eax.
fn _ftol(c: &mut Cpu) {
    let v = x87::st(c, 0);
    x87::fpop(c);
    let i = if v.is_nan() {
        i64::MIN
    } else {
        v.trunc() as i64
    };
    c.r[EDX] = (i >> 32) as u32;
    ret_cdecl(c, i as u32);
}

// --- random numbers, time ---------------------------------------------------------------------

static SEED: Mutex<u32> = Mutex::new(1);

fn srand(c: &mut Cpu) {
    *SEED.lock().expect("rand") = arg(c, 0);
    ret_cdecl(c, 0);
}

fn rand(c: &mut Cpu) {
    let mut s = SEED.lock().expect("rand");
    *s = s.wrapping_mul(214_013).wrapping_add(2_531_011);
    let v = (*s >> 16) & 0x7fff;
    drop(s);
    ret_cdecl(c, v);
}

/// Seconds since 1970 (UTC; the game's clock: real or virtual).
fn now() -> i64 {
    (rc_runtime::clock::wall_ms() / 1000) as i64
}

fn time(c: &mut Cpu) {
    let p = arg(c, 0);
    let t = now() as u32;
    if p != 0 {
        c.mem().st32(p, t);
    }
    ret_cdecl(c, t);
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// How far the player's time of day is ahead of UTC at `t`, in seconds. With the virtual clock
/// not at all: a scripted run is the same wherever it runs.
fn zone(t: i64) -> i64 {
    if rc_runtime::clock::is_virtual() {
        return 0;
    }
    let Some([y, mo, d, h, mi]) = host::local_time(t) else {
        return 0;
    };
    let days = days_from_civil(y.into(), mo.into(), d.into());
    days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 - t.div_euclid(60) * 60
}

/// `struct tm` of `t` into the runtime's static buffer.
fn tm_of(m: Mem, t: i64) -> u32 {
    let a = globals(m) + G_TM;
    let days = t.div_euclid(86_400);
    let secs = t.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    let yday = days - days_from_civil(y, 1, 1);
    let wday = (days + 4).rem_euclid(7);
    for (i, v) in [
        secs % 60,
        secs / 60 % 60,
        secs / 3600,
        d,
        mo - 1,
        y - 1900,
        wday,
        yday,
        0,
    ]
    .iter()
    .enumerate()
    {
        m.st32(a + 4 * i as u32, *v as i32 as u32);
    }
    a
}

fn localtime(c: &mut Cpu) {
    let m = c.mem();
    let t = i64::from(m.ld32(arg(c, 0)) as i32);
    ret_cdecl(c, tm_of(m, t + zone(t)));
}

fn gmtime(c: &mut Cpu) {
    let m = c.mem();
    let t = i64::from(m.ld32(arg(c, 0)) as i32);
    ret_cdecl(c, tm_of(m, t));
}

fn mktime(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 0);
    let f = |i: u32| i64::from(m.ld32(p + 4 * i) as i32);
    let (sec, min, hour, mday, mon, year) = (f(0), f(1), f(2), f(3), f(4), f(5));
    let y = year + 1900 + mon.div_euclid(12);
    let mo = mon.rem_euclid(12) + 1;
    let t = (days_from_civil(y, mo, 1) + mday - 1) * 86_400 + hour * 3600 + min * 60 + sec;
    // The fields normalised, as mktime does.
    let a = tm_of(m, t);
    let mut b = [0u8; 36];
    m.read(a, &mut b);
    m.write(p, &b);
    // (The zone at that moment, not at the one this would be in UTC.)
    let utc = t - zone(t - zone(t));
    ret_cdecl(c, utc as u32);
}

/// `strftime` for the conversions MFC's `CTime::Format` asks for.
fn strftime(c: &mut Cpu) {
    let m = c.mem();
    let (buf, max, fmt, tm) = (arg(c, 0), arg(c, 1) as usize, arg(c, 2), arg(c, 3));
    let f = |i: u32| m.ld32(tm + 4 * i) as i32;
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let mut out = String::new();
    let fmt = bytes(m, fmt);
    let mut i = 0;
    while i < fmt.len() {
        let ch = fmt[i];
        i += 1;
        if ch != b'%' || i >= fmt.len() {
            out.push(ch as char);
            continue;
        }
        let mut k = fmt[i];
        i += 1;
        if k == b'#' && i < fmt.len() {
            k = fmt[i];
            i += 1;
        }
        let wday = f(6).rem_euclid(7) as usize;
        let mon = f(4).rem_euclid(12) as usize;
        match k {
            b'a' => out.push_str(&DAYS[wday][..3]),
            b'A' => out.push_str(DAYS[wday]),
            b'b' => out.push_str(&MONTHS[mon][..3]),
            b'B' => out.push_str(MONTHS[mon]),
            b'd' => out.push_str(&format!("{:02}", f(3))),
            b'H' => out.push_str(&format!("{:02}", f(2))),
            b'I' => out.push_str(&format!("{:02}", (f(2) + 11) % 12 + 1)),
            b'j' => out.push_str(&format!("{:03}", f(7) + 1)),
            b'm' => out.push_str(&format!("{:02}", f(4) + 1)),
            b'M' => out.push_str(&format!("{:02}", f(1))),
            b'p' => out.push_str(if f(2) < 12 { "AM" } else { "PM" }),
            b'S' => out.push_str(&format!("{:02}", f(0))),
            b'y' => out.push_str(&format!("{:02}", (f(5) + 1900) % 100)),
            b'Y' => out.push_str(&format!("{}", f(5) + 1900)),
            b'c' => out.push_str(&format!(
                "{:02}/{:02}/{:02} {:02}:{:02}:{:02}",
                f(4) + 1,
                f(3),
                (f(5) + 1900) % 100,
                f(2),
                f(1),
                f(0)
            )),
            b'x' => out.push_str(&format!(
                "{:02}/{:02}/{:02}",
                f(4) + 1,
                f(3),
                (f(5) + 1900) % 100
            )),
            b'X' => out.push_str(&format!("{:02}:{:02}:{:02}", f(2), f(1), f(0))),
            b'w' => out.push_str(&format!("{wday}")),
            b'%' => out.push('%'),
            _ => {}
        }
    }
    let b = out.as_bytes();
    let r = if b.len() < max {
        put_bytes(m, buf, b);
        b.len() as u32
    } else {
        0
    };
    ret_cdecl(c, r);
}

// --- threads ----------------------------------------------------------------------------------

/// `_beginthreadex(security, stack, start, arg, flags, &id)`: a guest thread (stdcall start
/// routine, as `CreateThread`).
fn _beginthreadex(c: &mut Cpu) {
    let m = c.mem();
    let (stack, start, param, tid) = (arg(c, 1), arg(c, 2), arg(c, 3), arg(c, 5));
    let id = rc_runtime::threads::spawn(m, start, param, stack);
    if tid != 0 {
        m.st32(tid, id);
    }
    let h = rc_runtime::handles::insert(rc_runtime::handles::Object::Thread(id));
    ret_cdecl(c, h);
}

fn _endthreadex(c: &mut Cpu) {
    let code = arg(c, 0);
    let me = rc_runtime::threads::current();
    if me == 1 {
        crate::d3d::settle();
        host::exit(code as i32);
    }
    rc_runtime::threads::end_current(me, code);
}

// --- files by name, paths --------------------------------------------------------------------

fn _access(c: &mut Cpu) {
    let m = c.mem();
    let name = crate::codepage::decode(&bytes(m, arg(c, 0)));
    let ok = !name.is_empty() && vfs::behind(&name).is_some_and(|p| host::exists(&p));
    crate::kernel32::log::trace_files(&format!("_access({name}) = {ok}"));
    if !ok {
        set_errno(m, ENOENT);
    }
    ret_cdecl(c, if ok { 0 } else { u32::MAX });
}

fn remove(c: &mut Cpu) {
    let m = c.mem();
    let name = crate::codepage::decode(&bytes(m, arg(c, 0)));
    let ok = vfs::remove(&name);
    if !ok {
        set_errno(m, ENOENT);
    }
    ret_cdecl(c, if ok { 0 } else { u32::MAX });
}

fn rename(c: &mut Cpu) {
    let m = c.mem();
    let from = crate::codepage::decode(&bytes(m, arg(c, 0)));
    let to = crate::codepage::decode(&bytes(m, arg(c, 1)));
    let ok = vfs::copy(&from, &to);
    if ok {
        vfs::remove(&from);
    }
    if !ok {
        set_errno(m, EACCES);
    }
    ret_cdecl(c, if ok { 0 } else { u32::MAX });
}

/// The parts of a path: drive, directory (with its last backslash), name, extension (with its
/// dot).
pub(crate) fn split_path(p: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let (drive, rest) = if p.len() >= 2 && p[1] == b':' {
        (p[..2].to_vec(), &p[2..])
    } else {
        (Vec::new(), p)
    };
    let cut = rest
        .iter()
        .rposition(|&b| b == b'\\' || b == b'/')
        .map_or(0, |i| i + 1);
    let (dir, file) = rest.split_at(cut);
    let dot = file.iter().rposition(|&b| b == b'.').unwrap_or(file.len());
    (
        drive,
        dir.to_vec(),
        file[..dot].to_vec(),
        file[dot..].to_vec(),
    )
}

fn _splitpath(c: &mut Cpu) {
    let m = c.mem();
    let p = bytes(m, arg(c, 0));
    let (d, dir, name, ext) = split_path(&p);
    for (k, part) in [d, dir, name, ext].iter().enumerate() {
        let out = arg(c, 1 + k as u32);
        if out != 0 {
            put_bytes(m, out, part);
        }
    }
    ret_cdecl(c, 0);
}

fn _makepath(c: &mut Cpu) {
    let m = c.mem();
    let out = arg(c, 0);
    let (d, dir, name, ext) = (
        bytes(m, arg(c, 1)),
        bytes(m, arg(c, 2)),
        bytes(m, arg(c, 3)),
        bytes(m, arg(c, 4)),
    );
    let mut s = Vec::new();
    if !d.is_empty() {
        s.push(d[0]);
        s.push(b':');
    }
    s.extend(&dir);
    if !dir.is_empty() && !matches!(dir.last(), Some(b'\\' | b'/')) {
        s.push(b'\\');
    }
    s.extend(&name);
    if !ext.is_empty() && ext[0] != b'.' {
        s.push(b'.');
    }
    s.extend(&ext);
    put_bytes(m, out, &s);
    ret_cdecl(c, 0);
}

fn _fullpath(c: &mut Cpu) {
    let m = c.mem();
    let (out, rel, max) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let full = vfs::absolute(&crate::codepage::decode(&bytes(m, rel)));
    let b: Vec<u8> = full
        .chars()
        .map(|ch| crate::codepage::from_unicode(ch as u16).unwrap_or(b'?'))
        .collect();
    let dst = if out == 0 {
        vm::heap_alloc(m, b.len() as u32 + 1, false)
    } else {
        out
    };
    if out != 0 && b.len() as u32 >= max {
        return ret_cdecl(c, 0);
    }
    put_bytes(m, dst, &b);
    ret_cdecl(c, dst);
}

// --- qsort -------------------------------------------------------------------------------------

/// `qsort(base, n, size, compare)`: the guest's comparison on a copy of the elements, the sorted
/// order written back.
fn qsort(c: &mut Cpu) {
    let m = c.mem();
    let (base, n, size, cmp) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    if n > 1 && size > 0 {
        let total = n * size;
        let copy = vm::heap_alloc(m, total, false);
        copy_guest(m, copy, base, total);
        let mut order: Vec<u32> = (0..n).collect();
        order.sort_by(|&a, &b| {
            let r = dispatch::call_guest(c, cmp, &[copy + a * size, copy + b * size]) as i32;
            r.cmp(&0)
        });
        for (i, &k) in order.iter().enumerate() {
            copy_guest(m, base + i as u32 * size, copy + k * size, size);
        }
        vm::heap_free(copy);
    }
    ret_cdecl(c, 0);
}

// --- registration -------------------------------------------------------------------------------

/// `printf`, `sprintf` and friends read their arguments from guest memory.
pub(crate) struct GuestArgs {
    pub m: Mem,
    pub p: u32,
}

impl crate::crtfmt::Args for GuestArgs {
    fn u32(&mut self) -> u32 {
        let v = self.m.ld32(self.p);
        self.p += 4;
        v
    }
    fn u64(&mut self) -> u64 {
        let v = self.m.ld64(self.p);
        self.p += 8;
        v
    }
    fn str_at(&mut self, addr: u32, max: usize) -> Vec<u8> {
        self.m.cstr(addr, max.min(0x1_0000))
    }
    fn wstr_at(&mut self, addr: u32, max: usize) -> Vec<u8> {
        wbytes(self.m, addr, max)
            .into_iter()
            .map(|ch| crate::codepage::from_unicode(ch).unwrap_or(b'?'))
            .collect()
    }
    fn store_count(&mut self, addr: u32, count: u32) {
        self.m.st32(addr, count);
    }
}

fn sprintf(c: &mut Cpu) {
    let m = c.mem();
    let (buf, fmt) = (arg(c, 0), arg(c, 1));
    let out = crate::crtfmt::printf(
        &bytes(m, fmt),
        &mut GuestArgs {
            m,
            p: c.r[ESP] + 12,
        },
    );
    put_bytes(m, buf, &out);
    ret_cdecl(c, out.len() as u32);
}

fn vsprintf(c: &mut Cpu) {
    let m = c.mem();
    let (buf, fmt, va) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let out = crate::crtfmt::printf(&bytes(m, fmt), &mut GuestArgs { m, p: va });
    put_bytes(m, buf, &out);
    ret_cdecl(c, out.len() as u32);
}

/// `swprintf(buf, fmt, ...)`: wide, as narrow text converted.
fn swprintf(c: &mut Cpu) {
    let m = c.mem();
    let (buf, fmt) = (arg(c, 0), arg(c, 1));
    let f: Vec<u8> = wbytes(m, fmt, 0x8000)
        .into_iter()
        .map(|ch| crate::codepage::from_unicode(ch).unwrap_or(b'?'))
        .collect();
    let out = crate::crtfmt::printf(
        &f,
        &mut GuestArgs {
            m,
            p: c.r[ESP] + 12,
        },
    );
    for (i, &b) in out.iter().chain(std::iter::once(&0)).enumerate() {
        let w = if b == 0 {
            0
        } else {
            crate::codepage::to_unicode(b)
        };
        m.st16(buf + 2 * i as u32, w);
    }
    ret_cdecl(c, out.len() as u32);
}

/// Store `sscanf`'s conversions through the pointer arguments from `p` on.
pub(crate) fn store_scanned(m: Mem, mut p: u32, values: &[crate::crtfmt::Scanned]) {
    use crate::crtfmt::Scanned;
    for v in values {
        let dst = m.ld32(p);
        p += 4;
        match v {
            Scanned::Int { value, size } => match size {
                1 => m.st8(dst, *value as u8),
                2 => m.st16(dst, *value as u16),
                8 => m.st64(dst, *value),
                _ => m.st32(dst, *value as u32),
            },
            Scanned::Float { value, size } => {
                if *size == 8 {
                    m.st64(dst, value.to_bits());
                } else {
                    m.st32(dst, (*value as f32).to_bits());
                }
            }
            Scanned::Bytes { data, nul } => {
                m.write(dst, data);
                if *nul {
                    m.st8(dst + data.len() as u32, 0);
                }
            }
        }
    }
}

fn sscanf(c: &mut Cpu) {
    let m = c.mem();
    let (s, fmt) = (bytes(m, arg(c, 0)), bytes(m, arg(c, 1)));
    let (values, n) = crate::crtfmt::scanf(&s, &fmt);
    store_scanned(m, c.r[ESP] + 12, &values);
    ret_cdecl(c, n as u32);
}

fn operator_new_entry(c: &mut Cpu) {
    operator_new(c)
}

/// The thiscall `type_info` destructor keeps `ecx`; cdecl's return is right for it.
fn type_info_dtor_entry(c: &mut Cpu) {
    let _ = c.r[ECX];
    type_info_dtor(c)
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register(
        "msvcrt.dll",
        table![
            __set_app_type,
            __p__fmode,
            __p__commode,
            __setusermatherr,
            _controlfp,
            _initterm,
            __getmainargs,
            __p___argc,
            __p___argv,
            _onexit,
            __dllonexit,
            exit,
            _exit,
            abort,
            _purecall,
            _XcptFilter,
            _errno,
            __doserrno,
            malloc,
            calloc,
            free,
            realloc,
            _msize,
            _expand,
            memcpy,
            memmove,
            memset,
            memcmp,
            strlen,
            strcpy,
            strncpy,
            strchr,
            strrchr,
            strstr,
            strncmp,
            _stricmp,
            _strnicmp,
            _strlwr,
            _strupr,
            _strdup,
            _swab,
            toupper,
            isdigit,
            isspace,
            isxdigit,
            wcslen,
            wcscpy,
            wcsncpy,
            _setmbcp,
            _mbsinc,
            _mbsdec,
            _mbclen,
            _ismbcdigit,
            _ismbcspace,
            _mbsnbcmp,
            _mbsnbicmp,
            _mbscmp,
            _mbschr,
            _mbsrchr,
            _mbsstr,
            _mbslwr,
            _mbsupr,
            _mbsrev,
            _mbsspn,
            _mbscspn,
            _mbspbrk,
            atoi,
            atol,
            strtol,
            strtoul,
            atof,
            strtod,
            _itoa,
            _ltoa,
            _ultoa,
            abs,
            labs,
            sin,
            cos,
            sqrt,
            atan,
            asin,
            acos,
            log,
            ceil,
            floor,
            fabs,
            atan2,
            pow,
            fmod,
            modf,
            _CIpow,
            _CIacos,
            _ftol,
            srand,
            rand,
            time,
            localtime,
            gmtime,
            mktime,
            strftime,
            _beginthreadex,
            _endthreadex,
            _access,
            remove,
            rename,
            _splitpath,
            _makepath,
            _fullpath,
            qsort,
            sprintf,
            vsprintf,
            swprintf,
            sscanf,
        ],
    );
    imports::register(
        "msvcrt.dll",
        &[
            (
                "??2@YAPAXI@Z",
                operator_new_entry as rc_runtime::dispatch::GuestFn,
            ),
            ("??3@YAXPAX@Z", operator_delete),
            ("??1type_info@@UAE@XZ", type_info_dtor_entry),
            ("?terminate@@YAXXZ", terminate),
        ],
    );
    imports::register_data("msvcrt.dll", "_acmdln", 4, acmdln_init);
    imports::register_data("msvcrt.dll", "_mbctype", 260, mbctype_init);
    imports::register_data("msvcrt.dll", "_adjust_fdiv", 4, _adjust_fdiv_init);
    crate::msvcrt_io::register();
    crate::cxx::register();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_are_compared_where_they_are() {
        let m = rc_runtime::mem::GuestMemory::get(1 << 20).mem();
        let words: [&[u8]; 7] = [b"", b"a", b"A", b"light", b"LightMap", b"lamp", b"l\xe4mp"];
        for (x, y) in words.iter().flat_map(|x| words.iter().map(move |y| (x, y))) {
            for (n, fold) in [0, 1, 3, 5, 6, 100]
                .map(|n| [(n, true), (n, false)])
                .concat()
            {
                m.write(0x3000, &[x, &b"\0q"[..]].concat());
                m.write(0x3100, &[y, &b"\0"[..]].concat());
                let cut = |s: &[u8]| s[..s.len().min(n as usize)].to_vec();
                let want = cmp_bytes(&cut(x), &cut(y), fold);
                assert_eq!(
                    compare(m, (0x3000, 0x3100), n, fold),
                    want,
                    "{x:?} {y:?} {n}"
                );
            }
        }
    }

    #[test]
    fn paths_split_as_the_crt_does() {
        let (d, dir, n, e) = split_path(b"C:\\GAME\\Data\\Dialogs_Ger.txt");
        assert_eq!(
            (&d[..], &dir[..], &n[..], &e[..]),
            (
                &b"C:"[..],
                &b"\\GAME\\Data\\"[..],
                &b"Dialogs_Ger"[..],
                &b".txt"[..]
            )
        );
        let (d, dir, n, e) = split_path(b"name");
        assert!(d.is_empty() && dir.is_empty() && e.is_empty());
        assert_eq!(n, b"name");
    }

    #[test]
    fn integers_parse_as_strtol() {
        assert_eq!(parse_int(b"  -42xyz", 10), (-42, false, 5));
        assert_eq!(parse_int(b"0x1F", 0), (31, false, 4));
        assert_eq!(parse_int(b"017", 0), (15, false, 3));
        assert_eq!(parse_int(b"abc", 10).2, 0);
        assert_eq!(parse_f64(b" 2.5e1rest"), (25.0, 6));
        assert_eq!(parse_f64(b"x").1, 0);
    }

    #[test]
    fn dates_round_trip() {
        for days in [-1, 0, 11_000, 19_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(to_radix(255, false, 16), b"ff");
        assert_eq!(to_radix(5, true, 10), b"-5");
    }
}
