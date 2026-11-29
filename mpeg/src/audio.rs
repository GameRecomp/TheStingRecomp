// SPDX-License-Identifier: MIT
// Port of pl_mpeg by Dominic Szablewski (MIT): the MP2 audio decoder (plm_audio).
// pl_mpeg's decoder is based on kjmp2 by Martin J. Fiedler.

use std::f32::consts::FRAC_1_SQRT_2;

use crate::audio_tables::*;
use crate::buffer::Buffer;
use crate::Samples;

/// Samples per channel in one MP2 frame.
pub(crate) const SAMPLES_PER_FRAME: usize = 1152;

const FRAME_SYNC: i32 = 0x7ff;

const MPEG_1: i32 = 0x3;
const LAYER_II: i32 = 0x2;

const MODE_JOINT_STEREO: i32 = 0x1;
const MODE_MONO: i32 = 0x3;

/// A quantizer spec: (levels, group, bits).
type QuantizerSpec = (u16, u8, u8);

pub(crate) struct Audio {
    time: f64,
    samples_decoded: i64,
    samplerate_index: i32,
    bitrate_index: i32,
    version: i32,
    layer: i32,
    mode: i32,
    bound: i32,
    v_pos: i32,
    next_frame_data_size: i32,
    has_header: bool,

    buffer: Buffer,

    allocation: [[Option<QuantizerSpec>; 32]; 2],
    scale_factor_info: [[u8; 32]; 2],
    scale_factor: [[[i32; 3]; 32]; 2],
    sample: [[[i32; 3]; 32]; 2],

    interleaved: Vec<f32>,
    d: [f32; 1024],
    v: [[f32; 1024]; 2],
    u: [f32; 32],
}

impl Audio {
    pub(crate) fn new(buffer: Buffer) -> Audio {
        let mut d = [0.0; 1024];
        d[..512].copy_from_slice(&SYNTHESIS_WINDOW);
        d[512..].copy_from_slice(&SYNTHESIS_WINDOW);
        let mut a = Audio {
            time: 0.0,
            samples_decoded: 0,
            samplerate_index: 3, // Indicates 0
            bitrate_index: 0,
            version: 0,
            layer: 0,
            mode: 0,
            bound: 0,
            v_pos: 0,
            next_frame_data_size: 0,
            has_header: false,
            buffer,
            allocation: [[None; 32]; 2],
            scale_factor_info: [[0; 32]; 2],
            scale_factor: [[[0; 3]; 32]; 2],
            sample: [[[0; 3]; 32]; 2],
            interleaved: vec![0.0; SAMPLES_PER_FRAME * 2],
            d,
            v: [[0.0; 1024]; 2],
            u: [0.0; 32],
        };

        // Attempt to decode first header
        a.next_frame_data_size = a.decode_header();
        a
    }

    pub(crate) fn has_header(&mut self) -> bool {
        if self.has_header {
            return true;
        }
        self.next_frame_data_size = self.decode_header();
        self.has_header
    }

    pub(crate) fn samplerate(&self) -> u32 {
        if self.has_header {
            u32::from(SAMPLE_RATE[self.samplerate_index as usize])
        } else {
            0
        }
    }

    pub(crate) fn rewind(&mut self) {
        self.buffer.rewind();
        self.time = 0.0;
        self.samples_decoded = 0;
        self.next_frame_data_size = 0;
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.buffer.has_ended()
    }

    pub(crate) fn decode(&mut self) -> Option<Samples> {
        // Do we have at least enough information to decode the frame header?
        if self.next_frame_data_size == 0 {
            if !self.buffer.has(48) {
                return None;
            }
            self.next_frame_data_size = self.decode_header();
        }

        if self.next_frame_data_size <= 0
            || !self.buffer.has((self.next_frame_data_size as usize) << 3)
        {
            return None;
        }

        self.decode_frame();
        self.next_frame_data_size = 0;

        let time = self.time;
        self.samples_decoded += SAMPLES_PER_FRAME as i64;
        self.time =
            self.samples_decoded as f64 / f64::from(SAMPLE_RATE[self.samplerate_index as usize]);

        Some(Samples {
            time,
            interleaved: self.interleaved.clone(),
        })
    }

    fn decode_header(&mut self) -> i32 {
        if !self.buffer.has(48) {
            return 0;
        }

        self.buffer.skip_bytes(0x00);
        let sync = self.buffer.read(11);

        // Attempt to resync if no syncword was found. The syncword is not guaranteed to not
        // occur elsewhere in the stream, so after a resync the header (samplerate, bitrate)
        // is checked against the previous one. This may still decode garbage.
        if sync != FRAME_SYNC && !self.buffer.find_frame_sync() {
            return 0;
        }

        self.version = self.buffer.read(2);
        self.layer = self.buffer.read(2);
        let has_crc = self.buffer.read(1) == 0;

        if self.version != MPEG_1 || self.layer != LAYER_II {
            return 0;
        }

        let bitrate_index = self.buffer.read(4) - 1;
        // pl_mpeg lets -1 (free format) through and indexes out of bounds; reject it.
        if !(0..=13).contains(&bitrate_index) {
            return 0;
        }

        let samplerate_index = self.buffer.read(2);
        if samplerate_index == 3 {
            return 0;
        }

        let padding = self.buffer.read(1);
        self.buffer.skip(1); // f_private
        let mode = self.buffer.read(2);

        // If we already have a header, make sure the samplerate, bitrate and mode are still the
        // same, otherwise we might have missed sync.
        if self.has_header
            && (self.bitrate_index != bitrate_index
                || self.samplerate_index != samplerate_index
                || self.mode != mode)
        {
            return 0;
        }

        self.bitrate_index = bitrate_index;
        self.samplerate_index = samplerate_index;
        self.mode = mode;
        self.has_header = true;

        // Parse the mode_extension, set up the stereo bound
        if mode == MODE_JOINT_STEREO {
            self.bound = (self.buffer.read(2) + 1) << 2;
        } else {
            self.buffer.skip(2);
            self.bound = if mode == MODE_MONO { 0 } else { 32 };
        }

        // Discard the last 4 bits of the header and the CRC value, if present
        self.buffer.skip(4); // copyright(1), original(1), emphasis(2)
        if has_crc {
            self.buffer.skip(16);
        }

        // Compute frame size, check if we have enough data to decode the whole frame.
        let bitrate = i32::from(BIT_RATE[self.bitrate_index as usize]);
        let samplerate = i32::from(SAMPLE_RATE[self.samplerate_index as usize]);
        let frame_size = (144000 * bitrate / samplerate) + padding;
        frame_size - if has_crc { 6 } else { 4 }
    }

    fn decode_frame(&mut self) {
        // Prepare the quantizer table lookups
        let tab1 = if self.mode == MODE_MONO { 0 } else { 1 };
        let tab2 = QUANT_LUT_STEP_1[tab1][self.bitrate_index as usize];
        let mut tab3 =
            i32::from(QUANT_LUT_STEP_2[usize::from(tab2)][self.samplerate_index as usize]);
        let sblimit = (tab3 & 63) as usize;
        tab3 >>= 6;
        let tab3 = tab3 as usize;

        if self.bound > sblimit as i32 {
            self.bound = sblimit as i32;
        }
        let bound = self.bound as usize;

        // Read the allocation information
        for sb in 0..bound {
            self.allocation[0][sb] = self.read_allocation(sb, tab3);
            self.allocation[1][sb] = self.read_allocation(sb, tab3);
        }

        for sb in bound..sblimit {
            let a = self.read_allocation(sb, tab3);
            self.allocation[0][sb] = a;
            self.allocation[1][sb] = a;
        }

        // Read scale factor selector information
        let channels = if self.mode == MODE_MONO { 1 } else { 2 };
        for sb in 0..sblimit {
            for ch in 0..channels {
                if self.allocation[ch][sb].is_some() {
                    self.scale_factor_info[ch][sb] = self.buffer.read(2) as u8;
                }
            }
            if self.mode == MODE_MONO {
                self.scale_factor_info[1][sb] = self.scale_factor_info[0][sb];
            }
        }

        // Read scale factors
        for sb in 0..sblimit {
            for ch in 0..channels {
                if self.allocation[ch][sb].is_some() {
                    let b = &mut self.buffer;
                    let sf = &mut self.scale_factor[ch][sb];
                    match self.scale_factor_info[ch][sb] {
                        0 => {
                            sf[0] = b.read(6);
                            sf[1] = b.read(6);
                            sf[2] = b.read(6);
                        }
                        1 => {
                            let v = b.read(6);
                            sf[0] = v;
                            sf[1] = v;
                            sf[2] = b.read(6);
                        }
                        2 => {
                            let v = b.read(6);
                            *sf = [v; 3];
                        }
                        _ => {
                            sf[0] = b.read(6);
                            let v = b.read(6);
                            sf[1] = v;
                            sf[2] = v;
                        }
                    }
                }
            }
            if self.mode == MODE_MONO {
                self.scale_factor[1][sb] = self.scale_factor[0][sb];
            }
        }

        // Coefficient input and reconstruction
        let mut out_pos = 0;
        for part in 0..3 {
            for _granule in 0..4 {
                // Read the samples
                for sb in 0..bound {
                    self.read_samples(0, sb, part);
                    self.read_samples(1, sb, part);
                }
                for sb in bound..sblimit {
                    self.read_samples(0, sb, part);
                    self.sample[1][sb] = self.sample[0][sb];
                }
                for sb in sblimit..32 {
                    self.sample[0][sb] = [0; 3];
                    self.sample[1][sb] = [0; 3];
                }

                // Synthesis loop
                for p in 0..3 {
                    // Shifting step
                    self.v_pos = (self.v_pos - 64) & 1023;
                    let v_pos = self.v_pos as usize;

                    for ch in 0..2 {
                        idct36(&self.sample[ch], p, &mut self.v[ch], v_pos);

                        // Build U, windowing, calculate output
                        self.u = [0.0; 32];

                        let mut d_index = 512 - (v_pos >> 1);
                        let mut v_index = (v_pos % 128) >> 1;
                        while v_index < 1024 {
                            for i in 0..32 {
                                self.u[i] += self.d[d_index] * self.v[ch][v_index];
                                d_index += 1;
                                v_index += 1;
                            }
                            v_index += 128 - 32;
                            d_index += 64 - 32;
                        }

                        d_index -= 512 - 32;
                        v_index = (128 - 32 + 1024) - v_index;
                        while v_index < 1024 {
                            for i in 0..32 {
                                self.u[i] += self.d[d_index] * self.v[ch][v_index];
                                d_index += 1;
                                v_index += 1;
                            }
                            v_index += 128 - 32;
                            d_index += 64 - 32;
                        }

                        // Output samples
                        for j in 0..32 {
                            self.interleaved[((out_pos + j) << 1) + ch] =
                                self.u[j] / -1090519040.0f32;
                        }
                    } // End of synthesis channel loop
                    out_pos += 32;
                } // End of synthesis sub-block loop
            } // Decoding of the granule finished
        }

        self.buffer.align();
    }

    fn read_allocation(&mut self, sb: usize, tab3: usize) -> Option<QuantizerSpec> {
        let tab4 = QUANT_LUT_STEP_3[tab3][sb];
        let bits = self.buffer.read(usize::from(tab4 >> 4));
        let qtab = QUANT_LUT_STEP_4[usize::from(tab4 & 15)][bits as usize];
        if qtab != 0 {
            Some(QUANT_TAB[usize::from(qtab) - 1])
        } else {
            None
        }
    }

    fn read_samples(&mut self, ch: usize, sb: usize, part: usize) {
        let q = self.allocation[ch][sb];
        let mut sf = self.scale_factor[ch][sb][part];
        let sample = &mut self.sample[ch][sb];

        let Some((levels, group, bits)) = q else {
            // No bits allocated for this subband
            *sample = [0; 3];
            return;
        };

        // Resolve scalefactor
        if sf == 63 {
            sf = 0;
        } else {
            let shift = sf / 3;
            sf = (SCALEFACTOR_BASE[(sf % 3) as usize] + ((1 << shift) >> 1)) >> shift;
        }

        // Decode samples
        let mut adj = i32::from(levels);
        let bits = usize::from(bits);
        if group != 0 {
            // Decode grouped samples
            let mut val = self.buffer.read(bits);
            sample[0] = val % adj;
            val /= adj;
            sample[1] = val % adj;
            sample[2] = val / adj;
        } else {
            // Decode direct samples
            sample[0] = self.buffer.read(bits);
            sample[1] = self.buffer.read(bits);
            sample[2] = self.buffer.read(bits);
        }

        // Postmultiply samples
        let scale = 65536 / (adj + 1);
        adj = ((adj + 1) >> 1) - 1;

        for s in sample.iter_mut() {
            let val = (adj - *s) * scale;
            *s = (val * (sf >> 12) + ((val * (sf & 4095) + 2048) >> 12)) >> 12;
        }
    }
}

/// pl_mpeg's 32-point DCT of one sub-sample of all subbands into the V buffer at `dp`.
// The constants are pl_mpeg's, digit for digit (0.707106781187 is FRAC_1_SQRT_2 as f32).
#[allow(clippy::excessive_precision)]
#[rustfmt::skip]
fn idct36(s: &[[i32; 3]; 32], ss: usize, d: &mut [f32; 1024], dp: usize) {
    let f = |i: usize, j: usize| (s[i][ss] + s[j][ss]) as f32;
    let g = |i: usize, j: usize| (s[i][ss] - s[j][ss]) as f32;

    let mut t01 = f(0, 31);
    let mut t02 = g(0, 31) * 0.500602998235;
    let mut t03 = f(1, 30);
    let mut t04 = g(1, 30) * 0.505470959898;
    let mut t05 = f(2, 29);
    let mut t06 = g(2, 29) * 0.515447309923;
    let mut t07 = f(3, 28);
    let mut t08 = g(3, 28) * 0.53104259109;
    let mut t09 = f(4, 27);
    let mut t10 = g(4, 27) * 0.553103896034;
    let mut t11 = f(5, 26);
    let mut t12 = g(5, 26) * 0.582934968206;
    let mut t13 = f(6, 25);
    let mut t14 = g(6, 25) * 0.622504123036;
    let mut t15 = f(7, 24);
    let mut t16 = g(7, 24) * 0.674808341455;
    let mut t17 = f(8, 23);
    let mut t18 = g(8, 23) * 0.744536271002;
    let mut t19 = f(9, 22);
    let mut t20 = g(9, 22) * 0.839349645416;
    let mut t21 = f(10, 21);
    let mut t22 = g(10, 21) * 0.972568237862;
    let mut t23 = f(11, 20);
    let mut t24 = g(11, 20) * 1.16943993343;
    let mut t25 = f(12, 19);
    let mut t26 = g(12, 19) * 1.48416461631;
    let mut t27 = f(13, 18);
    let mut t28 = g(13, 18) * 2.05778100995;
    let mut t29 = f(14, 17);
    let mut t30 = g(14, 17) * 3.40760841847;
    let mut t31 = f(15, 16);
    let mut t32 = g(15, 16) * 10.1900081235;

    let mut t33 = t01 + t31; t31 = (t01 - t31) * 0.502419286188;
    t01 = t03 + t29; t29 = (t03 - t29) * 0.52249861494;
    t03 = t05 + t27; t27 = (t05 - t27) * 0.566944034816;
    t05 = t07 + t25; t25 = (t07 - t25) * 0.64682178336;
    t07 = t09 + t23; t23 = (t09 - t23) * 0.788154623451;
    t09 = t11 + t21; t21 = (t11 - t21) * 1.06067768599;
    t11 = t13 + t19; t19 = (t13 - t19) * 1.72244709824;
    t13 = t15 + t17; t17 = (t15 - t17) * 5.10114861869;
    t15 = t33 + t13; t13 = (t33 - t13) * 0.509795579104;
    t33 = t01 + t11; t01 = (t01 - t11) * 0.601344886935;
    t11 = t03 + t09; t09 = (t03 - t09) * 0.899976223136;
    t03 = t05 + t07; t07 = (t05 - t07) * 2.56291544774;
    t05 = t15 + t03; t15 = (t15 - t03) * 0.541196100146;
    t03 = t33 + t11; t11 = (t33 - t11) * 1.30656296488;
    t33 = t05 + t03; t05 = (t05 - t03) * FRAC_1_SQRT_2;
    t03 = t15 + t11; t15 = (t15 - t11) * FRAC_1_SQRT_2;
    t03 += t15;
    t11 = t13 + t07; t13 = (t13 - t07) * 0.541196100146;
    t07 = t01 + t09; t09 = (t01 - t09) * 1.30656296488;
    t01 = t11 + t07; t07 = (t11 - t07) * FRAC_1_SQRT_2;
    t11 = t13 + t09; t13 = (t13 - t09) * FRAC_1_SQRT_2;
    t11 += t13; t01 += t11;
    t11 += t07; t07 += t13;
    t09 = t31 + t17; t31 = (t31 - t17) * 0.509795579104;
    t17 = t29 + t19; t29 = (t29 - t19) * 0.601344886935;
    t19 = t27 + t21; t21 = (t27 - t21) * 0.899976223136;
    t27 = t25 + t23; t23 = (t25 - t23) * 2.56291544774;
    t25 = t09 + t27; t09 = (t09 - t27) * 0.541196100146;
    t27 = t17 + t19; t19 = (t17 - t19) * 1.30656296488;
    t17 = t25 + t27; t27 = (t25 - t27) * FRAC_1_SQRT_2;
    t25 = t09 + t19; t19 = (t09 - t19) * FRAC_1_SQRT_2;
    t25 += t19;
    t09 = t31 + t23; t31 = (t31 - t23) * 0.541196100146;
    t23 = t29 + t21; t21 = (t29 - t21) * 1.30656296488;
    t29 = t09 + t23; t23 = (t09 - t23) * FRAC_1_SQRT_2;
    t09 = t31 + t21; t31 = (t31 - t21) * FRAC_1_SQRT_2;
    t09 += t31; t29 += t09; t09 += t23; t23 += t31;
    t17 += t29; t29 += t25; t25 += t09; t09 += t27;
    t27 += t23; t23 += t19; t19 += t31;
    t21 = t02 + t32; t02 = (t02 - t32) * 0.502419286188;
    t32 = t04 + t30; t04 = (t04 - t30) * 0.52249861494;
    t30 = t06 + t28; t28 = (t06 - t28) * 0.566944034816;
    t06 = t08 + t26; t08 = (t08 - t26) * 0.64682178336;
    t26 = t10 + t24; t10 = (t10 - t24) * 0.788154623451;
    t24 = t12 + t22; t22 = (t12 - t22) * 1.06067768599;
    t12 = t14 + t20; t20 = (t14 - t20) * 1.72244709824;
    t14 = t16 + t18; t16 = (t16 - t18) * 5.10114861869;
    t18 = t21 + t14; t14 = (t21 - t14) * 0.509795579104;
    t21 = t32 + t12; t32 = (t32 - t12) * 0.601344886935;
    t12 = t30 + t24; t24 = (t30 - t24) * 0.899976223136;
    t30 = t06 + t26; t26 = (t06 - t26) * 2.56291544774;
    t06 = t18 + t30; t18 = (t18 - t30) * 0.541196100146;
    t30 = t21 + t12; t12 = (t21 - t12) * 1.30656296488;
    t21 = t06 + t30; t30 = (t06 - t30) * FRAC_1_SQRT_2;
    t06 = t18 + t12; t12 = (t18 - t12) * FRAC_1_SQRT_2;
    t06 += t12;
    t18 = t14 + t26; t26 = (t14 - t26) * 0.541196100146;
    t14 = t32 + t24; t24 = (t32 - t24) * 1.30656296488;
    t32 = t18 + t14; t14 = (t18 - t14) * FRAC_1_SQRT_2;
    t18 = t26 + t24; t24 = (t26 - t24) * FRAC_1_SQRT_2;
    t18 += t24; t32 += t18;
    t18 += t14; t26 = t14 + t24;
    t14 = t02 + t16; t02 = (t02 - t16) * 0.509795579104;
    t16 = t04 + t20; t04 = (t04 - t20) * 0.601344886935;
    t20 = t28 + t22; t22 = (t28 - t22) * 0.899976223136;
    t28 = t08 + t10; t10 = (t08 - t10) * 2.56291544774;
    t08 = t14 + t28; t14 = (t14 - t28) * 0.541196100146;
    t28 = t16 + t20; t20 = (t16 - t20) * 1.30656296488;
    t16 = t08 + t28; t28 = (t08 - t28) * FRAC_1_SQRT_2;
    t08 = t14 + t20; t20 = (t14 - t20) * FRAC_1_SQRT_2;
    t08 += t20;
    t14 = t02 + t10; t02 = (t02 - t10) * 0.541196100146;
    t10 = t04 + t22; t22 = (t04 - t22) * 1.30656296488;
    t04 = t14 + t10; t10 = (t14 - t10) * FRAC_1_SQRT_2;
    t14 = t02 + t22; t02 = (t02 - t22) * FRAC_1_SQRT_2;
    t14 += t02; t04 += t14; t14 += t10; t10 += t02;
    t16 += t04; t04 += t08; t08 += t14; t14 += t28;
    t28 += t10; t10 += t20; t20 += t02; t21 += t16;
    t16 += t32; t32 += t04; t04 += t06; t06 += t08;
    t08 += t18; t18 += t14; t14 += t30; t30 += t28;
    t28 += t26; t26 += t10; t10 += t12; t12 += t20;
    t20 += t24; t24 += t02;

    d[dp + 48] = -t33;
    d[dp + 49] = -t21; d[dp + 47] = -t21;
    d[dp + 50] = -t17; d[dp + 46] = -t17;
    d[dp + 51] = -t16; d[dp + 45] = -t16;
    d[dp + 52] = -t01; d[dp + 44] = -t01;
    d[dp + 53] = -t32; d[dp + 43] = -t32;
    d[dp + 54] = -t29; d[dp + 42] = -t29;
    d[dp + 55] = -t04; d[dp + 41] = -t04;
    d[dp + 56] = -t03; d[dp + 40] = -t03;
    d[dp + 57] = -t06; d[dp + 39] = -t06;
    d[dp + 58] = -t25; d[dp + 38] = -t25;
    d[dp + 59] = -t08; d[dp + 37] = -t08;
    d[dp + 60] = -t11; d[dp + 36] = -t11;
    d[dp + 61] = -t18; d[dp + 35] = -t18;
    d[dp + 62] = -t09; d[dp + 34] = -t09;
    d[dp + 63] = -t14; d[dp + 33] = -t14;
    d[dp + 32] = -t05;
    d[dp] = t05; d[dp + 31] = -t30;
    d[dp + 1] = t30; d[dp + 30] = -t27;
    d[dp + 2] = t27; d[dp + 29] = -t28;
    d[dp + 3] = t28; d[dp + 28] = -t07;
    d[dp + 4] = t07; d[dp + 27] = -t26;
    d[dp + 5] = t26; d[dp + 26] = -t23;
    d[dp + 6] = t23; d[dp + 25] = -t10;
    d[dp + 7] = t10; d[dp + 24] = -t15;
    d[dp + 8] = t15; d[dp + 23] = -t12;
    d[dp + 9] = t12; d[dp + 22] = -t19;
    d[dp + 10] = t19; d[dp + 21] = -t20;
    d[dp + 11] = t20; d[dp + 20] = -t13;
    d[dp + 12] = t13; d[dp + 19] = -t24;
    d[dp + 13] = t24; d[dp + 18] = -t31;
    d[dp + 14] = t31; d[dp + 17] = -t02;
    d[dp + 15] = t02; d[dp + 16] = 0.0;
}
