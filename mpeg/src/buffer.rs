// SPDX-License-Identifier: MIT
// Port of pl_mpeg by Dominic Szablewski (MIT): the bit buffer (plm_buffer).

use std::sync::Arc;

use crate::demux::Demux;

/// Where the bytes live: the whole file (pl_mpeg's FIXED_MEM mode) or a growing buffer that a
/// demuxer appends packets to (RING mode).
enum Storage {
    Fixed(Arc<[u8]>),
    Ring(Vec<u8>),
}

/// The demuxer that feeds a ring buffer, and the packet type it wants (pl_mpeg's load callback).
struct Source {
    demux: Demux,
    packet_type: i32,
}

/// A bit reader over MPEG data.
pub(crate) struct Buffer {
    pub(crate) bit_index: usize,
    pub(crate) length: usize,
    total_size: usize,
    discard_read_bytes: bool,
    has_ended: bool,
    storage: Storage,
    source: Option<Box<Source>>,
}

/// A VLC table: (index, value) pairs, walked one bit at a time.
pub(crate) type Vlc = [(i16, i16)];
pub(crate) type VlcUint = [(i16, u16)];

impl Buffer {
    /// A buffer over all of `bytes` (plm_buffer_create_with_memory).
    pub(crate) fn with_memory(bytes: Arc<[u8]>) -> Buffer {
        let length = bytes.len();
        Buffer {
            bit_index: 0,
            length,
            total_size: length,
            discard_read_bytes: false,
            has_ended: false,
            storage: Storage::Fixed(bytes),
            source: None,
        }
    }

    /// A ring buffer filled with the packets of `packet_type` from `demux`
    /// (plm_buffer_create_with_capacity with plm's load callback).
    pub(crate) fn with_demux(demux: Demux, packet_type: i32) -> Buffer {
        Buffer {
            bit_index: 0,
            length: 0,
            total_size: 0,
            discard_read_bytes: true,
            has_ended: false,
            storage: Storage::Ring(Vec::new()),
            source: Some(Box::new(Source { demux, packet_type })),
        }
    }

    /// A ring buffer without a source; data comes only from `write` (used by tests).
    #[cfg(test)]
    pub(crate) fn for_writing() -> Buffer {
        Buffer {
            bit_index: 0,
            length: 0,
            total_size: 0,
            discard_read_bytes: true,
            has_ended: false,
            storage: Storage::Ring(Vec::new()),
            source: None,
        }
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        match &self.storage {
            Storage::Fixed(b) => &b[..self.length],
            Storage::Ring(v) => &v[..self.length],
        }
    }

    pub(crate) fn size(&self) -> usize {
        self.length
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> usize {
        if matches!(self.storage, Storage::Fixed(_)) {
            return 0;
        }
        if self.discard_read_bytes {
            // pl_mpeg shifts all unread data to the start instead of a real ring buffer.
            self.discard_read_bytes_now();
            self.total_size = 0;
        }
        if let Storage::Ring(v) = &mut self.storage {
            v.truncate(self.length);
            v.extend_from_slice(bytes);
        }
        self.length += bytes.len();
        self.has_ended = false;
        bytes.len()
    }

    pub(crate) fn signal_end(&mut self) {
        self.total_size = self.length;
    }

    pub(crate) fn rewind(&mut self) {
        self.seek(0);
    }

    pub(crate) fn seek(&mut self, pos: usize) {
        self.has_ended = false;
        match self.storage {
            Storage::Ring(_) => {
                if pos != 0 {
                    // Seeking to non-0 is forbidden for dynamic-mem buffers.
                    return;
                }
                self.bit_index = 0;
                self.length = 0;
                self.total_size = 0;
                // plm_rewind also rewinds the demuxer that feeds this buffer.
                if let Some(src) = &mut self.source {
                    src.demux.rewind();
                }
            }
            Storage::Fixed(_) => {
                if pos < self.length {
                    self.bit_index = pos << 3;
                }
            }
        }
    }

    pub(crate) fn tell(&self) -> usize {
        self.bit_index >> 3
    }

    pub(crate) fn discard_read_bytes_now(&mut self) {
        let byte_pos = self.bit_index >> 3;
        if byte_pos == self.length {
            self.bit_index = 0;
            self.length = 0;
        } else if byte_pos > 0 {
            if let Storage::Ring(v) = &mut self.storage {
                v.copy_within(byte_pos..self.length, 0);
            }
            self.bit_index -= byte_pos << 3;
            self.length -= byte_pos;
        }
    }

    /// pl_mpeg's plm_read_packets for one stream: demux until a packet of our type was written.
    fn load(&mut self) {
        let Some(mut src) = self.source.take() else {
            return;
        };
        let mut found = false;
        while let Some(packet) = src.demux.decode() {
            if packet.packet_type == src.packet_type {
                self.write(src.demux.packet_data(&packet));
                found = true;
                break;
            }
        }
        if !found && src.demux.has_ended() {
            self.signal_end();
        }
        self.source = Some(src);
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.has_ended
    }

    fn available(&self) -> usize {
        (self.length << 3).saturating_sub(self.bit_index)
    }

    pub(crate) fn has(&mut self, count: usize) -> bool {
        if self.available() >= count {
            return true;
        }
        if self.source.is_some() {
            self.load();
            if self.available() >= count {
                return true;
            }
        }
        if self.total_size != 0 && self.length == self.total_size {
            self.has_ended = true;
        }
        false
    }

    pub(crate) fn read(&mut self, count: usize) -> i32 {
        if !self.has(count) {
            return 0;
        }
        let mut count = count;
        let mut value: i32 = 0;
        let mut bit_index = self.bit_index;
        let bytes = self.bytes();
        while count > 0 {
            let current_byte = i32::from(bytes[bit_index >> 3]);
            let remaining = 8 - (bit_index & 7); // Remaining bits in byte
            let read = remaining.min(count); // Bits in this run
            let shift = remaining - read;
            let mask = 0xff >> (8 - read);
            value = (value << read) | ((current_byte & (mask << shift)) >> shift);
            bit_index += read;
            count -= read;
        }
        self.bit_index = bit_index;
        value
    }

    pub(crate) fn align(&mut self) {
        self.bit_index = ((self.bit_index + 7) >> 3) << 3;
    }

    pub(crate) fn skip(&mut self, count: usize) {
        if self.has(count) {
            self.bit_index += count;
        }
    }

    pub(crate) fn skip_bytes(&mut self, v: u8) -> usize {
        self.align();
        let mut skipped = 0;
        while self.has(8) && self.bytes()[self.bit_index >> 3] == v {
            self.bit_index += 8;
            skipped += 1;
        }
        skipped
    }

    pub(crate) fn next_start_code(&mut self) -> i32 {
        self.align();
        while self.has(5 << 3) {
            let byte_index = self.bit_index >> 3;
            let b = self.bytes();
            if b[byte_index] == 0x00 && b[byte_index + 1] == 0x00 && b[byte_index + 2] == 0x01 {
                let code = i32::from(b[byte_index + 3]);
                self.bit_index = (byte_index + 4) << 3;
                return code;
            }
            self.bit_index += 8;
        }
        -1
    }

    pub(crate) fn find_start_code(&mut self, code: i32) -> i32 {
        loop {
            let current = self.next_start_code();
            if current == code || current == -1 {
                return current;
            }
        }
    }

    pub(crate) fn has_start_code(&mut self, code: i32) -> i32 {
        let previous_bit_index = self.bit_index;
        let previous_discard_read_bytes = self.discard_read_bytes;
        self.discard_read_bytes = false;
        let current = self.find_start_code(code);
        self.bit_index = previous_bit_index;
        self.discard_read_bytes = previous_discard_read_bytes;
        current
    }

    pub(crate) fn peek_non_zero(&mut self, bit_count: usize) -> bool {
        if !self.has(bit_count) {
            return false;
        }
        let val = self.read(bit_count);
        self.bit_index -= bit_count;
        val != 0
    }

    pub(crate) fn read_vlc(&mut self, table: &Vlc) -> i16 {
        let mut state = (0i16, 0i16);
        loop {
            state = table[(i32::from(state.0) + self.read(1)) as usize];
            if state.0 <= 0 {
                return state.1;
            }
        }
    }

    pub(crate) fn read_vlc_uint(&mut self, table: &VlcUint) -> u16 {
        let mut state = (0i16, 0u16);
        loop {
            state = table[(i32::from(state.0) + self.read(1)) as usize];
            if state.0 <= 0 {
                return state.1;
            }
        }
    }

    /// plm_audio_find_frame_sync: scan for an MP2 sync word in the bytes already loaded.
    pub(crate) fn find_frame_sync(&mut self) -> bool {
        let mut i = self.bit_index >> 3;
        let length = self.length;
        while i + 1 < length {
            let b = self.bytes();
            if b[i] == 0xFF && (b[i + 1] & 0xFE) == 0xFC {
                self.bit_index = ((i + 1) << 3) + 3;
                return true;
            }
            i += 1;
        }
        self.bit_index = (i + 1) << 3;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(bytes: &[u8]) -> Buffer {
        Buffer::with_memory(Arc::from(bytes))
    }

    #[test]
    fn reads_bits_msb_first() {
        let mut b = mem(&[0b1011_0010, 0xFF, 0x0F]);
        assert_eq!(b.read(1), 1);
        assert_eq!(b.read(3), 0b011);
        assert_eq!(b.read(6), 0b00_1011);
        assert_eq!(b.read(10), 0b11_1111_0000);
        assert_eq!(b.read(4), 0xF);
        // Past the end: 0, and the buffer reports the end.
        assert_eq!(b.read(1), 0);
        assert!(b.has_ended());
    }

    #[test]
    fn align_skip_and_peek() {
        let mut b = mem(&[0x80, 0x00, 0x00, 0x01, 0x00]);
        b.read(1);
        b.align();
        assert_eq!(b.tell(), 1);
        assert!(!b.peek_non_zero(16));
        assert_eq!(b.tell(), 1);
        b.skip(16);
        assert!(b.peek_non_zero(8));
        assert_eq!(b.read(8), 1);
    }

    #[test]
    fn start_codes() {
        let data = [
            0xFF, 0x00, 0x00, 0x01, 0xB3, 0x12, 0x00, 0x00, 0x01, 0x00, 0, 0, 0, 0,
        ];
        let mut b = mem(&data);
        assert_eq!(b.has_start_code(0x00), 0x00);
        assert_eq!(b.tell(), 0);
        assert_eq!(b.next_start_code(), 0xB3);
        assert_eq!(b.read(8), 0x12);
        assert_eq!(b.find_start_code(0x00), 0x00);
        assert_eq!(b.find_start_code(0x00), -1);
    }

    #[test]
    fn skip_bytes_counts() {
        let mut b = mem(&[0xFF, 0xFF, 0xFF, 0x42]);
        assert_eq!(b.skip_bytes(0xFF), 3);
        assert_eq!(b.read(8), 0x42);
    }

    #[test]
    fn ring_buffer_appends_and_discards() {
        let mut b = Buffer::for_writing();
        b.write(&[0xAB, 0xCD]);
        assert_eq!(b.read(8), 0xAB);
        b.write(&[0xEF]);
        // The read byte was discarded on write.
        assert_eq!(b.length, 2);
        assert_eq!(b.read(16), 0xCDEF);
        assert!(!b.has(1));
    }

    #[test]
    fn vlc_tables() {
        use crate::video_tables::{
            DCT_COEFF, DCT_SIZE_LUMINANCE, MACROBLOCK_ADDRESS_INCREMENT, MOTION,
        };
        // Address increment: "1" -> 1, "011" -> 2, "0000 0001 000" -> 35 (escape).
        let mut b = mem(&[0b1011_0000, 0b0001_0000, 0]);
        assert_eq!(b.read_vlc(&MACROBLOCK_ADDRESS_INCREMENT), 1);
        assert_eq!(b.read_vlc(&MACROBLOCK_ADDRESS_INCREMENT), 2);
        assert_eq!(b.read_vlc(&MACROBLOCK_ADDRESS_INCREMENT), 35);
        // Motion: "1" -> 0, "011" -> -1, "0010" -> 2.
        let mut b = mem(&[0b1011_0010, 0]);
        assert_eq!(b.read_vlc(&MOTION), 0);
        assert_eq!(b.read_vlc(&MOTION), -1);
        assert_eq!(b.read_vlc(&MOTION), 2);
        // DCT size (luma): "100" -> 0, "00" -> 1, "111110" -> 7.
        let mut b = mem(&[0b1000_0111, 0b1100_0000]);
        assert_eq!(b.read_vlc(&DCT_SIZE_LUMINANCE), 0);
        assert_eq!(b.read_vlc(&DCT_SIZE_LUMINANCE), 1);
        assert_eq!(b.read_vlc(&DCT_SIZE_LUMINANCE), 7);
        // DCT coeff: "1" -> run 0 level 1, "011" -> run 1 level 1, "000001" -> escape.
        let mut b = mem(&[0b1011_0000, 0b0100_0000]);
        assert_eq!(b.read_vlc_uint(&DCT_COEFF), 0x0001);
        assert_eq!(b.read_vlc_uint(&DCT_COEFF), 0x0101);
        assert_eq!(b.read_vlc_uint(&DCT_COEFF), 0xffff);
    }
}
