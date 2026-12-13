// SPDX-License-Identifier: MIT
//! The sound on the Switch: the platform's mixer (stereo at [`crate::audio::RATE`], 44.1 kHz)
//! played through libnx's audout, which takes 48 kHz stereo 16-bit samples in buffers aligned to
//! a page. A thread of its own resamples the mixer's output and keeps three buffers queued.

use std::ffi::c_void;

/// libnx's `AudioOutBuffer` (services/audout.h).
#[repr(C)]
struct AudioOutBuffer {
    next: *mut AudioOutBuffer,
    buffer: *mut c_void,
    buffer_size: u64,
    data_size: u64,
    data_offset: u64,
}

unsafe extern "C" {
    fn audoutInitialize() -> u32;
    fn audoutStartAudioOut() -> u32;
    fn audoutAppendAudioOutBuffer(buffer: *mut AudioOutBuffer) -> u32;
    fn audoutWaitPlayFinish(
        released: *mut *mut AudioOutBuffer,
        count: *mut u32,
        timeout: u64,
    ) -> u32;
}

/// audout's rate and channels.
const OUT_RATE: u32 = 48_000;
/// Frames a buffer (two channels of 16 bits: 8 KiB, two pages; about 43 ms).
const FRAMES: usize = 2048;
const BUFFERS: usize = 3;
const PAGE: usize = 0x1000;

/// The audio thread, started once.
pub(crate) fn start() {
    std::thread::Builder::new()
        .name("audio".into())
        .spawn(run)
        .expect("the audio thread");
}

/// The mixer's samples at audout's rate, linearly between the mixer's.
struct Resampler {
    from: Vec<f32>,
    /// Where in `from` the next output frame lies (in its frames).
    pos: f64,
    step: f64,
}

impl Resampler {
    fn new() -> Resampler {
        Resampler {
            from: vec![0.0; 2],
            pos: 0.0,
            step: f64::from(crate::audio::RATE) / f64::from(OUT_RATE),
        }
    }

    fn fill(&mut self, out: &mut [i16]) {
        for frame in out.chunks_exact_mut(2) {
            // Enough of the mixer's frames past this one (and the one after it).
            while self.pos as usize + 1 >= self.from.len() / 2 {
                let keep = self.from.split_off((self.pos as usize) * 2);
                self.pos -= (self.pos as usize) as f64;
                let mut more = vec![0.0f32; 1024];
                crate::audio::mix(&mut more);
                self.from = keep;
                self.from.extend_from_slice(&more);
            }
            let i = self.pos as usize;
            let t = (self.pos - i as f64) as f32;
            for (c, s) in frame.iter_mut().enumerate() {
                let (a, b) = (self.from[2 * i + c], self.from[2 * i + 2 + c]);
                *s = ((a + (b - a) * t).clamp(-1.0, 1.0) * 32767.0) as i16;
            }
            self.pos += self.step;
        }
    }
}

fn run() {
    // SAFETY: plain calls into libnx's audout.
    let ok = unsafe { audoutInitialize() == 0 && audoutStartAudioOut() == 0 };
    if !ok {
        eprintln!("switch: no sound (audout)");
        return;
    }
    let bytes = (FRAMES * 4).div_ceil(PAGE) * PAGE;
    let layout = std::alloc::Layout::from_size_align(bytes, PAGE).expect("audio buffer layout");
    let mut resampler = Resampler::new();
    // The buffers stay for the program (audout keeps pointers to them while queued).
    let buffers: Vec<*mut AudioOutBuffer> = (0..BUFFERS)
        .map(|_| {
            // SAFETY: a non-zero size; the memory is never freed.
            let data = unsafe { std::alloc::alloc_zeroed(layout) };
            assert!(!data.is_null(), "audio buffer");
            Box::into_raw(Box::new(AudioOutBuffer {
                next: std::ptr::null_mut(),
                buffer: data.cast(),
                buffer_size: bytes as u64,
                data_size: (FRAMES * 4) as u64,
                data_offset: 0,
            }))
        })
        .collect();
    let queue = |b: *mut AudioOutBuffer, resampler: &mut Resampler| {
        // SAFETY: `b` is one of ours, released by audout (or never queued): its samples are ours
        // to write, FRAMES stereo frames of 16 bits inside its buffer.
        unsafe {
            let samples = std::slice::from_raw_parts_mut((*b).buffer.cast::<i16>(), FRAMES * 2);
            resampler.fill(samples);
            audoutAppendAudioOutBuffer(b);
        }
    };
    for &b in &buffers {
        queue(b, &mut resampler);
    }
    loop {
        let mut released: *mut AudioOutBuffer = std::ptr::null_mut();
        let mut count = 0u32;
        // SAFETY: out pointers for audout's answer.
        let r = unsafe { audoutWaitPlayFinish(&mut released, &mut count, u64::MAX) };
        if r == 0 && count > 0 && !released.is_null() {
            queue(released, &mut resampler);
        }
    }
}
