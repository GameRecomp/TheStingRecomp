// SPDX-License-Identifier: MIT
//! msvcrt's files: the low-level descriptors (`_sopen`, `_read`, `_write`, `_lseek`, `_close`,
//! `_open_osfhandle`, ...) on kernel32's handles, and the `FILE` streams on the descriptors.
//!
//! A `FILE` is MSVCRT 6's 32-byte structure in guest memory (`_ptr`, `_cnt`, `_base`, `_flag`,
//! `_file`, ...), so code that looks into it (MFC's `CStdioFile`, MSVCIRT) sees what it expects;
//! the buffering is the HLE's (`_cnt` stays 0, so the CRT's macros would call into it). The
//! descriptors' flags are kept in `__pioinfo` as the DLL has them (MSVCIRT reads `_osfile`):
//! blocks of 32 entries of 0x24 bytes (`osfhnd`, `osfile`, `pipech`, lock).
//!
//! Text mode (the default, `t`): reading turns CR LF into LF and stops at Ctrl-Z, writing turns
//! LF into CR LF.

#![allow(non_snake_case)]

use crate::msvcrt::{arg, bytes, put_bytes, set_errno, EBADF, EINVAL, ENOENT};
use rc_runtime::cpu::{Cpu, ESP};
use rc_runtime::handles::{self, Object, INVALID, STD_ERROR, STD_INPUT, STD_OUTPUT};
use rc_runtime::imports::{self, ret_cdecl};
use rc_runtime::mem::Mem;
use std::io::{SeekFrom, Write};
use std::sync::Mutex;

const FILE_SIZE: u32 = 32;
const IOB_ENTRIES: u32 = 20;
const IOINFO_SIZE: u32 = 0x24;
const IOINFO_PER_BLOCK: u32 = 32;
const IOINFO_BLOCKS: u32 = 64;

// _flag bits
const IOREAD: u32 = 0x1;
const IOWRT: u32 = 0x2;
const IOEOF: u32 = 0x10;
const IOERR: u32 = 0x20;
const IORW: u32 = 0x80;

// osfile bits
const FOPEN: u8 = 0x01;
const FEOFLAG: u8 = 0x02;
const FAPPEND: u8 = 0x20;
const FDEV: u8 = 0x40;
const FTEXT: u8 = 0x80;

// _open flags
const O_WRONLY: u32 = 0x1;
const O_RDWR: u32 = 0x2;
const O_APPEND: u32 = 0x8;
const O_CREAT: u32 = 0x100;
const O_TRUNC: u32 = 0x200;
const O_EXCL: u32 = 0x400;
const O_TEXT: u32 = 0x4000;
const O_BINARY: u32 = 0x8000;

struct Fd {
    handle: u32,
    text: bool,
    append: bool,
    /// Bytes read ahead from the handle and not yet handed out.
    ahead: Vec<u8>,
    /// Bytes a stream wrote (`fwrite`, ...) that the handle has not got yet: the C runtime
    /// buffers its streams, and a game may write a saved game a number at a time. Never both
    /// this and `ahead`.
    behind: Vec<u8>,
    /// Where the handle stands, while nothing else has moved it (`ftell` without asking).
    at: Option<u64>,
    /// Text mode met Ctrl-Z.
    eof: bool,
}

struct Io {
    fds: Vec<Option<Fd>>,
    /// Guest `__pioinfo` (the block table) once made.
    pioinfo: u32,
}

static IO: Mutex<Io> = Mutex::new(Io {
    fds: Vec::new(),
    pioinfo: 0,
});

/// The standard descriptors 0, 1, 2 (text mode, devices).
fn ensure_std(io: &mut Io) {
    if io.fds.is_empty() {
        for h in [STD_INPUT, STD_OUTPUT, STD_ERROR] {
            io.fds.push(Some(Fd {
                handle: h,
                text: true,
                append: false,
                ahead: Vec::new(),
                behind: Vec::new(),
                at: None,
                eof: false,
            }));
        }
    }
}

/// What a stream may hold back before it is written.
const BEHIND: usize = 0x1_0000;

impl Fd {
    /// What the stream held back goes to the handle.
    fn flush(&mut self) -> bool {
        if self.behind.is_empty() {
            return true;
        }
        let data = std::mem::take(&mut self.behind);
        self.at = self.at.map(|p| p + data.len() as u64);
        write_handle(self.handle, &data)
    }

    /// Where the next byte is read or written.
    fn tell(&mut self) -> Option<u64> {
        if self.at.is_none() {
            self.at = seek_handle(self.handle, SeekFrom::Current(0));
        }
        Some(self.at? + self.behind.len() as u64 - self.ahead.len() as u64)
    }
}

/// Everything the streams hold back is written: at each frame's end (nothing is lost if the
/// program ends), and before a file is opened, copied or looked at another way.
pub fn flush_all() {
    let mut io = IO.lock().expect("msvcrt io");
    for d in io.fds.iter_mut().flatten() {
        d.flush();
    }
}

fn osfile_of(fd: &Fd) -> u8 {
    let mut f = FOPEN;
    if fd.text {
        f |= FTEXT;
    }
    if fd.append {
        f |= FAPPEND;
    }
    if matches!(fd.handle, STD_INPUT | STD_OUTPUT | STD_ERROR) {
        f |= FDEV;
    }
    if fd.eof {
        f |= FEOFLAG;
    }
    f
}

/// Mirror descriptor `n` into `__pioinfo` (if the guest has it).
fn mirror(m: Mem, io: &Io, n: usize) {
    if io.pioinfo == 0 || n as u32 >= IOINFO_PER_BLOCK * IOINFO_BLOCKS {
        return;
    }
    let block_slot = io.pioinfo + 4 * (n as u32 / IOINFO_PER_BLOCK);
    let mut block = m.ld32(block_slot);
    if block == 0 {
        block = rc_runtime::vm::heap_alloc(m, IOINFO_SIZE * IOINFO_PER_BLOCK, true);
        for i in 0..IOINFO_PER_BLOCK {
            m.st32(block + i * IOINFO_SIZE, INVALID);
            m.st8(block + i * IOINFO_SIZE + 5, 10);
        }
        m.st32(block_slot, block);
    }
    let e = block + (n as u32 % IOINFO_PER_BLOCK) * IOINFO_SIZE;
    match io.fds.get(n).and_then(Option::as_ref) {
        Some(fd) => {
            m.st32(e, fd.handle);
            m.st8(e + 4, osfile_of(fd));
        }
        None => {
            m.st32(e, INVALID);
            m.st8(e + 4, 0);
        }
    }
}

/// `__pioinfo` is the table itself (`ioinfo *__pioinfo[64]`): the import names its address.
fn pioinfo_init(m: Mem, a: u32) {
    let mut io = IO.lock().expect("msvcrt io");
    ensure_std(&mut io);
    io.pioinfo = a;
    for n in 0..io.fds.len() {
        mirror(m, &io, n);
    }
}

/// `__badioinfo`: the entry `_pioinfo` gives for a descriptor out of range.
fn badioinfo_init(m: Mem, a: u32) {
    m.st32(a, INVALID);
    m.st8(a + 4, FTEXT);
    m.st8(a + 5, 10);
}

/// `_iob`: stdin, stdout, stderr and the free streams.
fn iob_init(m: Mem, a: u32) {
    for (i, flag) in [(0u32, IOREAD), (1, IOWRT), (2, IOWRT)] {
        let f = a + i * FILE_SIZE;
        m.st32(f + 12, flag);
        m.st32(f + 16, i);
    }
    for i in 3..IOB_ENTRIES {
        m.st32(a + i * FILE_SIZE + 16, u32::MAX);
    }
}

fn new_fd(m: Mem, fd: Fd) -> u32 {
    let mut io = IO.lock().expect("msvcrt io");
    ensure_std(&mut io);
    let n = match io.fds.iter().position(Option::is_none) {
        Some(n) => {
            io.fds[n] = Some(fd);
            n
        }
        None => {
            io.fds.push(Some(fd));
            io.fds.len() - 1
        }
    };
    mirror(m, &io, n);
    n as u32
}

fn with_fd<R>(fd: u32, f: impl FnOnce(&mut Fd) -> R) -> Option<R> {
    let mut io = IO.lock().expect("msvcrt io");
    ensure_std(&mut io);
    io.fds.get_mut(fd as usize).and_then(Option::as_mut).map(f)
}

fn read_handle(h: u32, n: usize) -> Option<Vec<u8>> {
    if h == STD_INPUT {
        return Some(Vec::new());
    }
    handles::with(h, |o| match o {
        Object::File { file, .. } => {
            let mut buf = vec![0u8; n];
            let mut total = 0;
            while total < n {
                match file.read(&mut buf[total..]) {
                    Ok(0) | Err(_) => break,
                    Ok(k) => total += k,
                }
            }
            buf.truncate(total);
            Some(buf)
        }
        _ => None,
    })
    .flatten()
}

fn write_handle(h: u32, data: &[u8]) -> bool {
    if matches!(h, STD_OUTPUT | STD_ERROR) {
        let _ = std::io::stderr().write_all(data);
        return true;
    }
    handles::with(h, |o| match o {
        Object::File { file, .. } => file.write_all(data).is_ok(),
        _ => false,
    })
    .unwrap_or(false)
}

fn seek_handle(h: u32, to: SeekFrom) -> Option<u64> {
    handles::with(h, |o| match o {
        Object::File { file, .. } => file.seek(to).ok(),
        _ => None,
    })
    .flatten()
}

/// Read up to `n` bytes from descriptor `fd` (text mode translated). `None` if `fd` is bad.
fn fd_read(fd: u32, n: usize) -> Option<Vec<u8>> {
    with_fd(fd, |d| {
        d.flush();
        let mut out = Vec::with_capacity(n);
        while out.len() < n && !d.eof {
            if d.ahead.is_empty() {
                let got = read_handle(d.handle, (n - out.len()).max(4096)).unwrap_or_default();
                d.at = d.at.map(|p| p + got.len() as u64);
                if got.is_empty() {
                    break;
                }
                d.ahead = got;
            }
            if !d.text {
                let k = (n - out.len()).min(d.ahead.len());
                out.extend(d.ahead.drain(..k));
                continue;
            }
            let mut i = 0;
            while i < d.ahead.len() && out.len() < n {
                match d.ahead[i] {
                    0x1a => {
                        d.eof = true;
                        break;
                    }
                    b'\r' if d.ahead.get(i + 1) == Some(&b'\n') => {}
                    b'\r' if i + 1 == d.ahead.len() => {
                        // A CR at the end of what was read: look at the next byte first.
                        let next = read_handle(d.handle, 1).unwrap_or_default();
                        d.at = d.at.map(|p| p + next.len() as u64);
                        if next.first() == Some(&b'\n') {
                            out.push(b'\n');
                            i += 1;
                            continue;
                        }
                        out.push(b'\r');
                        d.ahead.extend(next);
                    }
                    b => out.push(b),
                }
                i += 1;
            }
            d.ahead.drain(..i);
        }
        out
    })
}

/// Write to descriptor `fd` at once (`_write`).
fn fd_write(fd: u32, data: &[u8]) -> Option<bool> {
    with_fd(fd, |d| put(d, data) && d.flush())
}

/// Write to a stream's descriptor, buffered but for the devices.
fn stream_write(fd: u32, data: &[u8]) -> Option<bool> {
    with_fd(fd, |d| {
        let device = matches!(d.handle, STD_INPUT | STD_OUTPUT | STD_ERROR);
        put(d, data) && (!(device || d.append || d.behind.len() >= BEHIND) || d.flush())
    })
}

/// `data` (text mode translated) after what the descriptor holds back; false for a handle that
/// is none.
fn put(d: &mut Fd, data: &[u8]) -> bool {
    if d.append {
        d.at = seek_handle(d.handle, SeekFrom::End(0));
    }
    if !d.ahead.is_empty() {
        let back = d.ahead.len() as i64;
        d.ahead.clear();
        d.at = seek_handle(d.handle, SeekFrom::Current(-back));
    }
    if !d.text {
        d.behind.extend_from_slice(data);
        return true;
    }
    for &b in data {
        if b == b'\n' {
            d.behind.push(b'\r');
        }
        d.behind.push(b);
    }
    true
}

fn fd_seek(fd: u32, to: SeekFrom) -> Option<u64> {
    with_fd(fd, |d| {
        d.flush();
        let pending = d.ahead.len() as i64;
        d.ahead.clear();
        d.eof = false;
        let to = match to {
            SeekFrom::Current(k) => SeekFrom::Current(k - pending),
            other => other,
        };
        d.at = seek_handle(d.handle, to);
        d.at
    })
    .flatten()
}

fn fd_close(m: Mem, fd: u32) -> bool {
    let mut io = IO.lock().expect("msvcrt io");
    ensure_std(&mut io);
    let Some(mut d) = io.fds.get_mut(fd as usize).and_then(Option::take) else {
        return false;
    };
    d.flush();
    if !matches!(d.handle, STD_INPUT | STD_OUTPUT | STD_ERROR) {
        handles::close(d.handle);
    }
    mirror(m, &io, fd as usize);
    true
}

// --- descriptors ------------------------------------------------------------------------------

fn open_flags(oflag: u32) -> (bool, u32) {
    let write = oflag & (O_WRONLY | O_RDWR) != 0;
    let disposition = if oflag & O_CREAT != 0 && oflag & O_EXCL != 0 {
        1
    } else if oflag & O_CREAT != 0 && oflag & O_TRUNC != 0 {
        2
    } else if oflag & O_TRUNC != 0 {
        5
    } else if oflag & O_CREAT != 0 {
        4
    } else {
        3
    };
    (write, disposition)
}

fn fmode_text(m: Mem) -> bool {
    // _fmode: 0 or _O_TEXT means text, _O_BINARY binary.
    m.ld32(crate::msvcrt::globals(m)) & O_BINARY == 0
}

fn open_fd(m: Mem, name: &str, oflag: u32) -> Result<u32, u32> {
    let (write, disposition) = open_flags(oflag);
    let h = crate::kernel32::open_file(name, write, disposition).map_err(|e| match e {
        2 | 3 => ENOENT,
        _ => crate::msvcrt::EACCES,
    })?;
    let text = if oflag & O_BINARY != 0 {
        false
    } else if oflag & O_TEXT != 0 {
        true
    } else {
        fmode_text(m)
    };
    Ok(new_fd(
        m,
        Fd {
            handle: h,
            text,
            append: oflag & O_APPEND != 0,
            ahead: Vec::new(),
            behind: Vec::new(),
            at: None,
            eof: false,
        },
    ))
}

fn _sopen(c: &mut Cpu) {
    let m = c.mem();
    let name = crate::codepage::decode(&bytes(m, arg(c, 0)));
    match open_fd(m, &name, arg(c, 1)) {
        Ok(fd) => ret_cdecl(c, fd),
        Err(e) => {
            set_errno(m, e);
            ret_cdecl(c, u32::MAX)
        }
    }
}

fn _read(c: &mut Cpu) {
    let m = c.mem();
    let (fd, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    match fd_read(fd, n as usize) {
        Some(data) => {
            m.write(buf, &data);
            ret_cdecl(c, data.len() as u32)
        }
        None => {
            set_errno(m, EBADF);
            ret_cdecl(c, u32::MAX)
        }
    }
}

fn _write(c: &mut Cpu) {
    let m = c.mem();
    let (fd, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let mut data = vec![0u8; n as usize];
    m.read(buf, &mut data);
    match fd_write(fd, &data) {
        Some(true) => ret_cdecl(c, n),
        _ => {
            set_errno(m, EBADF);
            ret_cdecl(c, u32::MAX)
        }
    }
}

fn seek_from(off: i32, whence: u32) -> SeekFrom {
    match whence {
        0 => SeekFrom::Start(off.max(0) as u64),
        1 => SeekFrom::Current(i64::from(off)),
        _ => SeekFrom::End(i64::from(off)),
    }
}

fn _lseek(c: &mut Cpu) {
    let m = c.mem();
    let (fd, off, whence) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2));
    match fd_seek(fd, seek_from(off, whence)) {
        Some(p) => ret_cdecl(c, p as u32),
        None => {
            set_errno(m, EINVAL);
            ret_cdecl(c, u32::MAX)
        }
    }
}

fn _close(c: &mut Cpu) {
    let m = c.mem();
    let ok = fd_close(m, arg(c, 0));
    if !ok {
        set_errno(m, EBADF);
    }
    ret_cdecl(c, if ok { 0 } else { u32::MAX });
}

fn _open_osfhandle(c: &mut Cpu) {
    let m = c.mem();
    let (h, flags) = (arg(c, 0), arg(c, 1));
    let fd = new_fd(
        m,
        Fd {
            handle: h,
            text: flags & O_TEXT != 0,
            append: flags & O_APPEND != 0,
            ahead: Vec::new(),
            behind: Vec::new(),
            at: None,
            eof: false,
        },
    );
    ret_cdecl(c, fd);
}

fn _get_osfhandle(c: &mut Cpu) {
    let h = with_fd(arg(c, 0), |d| {
        d.flush();
        d.handle
    })
    .unwrap_or(INVALID);
    ret_cdecl(c, h);
}

fn _setmode(c: &mut Cpu) {
    let m = c.mem();
    let (fd, mode) = (arg(c, 0), arg(c, 1));
    let old = with_fd(fd, |d| {
        let was = if d.text { O_TEXT } else { O_BINARY };
        d.text = mode & O_TEXT != 0;
        was
    });
    {
        let io = IO.lock().expect("msvcrt io");
        mirror(m, &io, fd as usize);
    }
    ret_cdecl(c, old.unwrap_or(u32::MAX));
}

// --- streams ------------------------------------------------------------------------------------

fn iob(m: Mem) -> u32 {
    imports::data_address(m, "msvcrt.dll", "_iob").expect("registered")
}

/// A free `FILE`: one of `_iob`'s or a new one.
fn new_stream(m: Mem, fd: u32, flag: u32) -> u32 {
    let base = iob(m);
    let f = (3..IOB_ENTRIES)
        .map(|i| base + i * FILE_SIZE)
        .find(|&f| m.ld32(f + 12) == 0)
        .unwrap_or_else(|| rc_runtime::vm::heap_alloc(m, FILE_SIZE, true));
    for i in (0..FILE_SIZE).step_by(4) {
        m.st32(f + i, 0);
    }
    m.st32(f + 12, flag);
    m.st32(f + 16, fd);
    f
}

fn stream_fd(m: Mem, f: u32) -> u32 {
    m.ld32(f + 16)
}

/// fopen's mode string: the `_open` flags and the stream's `_flag`.
fn parse_mode(mode: &[u8]) -> Option<(u32, u32)> {
    let (mut oflag, mut flag) = match mode.first()? {
        b'r' => (0, IOREAD),
        b'w' => (O_WRONLY | O_CREAT | O_TRUNC, IOWRT),
        b'a' => (O_WRONLY | O_CREAT | O_APPEND, IOWRT),
        _ => return None,
    };
    for &ch in &mode[1..] {
        match ch {
            b'+' => {
                oflag = (oflag & !O_WRONLY) | O_RDWR;
                flag = IORW;
            }
            b'b' => oflag |= O_BINARY,
            b't' => oflag |= O_TEXT,
            _ => {}
        }
    }
    Some((oflag, flag))
}

fn fopen(c: &mut Cpu) {
    let m = c.mem();
    let name = crate::codepage::decode(&bytes(m, arg(c, 0)));
    let Some((oflag, flag)) = parse_mode(&bytes(m, arg(c, 1))) else {
        set_errno(m, EINVAL);
        return ret_cdecl(c, 0);
    };
    match open_fd(m, &name, oflag) {
        Ok(fd) => {
            let f = new_stream(m, fd, flag);
            ret_cdecl(c, f)
        }
        Err(e) => {
            set_errno(m, e);
            ret_cdecl(c, 0)
        }
    }
}

fn _fdopen(c: &mut Cpu) {
    let m = c.mem();
    let fd = arg(c, 0);
    let Some((_, flag)) = parse_mode(&bytes(m, arg(c, 1))) else {
        return ret_cdecl(c, 0);
    };
    let f = new_stream(m, fd, flag);
    ret_cdecl(c, f)
}

fn fclose(c: &mut Cpu) {
    let m = c.mem();
    let f = arg(c, 0);
    let ok = fd_close(m, stream_fd(m, f));
    m.st32(f + 12, 0);
    m.st32(f + 16, u32::MAX);
    ret_cdecl(c, if ok { 0 } else { u32::MAX });
}

fn set_flag(m: Mem, f: u32, bits: u32) {
    m.st32(f + 12, m.ld32(f + 12) | bits);
}

fn fread(c: &mut Cpu) {
    let m = c.mem();
    let (buf, size, count, f) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let want = size.saturating_mul(count) as usize;
    if want == 0 {
        return ret_cdecl(c, 0);
    }
    let data = fd_read(stream_fd(m, f), want).unwrap_or_default();
    m.write(buf, &data);
    if data.len() < want {
        set_flag(m, f, IOEOF);
    }
    ret_cdecl(c, data.len() as u32 / size);
}

fn fwrite(c: &mut Cpu) {
    let m = c.mem();
    let (buf, size, count, f) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let n = size.saturating_mul(count);
    let mut data = vec![0u8; n as usize];
    m.read(buf, &mut data);
    let ok = stream_write(stream_fd(m, f), &data) == Some(true);
    if !ok {
        set_flag(m, f, IOERR);
    }
    ret_cdecl(c, if ok { count } else { 0 });
}

fn fgetc(c: &mut Cpu) {
    let m = c.mem();
    let f = arg(c, 0);
    match fd_read(stream_fd(m, f), 1).as_deref() {
        Some([b]) => ret_cdecl(c, u32::from(*b)),
        _ => {
            set_flag(m, f, IOEOF);
            ret_cdecl(c, u32::MAX)
        }
    }
}

fn fputc(c: &mut Cpu) {
    let m = c.mem();
    let (ch, f) = (arg(c, 0) as u8, arg(c, 1));
    let ok = stream_write(stream_fd(m, f), &[ch]) == Some(true);
    ret_cdecl(c, if ok { u32::from(ch) } else { u32::MAX });
}

fn fgets(c: &mut Cpu) {
    let m = c.mem();
    let (buf, n, f) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2));
    if n <= 0 {
        return ret_cdecl(c, 0);
    }
    let fd = stream_fd(m, f);
    let mut line = Vec::new();
    while (line.len() as i32) < n - 1 {
        match fd_read(fd, 1).as_deref() {
            Some([b]) => {
                line.push(*b);
                if *b == b'\n' {
                    break;
                }
            }
            _ => {
                set_flag(m, f, IOEOF);
                break;
            }
        }
    }
    if line.is_empty() {
        return ret_cdecl(c, 0);
    }
    put_bytes(m, buf, &line);
    ret_cdecl(c, buf);
}

fn fputs(c: &mut Cpu) {
    let m = c.mem();
    let (s, f) = (bytes(m, arg(c, 0)), arg(c, 1));
    let ok = stream_write(stream_fd(m, f), &s) == Some(true);
    ret_cdecl(c, if ok { 0 } else { u32::MAX });
}

fn fseek(c: &mut Cpu) {
    let m = c.mem();
    let (f, off, whence) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2));
    let ok = fd_seek(stream_fd(m, f), seek_from(off, whence)).is_some();
    if ok {
        m.st32(f + 12, m.ld32(f + 12) & !IOEOF);
    }
    ret_cdecl(c, if ok { 0 } else { u32::MAX });
}

fn ftell(c: &mut Cpu) {
    let m = c.mem();
    let f = arg(c, 0);
    let p = with_fd(stream_fd(m, f), Fd::tell).flatten();
    ret_cdecl(c, p.map_or(u32::MAX, |p| p as u32));
}

/// `fflush(stream)`; all of them for 0.
fn fflush(c: &mut Cpu) {
    flush_all();
    ret_cdecl(c, 0);
}

fn clearerr(c: &mut Cpu) {
    let m = c.mem();
    let f = arg(c, 0);
    m.st32(f + 12, m.ld32(f + 12) & !(IOEOF | IOERR));
    ret_cdecl(c, 0);
}

fn fprintf(c: &mut Cpu) {
    let m = c.mem();
    let (f, fmt) = (arg(c, 0), arg(c, 1));
    let out = crate::crtfmt::printf(
        &bytes(m, fmt),
        &mut crate::msvcrt::GuestArgs {
            m,
            p: c.r[ESP] + 12,
        },
    );
    let ok = stream_write(stream_fd(m, f), &out) == Some(true);
    ret_cdecl(c, if ok { out.len() as u32 } else { u32::MAX });
}

fn printf(c: &mut Cpu) {
    let m = c.mem();
    let out = crate::crtfmt::printf(
        &bytes(m, arg(c, 0)),
        &mut crate::msvcrt::GuestArgs { m, p: c.r[ESP] + 8 },
    );
    let _ = fd_write(1, &out);
    ret_cdecl(c, out.len() as u32);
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
            _sopen,
            _read,
            _write,
            _lseek,
            _close,
            _open_osfhandle,
            _get_osfhandle,
            _setmode,
            fopen,
            _fdopen,
            fclose,
            fread,
            fwrite,
            fgetc,
            fputc,
            fgets,
            fputs,
            fseek,
            ftell,
            fflush,
            clearerr,
            fprintf,
            printf,
        ],
    );
    imports::register_data("msvcrt.dll", "_iob", FILE_SIZE * IOB_ENTRIES, iob_init);
    imports::register_data("msvcrt.dll", "__pioinfo", 4 * IOINFO_BLOCKS, pioinfo_init);
    imports::register_data("msvcrt.dll", "__badioinfo", IOINFO_SIZE, badioinfo_init);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes() {
        assert_eq!(parse_mode(b"rb"), Some((O_BINARY, IOREAD)));
        assert_eq!(
            parse_mode(b"w"),
            Some((O_WRONLY | O_CREAT | O_TRUNC, IOWRT))
        );
        assert_eq!(parse_mode(b"r+t"), Some((O_RDWR | O_TEXT, IORW)));
        assert_eq!(parse_mode(b"x"), None);
        assert_eq!(open_flags(O_WRONLY | O_CREAT | O_TRUNC), (true, 2));
        assert_eq!(open_flags(0), (false, 3));
    }

    /// A stream's reads, writes and seeks in any order, against the file as bytes in memory.
    #[test]
    fn streams_hold_back_what_they_write() {
        let path = std::env::temp_dir().join(format!("rc-stream-{}", std::process::id()));
        let how = rc_runtime::host::Open {
            write: true,
            create: true,
            truncate: true,
            ..Default::default()
        };
        let file = rc_runtime::host::File::open(&path, how).unwrap();
        let handle = handles::insert(Object::File {
            file,
            path: path.clone(),
            kept: None,
        });
        let mut io = IO.lock().unwrap();
        ensure_std(&mut io);
        let fd = io.fds.len() as u32;
        io.fds.push(Some(Fd {
            handle,
            text: false,
            append: false,
            ahead: Vec::new(),
            behind: Vec::new(),
            at: None,
            eof: false,
        }));
        drop(io);
        let (mut want, mut at) = (Vec::<u8>::new(), 0usize);
        let mut x = 1u32;
        let mut random = |n: u32| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % n) as usize
        };
        for _ in 0..5000 {
            match random(6) {
                0..=2 => {
                    let data: Vec<u8> = (0..1 + random(40)).map(|_| random(256) as u8).collect();
                    assert_eq!(stream_write(fd, &data), Some(true));
                    want.resize(want.len().max(at + data.len()), 0);
                    want[at..at + data.len()].copy_from_slice(&data);
                    at += data.len();
                }
                3 => {
                    let n = 1 + random(60);
                    let end = (at + n).min(want.len());
                    assert_eq!(fd_read(fd, n).unwrap(), want[at..end]);
                    at = end;
                }
                4 => {
                    at = random(want.len() as u32 + 1);
                    assert_eq!(fd_seek(fd, SeekFrom::Start(at as u64)), Some(at as u64));
                }
                _ => {}
            }
            assert_eq!(with_fd(fd, Fd::tell).flatten(), Some(at as u64));
        }
        flush_all();
        assert_eq!(std::fs::read(&path).unwrap(), want);
        handles::close(handle);
        let _ = std::fs::remove_file(path);
    }
}
