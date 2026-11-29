// SPDX-License-Identifier: MIT
// Port of pl_mpeg by Dominic Szablewski (MIT): the MPEG-PS demuxer (plm_demux).

use std::sync::Arc;

use crate::buffer::Buffer;

pub(crate) const PACKET_PRIVATE: i32 = 0xBD;
pub(crate) const PACKET_AUDIO_1: i32 = 0xC0;
pub(crate) const PACKET_AUDIO_4: i32 = 0xC3;
pub(crate) const PACKET_VIDEO_1: i32 = 0xE0;

/// PLM_PACKET_INVALID_TS.
pub(crate) const INVALID_TS: f64 = -1.0;

const START_PACK: i32 = 0xBA;
const START_SYSTEM: i32 = 0xBB;

/// A demuxed packet; its data is `length` bytes at byte `start` of the demuxer's buffer.
#[derive(Clone, Copy, Default)]
pub(crate) struct Packet {
    pub(crate) packet_type: i32,
    pub(crate) pts: f64,
    start: usize,
    length: usize,
}

pub(crate) struct Demux {
    buffer: Buffer,

    last_file_size: usize,
    start_time: f64,
    duration: f64,

    start_code: i32,
    has_pack_header: bool,
    has_system_header: bool,
    has_headers: bool,

    num_audio_streams: i32,
    num_video_streams: i32,
    current_packet: Packet,
    next_packet: Packet,
}

impl Demux {
    pub(crate) fn new(data: Arc<[u8]>) -> Demux {
        let mut d = Demux {
            buffer: Buffer::with_memory(data),
            last_file_size: 0,
            start_time: INVALID_TS,
            duration: INVALID_TS,
            start_code: -1,
            has_pack_header: false,
            has_system_header: false,
            has_headers: false,
            num_audio_streams: 0,
            num_video_streams: 0,
            current_packet: Packet::default(),
            next_packet: Packet::default(),
        };
        d.has_headers();
        d
    }

    pub(crate) fn packet_data(&self, packet: &Packet) -> &[u8] {
        &self.buffer.bytes()[packet.start..packet.start + packet.length]
    }

    pub(crate) fn has_headers(&mut self) -> bool {
        if self.has_headers {
            return true;
        }

        // Decode pack header
        if !self.has_pack_header {
            if self.start_code != START_PACK && self.buffer.find_start_code(START_PACK) == -1 {
                return false;
            }
            self.start_code = START_PACK;
            if !self.buffer.has(64) {
                return false;
            }
            self.start_code = -1;

            if self.buffer.read(4) != 0x02 {
                return false;
            }

            // The system clock reference is read but not used (pl_mpeg stores it).
            self.decode_time();
            self.buffer.skip(1);
            self.buffer.skip(22); // mux_rate * 50
            self.buffer.skip(1);

            self.has_pack_header = true;
        }

        // Decode system header
        if !self.has_system_header {
            if self.start_code != START_SYSTEM && self.buffer.find_start_code(START_SYSTEM) == -1 {
                return false;
            }
            self.start_code = START_SYSTEM;
            if !self.buffer.has(56) {
                return false;
            }
            self.start_code = -1;

            self.buffer.skip(16); // header_length
            self.buffer.skip(24); // rate bound
            self.num_audio_streams = self.buffer.read(6);
            self.buffer.skip(5); // misc flags
            self.num_video_streams = self.buffer.read(5);

            self.has_system_header = true;
        }

        self.has_headers = true;
        true
    }

    pub(crate) fn num_video_streams(&mut self) -> i32 {
        if self.has_headers() {
            self.num_video_streams
        } else {
            0
        }
    }

    pub(crate) fn num_audio_streams(&mut self) -> i32 {
        if self.has_headers() {
            self.num_audio_streams
        } else {
            0
        }
    }

    pub(crate) fn rewind(&mut self) {
        self.buffer.rewind();
        self.current_packet.length = 0;
        self.next_packet.length = 0;
        self.start_code = -1;
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.buffer.has_ended()
    }

    fn buffer_seek(&mut self, pos: usize) {
        self.buffer.seek(pos);
        self.current_packet.length = 0;
        self.next_packet.length = 0;
        self.start_code = -1;
    }

    pub(crate) fn start_time(&mut self, packet_type: i32) -> f64 {
        if self.start_time != INVALID_TS {
            return self.start_time;
        }

        let previous_pos = self.buffer.tell();
        let previous_start_code = self.start_code;

        // Find first video PTS
        self.rewind();
        while let Some(packet) = self.decode() {
            if packet.packet_type == packet_type {
                self.start_time = packet.pts;
            }
            if self.start_time != INVALID_TS {
                break;
            }
        }

        self.buffer_seek(previous_pos);
        self.start_code = previous_start_code;
        self.start_time
    }

    pub(crate) fn duration(&mut self, packet_type: i32) -> f64 {
        let file_size = self.buffer.size();

        if self.duration != INVALID_TS && self.last_file_size == file_size {
            return self.duration;
        }

        let previous_pos = self.buffer.tell();
        let previous_start_code = self.start_code;

        // Find last video PTS. Start searching 64kb from the end and go further back if needed.
        let start_range: i64 = 64 * 1024;
        let max_range: i64 = 4096 * 1024;
        let mut range = start_range;
        while range <= max_range {
            let mut seek_pos = file_size as i64 - range;
            if seek_pos < 0 {
                seek_pos = 0;
                range = max_range; // Make sure to bail after this round
            }
            self.buffer_seek(seek_pos as usize);
            self.current_packet.length = 0;

            let mut last_pts = INVALID_TS;
            while let Some(packet) = self.decode() {
                if packet.pts != INVALID_TS && packet.packet_type == packet_type {
                    last_pts = packet.pts;
                }
            }
            if last_pts != INVALID_TS {
                self.duration = last_pts - self.start_time(packet_type);
                break;
            }
            range *= 2;
        }

        self.buffer_seek(previous_pos);
        self.start_code = previous_start_code;
        self.last_file_size = file_size;
        self.duration
    }

    pub(crate) fn decode(&mut self) -> Option<Packet> {
        if !self.has_headers() {
            return None;
        }

        if self.current_packet.length != 0 {
            let bits_till_next_packet = self.current_packet.length << 3;
            if !self.buffer.has(bits_till_next_packet) {
                return None;
            }
            self.buffer.skip(bits_till_next_packet);
            self.current_packet.length = 0;
        }

        // Pending packet waiting for data?
        if self.next_packet.length != 0 {
            return self.get_packet();
        }

        // Pending packet waiting for header?
        if self.start_code != -1 {
            return self.decode_packet(self.start_code);
        }

        loop {
            self.start_code = self.buffer.next_start_code();
            if self.start_code == PACKET_VIDEO_1
                || self.start_code == PACKET_PRIVATE
                || (PACKET_AUDIO_1..=PACKET_AUDIO_4).contains(&self.start_code)
            {
                return self.decode_packet(self.start_code);
            }
            if self.start_code == -1 {
                return None;
            }
        }
    }

    fn decode_time(&mut self) -> f64 {
        // pl_mpeg shifts an int by 30 here; 64 bits keep the 33-bit clock intact.
        let mut clock = i64::from(self.buffer.read(3)) << 30;
        self.buffer.skip(1);
        clock |= i64::from(self.buffer.read(15)) << 15;
        self.buffer.skip(1);
        clock |= i64::from(self.buffer.read(15));
        self.buffer.skip(1);
        clock as f64 / 90000.0
    }

    fn decode_packet(&mut self, packet_type: i32) -> Option<Packet> {
        if !self.buffer.has(16 << 3) {
            return None;
        }

        self.start_code = -1;

        self.next_packet.packet_type = packet_type;
        self.next_packet.length = self.buffer.read(16) as usize;
        let stuffing = self.buffer.skip_bytes(0xff);
        self.next_packet.length = self.next_packet.length.wrapping_sub(stuffing);

        // skip P-STD
        if self.buffer.read(2) == 0x01 {
            self.buffer.skip(16);
            self.next_packet.length = self.next_packet.length.wrapping_sub(2);
        }

        let pts_dts_marker = self.buffer.read(2);
        if pts_dts_marker == 0x03 {
            self.next_packet.pts = self.decode_time();
            self.buffer.skip(40); // skip dts
            self.next_packet.length = self.next_packet.length.wrapping_sub(10);
        } else if pts_dts_marker == 0x02 {
            self.next_packet.pts = self.decode_time();
            self.next_packet.length = self.next_packet.length.wrapping_sub(5);
        } else if pts_dts_marker == 0x00 {
            self.next_packet.pts = INVALID_TS;
            self.buffer.skip(4);
            self.next_packet.length = self.next_packet.length.wrapping_sub(1);
        } else {
            return None; // invalid
        }

        self.get_packet()
    }

    fn get_packet(&mut self) -> Option<Packet> {
        // A length that wrapped below zero (corrupt header) never fits, as in pl_mpeg.
        if !self.buffer.has(self.next_packet.length << 3) {
            return None;
        }

        self.current_packet = Packet {
            packet_type: self.next_packet.packet_type,
            pts: self.next_packet.pts,
            start: self.buffer.bit_index >> 3,
            length: self.next_packet.length,
        };

        self.next_packet.length = 0;
        Some(self.current_packet)
    }
}
