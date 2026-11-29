// SPDX-License-Identifier: MIT
//! Cue sheets of mixed-mode CD images (a data track and audio tracks), and the audio tracks' PCM
//! taken from a raw image.
//!
//! A cue sheet names the image file(s) and, per track, its mode and indexes in `MM:SS:FF`
//! (75 frames a second, one frame = one 2352-byte sector). `INDEX 01` is where a track's
//! sound starts; `INDEX 00` marks a pregap that is in the file, `PREGAP` one that is not. A
//! track's length as a drive reports it (its table of contents) runs from its `INDEX 01` to the
//! next track's `INDEX 01`, the next track's pregap included.

use crate::{format_err, Result};

/// Frames (sectors) per second.
pub const FRAMES_PER_SECOND: u32 = 75;
/// Bytes of a raw sector: 1/75 s of 44.1 kHz 16-bit stereo for audio.
pub const SECTOR: u64 = 2352;
/// The lead-in a drive adds before the first track (two seconds): MSF 00:02:00 is LBA 0.
pub const LEAD_IN: u32 = 150;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueTrack {
    pub number: u32,
    /// `AUDIO`, `MODE1/2352`, `MODE2/2352`, ...
    pub mode: String,
    /// The `FILE` the track is in.
    pub file: String,
    /// `INDEX 00`, frames into the file.
    pub index0: Option<u32>,
    /// `INDEX 01`, frames into the file.
    pub index1: u32,
    /// `PREGAP`: frames of silence the file does not hold.
    pub pregap: u32,
}

impl CueTrack {
    pub fn is_audio(&self) -> bool {
        self.mode.eq_ignore_ascii_case("AUDIO")
    }
}

/// One audio track as the manifest pins it and the runtime plays it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioTrack {
    pub track: u32,
    /// The first sector (`INDEX 01`) in the image file.
    pub start: u64,
    /// Sectors up to the next track's `INDEX 01` (or the end of the file).
    pub sectors: u64,
    /// The track's start on the disc (table of contents), without the lead-in.
    pub lba: u32,
}

fn msf(s: &str) -> Result<u32> {
    let p: Vec<&str> = s.split(':').collect();
    let [m, s, f] = p.as_slice() else {
        return format_err(format!("cue: bad time {s:?}"));
    };
    let n = |x: &str| {
        x.parse::<u32>()
            .map_err(|_| crate::Error::Format(format!("cue: bad time {x:?}")))
    };
    Ok((n(m)? * 60 + n(s)?) * FRAMES_PER_SECOND + n(f)?)
}

/// The tracks of a cue sheet.
pub fn parse(text: &str) -> Result<Vec<CueTrack>> {
    let mut tracks: Vec<CueTrack> = Vec::new();
    let mut file = String::new();
    for line in text.lines() {
        let line = line.trim();
        let mut words = line.split_whitespace();
        match words.next().map(str::to_ascii_uppercase).as_deref() {
            Some("FILE") => {
                let rest = line[4..].trim();
                file = match rest.strip_prefix('"') {
                    Some(r) => r.split('"').next().unwrap_or("").to_string(),
                    None => rest.split_whitespace().next().unwrap_or("").to_string(),
                };
            }
            Some("TRACK") => {
                let number = words
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or_else(|| crate::Error::Format(format!("cue: {line}")))?;
                let mode = words.next().unwrap_or("").to_string();
                tracks.push(CueTrack {
                    number,
                    mode,
                    file: file.clone(),
                    index0: None,
                    index1: 0,
                    pregap: 0,
                });
            }
            Some("INDEX") => {
                let Some(t) = tracks.last_mut() else {
                    return format_err("cue: INDEX before TRACK");
                };
                let n: u32 = words.next().and_then(|n| n.parse().ok()).unwrap_or(99);
                let at = msf(words.next().unwrap_or(""))?;
                match n {
                    0 => t.index0 = Some(at),
                    1 => t.index1 = at,
                    _ => {}
                }
            }
            Some("PREGAP") => {
                let Some(t) = tracks.last_mut() else {
                    return format_err("cue: PREGAP before TRACK");
                };
                t.pregap = msf(words.next().unwrap_or(""))?;
            }
            _ => {}
        }
    }
    if tracks.is_empty() {
        return format_err("cue: no tracks");
    }
    Ok(tracks)
}

/// The audio tracks of a cue sheet whose tracks are all in one image file of `file_size` bytes,
/// with their places in the file and on the disc.
pub fn audio_tracks(tracks: &[CueTrack], file_size: u64) -> Result<Vec<AudioTrack>> {
    if tracks.iter().any(|t| t.file != tracks[0].file) {
        return format_err("cue: the tracks are in several files");
    }
    let file_sectors = file_size / SECTOR;
    let mut out = Vec::new();
    // The disc position: a file's frames plus the pregaps the file lacks so far.
    let mut missing = 0u32;
    for (i, t) in tracks.iter().enumerate() {
        missing += t.pregap;
        let next = tracks
            .get(i + 1)
            .map(|n| u64::from(n.index1))
            .unwrap_or(file_sectors);
        if !t.is_audio() {
            continue;
        }
        if next < u64::from(t.index1) || next > file_sectors {
            return format_err(format!("cue: track {} lies outside the image", t.number));
        }
        out.push(AudioTrack {
            track: t.number,
            start: u64::from(t.index1),
            sectors: next - u64::from(t.index1),
            lba: t.index1 + missing,
        });
    }
    Ok(out)
}

/// The audio tracks of a raw image without a cue sheet, worked out from the image itself: the
/// data track ends where the sectors stop starting with the MODE1 sync pattern; a track starts
/// after a run of digital silence (a pregap) of at least `min_gap` sectors; a piece shorter than
/// two seconds (the data track's postgap) joins the track after it. A track that begins with
/// silence of its own starts that much later than on the disc (harmless for playing it).
pub fn guess_audio_tracks(r: &mut dyn crate::ReadSeek, min_gap: u64) -> Result<Vec<AudioTrack>> {
    use std::io::SeekFrom;
    const SYNC: [u8; 12] = [
        0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0,
    ];
    let total = r.seek(SeekFrom::End(0))? / SECTOR;
    r.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; SECTOR as usize];
    let mut starts: Vec<u64> = Vec::new();
    let mut audio = false;
    let mut silent = 0u64;
    for i in 0..total {
        r.read_exact(&mut buf)?;
        if !audio {
            if buf[..12] == SYNC {
                continue;
            }
            audio = true;
            starts.push(i);
            continue;
        }
        if buf.iter().all(|&b| b == 0) {
            silent += 1;
        } else {
            if silent >= min_gap {
                starts.push(i);
            }
            silent = 0;
        }
    }
    if starts.is_empty() {
        return format_err("no audio tracks: the image is all data");
    }
    let mut spans: Vec<(u64, u64)> = starts.windows(2).map(|w| (w[0], w[1] - w[0])).collect();
    let last = *starts.last().expect("one");
    spans.push((last, total - last));
    // Short pieces (under two seconds) join the next track.
    let mut merged: Vec<(u64, u64)> = Vec::new();
    let mut carry: Option<u64> = None;
    for (s, n) in spans {
        let s0 = carry.take().unwrap_or(s);
        if n < 150 {
            carry = Some(s0);
            continue;
        }
        merged.push((s, n + (s - s0)));
    }
    Ok(merged
        .into_iter()
        .enumerate()
        .map(|(k, (s, n))| AudioTrack {
            track: k as u32 + 2,
            start: s,
            sectors: n,
            lba: s as u32,
        })
        .collect())
}

/// A WAV header for `sectors` raw audio sectors (44.1 kHz, 16-bit, stereo, little-endian).
pub fn wav_header(sectors: u64) -> [u8; 44] {
    let data = (sectors * SECTOR) as u32;
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&(36 + data).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&2u16.to_le_bytes()); // stereo
    h[24..28].copy_from_slice(&44_100u32.to_le_bytes());
    h[28..32].copy_from_slice(&(44_100u32 * 4).to_le_bytes());
    h[32..34].copy_from_slice(&4u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of the German cover CD's sheet: one file, a pregap not in it before track 2,
    /// pregaps in it before the others.
    const SHEET: &str = "FILE \"x.BIN\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    PREGAP 00:02:00\n    INDEX 01 57:51:18\n  TRACK 03 AUDIO\n    INDEX 00 59:44:38\n    INDEX 01 59:46:38\n";

    #[test]
    fn the_sheet_parses() {
        let t = parse(SHEET).unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(t[0].mode, "MODE1/2352");
        assert_eq!(t[1].pregap, 150);
        assert_eq!(t[1].index1, (57 * 60 + 51) * 75 + 18);
        assert_eq!(t[2].index0, Some((59 * 60 + 44) * 75 + 38));
        assert_eq!(t[2].file, "x.BIN");
    }

    #[test]
    fn tracks_in_the_file_and_on_the_disc() {
        let t = parse(SHEET).unwrap();
        let t2 = u64::from(t[1].index1);
        let t3 = u64::from(t[2].index1);
        let size = (t3 + 1000) * SECTOR;
        let a = audio_tracks(&t, size).unwrap();
        assert_eq!(
            a,
            [
                AudioTrack {
                    track: 2,
                    start: t2,
                    sectors: t3 - t2,
                    lba: t2 as u32 + 150
                },
                AudioTrack {
                    track: 3,
                    start: t3,
                    sectors: 1000,
                    lba: t3 as u32 + 150
                },
            ]
        );
        assert!(audio_tracks(&t, t2 * SECTOR).is_err());
    }

    #[test]
    fn tracks_from_silences() {
        let sector = |b: u8, sync: bool| {
            let mut s = vec![b; SECTOR as usize];
            if sync {
                s[..12].copy_from_slice(&[
                    0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0,
                ]);
            }
            s
        };
        let mut img = Vec::new();
        for _ in 0..10 {
            img.extend(sector(7, true)); // data
        }
        for _ in 0..20 {
            img.extend(sector(1, false)); // a postgap, too short for a track
        }
        for _ in 0..200 {
            img.extend(sector(3, false)); // track 2
        }
        for _ in 0..80 {
            img.extend(sector(0, false)); // a pregap
        }
        for _ in 0..300 {
            img.extend(sector(5, false)); // track 3
        }
        let t = guess_audio_tracks(&mut std::io::Cursor::new(img), 60).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].track, t[0].start, t[0].sectors), (2, 30, 280));
        assert_eq!((t[1].track, t[1].start, t[1].sectors), (3, 310, 300));
    }

    #[test]
    fn the_wav_header_says_cd_audio() {
        let h = wav_header(75);
        assert_eq!(&h[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(h[40..44].try_into().unwrap()), 75 * 2352);
        assert_eq!(u32::from_le_bytes(h[24..28].try_into().unwrap()), 44_100);
    }
}
