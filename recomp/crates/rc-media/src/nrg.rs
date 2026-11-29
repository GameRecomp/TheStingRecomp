// SPDX-License-Identifier: MIT
//! Nero images (`.nrg`): the tracks' data as they were written, then chunks (`CUEX`, `DAOX`,
//! `ETN2`, …) that a footer points to (`NER5` with a 64-bit offset, `NERO` with a 32-bit one).
//! The `DAOX` chunk gives each track's sector size and where it starts and ends in the file.
//!
//! [`Nrg`] shows such an image as a raw CD image (2352-byte sectors), so the readers for raw
//! images take it as they are: a data track's 2048-byte sectors get the MODE1 sync pattern and
//! header (its error codes zero, which nothing here checks), and the audio tracks' 2352-byte
//! sectors are as they are. The image starts with the first track's first sector; what lies
//! between two tracks in the file (a gap written as audio sectors) stays where it is.

use crate::{format_err, ReadSeek, Result};
use std::io::{self, Read, Seek, SeekFrom};

const RAW: u64 = 2352;
const SYNC: [u8; 12] = [
    0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0,
];

/// One track of a Nero image: its sector size and where its sectors are in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Track {
    pub number: u8,
    pub sector: u64,
    pub start: u64,
    pub end: u64,
}

/// The tracks of a Nero image, or `None` if `r` is not one.
pub fn tracks(r: &mut dyn ReadSeek) -> Option<Vec<Track>> {
    let len = r.seek(SeekFrom::End(0)).ok()?;
    if len < 12 {
        return None;
    }
    let mut foot = [0u8; 12];
    r.seek(SeekFrom::Start(len - 12)).ok()?;
    r.read_exact(&mut foot).ok()?;
    // "NER5" and a 64-bit offset in the last 12 bytes, or "NERO" and a 32-bit one in the last 8.
    let chunks = if &foot[..4] == b"NER5" {
        u64::from_be_bytes(foot[4..12].try_into().ok()?)
    } else if &foot[4..8] == b"NERO" {
        u64::from(u32::from_be_bytes(foot[8..12].try_into().ok()?))
    } else {
        return None;
    };
    if chunks >= len {
        return None;
    }
    let mut data = vec![0u8; (len - chunks) as usize];
    r.seek(SeekFrom::Start(chunks)).ok()?;
    r.read_exact(&mut data).ok()?;
    let mut at = 0usize;
    while at + 8 <= data.len() {
        let tag = &data[at..at + 4];
        let n = u32::from_be_bytes(data[at + 4..at + 8].try_into().ok()?) as usize;
        let body = data.get(at + 8..at + 8 + n)?;
        if tag == b"DAOX" {
            return daox(body);
        }
        if tag == b"END!" {
            break;
        }
        at += 8 + n;
    }
    None
}

/// `DAOX`: 22 bytes of header (the last two the first and last track), then 42 bytes a track
/// (ISRC, sector size, mode, two unused, then the pregap's, the start's and the end's offset).
fn daox(c: &[u8]) -> Option<Vec<Track>> {
    let (first, last) = (*c.get(20)?, *c.get(21)?);
    let mut out = Vec::new();
    for (k, n) in (first..=last).enumerate() {
        let t = c.get(22 + 42 * k..22 + 42 * (k + 1))?;
        let sector = u64::from(u16::from_be_bytes([t[12], t[13]]));
        let start = u64::from_be_bytes(t[26..34].try_into().ok()?);
        let end = u64::from_be_bytes(t[34..42].try_into().ok()?);
        if sector == 0 || end < start {
            return None;
        }
        out.push(Track {
            number: n,
            sector,
            start,
            end,
        });
    }
    (!out.is_empty()).then_some(out)
}

/// A piece of the raw image: `count` sectors from `at` in the file, each `sector` bytes there.
#[derive(Debug, Clone, Copy)]
struct Piece {
    first: u64,
    count: u64,
    at: u64,
    sector: u64,
}

/// A Nero image as a raw CD image of 2352-byte sectors.
pub struct Nrg<R> {
    inner: R,
    pieces: Vec<Piece>,
    len: u64,
    pos: u64,
}

impl<R: ReadSeek> Nrg<R> {
    /// The raw image of a Nero image (`tracks` as [`tracks`] read them).
    pub fn new(inner: R, tracks: &[Track]) -> Result<Self> {
        let mut pieces = Vec::new();
        let mut next = 0u64;
        let mut file_at = tracks.first().map_or(0, |t| t.start);
        for t in tracks {
            // What lies between the previous track's end and this one's start (a gap written
            // as audio sectors) is kept.
            if t.start > file_at && t.sector == RAW {
                let n = (t.start - file_at) / RAW;
                pieces.push(Piece {
                    first: next,
                    count: n,
                    at: file_at,
                    sector: RAW,
                });
                next += n;
            }
            if t.sector != RAW && t.sector != 2048 {
                return format_err(format!(
                    "nrg: track {} has {}-byte sectors",
                    t.number, t.sector
                ));
            }
            let n = (t.end - t.start) / t.sector;
            pieces.push(Piece {
                first: next,
                count: n,
                at: t.start,
                sector: t.sector,
            });
            next += n;
            file_at = t.end;
        }
        Ok(Nrg {
            inner,
            pieces,
            len: next * RAW,
            pos: 0,
        })
    }

    /// The audio tracks in the raw image's sectors: track number, first sector, sectors.
    pub fn audio_tracks(&self, tracks: &[Track]) -> Vec<(u8, u64, u64)> {
        tracks
            .iter()
            .filter(|t| t.sector == RAW)
            .filter_map(|t| {
                let p = self
                    .pieces
                    .iter()
                    .find(|p| p.at == t.start && p.sector == RAW)?;
                Some((t.number, p.first, p.count))
            })
            .collect()
    }

    /// Raw sector `n` into `out`.
    fn sector(&mut self, n: u64, out: &mut [u8; RAW as usize]) -> io::Result<()> {
        let Some(p) = self
            .pieces
            .iter()
            .find(|p| n >= p.first && n < p.first + p.count)
            .copied()
        else {
            out.fill(0);
            return Ok(());
        };
        let k = n - p.first;
        self.inner.seek(SeekFrom::Start(p.at + k * p.sector))?;
        if p.sector == RAW {
            return self.inner.read_exact(out);
        }
        // MODE1: sync, the address as minutes, seconds and frames (BCD, 150 frames in), mode 1.
        out.fill(0);
        out[..12].copy_from_slice(&SYNC);
        let lba = n + 150;
        let bcd = |v: u64| (((v / 10) << 4) | (v % 10)) as u8;
        out[12] = bcd(lba / 4500);
        out[13] = bcd(lba / 75 % 60);
        out[14] = bcd(lba % 75);
        out[15] = 1;
        self.inner.read_exact(&mut out[16..16 + 2048])
    }
}

impl<R: ReadSeek> Read for Nrg<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let n = self.pos / RAW;
        let off = (self.pos % RAW) as usize;
        let mut s = [0u8; RAW as usize];
        self.sector(n, &mut s)?;
        let take = buf.len().min(RAW as usize - off);
        buf[..take].copy_from_slice(&s[off..off + take]);
        self.pos += take as u64;
        Ok(take)
    }
}

impl<R: ReadSeek> Seek for Nrg<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let new = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos =
            new.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        Ok(self.pos)
    }
}

/// `r` as a raw CD image if it is a Nero image, else as it is.
pub fn as_raw(mut r: Box<dyn ReadSeek>) -> Result<Box<dyn ReadSeek>> {
    let t = tracks(&mut *r);
    r.seek(SeekFrom::Start(0))?;
    Ok(match t {
        Some(t) => Box::new(Nrg::new(r, &t)?),
        None => r,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Nero image: a data track of two 2048-byte sectors, a gap of one audio sector, an audio
    /// track of one sector, the DAOX chunk and a NER5 footer.
    fn image() -> Vec<u8> {
        let mut d = Vec::new();
        d.extend(vec![1u8; 2048]);
        d.extend(vec![2u8; 2048]);
        d.extend(vec![0u8; 2352]);
        d.extend(vec![3u8; 2352]);
        let chunks = d.len() as u64;
        let mut daox = vec![0u8; 22];
        daox[20] = 1;
        daox[21] = 2;
        for (sector, start, end) in [
            (2048u16, 0u64, 4096u64),
            (2352, 4096 + 2352, 4096 + 2 * 2352),
        ] {
            let mut t = vec![0u8; 18];
            t[12..14].copy_from_slice(&sector.to_be_bytes());
            t.extend(start.to_be_bytes());
            t.extend(start.to_be_bytes());
            t.extend(end.to_be_bytes());
            daox.extend(t);
        }
        d.extend(b"DAOX");
        d.extend((daox.len() as u32).to_be_bytes());
        d.extend(daox);
        d.extend(b"END!\0\0\0\0");
        d.extend(b"NER5");
        d.extend(chunks.to_be_bytes());
        d
    }

    #[test]
    fn a_nero_image_reads_as_a_raw_one() {
        let mut r = io::Cursor::new(image());
        let t = tracks(&mut r).expect("a Nero image");
        assert_eq!(t.len(), 2);
        assert_eq!((t[1].sector, t[1].start), (2352, 4096 + 2352));
        let mut raw = Nrg::new(r, &t).unwrap();
        let mut all = Vec::new();
        raw.read_to_end(&mut all).unwrap();
        assert_eq!(all.len(), 4 * 2352);
        assert_eq!(&all[..12], &SYNC);
        assert_eq!(all[15], 1);
        assert_eq!(&all[16..20], &[1, 1, 1, 1]);
        assert_eq!(all[2352 + 16], 2);
        assert!(all[2 * 2352..3 * 2352].iter().all(|&b| b == 0), "the gap");
        assert!(all[3 * 2352..].iter().all(|&b| b == 3), "the audio track");
        assert!(tracks(&mut io::Cursor::new(vec![0u8; 100])).is_none());
    }
}
