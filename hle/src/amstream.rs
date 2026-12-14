// SPDX-License-Identifier: MIT
//! DirectShow's multimedia streaming (`amstream.dll`), as the game plays its videos: an
//! `IAMMultiMediaStream` opens `Movies\movieN.mpg` (MPEG-1 system streams), its primary video
//! stream (`IDirectDrawMediaStream`) makes a sample on a DirectDraw surface
//! (`IDirectDrawStreamSample`), and each `Update` of the sample puts the next frame there until
//! the end of the stream.
//!
//! The movies are decoded by `rc-mpeg` (MPEG-1 video, MP2 sound): the sound whole when the file
//! is opened, played through the mixer when the stream runs, and its position is the clock the
//! pictures follow; each `Update` waits for the next picture's time, as DirectShow's does, and
//! converts it into the sample's surface.

#![allow(non_snake_case)]

use crate::com::{self, Interface, S_OK};
use crate::mixer;
use rc_runtime::cpu::Cpu;
use rc_runtime::imports::ret_stdcall;
use rc_runtime::mem::Mem;
use rc_runtime::{host, vfs};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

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

/// The mixer voice of a movie's sound (one movie plays at a time).
const VOICE: u32 = 0xd700_0000;

#[derive(Default)]
struct Stream {
    /// The movie's file, once opened.
    file: Option<std::path::PathBuf>,
    width: u32,
    height: u32,
    /// The guest objects of its video stream and of the samples made on it.
    video: u32,
    running: bool,
    /// The decoder (pictures) and the decoded sound.
    mpeg: Option<rc_mpeg::Mpeg>,
    sound: Option<Arc<mixer::Pcm>>,
    /// The next picture, decoded ahead.
    next: Option<rc_mpeg::Frame>,
    /// No picture is left.
    ended: bool,
    /// When the stream started running (the clock without sound), and the time it started at.
    started: Option<rc_runtime::clock::Moment>,
    start_time: f64,
    /// When the game last asked for a picture.
    asked: Option<rc_runtime::clock::Moment>,
    /// The frames the game has shown since.
    unasked: u32,
}

impl Stream {
    /// The stream's time in seconds: the sound's position, or the time since it started.
    fn time(&self) -> f64 {
        if !self.running {
            return self.start_time;
        }
        if let Some(pcm) = &self.sound {
            if let Some(pos) = mixer::position(VOICE) {
                return pos / f64::from(pcm.rate.max(1));
            }
        }
        self.start_time + self.started.map_or(0.0, |t| t.elapsed_secs())
    }

    fn next_picture(&mut self) {
        self.next = self.mpeg.as_mut().and_then(rc_mpeg::Mpeg::decode_video);
        if self.next.is_none() {
            self.ended = true;
        }
    }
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

/// Whether a video is being played: the game asked for a picture a moment ago. (The Sting leaves
/// a stream running when Escape ended its video.)
pub fn playing() -> bool {
    let s = STREAMS.lock().expect("amstream");
    let asked = |s: &Stream| s.asked.is_some_and(|t| t.elapsed_secs() < 0.5);
    s.1.values().any(|s| s.running && !s.ended && asked(s))
}

/// The game has shown a frame. One that shows frames without asking for the video's pictures has
/// left it: The Sting does when Escape ends a video, without stopping the stream or letting go of
/// it, and its sound would go on to the video's end. (A game that only halts shows no frames.)
pub fn frame_shown() {
    let mut g = STREAMS.lock().expect("amstream");
    for s in g.1.values_mut().filter(|s| s.running && s.sound.is_some()) {
        s.unasked += 1;
        if s.unasked >= 10 && s.asked.is_some_and(|t| t.elapsed_secs() > 0.5) {
            s.start_time = s.time();
            mixer::stop(VOICE);
            s.started = Some(rc_runtime::clock::Moment::now());
            s.sound = None;
        }
    }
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
    let data = host::read(&path).unwrap_or_default();
    let (w, h) = mpeg_size(&data[..data.len().min(0x1_0000)]).unwrap_or((320, 240));
    let mut mpeg = rc_mpeg::Mpeg::new(data);
    // The sound, decoded whole (a minute of it is 10 MB).
    let sound = mpeg.as_mut().and_then(|v| {
        let rate = v.samplerate();
        let mut samples = Vec::new();
        while let Some(s) = v.decode_audio() {
            samples.extend(
                s.interleaved
                    .iter()
                    .map(|&x| (x.clamp(-1.0, 1.0) * 32767.0) as i16),
            );
        }
        v.rewind();
        (rate != 0 && !samples.is_empty()).then(|| {
            Arc::new(mixer::Pcm {
                samples,
                channels: 2,
                rate,
            })
        })
    });
    crate::kernel32::log::info(&format!(
        "amstream: {name}: MPEG-1 {w}x{h}, {:.1} s{}",
        mpeg.as_ref().map_or(0.0, rc_mpeg::Mpeg::duration),
        if mpeg.is_none() {
            " (not decodable: skipped)"
        } else {
            ""
        }
    ));
    with(sid, |s| {
        s.file = Some(path);
        s.width = w;
        s.height = h;
        s.ended = mpeg.is_none();
        s.mpeg = mpeg;
        s.sound = sound;
        s.next = None;
        s.start_time = 0.0;
        if !s.ended {
            s.next_picture();
        }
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

/// `SetState(this, STREAMSTATE_RUN 1 or STOP 0)`: the sound starts or stops with it.
fn mms_SetState(c: &mut Cpu) {
    let run = c.arg(1) == 1;
    with(id(c), |s| {
        if run == s.running {
            return;
        }
        if run {
            if let Some(pcm) = &s.sound {
                let at = s.start_time * f64::from(pcm.rate);
                mixer::play(VOICE, pcm.clone(), 0, 1, 1.0, 0.0);
                mixer::seek(VOICE, at);
            }
            s.started = Some(rc_runtime::clock::Moment::now());
            s.running = true;
        } else {
            s.start_time = s.time();
            s.running = false;
            if s.sound.is_some() {
                mixer::stop(VOICE);
            }
        }
    });
    ok(c, 2)
}

/// Seconds as `STREAM_TIME` (100 ns units, 64 bits).
fn stream_time(t: f64) -> u64 {
    (t.max(0.0) * 1e7) as u64
}

fn mms_GetTime(c: &mut Cpu) {
    let t = with(id(c), |s| s.time()).unwrap_or(0.0);
    c.mem().st64(c.arg(1), stream_time(t));
    ok(c, 2)
}

fn mms_GetDuration(c: &mut Cpu) {
    let d = with(id(c), |s| {
        s.mpeg.as_ref().map_or(0.0, rc_mpeg::Mpeg::duration)
    })
    .unwrap_or(0.0);
    c.mem().st64(c.arg(1), stream_time(d));
    ok(c, 2)
}

/// `Seek(this, time)`: only back to the start is needed (the game replays nothing else).
fn mms_Seek(c: &mut Cpu) {
    let t = c.mem().ld64(c.arg(1));
    with(id(c), |s| {
        if t != 0 {
            return;
        }
        if let Some(m) = &mut s.mpeg {
            m.rewind();
            s.ended = false;
            s.start_time = 0.0;
            s.started = Some(rc_runtime::clock::Moment::now());
            s.next_picture();
            if s.running && s.sound.is_some() {
                mixer::seek(VOICE, 0.0);
            }
        }
    });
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
/// pictures: their size, the display's RGB format.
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
        let bpp = crate::ddraw::display_mode().2;
        let masks: [u32; 3] = if bpp == 16 {
            [0xf800, 0x07e0, 0x001f]
        } else {
            [0x00ff_0000, 0x0000_ff00, 0x0000_00ff]
        };
        m.st32(d + 84, bpp);
        m.st32(d + 88, masks[0]);
        m.st32(d + 92, masks[1]);
        m.st32(d + 96, masks[2]);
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
    let (mut surface, out) = (c.arg(1), c.arg(4));
    if surface != 0 {
        com::add_ref_raw(m, surface);
    } else {
        // Without a surface the stream makes one of its pictures' size (the game's way).
        let (w, h) = with(id(c), |s| (s.width, s.height)).unwrap_or((320, 240));
        surface = crate::ddraw::create_offscreen(m, w, h);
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

/// `Update(this, flags, event, apc, apc data)`: waits for the next picture's time and puts the
/// latest due picture into the sample's surface; the end of the stream after the last.
fn smp_Update(c: &mut Cpu) {
    let m = c.mem();
    let (this, sid) = (c.arg(0), id(c));
    let surface = m.ld32(this + 12);
    with(sid, |s| {
        s.asked = Some(rc_runtime::clock::Moment::now());
        s.unasked = 0;
    });
    // Wait for the next picture (as DirectShow's synchronous Update), in short sleeps.
    loop {
        let wait = with(sid, |s| {
            let due = s.next.as_ref()?.time;
            s.running.then(|| due - s.time())
        })
        .flatten();
        match wait {
            Some(w) if w > 0.0 => {
                rc_runtime::threads::sleep_ms(((w * 1000.0).ceil() as u32).min(20))
            }
            _ => break,
        }
    }
    // The latest picture due (late pictures are skipped).
    let frame = with(sid, |s| {
        let now = s.time();
        let mut f = s.next.take()?;
        s.next_picture();
        while s.next.as_ref().is_some_and(|n| n.time <= now) {
            f = s.next.take()?;
            s.next_picture();
        }
        Some(f)
    })
    .flatten();
    let Some(frame) = frame else {
        return ret_stdcall(c, MS_S_ENDOFSTREAM, 5);
    };
    if let Some(info) = crate::ddraw::info(m, surface) {
        put_picture(m, &info, &frame);
        crate::ddraw::touched(m, surface);
    }
    ok(c, 5)
}

/// A decoded picture into a surface, converted to its pixel format (16 or 32 bits by its masks).
fn put_picture(m: Mem, info: &crate::ddraw::SurfaceInfo, f: &rc_mpeg::Frame) {
    let rgba = f.to_rgba();
    let (w, h) = (f.width.min(info.width), f.height.min(info.height));
    let field = |mask: u32, v: u8| -> u32 {
        if mask == 0 {
            return 0;
        }
        let shift = mask.trailing_zeros();
        let bits = (mask >> shift).count_ones();
        ((u32::from(v) >> (8 - bits.min(8))) << shift) & mask
    };
    let bytes = info.bpp / 8;
    let mut row = vec![0u8; (w * bytes) as usize];
    for y in 0..h {
        let src = &rgba[(y * f.width * 4) as usize..];
        for x in 0..w as usize {
            let p = &src[x * 4..x * 4 + 3];
            let v = field(info.masks[0], p[0])
                | field(info.masks[1], p[1])
                | field(info.masks[2], p[2]);
            let o = x * bytes as usize;
            row[o..o + bytes as usize].copy_from_slice(&v.to_le_bytes()[..bytes as usize]);
        }
        m.write(info.buf + y * info.pitch, &row);
    }
}

fn smp_CompletionStatus(c: &mut Cpu) {
    let ended = with(id(c), |s| s.ended).unwrap_or(true);
    ret_stdcall(c, if ended { MS_S_ENDOFSTREAM } else { S_OK }, 3);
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
