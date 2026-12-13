// SPDX-License-Identifier: MIT
//! winmm beyond `timeGetTime`: mmio (the RIFF reader the game loads its sounds with), the mixer
//! API (one device with the CD audio and wave volume lines, kept as values), multimedia timers
//! (their callbacks run at the guest's yield points, on the thread that yields) and MCI.
//!
//! MCI is [`crate::mci`]: the CD audio device on the audio tracks `recomp extract` took out.

#![allow(non_snake_case)]

use rc_runtime::cpu::Cpu;
use rc_runtime::handles::{self, Object};
use rc_runtime::imports::{self, ret_stdcall};
use rc_runtime::mem::Mem;
use std::io::SeekFrom;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

fn arg(c: &Cpu, n: u32) -> u32 {
    c.arg(n)
}

// --- mmio ------------------------------------------------------------------------------------------

/// `mmioOpenA(name, info, flags)`: the file through kernel32 (read, or write with MMIO_CREATE).
fn mmioOpenA(c: &mut Cpu) {
    let m = c.mem();
    let (name, info, flags) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let path = crate::codepage::decode(&m.cstr(name, 512));
    let write = flags & 0x3 != 0;
    let create = flags & 0x1000 != 0;
    let h = crate::kernel32::open_file(&path, write, if create { 2 } else { 3 }).unwrap_or(0);
    if info != 0 {
        // MMIOINFO's wErrorRet at 12.
        m.st32(info + 12, if h == 0 { 257 } else { 0 }); // MMIOERR_FILENOTFOUND
    }
    ret_stdcall(c, h, 3);
}

fn mmioClose(c: &mut Cpu) {
    let h = arg(c, 0);
    BUFFERS.lock().expect("mmio").retain(|e| {
        if e.0 == h {
            rc_runtime::vm::heap_free(e.1);
        }
        e.0 != h
    });
    handles::close(h);
    ret_stdcall(c, 0, 2);
}

fn read(h: u32, n: usize) -> Vec<u8> {
    handles::with(h, |o| match o {
        Object::File { file, .. } => {
            let mut b = vec![0u8; n];
            let mut k = 0;
            while k < n {
                match file.read(&mut b[k..]) {
                    Ok(0) | Err(_) => break,
                    Ok(x) => k += x,
                }
            }
            b.truncate(k);
            b
        }
        _ => Vec::new(),
    })
    .unwrap_or_default()
}

fn seek(h: u32, to: SeekFrom) -> Option<u64> {
    handles::with(h, |o| match o {
        Object::File { file, .. } => file.seek(to).ok(),
        _ => None,
    })
    .flatten()
}

fn mmioRead(c: &mut Cpu) {
    let m = c.mem();
    let (h, buf, n) = (arg(c, 0), arg(c, 1), arg(c, 2) as i32);
    let data = read(h, n.max(0) as usize);
    m.write(buf, &data);
    ret_stdcall(c, data.len() as u32, 3);
}

fn mmioSeek(c: &mut Cpu) {
    let (h, off, whence) = (arg(c, 0), arg(c, 1) as i32, arg(c, 2));
    let to = match whence {
        0 => SeekFrom::Start(off.max(0) as u64),
        1 => SeekFrom::Current(i64::from(off)),
        _ => SeekFrom::End(i64::from(off)),
    };
    let r = seek(h, to).map_or(u32::MAX, |p| p as u32);
    ret_stdcall(c, r, 3);
}

/// MMCKINFO: ckid, cksize, fccType, dwDataOffset, dwFlags.
/// `mmioDescend(h, chunk, parent, flags)`: MMIO_FINDCHUNK 0x10, MMIO_FINDRIFF 0x20,
/// MMIO_FINDLIST 0x40 search for the id (or the form type) in `chunk`.
fn mmioDescend(c: &mut Cpu) {
    let m = c.mem();
    let (h, ck, parent, flags) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let end = if parent != 0 {
        u64::from(m.ld32(parent + 12)) + u64::from(m.ld32(parent + 4))
    } else {
        u64::MAX
    };
    let (want_id, want_type) = (m.ld32(ck), m.ld32(ck + 8));
    loop {
        let Some(at) = seek(h, SeekFrom::Current(0)) else {
            return ret_stdcall(c, 258, 4);
        };
        if at + 8 > end {
            return ret_stdcall(c, 265, 4); // MMIOERR_CHUNKNOTFOUND
        }
        let head = read(h, 8);
        if head.len() < 8 {
            return ret_stdcall(c, 265, 4);
        }
        let id = u32::from_le_bytes(head[0..4].try_into().unwrap());
        let size = u32::from_le_bytes(head[4..8].try_into().unwrap());
        let is_list = id == u32::from_le_bytes(*b"RIFF") || id == u32::from_le_bytes(*b"LIST");
        let form = if is_list {
            u32::from_le_bytes(read(h, 4).try_into().unwrap_or([0; 4]))
        } else {
            0
        };
        let data = at + 8;
        let hit = match flags & 0x70 {
            0x10 => id == want_id,
            0x20 => id == u32::from_le_bytes(*b"RIFF") && form == want_type,
            0x40 => id == u32::from_le_bytes(*b"LIST") && form == want_type,
            _ => true,
        };
        if hit {
            m.st32(ck, id);
            m.st32(ck + 4, size);
            m.st32(ck + 8, form);
            m.st32(ck + 12, data as u32);
            m.st32(ck + 16, 0);
            return ret_stdcall(c, 0, 4);
        }
        // Next chunk (word aligned).
        let next = data + u64::from(size) + u64::from(size & 1);
        if seek(h, SeekFrom::Start(next)).is_none() {
            return ret_stdcall(c, 265, 4);
        }
    }
}

/// `mmioAscend(h, chunk, flags)`: to the end of the chunk (padded).
fn mmioAscend(c: &mut Cpu) {
    let m = c.mem();
    let (h, ck) = (arg(c, 0), arg(c, 1));
    let size = m.ld32(ck + 4);
    let end = u64::from(m.ld32(ck + 12)) + u64::from(size) + u64::from(size & 1);
    seek(h, SeekFrom::Start(end));
    ret_stdcall(c, 0, 3);
}

// MMIOINFO: dwFlags 0, fccIOProc 4, pIOProc 8, wErrorRet 12, htask 16, cchBuffer 20,
// pchBuffer 24, pchNext 28, pchEndRead 32, pchEndWrite 36, lBufOffset 40, lDiskOffset 44, ...,
// hmmio 68. Reading through it: the caller takes bytes at pchNext up to pchEndRead and calls
// mmioAdvance for more; mmioSetInfo tells how far it got.

const BUF: u32 = 0x4000;

/// Each handle's buffer in guest memory and the file offset it holds.
static BUFFERS: Mutex<Vec<(u32, u32, u64)>> = Mutex::new(Vec::new());

fn buffer_of(m: Mem, h: u32) -> u32 {
    let mut b = BUFFERS.lock().expect("mmio");
    if let Some(e) = b.iter().find(|e| e.0 == h) {
        return e.1;
    }
    let a = rc_runtime::vm::heap_alloc(m, BUF, true);
    b.push((h, a, 0));
    a
}

fn mmioGetInfo(c: &mut Cpu) {
    let m = c.mem();
    let (h, info) = (arg(c, 0), arg(c, 1));
    let buf = buffer_of(m, h);
    let pos = seek(h, SeekFrom::Current(0)).unwrap_or(0) as u32;
    for o in (0..72).step_by(4) {
        m.st32(info + o, 0);
    }
    m.st32(info + 20, BUF);
    m.st32(info + 24, buf);
    m.st32(info + 28, buf);
    m.st32(info + 32, buf); // nothing read yet: the caller advances first
    m.st32(info + 36, buf + BUF);
    m.st32(info + 40, pos);
    m.st32(info + 44, pos);
    m.st32(info + 68, h);
    ret_stdcall(c, 0, 3);
}

/// `mmioAdvance(h, info, MMIO_READ)`: the next bytes from where the caller is.
fn mmioAdvance(c: &mut Cpu) {
    let m = c.mem();
    let (h, info) = (arg(c, 0), arg(c, 1));
    let (buf, next, offset) = (m.ld32(info + 24), m.ld32(info + 28), m.ld32(info + 40));
    let at = u64::from(offset) + u64::from(next.saturating_sub(buf));
    seek(h, SeekFrom::Start(at));
    let data = read(h, BUF as usize);
    m.write(buf, &data);
    m.st32(info + 28, buf);
    m.st32(info + 32, buf + data.len() as u32);
    m.st32(info + 40, at as u32);
    m.st32(info + 44, (at + data.len() as u64) as u32);
    ret_stdcall(c, 0, 3);
}

/// `mmioSetInfo`: the file continues where the caller's pchNext is.
fn mmioSetInfo(c: &mut Cpu) {
    let m = c.mem();
    let (h, info) = (arg(c, 0), arg(c, 1));
    let (buf, next, offset) = (m.ld32(info + 24), m.ld32(info + 28), m.ld32(info + 40));
    if buf != 0 {
        seek(
            h,
            SeekFrom::Start(u64::from(offset) + u64::from(next.saturating_sub(buf))),
        );
    }
    ret_stdcall(c, 0, 3);
}

// --- mixer --------------------------------------------------------------------------------------------

/// The volumes of the lines (0..=0xffff): master, wave, CD audio.
static VOLUME: Mutex<[u32; 3]> = Mutex::new([0xffff; 3]);

pub fn volume(line: usize) -> f32 {
    VOLUME.lock().expect("mixer")[line] as f32 / 65535.0
}

fn mixerGetNumDevs(c: &mut Cpu) {
    ret_stdcall(c, 1, 0);
}

fn mixerOpen(c: &mut Cpu) {
    let out = arg(c, 0);
    c.mem().st32(out, 0x0000_0d00);
    ret_stdcall(c, 0, 5);
}

fn mixerClose(c: &mut Cpu) {
    ret_stdcall(c, 0, 1);
}

/// Line ids: 0 the speakers (destination), 1 the wave line, 2 the CD audio line.
const COMPONENTS: [u32; 3] = [4, 0x1008, 0x1005]; // SPEAKERS, SRC_WAVEOUT, SRC_COMPACTDISC

fn write_line(m: Mem, p: u32, id: u32) {
    // MIXERLINEA: cbStruct, dwDestination, dwSource, dwLineID, fdwLine, dwUser,
    // dwComponentType, cChannels, cConnections, cControls, szShortName[16], szName[64],
    // Target {dwType, dwDeviceID, wMid, wPid, vDriverVersion, szPname[32]}.
    let names = ["Volume", "Wave", "CD Audio"];
    m.st32(p + 4, 0);
    m.st32(p + 8, id.saturating_sub(1));
    m.st32(p + 12, id);
    m.st32(p + 16, 1); // MIXERLINE_LINEF_ACTIVE
    m.st32(p + 20, 0);
    m.st32(p + 24, COMPONENTS[id as usize]);
    m.st32(p + 28, 2);
    m.st32(p + 32, if id == 0 { 2 } else { 0 });
    m.st32(p + 36, 1);
    let name = names[id as usize].as_bytes();
    m.write(p + 40, &[0u8; 80]);
    m.write(p + 40, name);
    m.write(p + 56, name);
}

/// `mixerGetLineInfoA(mixer, line, flags)`: by destination (0), source (1), line id (2) or
/// component type (3).
fn mixerGetLineInfoA(c: &mut Cpu) {
    let m = c.mem();
    let (p, flags) = (arg(c, 1), arg(c, 2));
    let id = match flags & 0xf {
        0 => Some(0),
        1 => Some(1 + m.ld32(p + 8).min(1)),
        2 => (m.ld32(p + 12) < 3).then(|| m.ld32(p + 12)),
        3 => COMPONENTS
            .iter()
            .position(|&k| k == m.ld32(p + 24))
            .map(|i| i as u32),
        _ => None,
    };
    match id {
        Some(id) => {
            write_line(m, p, id);
            ret_stdcall(c, 0, 3)
        }
        None => ret_stdcall(c, 1025, 3), // MIXERR_INVALLINE
    }
}

/// `mixerGetLineControlsA`: each line has one volume control, its id the line's.
fn mixerGetLineControlsA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 1);
    // MIXERLINECONTROLSA: cbStruct, dwLineID (or dwControlID), dwControlType, cControls, cbmxctrl,
    // pamxctrl.
    let id = m.ld32(p + 4).min(2);
    let ctrl = m.ld32(p + 20);
    // MIXERCONTROLA: cbStruct, dwControlID, dwControlType, fdwControl, cMultipleItems,
    // szShortName[16], szName[64], Bounds (min, max), Metrics (steps).
    m.write(ctrl, &[0u8; 148]);
    m.st32(ctrl, 148);
    m.st32(ctrl + 4, id);
    m.st32(ctrl + 8, 0x5003_0001); // MIXERCONTROL_CONTROLTYPE_VOLUME
    m.write(ctrl + 20, b"Volume");
    m.write(ctrl + 36, b"Volume");
    m.st32(ctrl + 100, 0);
    m.st32(ctrl + 104, 0xffff);
    m.st32(ctrl + 124, 0xffff);
    ret_stdcall(c, 0, 3);
}

/// MIXERCONTROLDETAILS: cbStruct, dwControlID, cChannels, cMultipleItems, cbDetails,
/// paDetails (one unsigned value a channel).
fn mixerGetControlDetailsA(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 1);
    let (id, channels, details) = (m.ld32(p + 4).min(2), m.ld32(p + 8).max(1), m.ld32(p + 20));
    let v = VOLUME.lock().expect("mixer")[id as usize];
    for i in 0..channels {
        m.st32(details + 4 * i, v);
    }
    ret_stdcall(c, 0, 3);
}

fn mixerSetControlDetails(c: &mut Cpu) {
    let m = c.mem();
    let p = arg(c, 1);
    let (id, details) = (m.ld32(p + 4).min(2), m.ld32(p + 20));
    VOLUME.lock().expect("mixer")[id as usize] = m.ld32(details).min(0xffff);
    ret_stdcall(c, 0, 3);
}

// --- multimedia timers -------------------------------------------------------------------------------

struct Timer {
    id: u32,
    period_ms: u64,
    due_ms: u64,
    proc_: u32,
    user: u32,
    periodic: bool,
}

static TIMERS: Mutex<Vec<Timer>> = Mutex::new(Vec::new());
static NEXT_TIMER: Mutex<u32> = Mutex::new(1);
/// The guest thread that calls them (0: not started).
static TIMER_THREAD: AtomicU32 = AtomicU32::new(0);

/// `timeSetEvent(delay, resolution, callback, user, flags)`: TIME_PERIODIC 1; TIME_CALLBACK_EVENT_SET
/// 0x10 sets an event instead of calling. The callbacks run on a guest thread of their own, as
/// Windows runs them (their own TLS, their own MFC thread state), started with the first timer.
fn timeSetEvent(c: &mut Cpu) {
    let (delay, proc_, user, flags) = (arg(c, 0), arg(c, 2), arg(c, 3), arg(c, 4));
    let id = {
        let mut n = NEXT_TIMER.lock().expect("timers");
        let id = *n;
        *n += 1;
        id
    };
    let now = rc_runtime::clock::ticks_ms();
    TIMERS.lock().expect("timers").push(Timer {
        id,
        period_ms: u64::from(delay.max(1)),
        due_ms: now + u64::from(delay),
        proc_: if flags & 0x30 != 0 { 0 } else { proc_ },
        user,
        periodic: flags & 1 != 0,
    });
    static THREAD: std::sync::Once = std::sync::Once::new();
    let m = c.mem();
    THREAD.call_once(|| {
        let entry = imports::address("winmm.dll", "rc_TimerThread");
        let t = rc_runtime::threads::spawn(m, entry, 0, 0);
        TIMER_THREAD.store(t, Ordering::Relaxed);
    });
    rc_runtime::threads::wake_by(TIMER_THREAD.load(Ordering::Relaxed), now + u64::from(delay));
    ret_stdcall(c, id, 5);
}

fn timeKillEvent(c: &mut Cpu) {
    let id = arg(c, 0);
    TIMERS.lock().expect("timers").retain(|t| t.id != id);
    ret_stdcall(c, 0, 1);
}

/// The timer thread: waits for the next due timer and calls it (`callback(id, 0, user, 0, 0)`,
/// stdcall); never ends.
fn rc_TimerThread(c: &mut Cpu) {
    loop {
        let now = rc_runtime::clock::ticks_ms();
        let due: Vec<(u32, u32, u32)> = {
            let mut t = TIMERS.lock().expect("timers");
            let mut v = Vec::new();
            t.retain_mut(|k| {
                if k.due_ms > now {
                    return true;
                }
                v.push((k.id, k.proc_, k.user));
                k.due_ms = now + k.period_ms;
                k.periodic
            });
            v
        };
        for (id, p, user) in due {
            if p != 0 {
                rc_runtime::dispatch::call_guest(c, p, &[id, 0, user, 0, 0]);
            }
        }
        // Until the next timer is due (`timeSetEvent` wakes it for a sooner one); now and then for
        // the CD. Each time it wakes costs the game two switches between host threads.
        let next = TIMERS
            .lock()
            .expect("timers")
            .iter()
            .map(|t| t.due_ms)
            .min();
        let now = rc_runtime::clock::ticks_ms();
        let ms = next.map_or(50, |d| d.saturating_sub(now).clamp(1, 50));
        crate::mci::pump(c.mem());
        rc_runtime::threads::sleep_ms(ms as u32);
    }
}

// --- MCI ------------------------------------------------------------------------------------------------

/// `mciSendCommandA(device, message, flags, params)`: the CD audio device ([`crate::mci`]).
fn mciSendCommandA(c: &mut Cpu) {
    let (dev, msg, flags, params) = (arg(c, 0), arg(c, 1), arg(c, 2), arg(c, 3));
    let r = crate::mci::command(c.mem(), dev, msg, flags, params);
    if r != 0 {
        crate::kernel32::log::debug(&format!(
            "mciSendCommand({dev}, {msg:#x}, {flags:#x}) = {r}"
        ));
    }
    ret_stdcall(c, r, 4);
}

macro_rules! table {
    ($($f:ident),* $(,)?) => {
        &[$((stringify!($f), $f as rc_runtime::dispatch::GuestFn)),*]
    };
}

pub fn register() {
    imports::register(
        "winmm.dll",
        table![
            mmioOpenA,
            mmioClose,
            mmioRead,
            mmioSeek,
            mmioDescend,
            mmioAscend,
            mmioGetInfo,
            mmioSetInfo,
            mmioAdvance,
            mixerGetNumDevs,
            mixerOpen,
            mixerClose,
            mixerGetLineInfoA,
            mixerGetLineControlsA,
            mixerGetControlDetailsA,
            mixerSetControlDetails,
            timeSetEvent,
            timeKillEvent,
            rc_TimerThread,
            mciSendCommandA,
        ],
    );
}
