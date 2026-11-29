// SPDX-License-Identifier: MIT
// Port of pl_mpeg by Dominic Szablewski (MIT): https://github.com/phoboslab/pl_mpeg
//
//! An MPEG-1 video and MP2 audio decoder for MPEG program streams, in safe Rust.
//!
//! A faithful port of pl_mpeg: the bit buffer, the MPEG-PS demuxer, the MPEG-1 video decoder
//! and the MPEG-1 Layer II audio decoder. The whole file is held in memory. Video and audio
//! are decoded independently, each from its own demuxer position over the same data.

mod audio;
#[rustfmt::skip]
mod audio_tables;
mod buffer;
mod demux;
mod video;
#[rustfmt::skip]
mod video_tables;

use std::sync::Arc;

use audio::Audio;
use buffer::Buffer;
use demux::{Demux, PACKET_AUDIO_1, PACKET_VIDEO_1};
use video::Video;

/// Samples per channel in one decoded audio frame.
pub const SAMPLES_PER_FRAME: usize = audio::SAMPLES_PER_FRAME;

/// An MPEG program stream: demuxer, video decoder and (if present) audio decoder.
pub struct Mpeg {
    video: Video,
    audio: Option<Audio>,
    duration: f64,
}

/// A decoded picture in YCbCr 4:2:0, the planes as pl_mpeg keeps them: the luma plane is
/// `y_width` wide (the width rounded up to whole macroblocks), the chroma planes `c_width`.
pub struct Frame {
    /// Presentation time in seconds.
    pub time: f64,
    pub width: u32,
    pub height: u32,
    /// Row length of `y` in bytes.
    pub y_width: u32,
    /// Row length of `cb` and `cr` in bytes.
    pub c_width: u32,
    pub y: Vec<u8>,
    pub cb: Vec<u8>,
    pub cr: Vec<u8>,
}

/// One decoded audio frame.
pub struct Samples {
    /// Presentation time in seconds.
    pub time: f64,
    /// `SAMPLES_PER_FRAME` stereo frames, L R L R, nominally in -1..1.
    pub interleaved: Vec<f32>,
}

impl Mpeg {
    /// Opens an MPEG program stream held in memory. `None` if it is not one or has no video.
    pub fn new(data: Vec<u8>) -> Option<Mpeg> {
        let data: Arc<[u8]> = Arc::from(data);
        let mut info = Demux::new(data.clone());
        if !info.has_headers() || info.num_video_streams() <= 0 {
            return None;
        }
        let mut video = Video::new(Buffer::with_demux(Demux::new(data.clone()), PACKET_VIDEO_1));
        if !video.has_header() {
            return None;
        }
        let mut audio = (info.num_audio_streams() > 0)
            .then(|| Audio::new(Buffer::with_demux(Demux::new(data), PACKET_AUDIO_1)));
        if let Some(a) = &mut audio {
            a.has_header();
        }
        let duration = info.duration(PACKET_VIDEO_1);
        Some(Mpeg {
            video,
            audio,
            duration,
        })
    }

    pub fn width(&self) -> u32 {
        self.video.header().0
    }

    pub fn height(&self) -> u32 {
        self.video.header().1
    }

    /// Pictures per second.
    pub fn framerate(&self) -> f64 {
        self.video.header().2
    }

    /// Pixel aspect ratio from the sequence header.
    pub fn pixel_aspect_ratio(&self) -> f64 {
        self.video.header().3
    }

    /// Audio samples per second; 0 without audio.
    pub fn samplerate(&self) -> u32 {
        self.audio.as_ref().map_or(0, Audio::samplerate)
    }

    /// Duration in seconds, from the last video PTS (best effort, as pl_mpeg).
    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// The next picture in display order; `None` at the end.
    pub fn decode_video(&mut self) -> Option<Frame> {
        self.video.decode()
    }

    /// The next `SAMPLES_PER_FRAME` stereo samples; `None` at the end or without audio.
    pub fn decode_audio(&mut self) -> Option<Samples> {
        self.audio.as_mut()?.decode()
    }

    /// Whether the video (or audio) stream has been read to its end.
    pub fn video_ended(&self) -> bool {
        self.video.has_ended()
    }

    pub fn audio_ended(&self) -> bool {
        self.audio.as_ref().is_none_or(Audio::has_ended)
    }

    /// Back to the start of both streams.
    pub fn rewind(&mut self) {
        self.video.rewind();
        if let Some(a) = &mut self.audio {
            a.rewind();
        }
    }
}

impl Frame {
    /// RGBA, `width * height * 4` bytes, converted as plm_frame_to_rgba (BT.601); alpha is 255.
    pub fn to_rgba(&self) -> Vec<u8> {
        let bytes_per_pixel = 4;
        let stride = self.width as usize * bytes_per_pixel;
        let mut dest = vec![255u8; stride * self.height as usize];
        let cols = (self.width >> 1) as usize;
        let rows = (self.height >> 1) as usize;
        let yw = self.y_width as usize;
        let cw = self.c_width as usize;
        let clamp = |n: i32| n.clamp(0, 255) as u8;
        for row in 0..rows {
            let mut y_index = row * 2 * yw;
            let mut d_index = row * 2 * stride;
            for c_index in row * cw..row * cw + cols {
                let cr = i32::from(self.cr[c_index]) - 128;
                let cb = i32::from(self.cb[c_index]) - 128;
                let r = (cr * 104597) >> 16;
                let g = (cb * 25674 + cr * 53278) >> 16;
                let b = (cb * 132201) >> 16;
                for (y_offset, dest_offset) in [
                    (0, 0),
                    (1, bytes_per_pixel),
                    (yw, stride),
                    (yw + 1, stride + bytes_per_pixel),
                ] {
                    let y = ((i32::from(self.y[y_index + y_offset]) - 16) * 76309) >> 16;
                    let o = d_index + dest_offset;
                    dest[o] = clamp(y + r);
                    dest[o + 1] = clamp(y - g);
                    dest[o + 2] = clamp(y + b);
                }
                y_index += 2;
                d_index += 2 * bytes_per_pixel;
            }
        }
        dest
    }
}

#[cfg(test)]
mod tests;
