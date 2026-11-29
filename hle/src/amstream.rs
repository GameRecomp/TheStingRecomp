// SPDX-License-Identifier: MIT
//! DirectShow's multimedia streaming (`amstream.dll`), as the game plays its videos: an
//! `IAMMultiMediaStream` opens `Movies\movieN.mpg` (MPEG-1 system streams), its primary video
//! stream (`IDirectDrawMediaStream`) makes a sample on a DirectDraw surface
//! (`IDirectDrawStreamSample`), and each `Update` of the sample puts the next frame there until
//! the end of the stream.
//!
//! The streams are opened and their pictures' size read from the MPEG sequence header, but no
//! frame is decoded yet: the first `Update` reports the end of the stream, so the game goes on
//! as after a video. The MPEG-1 decoder of our own comes in M6 (docs/PLAN.md).

#![allow(non_snake_case)]

use crate::com::{self, Interface, S_OK};
use rc_runtime::cpu::Cpu;
use rc_runtime::imports::ret_stdcall;
use rc_runtime::mem::Mem;
use rc_runtime::{host, vfs};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// {49C47CE5-9BA4-11D0-8212-00C04FC32C45}
const CLSID_AMMULTIMEDIASTREAM: [u8; 16] = com::guid(
    0x49c4_7ce5,
    0x9ba4,
    0x11d0,
    [0x82, 0x12, 0x00, 0xc0, 0x4f, 0xc3, 0x2c, 0x45],
);
/// MSPID_PrimaryVideo {A35FF56A-9FDA-11D0-8FDF-00C04FD9189D}
const MSPID_PRIMARY_VIDEO: [u8; 16] = com::guid(
    0xa35f_f56a,
    0x9fda,
    0x11d0,
    [0x8f, 0xdf, 0x00, 0xc0, 0x4f, 0xd9, 0x18, 0x9d],
);

const MS_S_ENDOFSTREAM: u32 = 0x0004_0003;
const E_FAIL: u32 = 0x8000_4005;
const MS_E_NOSTREAM: u32 = 0x8004_0401;

#[derive(Debug, Default, Clone)]
struct Stream {
    /// The movie's file, once opened.
    file: Option<std::path::PathBuf>,
    width: u32,
    height: u32,
    /// The guest objects of its video stream and of the samples made on it.
    video: u32,
    running: bool,
}

static STREAMS: Mutex<(u32, BTreeMap<u32, Stream>)> = Mutex::new((1, BTreeMap::new()));

fn with<R>(id: u32, f: impl FnOnce(&mut Stream) -> R) -> Option<R> {
    STREAMS.lock().expect("amstream").1.get_mut(&id).map(f)
}

fn id(c: &Cpu) -> u32 {
    com::id_of(c.mem(), c.arg(0))
}

/// QueryInterface for objects whose one vtable serves every interface asked for (the stream's
/// IMultiMediaStream and IAMMultiMediaStream, the media stream's IMediaStream and
/// IDirectDrawMediaStream, the sample's IStreamSample and IDirectDrawStreamSample).
fn query_self(c: &mut Cpu) {
    let m = c.mem();
    let (this, out) = (c.arg(0), c.arg(2));
    com::add_ref_raw(m, this);
    m.st32(out, this);
    ret_stdcall(c, S_OK, 3);
}

fn ok(c: &mut Cpu, args: u32) {
    ret_stdcall(c, S_OK, args);
}

// --- IAMMultiMediaStream -----------------------------------------------------------------------

fn mms_Initialize(c: &mut Cpu) {
    ok(c, 4)
}

/// `AddMediaStream(this, stream object, purpose id, flags, &media stream)`: the primary video
/// stream gets an object of ours; others (the audio renderer) are accepted and ignored.
fn mms_AddMediaStream(c: &mut Cpu) {
    let m = c.mem();
    let (purpose, out) = (com::read_guid(m, c.arg(2)), c.arg(4));
    let sid = id(c);
    if purpose == MSPID_PRIMARY_VIDEO {
        let v = com::new_object(m, &MEDIA_STREAM, sid);
        with(sid, |s| s.video = v);
        if out != 0 {
            com::add_ref_raw(m, v);
            m.st32(out, v);
        }
    } else if out != 0 {
        m.st32(out, 0);
    }
    ok(c, 5)
}

fn wide(m: Mem, a: u32) -> String {
    let mut s = String::new();
    let mut p = a;
    loop {
        let ch = m.ld16(p);
        if ch == 0 || s.len() > 520 {
            break;
        }
        s.push(char::from_u32(u32::from(ch)).unwrap_or('?'));
        p += 2;
    }
    s
}

/// The picture size of an MPEG-1 system or video stream (its first sequence header).
pub fn mpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let i = data.windows(4).position(|w| w == [0, 0, 1, 0xb3])?;
    let h = data.get(i + 4..i + 7)?;
    let w = (u32::from(h[0]) << 4) | (u32::from(h[1]) >> 4);
    let hh = (u32::from(h[1] & 15) << 8) | u32::from(h[2]);
    Some((w, hh))
}

fn mms_OpenFile(c: &mut Cpu) {
    let m = c.mem();
    let name = wide(m, c.arg(1));
    let sid = id(c);
    let Some(path) = vfs::host_path(&name).filter(|p| host::is_file(p)) else {
        crate::kernel32::log::info(&format!("amstream: {name}: not found"));
        return ret_stdcall(c, 0x8007_0002, 3);
    };
    let head = {
        let mut f = host::File::open(&path, host::Open::default()).ok();
        let mut b = vec![0u8; 0x1_0000];
        let n = f.as_mut().and_then(|f| f.read(&mut b).ok()).unwrap_or(0);
        b.truncate(n);
        b
    };
    let (w, h) = mpeg_size(&head).unwrap_or((320, 240));
    crate::kernel32::log::info(&format!(
        "amstream: {name}: MPEG-1 {w}x{h} (not decoded yet: skipped)"
    ));
    with(sid, |s| {
        s.file = Some(path);
        s.width = w;
        s.height = h;
    });
    ok(c, 3)
}

fn mms_GetMediaStream(c: &mut Cpu) {
    let m = c.mem();
    let (purpose, out) = (com::read_guid(m, c.arg(1)), c.arg(2));
    let v = with(id(c), |s| s.video).unwrap_or(0);
    if purpose == MSPID_PRIMARY_VIDEO && v != 0 {
        com::add_ref_raw(m, v);
        m.st32(out, v);
        ok(c, 3)
    } else {
        m.st32(out, 0);
        ret_stdcall(c, MS_E_NOSTREAM, 3)
    }
}

fn mms_GetState(c: &mut Cpu) {
    let out = c.arg(1);
    let run = with(id(c), |s| s.running).unwrap_or(false);
    c.mem().st32(out, u32::from(run));
    ok(c, 2)
}

fn mms_SetState(c: &mut Cpu) {
    let st = c.arg(1);
    with(id(c), |s| s.running = st == 1);
    ok(c, 2)
}

/// Times in 100 ns units (`STREAM_TIME`, 64 bits).
fn mms_GetTime(c: &mut Cpu) {
    c.mem().st64(c.arg(1), 0);
    ok(c, 2)
}

fn mms_GetDuration(c: &mut Cpu) {
    c.mem().st64(c.arg(1), 0);
    ok(c, 2)
}

fn mms_Seek(c: &mut Cpu) {
    ok(c, 3)
}

fn mms_GetEndOfStreamEventHandle(c: &mut Cpu) {
    let h = rc_runtime::handles::insert(rc_runtime::handles::Object::Event {
        set: true,
        manual: true,
    });
    c.mem().st32(c.arg(1), h);
    ok(c, 2)
}

fn mms_GetInformation(c: &mut Cpu) {
    let m = c.mem();
    let (caps, ty) = (c.arg(1), c.arg(2));
    if caps != 0 {
        m.st32(caps, 1); // MMSSF_HASCLOCK
    }
    if ty != 0 {
        m.st32(ty, 0); // STREAMTYPE_READ
    }
    ok(c, 3)
}

fn notimpl(c: &mut Cpu) {
    // Every method here has at most four arguments after `this`; the callers do not use them.
    ret_stdcall(c, com::E_NOTIMPL, 1);
}

static MMS: Interface = Interface {
    dll: "amstream.dll",
    name: "IAMMultiMediaStream",
    methods: &[
        ("QueryInterface", Some(query_self)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetInformation", Some(mms_GetInformation)),
        ("GetMediaStream", Some(mms_GetMediaStream)),
        ("EnumMediaStreams", None),
        ("GetState", Some(mms_GetState)),
        ("SetState", Some(mms_SetState)),
        ("GetTime", Some(mms_GetTime)),
        ("GetDuration", Some(mms_GetDuration)),
        ("Seek", Some(mms_Seek)),
        (
            "GetEndOfStreamEventHandle",
            Some(mms_GetEndOfStreamEventHandle),
        ),
        ("Initialize", Some(mms_Initialize)),
        ("GetFilterGraph", None),
        ("GetFilter", None),
        ("AddMediaStream", Some(mms_AddMediaStream)),
        ("OpenFile", Some(mms_OpenFile)),
        ("OpenMoniker", None),
        ("Render", None),
    ],
};

// --- IDirectDrawMediaStream ----------------------------------------------------------------------

/// `GetFormat(this, &current, &palette, &desired, &flags)`: DDSURFACEDESC (108 bytes) of the
/// pictures: their size, 16-bit RGB 565.
fn ms_GetFormat(c: &mut Cpu) {
    let m = c.mem();
    let (cur, pal, des, flags) = (c.arg(1), c.arg(2), c.arg(3), c.arg(4));
    let (w, h) = with(id(c), |s| (s.width, s.height)).unwrap_or((320, 240));
    for d in [cur, des] {
        if d == 0 {
            continue;
        }
        for o in (4..108).step_by(4) {
            m.st32(d + o, 0);
        }
        m.st32(d, 108);
        m.st32(d + 4, 0x1 | 0x2 | 0x4 | 0x1000); // CAPS, HEIGHT, WIDTH, PIXELFORMAT
        m.st32(d + 8, h);
        m.st32(d + 12, w);
        m.st32(d + 72, 32); // DDPIXELFORMAT.dwSize
        m.st32(d + 76, 0x40); // DDPF_RGB
        m.st32(d + 84, 16);
        m.st32(d + 88, 0xf800);
        m.st32(d + 92, 0x07e0);
        m.st32(d + 96, 0x001f);
        m.st32(d + 104, 0x40); // DDSCAPS_OFFSCREENPLAIN
    }
    if pal != 0 {
        m.st32(pal, 0);
    }
    if flags != 0 {
        m.st32(flags, 0);
    }
    ok(c, 5)
}

fn ms_SetFormat(c: &mut Cpu) {
    ok(c, 3)
}

/// `CreateSample(this, surface, rect, flags, &sample)`.
fn ms_CreateSample(c: &mut Cpu) {
    let m = c.mem();
    let (surface, out) = (c.arg(1), c.arg(4));
    if surface != 0 {
        com::add_ref_raw(m, surface);
    }
    let sample = com::new_object(m, &SAMPLE, id(c));
    // The surface beside the stream's id: [vtable][refs][stream][surface].
    m.st32(sample + 12, surface);
    m.st32(out, sample);
    ok(c, 5)
}

fn ms_GetTimePerFrame(c: &mut Cpu) {
    c.mem().st64(c.arg(1), 400_000); // 25 frames a second
    ok(c, 2)
}

fn ms_GetMultiMediaStream(c: &mut Cpu) {
    c.mem().st32(c.arg(1), 0);
    ret_stdcall(c, E_FAIL, 2);
}

static MEDIA_STREAM: Interface = Interface {
    dll: "amstream.dll",
    name: "IDirectDrawMediaStream",
    methods: &[
        ("QueryInterface", Some(query_self)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetMultiMediaStream", Some(ms_GetMultiMediaStream)),
        ("GetInformation", None),
        ("SetSameFormat", None),
        ("AllocateSample", None),
        ("CreateSharedSample", None),
        ("SendEndOfStream", Some(notimpl)),
        ("GetFormat", Some(ms_GetFormat)),
        ("SetFormat", Some(ms_SetFormat)),
        ("GetDirectDraw", None),
        ("SetDirectDraw", None),
        ("CreateSample", Some(ms_CreateSample)),
        ("GetTimePerFrame", Some(ms_GetTimePerFrame)),
    ],
};

// --- IDirectDrawStreamSample ---------------------------------------------------------------------

/// `Update(this, flags, event, apc, apc data)`: the next frame into the surface; for now the
/// end of the stream at once.
fn smp_Update(c: &mut Cpu) {
    ret_stdcall(c, MS_S_ENDOFSTREAM, 5);
}

fn smp_CompletionStatus(c: &mut Cpu) {
    ret_stdcall(c, MS_S_ENDOFSTREAM, 3);
}

/// `GetSurface(this, &surface, &rect)`.
fn smp_GetSurface(c: &mut Cpu) {
    let m = c.mem();
    let (this, out, rect) = (c.arg(0), c.arg(1), c.arg(2));
    let s = m.ld32(this + 12);
    if out != 0 {
        if s != 0 {
            com::add_ref_raw(m, s);
        }
        m.st32(out, s);
    }
    if rect != 0 {
        let (w, h) = with(id(c), |x| (x.width, x.height)).unwrap_or((0, 0));
        m.st32(rect, 0);
        m.st32(rect + 4, 0);
        m.st32(rect + 8, w);
        m.st32(rect + 12, h);
    }
    ok(c, 3)
}

fn smp_SetRect(c: &mut Cpu) {
    ok(c, 2)
}

fn smp_GetSampleTimes(c: &mut Cpu) {
    let m = c.mem();
    for k in 1..4 {
        let p = c.arg(k);
        if p != 0 {
            m.st64(p, 0);
        }
    }
    ok(c, 4)
}

static SAMPLE: Interface = Interface {
    dll: "amstream.dll",
    name: "IDirectDrawStreamSample",
    methods: &[
        ("QueryInterface", Some(query_self)),
        ("AddRef", Some(com::add_ref)),
        ("Release", Some(com::release)),
        ("GetMediaStream", None),
        ("GetSampleTimes", Some(smp_GetSampleTimes)),
        ("SetSampleTimes", None),
        ("Update", Some(smp_Update)),
        ("CompletionStatus", Some(smp_CompletionStatus)),
        ("GetSurface", Some(smp_GetSurface)),
        ("SetRect", Some(smp_SetRect)),
    ],
};

fn create(c: &mut Cpu, _iid: [u8; 16]) -> u32 {
    let sid = {
        let mut t = STREAMS.lock().expect("amstream");
        let id = t.0;
        t.0 += 1;
        t.1.insert(id, Stream::default());
        id
    };
    com::new_object(c.mem(), &MMS, sid)
}

pub fn register() {
    crate::small::register_class(CLSID_AMMULTIMEDIASTREAM, create);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picture_size_is_read() {
        let mut d = vec![0u8; 20];
        d.extend([0, 0, 1, 0xb3, 0x16, 0x01, 0x08, 0xc3]);
        assert_eq!(mpeg_size(&d), Some((352, 264)));
        assert_eq!(mpeg_size(&[0, 0, 1, 0xba]), None);
    }
}
