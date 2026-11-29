// SPDX-License-Identifier: MIT
// Port of pl_mpeg by Dominic Szablewski (MIT): the MPEG-1 video decoder (plm_video).
// pl_mpeg's decoder is inspired by the Java MPEG-1 decoder by Zoltan Korandi.

use crate::buffer::{Buffer, Vlc};
use crate::video_tables::*;
use crate::Frame;

const PICTURE_TYPE_INTRA: i32 = 1;
const PICTURE_TYPE_PREDICTIVE: i32 = 2;
const PICTURE_TYPE_B: i32 = 3;

const START_SEQUENCE: i32 = 0xB3;
const START_SLICE_FIRST: i32 = 0x01;
const START_SLICE_LAST: i32 = 0xAF;
const START_PICTURE: i32 = 0x00;
const START_EXTENSION: i32 = 0xB5;
const START_USER_DATA: i32 = 0xB2;

fn start_is_slice(c: i32) -> bool {
    (START_SLICE_FIRST..=START_SLICE_LAST).contains(&c)
}

fn macroblock_type_table(picture_type: i32) -> &'static Vlc {
    match picture_type {
        PICTURE_TYPE_INTRA => &MACROBLOCK_TYPE_INTRA,
        PICTURE_TYPE_PREDICTIVE => &MACROBLOCK_TYPE_PREDICTIVE,
        _ => &MACROBLOCK_TYPE_B,
    }
}

fn dct_size_table(plane_index: usize) -> &'static Vlc {
    if plane_index == 0 {
        &DCT_SIZE_LUMINANCE
    } else {
        &DCT_SIZE_CHROMINANCE
    }
}

#[derive(Clone, Copy, Default)]
struct Motion {
    full_px: bool,
    is_set: bool,
    r_size: i32,
    h: i32,
    v: i32,
}

/// The three planes of one decoded picture (pl_mpeg keeps all of them in one allocation).
struct Planes {
    y: Vec<u8>,
    cr: Vec<u8>,
    cb: Vec<u8>,
}

fn clamp(n: i32) -> u8 {
    n.clamp(0, 255) as u8
}

/// PLM_BLOCK_SET: write a `block_size` square to `dest`, evaluating `op` per pixel with the
/// running source and destination indices.
macro_rules! block_set {
    ($dest:expr, $di:ident, $dest_width:expr, $si:ident, $source_width:expr,
     $block_size:expr, $op:expr) => {{
        let dest_scan = $dest_width - $block_size;
        let source_scan = $source_width - $block_size;
        for _ in 0..$block_size {
            for _ in 0..$block_size {
                $dest[$di] = $op;
                $si += 1;
                $di += 1;
            }
            $si += source_scan;
            $di += dest_scan;
        }
    }};
}

pub(crate) struct Video {
    framerate: f64,
    pixel_aspect_ratio: f64,
    time: f64,
    frames_decoded: i32,
    width: i32,
    height: i32,
    mb_width: i32,
    mb_height: i32,
    mb_size: i32,

    luma_width: i32,
    luma_height: i32,

    chroma_width: i32,
    chroma_height: i32,

    start_code: i32,
    picture_type: i32,

    motion_forward: Motion,
    motion_backward: Motion,

    has_sequence_header: bool,

    quantizer_scale: i32,
    slice_begin: bool,
    macroblock_address: i32,

    mb_row: i32,
    mb_col: i32,

    macroblock_type: i32,
    macroblock_intra: bool,

    dc_predictor: [i32; 3],

    buffer: Buffer,

    /// The three frames; `frame_current` etc. are indices into it (pl_mpeg swaps structs that
    /// point into one allocation).
    frames: Vec<Planes>,
    frame_current: usize,
    frame_forward: usize,
    frame_backward: usize,

    block_data: [i32; 64],
    intra_quant_matrix: [u8; 64],
    non_intra_quant_matrix: [u8; 64],

    has_reference_frame: bool,
    assume_no_b_frames: bool,
}

impl Video {
    pub(crate) fn new(buffer: Buffer) -> Video {
        let mut v = Video {
            framerate: 0.0,
            pixel_aspect_ratio: 0.0,
            time: 0.0,
            frames_decoded: 0,
            width: 0,
            height: 0,
            mb_width: 0,
            mb_height: 0,
            mb_size: 0,
            luma_width: 0,
            luma_height: 0,
            chroma_width: 0,
            chroma_height: 0,
            start_code: 0,
            picture_type: 0,
            motion_forward: Motion::default(),
            motion_backward: Motion::default(),
            has_sequence_header: false,
            quantizer_scale: 0,
            slice_begin: false,
            macroblock_address: 0,
            mb_row: 0,
            mb_col: 0,
            macroblock_type: 0,
            macroblock_intra: false,
            dc_predictor: [0; 3],
            buffer,
            frames: Vec::new(),
            frame_current: 0,
            frame_forward: 1,
            frame_backward: 2,
            block_data: [0; 64],
            intra_quant_matrix: [0; 64],
            non_intra_quant_matrix: [0; 64],
            has_reference_frame: false,
            assume_no_b_frames: false,
        };

        // Attempt to decode the sequence header
        v.start_code = v.buffer.find_start_code(START_SEQUENCE);
        if v.start_code != -1 {
            v.decode_sequence_header();
        }
        v
    }

    /// Width, height, framerate and pixel aspect ratio; zeros without a sequence header.
    pub(crate) fn header(&self) -> (u32, u32, f64, f64) {
        if self.has_sequence_header {
            (
                self.width as u32,
                self.height as u32,
                self.framerate,
                self.pixel_aspect_ratio,
            )
        } else {
            (0, 0, 0.0, 0.0)
        }
    }

    pub(crate) fn rewind(&mut self) {
        self.buffer.rewind();
        self.time = 0.0;
        self.frames_decoded = 0;
        self.has_reference_frame = false;
        self.start_code = -1;
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.buffer.has_ended()
    }

    pub(crate) fn decode(&mut self) -> Option<Frame> {
        if !self.has_header() {
            return None;
        }

        let frame;
        loop {
            if self.start_code != START_PICTURE {
                self.start_code = self.buffer.find_start_code(START_PICTURE);

                if self.start_code == -1 {
                    // If we reached the end of the file and the previously decoded frame was a
                    // reference frame, we still have to return it.
                    if self.has_reference_frame
                        && !self.assume_no_b_frames
                        && self.buffer.has_ended()
                        && (self.picture_type == PICTURE_TYPE_INTRA
                            || self.picture_type == PICTURE_TYPE_PREDICTIVE)
                    {
                        self.has_reference_frame = false;
                        frame = self.frame_backward;
                        break;
                    }
                    return None;
                }
            }

            // Make sure we have a full picture in the buffer before attempting to decode it.
            // This can only be done by seeking for the start code of the next picture. If it
            // is missing but the source has ended, assume the last picture is in the buffer.
            if self.buffer.has_start_code(START_PICTURE) == -1 && !self.buffer.has_ended() {
                return None;
            }
            self.buffer.discard_read_bytes_now();

            self.decode_picture();

            if self.assume_no_b_frames {
                frame = self.frame_backward;
                break;
            } else if self.picture_type == PICTURE_TYPE_B {
                frame = self.frame_current;
                break;
            } else if self.has_reference_frame {
                frame = self.frame_forward;
                break;
            } else {
                self.has_reference_frame = true;
            }
        }

        let time = self.time;
        self.frames_decoded += 1;
        self.time = f64::from(self.frames_decoded) / self.framerate;

        let p = &self.frames[frame];
        Some(Frame {
            time,
            width: self.width as u32,
            height: self.height as u32,
            y_width: self.luma_width as u32,
            c_width: self.chroma_width as u32,
            y: p.y.clone(),
            cb: p.cb.clone(),
            cr: p.cr.clone(),
        })
    }

    pub(crate) fn has_header(&mut self) -> bool {
        if self.has_sequence_header {
            return true;
        }
        if self.start_code != START_SEQUENCE {
            self.start_code = self.buffer.find_start_code(START_SEQUENCE);
        }
        if self.start_code == -1 {
            return false;
        }
        self.decode_sequence_header()
    }

    fn decode_sequence_header(&mut self) -> bool {
        let max_header_size = 64 + 2 * 64 * 8; // 64 bit header + 2x 64 byte matrix
        if !self.buffer.has(max_header_size) {
            return false;
        }

        self.width = self.buffer.read(12);
        self.height = self.buffer.read(12);

        if self.width <= 0 || self.height <= 0 {
            return false;
        }

        // Get pixel aspect ratio
        let par_last = PIXEL_ASPECT_RATIO.len() as i32 - 1;
        let pixel_aspect_ratio_code = (self.buffer.read(4) - 1).clamp(0, par_last);
        self.pixel_aspect_ratio = f64::from(PIXEL_ASPECT_RATIO[pixel_aspect_ratio_code as usize]);

        // Get frame rate
        self.framerate = PICTURE_RATE[self.buffer.read(4) as usize];

        // Skip bit_rate, marker, buffer_size and constrained bit
        self.buffer.skip(18 + 1 + 10 + 1);

        // Load custom intra quant matrix?
        if self.buffer.read(1) != 0 {
            for &idx in ZIG_ZAG.iter() {
                self.intra_quant_matrix[usize::from(idx)] = self.buffer.read(8) as u8;
            }
        } else {
            self.intra_quant_matrix = INTRA_QUANT_MATRIX;
        }

        // Load custom non intra quant matrix?
        if self.buffer.read(1) != 0 {
            for &idx in ZIG_ZAG.iter() {
                self.non_intra_quant_matrix[usize::from(idx)] = self.buffer.read(8) as u8;
            }
        } else {
            self.non_intra_quant_matrix = NON_INTRA_QUANT_MATRIX;
        }

        self.mb_width = (self.width + 15) >> 4;
        self.mb_height = (self.height + 15) >> 4;
        self.mb_size = self.mb_width * self.mb_height;

        self.luma_width = self.mb_width << 4;
        self.luma_height = self.mb_height << 4;

        self.chroma_width = self.mb_width << 3;
        self.chroma_height = self.mb_height << 3;

        // All 3 frames = 9 planes
        let luma_plane_size = (self.luma_width * self.luma_height) as usize;
        let chroma_plane_size = (self.chroma_width * self.chroma_height) as usize;
        self.frames = (0..3)
            .map(|_| Planes {
                y: vec![0; luma_plane_size],
                cr: vec![0; chroma_plane_size],
                cb: vec![0; chroma_plane_size],
            })
            .collect();
        self.frame_current = 0;
        self.frame_forward = 1;
        self.frame_backward = 2;

        self.has_sequence_header = true;
        true
    }

    fn decode_picture(&mut self) {
        self.buffer.skip(10); // skip temporalReference
        self.picture_type = self.buffer.read(3);
        self.buffer.skip(16); // skip vbv_delay

        // D frames or unknown coding type
        if self.picture_type <= 0 || self.picture_type > PICTURE_TYPE_B {
            return;
        }

        // Forward full_px, f_code
        if self.picture_type == PICTURE_TYPE_PREDICTIVE || self.picture_type == PICTURE_TYPE_B {
            self.motion_forward.full_px = self.buffer.read(1) != 0;
            let f_code = self.buffer.read(3);
            if f_code == 0 {
                // Ignore picture with zero f_code
                return;
            }
            self.motion_forward.r_size = f_code - 1;
        }

        // Backward full_px, f_code
        if self.picture_type == PICTURE_TYPE_B {
            self.motion_backward.full_px = self.buffer.read(1) != 0;
            let f_code = self.buffer.read(3);
            if f_code == 0 {
                // Ignore picture with zero f_code
                return;
            }
            self.motion_backward.r_size = f_code - 1;
        }

        let frame_temp = self.frame_forward;
        if self.picture_type == PICTURE_TYPE_INTRA || self.picture_type == PICTURE_TYPE_PREDICTIVE {
            self.frame_forward = self.frame_backward;
        }

        // Find first slice start code; skip extension and user data
        loop {
            self.start_code = self.buffer.next_start_code();
            if self.start_code != START_EXTENSION && self.start_code != START_USER_DATA {
                break;
            }
        }

        // Decode all slices
        while start_is_slice(self.start_code) {
            self.decode_slice(self.start_code & 0x0000_00FF);
            if self.macroblock_address >= self.mb_size - 1 {
                break;
            }
            self.start_code = self.buffer.next_start_code();
        }

        // If this is a reference picture rotate the prediction pointers
        if self.picture_type == PICTURE_TYPE_INTRA || self.picture_type == PICTURE_TYPE_PREDICTIVE {
            self.frame_backward = self.frame_current;
            self.frame_current = frame_temp;
        }
    }

    fn reset_dc_predictors(&mut self) {
        self.dc_predictor = [128; 3];
    }

    fn decode_slice(&mut self, slice: i32) {
        self.slice_begin = true;
        self.macroblock_address = (slice - 1) * self.mb_width - 1;

        // Reset motion vectors and DC predictors
        self.motion_forward.h = 0;
        self.motion_backward.h = 0;
        self.motion_forward.v = 0;
        self.motion_backward.v = 0;
        self.reset_dc_predictors();

        self.quantizer_scale = self.buffer.read(5);

        // Skip extra
        while self.buffer.read(1) != 0 {
            self.buffer.skip(8);
        }

        loop {
            self.decode_macroblock();
            if !(self.macroblock_address < self.mb_size - 1 && self.buffer.peek_non_zero(23)) {
                break;
            }
        }
    }

    fn decode_macroblock(&mut self) {
        // Decode increment
        let mut increment = 0;
        let mut t = i32::from(self.buffer.read_vlc(&MACROBLOCK_ADDRESS_INCREMENT));

        while t == 34 {
            // macroblock_stuffing
            t = i32::from(self.buffer.read_vlc(&MACROBLOCK_ADDRESS_INCREMENT));
        }
        while t == 35 {
            // macroblock_escape
            increment += 33;
            t = i32::from(self.buffer.read_vlc(&MACROBLOCK_ADDRESS_INCREMENT));
        }
        increment += t;

        // Process any skipped macroblocks
        if self.slice_begin {
            // The first increment of each slice is relative to beginning of the previous row,
            // not the previous macroblock
            self.slice_begin = false;
            self.macroblock_address += increment;
        } else {
            if self.macroblock_address + increment >= self.mb_size {
                return; // invalid
            }
            if increment > 1 {
                // Skipped macroblocks reset DC predictors
                self.reset_dc_predictors();

                // Skipped macroblocks in P-pictures reset motion vectors
                if self.picture_type == PICTURE_TYPE_PREDICTIVE {
                    self.motion_forward.h = 0;
                    self.motion_forward.v = 0;
                }
            }

            // Predict skipped macroblocks
            while increment > 1 {
                self.macroblock_address += 1;
                self.mb_row = self.macroblock_address / self.mb_width;
                self.mb_col = self.macroblock_address % self.mb_width;

                self.predict_macroblock();
                increment -= 1;
            }
            self.macroblock_address += 1;
        }

        self.mb_row = self.macroblock_address / self.mb_width;
        self.mb_col = self.macroblock_address % self.mb_width;

        // A negative address (corrupt slice number) is caught here too.
        if self.mb_col < 0
            || self.mb_row < 0
            || self.mb_col >= self.mb_width
            || self.mb_row >= self.mb_height
        {
            return; // corrupt stream;
        }

        // Process the current macroblock
        let table = macroblock_type_table(self.picture_type);
        self.macroblock_type = i32::from(self.buffer.read_vlc(table));

        self.macroblock_intra = (self.macroblock_type & 0x01) != 0;
        self.motion_forward.is_set = (self.macroblock_type & 0x08) != 0;
        self.motion_backward.is_set = (self.macroblock_type & 0x04) != 0;

        // Quantizer scale
        if (self.macroblock_type & 0x10) != 0 {
            self.quantizer_scale = self.buffer.read(5);
        }

        if self.macroblock_intra {
            // Intra-coded macroblocks reset motion vectors
            self.motion_forward.h = 0;
            self.motion_backward.h = 0;
            self.motion_forward.v = 0;
            self.motion_backward.v = 0;
        } else {
            // Non-intra macroblocks reset DC predictors
            self.reset_dc_predictors();

            self.decode_motion_vectors();
            self.predict_macroblock();
        }

        // Decode blocks
        let cbp = if (self.macroblock_type & 0x02) != 0 {
            i32::from(self.buffer.read_vlc(&CODE_BLOCK_PATTERN))
        } else if self.macroblock_intra {
            0x3f
        } else {
            0
        };

        let mut mask = 0x20;
        for block in 0..6 {
            if (cbp & mask) != 0 {
                self.decode_block(block);
            }
            mask >>= 1;
        }
    }

    fn decode_motion_vectors(&mut self) {
        // Forward
        if self.motion_forward.is_set {
            let r_size = self.motion_forward.r_size;
            self.motion_forward.h = self.decode_motion_vector(r_size, self.motion_forward.h);
            self.motion_forward.v = self.decode_motion_vector(r_size, self.motion_forward.v);
        } else if self.picture_type == PICTURE_TYPE_PREDICTIVE {
            // No motion information in P-picture, reset vectors
            self.motion_forward.h = 0;
            self.motion_forward.v = 0;
        }

        if self.motion_backward.is_set {
            let r_size = self.motion_backward.r_size;
            self.motion_backward.h = self.decode_motion_vector(r_size, self.motion_backward.h);
            self.motion_backward.v = self.decode_motion_vector(r_size, self.motion_backward.v);
        }
    }

    fn decode_motion_vector(&mut self, r_size: i32, motion: i32) -> i32 {
        let fscale = 1 << r_size;
        let m_code = i32::from(self.buffer.read_vlc(&MOTION));
        let d = if m_code != 0 && fscale != 1 {
            let r = self.buffer.read(r_size as usize);
            let d = ((m_code.abs() - 1) << r_size) + r + 1;
            if m_code < 0 {
                -d
            } else {
                d
            }
        } else {
            m_code
        };

        let mut motion = motion + d;
        if motion > (fscale << 4) - 1 {
            motion -= fscale << 5;
        } else if motion < (-fscale) << 4 {
            motion += fscale << 5;
        }
        motion
    }

    fn predict_macroblock(&mut self) {
        let mut fw_h = self.motion_forward.h;
        let mut fw_v = self.motion_forward.v;

        if self.motion_forward.full_px {
            fw_h <<= 1;
            fw_v <<= 1;
        }

        if self.picture_type == PICTURE_TYPE_B {
            let mut bw_h = self.motion_backward.h;
            let mut bw_v = self.motion_backward.v;

            if self.motion_backward.full_px {
                bw_h <<= 1;
                bw_v <<= 1;
            }

            if self.motion_forward.is_set {
                self.copy_macroblock(self.frame_forward, fw_h, fw_v, false);
                if self.motion_backward.is_set {
                    self.copy_macroblock(self.frame_backward, bw_h, bw_v, true);
                }
            } else {
                self.copy_macroblock(self.frame_backward, bw_h, bw_v, false);
            }
        } else {
            self.copy_macroblock(self.frame_forward, fw_h, fw_v, false);
        }
    }

    /// plm_video_copy_macroblock (`interpolate` false) and plm_video_interpolate_macroblock.
    fn copy_macroblock(&mut self, source: usize, motion_h: i32, motion_v: i32, interpolate: bool) {
        let dest = self.frame_current;
        if source == dest {
            return; // cannot happen: the three frame indices are always distinct
        }
        let geo = Geometry {
            mb_width: self.mb_width,
            mb_height: self.mb_height,
            mb_row: self.mb_row,
            mb_col: self.mb_col,
        };
        let (s, d) = two_frames(&mut self.frames, source, dest);
        geo.process(&s.y, &mut d.y, motion_h, motion_v, 16, interpolate);
        geo.process(&s.cr, &mut d.cr, motion_h / 2, motion_v / 2, 8, interpolate);
        geo.process(&s.cb, &mut d.cb, motion_h / 2, motion_v / 2, 8, interpolate);
    }

    fn decode_block(&mut self, block: i32) {
        let mut n: i32 = 0;
        let quant_matrix;

        // Decode DC coefficient of intra-coded blocks
        if self.macroblock_intra {
            // DC prediction
            let plane_index = if block > 3 { (block - 3) as usize } else { 0 };
            let predictor = self.dc_predictor[plane_index];
            let dct_size = i32::from(self.buffer.read_vlc(dct_size_table(plane_index)));

            // Read DC coeff
            if dct_size > 0 {
                let differential = self.buffer.read(dct_size as usize);
                if (differential & (1 << (dct_size - 1))) != 0 {
                    self.block_data[0] = predictor.wrapping_add(differential);
                } else {
                    self.block_data[0] =
                        predictor.wrapping_add(-(1 << dct_size) | (differential + 1));
                }
            } else {
                self.block_data[0] = predictor;
            }

            // Save predictor value
            self.dc_predictor[plane_index] = self.block_data[0];

            // Dequantize + premultiply
            self.block_data[0] = self.block_data[0].wrapping_shl(3 + 5);

            quant_matrix = self.intra_quant_matrix;
            n = 1;
        } else {
            quant_matrix = self.non_intra_quant_matrix;
        }

        // Decode AC coefficients (+DC for non-intra)
        loop {
            let run;
            let mut level;
            let coeff = self.buffer.read_vlc_uint(&DCT_COEFF);

            if coeff == 0x0001 && n > 0 && self.buffer.read(1) == 0 {
                // end_of_block
                break;
            }
            if coeff == 0xffff {
                // escape
                run = self.buffer.read(6);
                level = self.buffer.read(8);
                if level == 0 {
                    level = self.buffer.read(8);
                } else if level == 128 {
                    level = self.buffer.read(8) - 256;
                } else if level > 128 {
                    level -= 256;
                }
            } else {
                run = i32::from(coeff >> 8);
                level = i32::from(coeff & 0xff);
                if self.buffer.read(1) != 0 {
                    level = -level;
                }
            }

            n += run;
            if !(0..64).contains(&n) {
                return; // invalid
            }

            let de_zig_zagged = usize::from(ZIG_ZAG[n as usize]);
            n += 1;

            // Dequantize, oddify, clip
            level <<= 1;
            if !self.macroblock_intra {
                level += if level < 0 { -1 } else { 1 };
            }
            level = (level * self.quantizer_scale * i32::from(quant_matrix[de_zig_zagged])) >> 4;
            if (level & 1) == 0 {
                level -= if level > 0 { 1 } else { -1 };
            }
            level = level.clamp(-2048, 2047);

            // Save premultiplied coefficient
            self.block_data[de_zig_zagged] = level * i32::from(PREMULTIPLIER_MATRIX[de_zig_zagged]);
        }

        // Move block to its place
        let frame = &mut self.frames[self.frame_current];
        let (d, dw, di): (&mut [u8], i32, i32) = if block < 4 {
            let mut di = (self.mb_row * self.luma_width + self.mb_col) << 4;
            if (block & 1) != 0 {
                di += 8;
            }
            if (block & 2) != 0 {
                di += self.luma_width << 3;
            }
            (&mut frame.y, self.luma_width, di)
        } else {
            let d = if block == 4 {
                &mut frame.cb
            } else {
                &mut frame.cr
            };
            let di = ((self.mb_row * self.luma_width) << 2) + (self.mb_col << 3);
            (d, self.chroma_width, di)
        };
        let dw = dw as usize;
        let mut di_u = di as usize;

        let s = &mut self.block_data;
        let mut si: usize = 0;
        if self.macroblock_intra {
            // Overwrite (no prediction)
            if n == 1 {
                let clamped = clamp(s[0].wrapping_add(128) >> 8);
                for row in 0..8 {
                    d[di_u + row * dw..][..8].fill(clamped);
                }
                s[0] = 0;
            } else {
                idct(s);
                block_set!(d, di_u, dw, si, 8, 8, clamp(s[si]));
                *s = [0; 64];
            }
        } else {
            // Add data to the predicted macroblock
            if n == 1 {
                let value = s[0].wrapping_add(128) >> 8;
                for row in 0..8 {
                    for p in &mut d[di_u + row * dw..][..8] {
                        *p = clamp(i32::from(*p) + value);
                    }
                }
                s[0] = 0;
            } else {
                idct(s);
                block_set!(d, di_u, dw, si, 8, 8, clamp(i32::from(d[di_u]) + s[si]));
                *s = [0; 64];
            }
        }
    }
}

fn two_frames(frames: &mut [Planes], s: usize, d: usize) -> (&Planes, &mut Planes) {
    if s < d {
        let (a, b) = frames.split_at_mut(d);
        (&a[s], &mut b[0])
    } else {
        let (a, b) = frames.split_at_mut(s);
        (&b[0], &mut a[d])
    }
}

/// The macroblock position plm_video_process_macroblock reads from the decoder.
struct Geometry {
    mb_width: i32,
    mb_height: i32,
    mb_row: i32,
    mb_col: i32,
}

impl Geometry {
    /// plm_video_process_macroblock: copy (or average into `d`) one motion-compensated block,
    /// with half-pel interpolation.
    fn process(
        &self,
        s: &[u8],
        d: &mut [u8],
        motion_h: i32,
        motion_v: i32,
        block_size: i32,
        interpolate: bool,
    ) {
        let dw = self.mb_width * block_size;

        let hp = motion_h >> 1;
        let vp = motion_v >> 1;
        let odd_h = (motion_h & 1) == 1;
        let odd_v = (motion_v & 1) == 1;

        let si = (i64::from(self.mb_row * block_size) + i64::from(vp)) * i64::from(dw)
            + i64::from(self.mb_col * block_size)
            + i64::from(hp);
        let di = i64::from((self.mb_row * dw + self.mb_col) * block_size);

        let max_address =
            i64::from(dw * (self.mb_height * block_size - block_size + 1) - block_size);
        if si < 0 || si > max_address || di > max_address {
            return; // corrupt video
        }
        // pl_mpeg can read up to one row and one byte past the plane here (into the next one);
        // with separate planes that would be out of bounds, so such (corrupt) vectors are skipped.
        let bs = block_size as i64;
        let last_read = si
            + (bs - 1) * i64::from(dw)
            + (bs - 1)
            + if odd_v { i64::from(dw) } else { 0 }
            + i64::from(odd_h);
        if last_read >= s.len() as i64 || di + (bs - 1) * i64::from(dw) + (bs - 1) >= d.len() as i64
        {
            return;
        }

        let dw = dw as usize;
        let bs = block_size as usize;
        let mut si = si as usize;
        let mut di = di as usize;
        let s1 = |i: usize| u32::from(s[i]);

        match (interpolate, odd_h, odd_v) {
            (false, false, false) => block_set!(d, di, dw, si, dw, bs, s[si]),
            (false, false, true) => {
                block_set!(
                    d,
                    di,
                    dw,
                    si,
                    dw,
                    bs,
                    ((s1(si) + s1(si + dw) + 1) >> 1) as u8
                )
            }
            (false, true, false) => {
                block_set!(
                    d,
                    di,
                    dw,
                    si,
                    dw,
                    bs,
                    ((s1(si) + s1(si + 1) + 1) >> 1) as u8
                )
            }
            (false, true, true) => block_set!(
                d,
                di,
                dw,
                si,
                dw,
                bs,
                ((s1(si) + s1(si + 1) + s1(si + dw) + s1(si + dw + 1) + 2) >> 2) as u8
            ),
            (true, false, false) => {
                block_set!(
                    d,
                    di,
                    dw,
                    si,
                    dw,
                    bs,
                    ((u32::from(d[di]) + s1(si) + 1) >> 1) as u8
                )
            }
            (true, false, true) => block_set!(
                d,
                di,
                dw,
                si,
                dw,
                bs,
                ((u32::from(d[di]) + ((s1(si) + s1(si + dw) + 1) >> 1) + 1) >> 1) as u8
            ),
            (true, true, false) => block_set!(
                d,
                di,
                dw,
                si,
                dw,
                bs,
                ((u32::from(d[di]) + ((s1(si) + s1(si + 1) + 1) >> 1) + 1) >> 1) as u8
            ),
            (true, true, true) => block_set!(
                d,
                di,
                dw,
                si,
                dw,
                bs,
                ((u32::from(d[di])
                    + ((s1(si) + s1(si + 1) + s1(si + dw) + s1(si + dw + 1) + 2) >> 2)
                    + 1)
                    >> 1) as u8
            ),
        }
    }
}

/// pl_mpeg's integer IDCT (columns, then rows), in place.
fn idct(block: &mut [i32; 64]) {
    // Transform columns
    for i in 0..8 {
        let b1 = block[4 * 8 + i];
        let b3 = block[2 * 8 + i] + block[6 * 8 + i];
        let b4 = block[5 * 8 + i] - block[3 * 8 + i];
        let tmp1 = block[8 + i] + block[7 * 8 + i];
        let tmp2 = block[3 * 8 + i] + block[5 * 8 + i];
        let b6 = block[8 + i] - block[7 * 8 + i];
        let b7 = tmp1 + tmp2;
        let m0 = block[i];
        let x4 = ((b6 * 473 - b4 * 196 + 128) >> 8) - b7;
        let x0 = x4 - (((tmp1 - tmp2) * 362 + 128) >> 8);
        let x1 = m0 - b1;
        let x2 = (((block[2 * 8 + i] - block[6 * 8 + i]) * 362 + 128) >> 8) - b3;
        let x3 = m0 + b1;
        let y3 = x1 + x2;
        let y4 = x3 + b3;
        let y5 = x1 - x2;
        let y6 = x3 - b3;
        let y7 = -x0 - ((b4 * 473 + b6 * 196 + 128) >> 8);
        block[i] = b7 + y4;
        block[8 + i] = x4 + y3;
        block[2 * 8 + i] = y5 - x0;
        block[3 * 8 + i] = y6 - y7;
        block[4 * 8 + i] = y6 + y7;
        block[5 * 8 + i] = x0 + y5;
        block[6 * 8 + i] = y3 - x4;
        block[7 * 8 + i] = y4 - b7;
    }

    // Transform rows
    for i in (0..64).step_by(8) {
        let b1 = block[4 + i];
        let b3 = block[2 + i] + block[6 + i];
        let b4 = block[5 + i] - block[3 + i];
        let tmp1 = block[1 + i] + block[7 + i];
        let tmp2 = block[3 + i] + block[5 + i];
        let b6 = block[1 + i] - block[7 + i];
        let b7 = tmp1 + tmp2;
        let m0 = block[i];
        let x4 = ((b6 * 473 - b4 * 196 + 128) >> 8) - b7;
        let x0 = x4 - (((tmp1 - tmp2) * 362 + 128) >> 8);
        let x1 = m0 - b1;
        let x2 = (((block[2 + i] - block[6 + i]) * 362 + 128) >> 8) - b3;
        let x3 = m0 + b1;
        let y3 = x1 + x2;
        let y4 = x3 + b3;
        let y5 = x1 - x2;
        let y6 = x3 - b3;
        let y7 = -x0 - ((b4 * 473 + b6 * 196 + 128) >> 8);
        block[i] = (b7 + y4 + 128) >> 8;
        block[1 + i] = (x4 + y3 + 128) >> 8;
        block[2 + i] = (y5 - x0 + 128) >> 8;
        block[3 + i] = (y6 - y7 + 128) >> 8;
        block[4 + i] = (y6 + y7 + 128) >> 8;
        block[5 + i] = (x0 + y5 + 128) >> 8;
        block[6 + i] = (y3 - x4 + 128) >> 8;
        block[7 + i] = (y4 - b7 + 128) >> 8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idct_dc_only_is_flat() {
        // A DC-only block (premultiplied as decode_block does) becomes a flat block.
        let mut b = [0i32; 64];
        b[0] = 100 << 8;
        idct(&mut b);
        assert!(b.iter().all(|&v| v == b[0]), "{b:?}");
        assert_eq!(b[0], 100);
    }

    #[test]
    fn motion_vector_wraps() {
        // r_size 0: range -16..15, wraps around.
        let mut v = Video::new(Buffer::with_memory(std::sync::Arc::from(
            &[0b0100_0000u8][..],
        )));
        // "010" -> +1 (motion VLC "01x" with x=0 is +1)
        assert_eq!(v.decode_motion_vector(0, 15), -16);
    }
}
