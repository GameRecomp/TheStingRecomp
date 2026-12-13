// SPDX-License-Identifier: MIT
//! MCI's CD audio device (`cdaudio`), on the audio tracks `recomp extract` took out of the CD
//! image: `<cd>/tracks/NN.wav` and their table of contents `<cd>/tracks/toc.txt` (a line a track:
//! number, start LBA, sectors). The game plays its music track by track from it.
//!
//! Commands: open, close, set (time format: milliseconds, MSF, TMSF), status (length, position,
//! number of tracks, mode, media present, current track, ready, time format, track type),
//! play (from, to, notify), stop, pause, resume, seek. A play with MCI_NOTIFY posts
//! `MM_MCINOTIFY` to the callback window when it ends (successful) or is replaced (superseded).

use crate::mixer;
use rc_runtime::mem::Mem;
use rc_runtime::{host, vfs};
use std::sync::{Arc, Mutex};

const MCI_OPEN: u32 = 0x0803;
const MCI_CLOSE: u32 = 0x0804;
const MCI_PLAY: u32 = 0x0806;
const MCI_SEEK: u32 = 0x0807;
const MCI_STOP: u32 = 0x0808;
const MCI_PAUSE: u32 = 0x0809;
const MCI_INFO: u32 = 0x080a;
const MCI_GETDEVCAPS: u32 = 0x080b;
const MCI_SET: u32 = 0x080d;
const MCI_STATUS: u32 = 0x0814;
const MCI_RESUME: u32 = 0x0855;

const MCI_NOTIFY: u32 = 0x1;
const MCI_FROM: u32 = 0x4;
const MCI_TO: u32 = 0x8;
const MCI_TRACK: u32 = 0x10;
const MCI_STATUS_ITEM: u32 = 0x100;
const MCI_SET_TIME_FORMAT: u32 = 0x400;
const MCI_SEEK_TO_START: u32 = 0x100;
const MCI_SEEK_TO_END: u32 = 0x200;
const MCI_OPEN_TYPE: u32 = 0x2000;
const MCI_OPEN_TYPE_ID: u32 = 0x1000;

const MCI_FORMAT_MILLISECONDS: u32 = 0;
const MCI_FORMAT_MSF: u32 = 2;
const MCI_FORMAT_TMSF: u32 = 10;

const MCI_MODE_STOP: u32 = 525;
const MCI_MODE_PLAY: u32 = 526;
const MCI_MODE_PAUSE: u32 = 529;

const MM_MCINOTIFY: u32 = 0x3b9;
const NOTIFY_SUCCESSFUL: u32 = 1;
const NOTIFY_SUPERSEDED: u32 = 2;
const NOTIFY_ABORTED: u32 = 4;

const MCIERR_DEVICE_NOT_INSTALLED: u32 = 306;
const MCIERR_INVALID_DEVICE_ID: u32 = 257;
const MCIERR_OUTOFRANGE: u32 = 265;
const MCIERR_UNSUPPORTED_FUNCTION: u32 = 274;

const DEVICE: u32 = 1;
const VOICE: u32 = 0xd600_0000;
/// Sectors (frames) a second.
const FPS: u32 = 75;

#[derive(Clone, Copy)]
struct Track {
    number: u32,
    lba: u32,
    sectors: u32,
}

#[derive(Default)]
struct Cd {
    open: bool,
    tracks: Vec<Track>,
    format: u32,
    /// Playing: the range in absolute sectors (LBA) and where the current voice's track is.
    playing: Option<(u32, u32)>,
    paused_at: Option<u32>,
    /// The track playing and the LBA its voice started at.
    voice: Option<(u32, u32)>,
    /// Where the head is when stopped.
    position: u32,
    notify: Option<u32>,
}

static CD: Mutex<Option<Cd>> = Mutex::new(None);

fn tracks() -> Vec<Track> {
    let Some(dir) = vfs::get().cd_dir else {
        return Vec::new();
    };
    let text = host::read_to_string(&dir.join("tracks").join("toc.txt")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let v: Vec<u32> = l
                .split_whitespace()
                .filter_map(|x| x.parse().ok())
                .collect();
            (v.len() == 3).then(|| Track {
                number: v[0],
                lba: v[1],
                sectors: v[2],
            })
        })
        .collect()
}

/// The disc's first track (data) and its audio tracks: track 1 ends where the first audio one
/// begins less its two-second pregap.
fn all_tracks(audio: &[Track]) -> Vec<Track> {
    let mut v = Vec::new();
    if let Some(first) = audio.first() {
        if first.number > 1 {
            v.push(Track {
                number: 1,
                lba: 0,
                sectors: first.lba.saturating_sub(150),
            });
        }
    }
    v.extend_from_slice(audio);
    v
}

fn to_lba(cd: &Cd, v: u32) -> u32 {
    match cd.format {
        MCI_FORMAT_TMSF => {
            let (t, mi, s, f) = (v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff, v >> 24);
            let start = cd
                .tracks
                .iter()
                .find(|x| x.number == t)
                .map_or(0, |x| x.lba);
            start + (mi * 60 + s) * FPS + f
        }
        MCI_FORMAT_MSF => {
            let (mi, s, f) = (v & 0xff, (v >> 8) & 0xff, (v >> 16) & 0xff);
            ((mi * 60 + s) * FPS + f).saturating_sub(150)
        }
        _ => v * FPS / 1000,
    }
}

fn from_lba(cd: &Cd, lba: u32) -> u32 {
    match cd.format {
        MCI_FORMAT_TMSF => {
            let t = cd
                .tracks
                .iter()
                .rev()
                .find(|x| x.lba <= lba)
                .copied()
                .unwrap_or(Track {
                    number: 1,
                    lba: 0,
                    sectors: 0,
                });
            let r = lba - t.lba;
            t.number | ((r / FPS / 60) << 8) | (((r / FPS) % 60) << 16) | ((r % FPS) << 24)
        }
        MCI_FORMAT_MSF => {
            let a = lba + 150;
            (a / FPS / 60) | (((a / FPS) % 60) << 8) | ((a % FPS) << 16)
        }
        _ => lba * 1000 / FPS,
    }
}

/// A length in the time format (TMSF lengths are MSF).
fn length_out(cd: &Cd, sectors: u32) -> u32 {
    match cd.format {
        MCI_FORMAT_TMSF | MCI_FORMAT_MSF => {
            (sectors / FPS / 60) | (((sectors / FPS) % 60) << 8) | ((sectors % FPS) << 16)
        }
        _ => sectors * 1000 / FPS,
    }
}

fn track_pcm(number: u32) -> Option<Arc<mixer::Pcm>> {
    let path = format!("{}:\\tracks\\{number:02}.wav", vfs::CD_DRIVE);
    let data = host::read(&vfs::host_path(&path)?).ok()?;
    mixer::decode_wav(&data).map(Arc::new)
}

/// Start the voice for the part of the range in the track that holds `lba`.
fn start_voice(cd: &mut Cd, lba: u32) -> bool {
    let Some(t) = cd
        .tracks
        .iter()
        .find(|t| t.lba <= lba && lba < t.lba + t.sectors)
        .copied()
    else {
        return false;
    };
    let Some(pcm) = track_pcm(t.number) else {
        return false;
    };
    let volume = crate::winmm::volume(2) * crate::winmm::volume(0);
    mixer::play(VOICE, pcm, 0, 1, volume, 0.0);
    // 588 frames of 44.1 kHz stereo a sector.
    mixer::seek(VOICE, f64::from((lba - t.lba) * 588));
    cd.voice = Some((t.number, t.lba));
    true
}

/// Where the head is now.
fn position(cd: &Cd) -> u32 {
    if let Some(p) = cd.paused_at {
        return p;
    }
    match (cd.playing, cd.voice) {
        (Some(_), Some((_, base))) => base + (mixer::position(VOICE).unwrap_or(0.0) / 588.0) as u32,
        _ => cd.position,
    }
}

fn notify(m: Mem, hwnd: u32, code: u32) {
    let _ = m;
    if hwnd != 0 {
        crate::user32::post(crate::user32::Msg {
            hwnd,
            msg: MM_MCINOTIFY,
            wparam: code,
            lparam: DEVICE,
        });
    }
}

/// Advance the playback: the next track of the range when one ends, the notification at the
/// end (called at the yield points and by every command).
pub fn pump(m: Mem) {
    let mut g = CD.lock().expect("cd");
    let Some(cd) = g.as_mut() else {
        return;
    };
    let Some((_, to)) = cd.playing else {
        return;
    };
    if (cd.paused_at.is_some() || mixer::playing(VOICE)) && position(cd) < to {
        return;
    }
    // This track is done (or the range's end reached).
    let next = cd
        .voice
        .and_then(|(n, _)| cd.tracks.iter().find(|t| t.number == n + 1).copied());
    mixer::stop(VOICE);
    if let Some(t) = next.filter(|t| t.lba < to) {
        if start_voice(cd, t.lba) {
            return;
        }
    }
    cd.position = to;
    cd.playing = None;
    cd.voice = None;
    if let Some(h) = cd.notify.take() {
        notify(m, h, NOTIFY_SUCCESSFUL);
    }
}

/// `mciSendCommandA(device, message, flags, params)`: the CD audio device; other devices are not
/// installed.
pub fn command(m: Mem, dev: u32, msg: u32, flags: u32, p: u32) -> u32 {
    pump(m);
    if msg == MCI_OPEN {
        let ty = m.ld32(p + 8);
        let is_cd = if flags & MCI_OPEN_TYPE_ID != 0 {
            ty & 0xffff == 516
        } else if flags & MCI_OPEN_TYPE != 0 && ty > 0xffff {
            m.cstr(ty, 64).eq_ignore_ascii_case(b"cdaudio")
        } else {
            false
        };
        let audio = tracks();
        if !is_cd || audio.is_empty() {
            return MCIERR_DEVICE_NOT_INSTALLED;
        }
        *CD.lock().expect("cd") = Some(Cd {
            open: true,
            tracks: all_tracks(&audio),
            format: MCI_FORMAT_MSF,
            ..Cd::default()
        });
        m.st32(p + 4, DEVICE);
        return 0;
    }
    if dev != DEVICE {
        return MCIERR_INVALID_DEVICE_ID;
    }
    let mut g = CD.lock().expect("cd");
    let Some(cd) = g.as_mut().filter(|c| c.open) else {
        return MCIERR_INVALID_DEVICE_ID;
    };
    let callback = if p != 0 { m.ld32(p) } else { 0 };
    let end = cd.tracks.last().map_or(0, |t| t.lba + t.sectors);
    let r = match msg {
        MCI_CLOSE => {
            mixer::stop(VOICE);
            if let Some(h) = cd.notify.take() {
                notify(m, h, NOTIFY_ABORTED);
            }
            *g = None;
            return 0;
        }
        MCI_SET => {
            if flags & MCI_SET_TIME_FORMAT != 0 {
                let f = m.ld32(p + 4);
                if !matches!(
                    f,
                    MCI_FORMAT_MILLISECONDS | MCI_FORMAT_MSF | MCI_FORMAT_TMSF
                ) {
                    return MCIERR_OUTOFRANGE;
                }
                cd.format = f;
            }
            0
        }
        MCI_STATUS if flags & MCI_STATUS_ITEM != 0 => {
            let (item, track) = (m.ld32(p + 8), m.ld32(p + 12));
            let t = cd.tracks.iter().find(|x| x.number == track).copied();
            let v = match item {
                1 => match (flags & MCI_TRACK != 0, t) {
                    (true, Some(t)) => length_out(cd, t.sectors),
                    (true, None) => return MCIERR_OUTOFRANGE,
                    _ => length_out(cd, end),
                },
                2 => match (flags & MCI_TRACK != 0, t) {
                    (true, Some(t)) => from_lba(cd, t.lba),
                    _ => from_lba(cd, position(cd)),
                },
                3 => cd.tracks.len() as u32,
                4 => {
                    if cd.paused_at.is_some() {
                        MCI_MODE_PAUSE
                    } else if cd.playing.is_some() {
                        MCI_MODE_PLAY
                    } else {
                        MCI_MODE_STOP
                    }
                }
                5 | 7 => 1, // media present, ready
                6 => cd.format,
                8 => {
                    let pos = position(cd);
                    cd.tracks
                        .iter()
                        .rev()
                        .find(|x| x.lba <= pos)
                        .map_or(1, |x| x.number)
                }
                0x4001 => {
                    // MCI_CDA_STATUS_TYPE_TRACK: audio 1088, other 1089
                    if t.is_some_and(|t| t.number > 1) {
                        1088
                    } else {
                        1089
                    }
                }
                _ => return MCIERR_UNSUPPORTED_FUNCTION,
            };
            m.st32(p + 4, v);
            0
        }
        MCI_PLAY => {
            let from = if flags & MCI_FROM != 0 {
                to_lba(cd, m.ld32(p + 4))
            } else {
                position(cd)
            };
            let to = if flags & MCI_TO != 0 {
                to_lba(cd, m.ld32(p + 8))
            } else {
                end
            };
            if let Some(h) = cd.notify.take() {
                notify(m, h, NOTIFY_SUPERSEDED);
            }
            mixer::stop(VOICE);
            cd.paused_at = None;
            if from >= to || !start_voice(cd, from) {
                cd.position = from;
                return MCIERR_OUTOFRANGE;
            }
            cd.playing = Some((from, to));
            if flags & MCI_NOTIFY != 0 {
                cd.notify = Some(callback);
            }
            0
        }
        MCI_STOP | MCI_PAUSE if msg == MCI_PAUSE && cd.playing.is_some() => {
            cd.paused_at = Some(position(cd));
            mixer::stop(VOICE);
            0
        }
        MCI_STOP | MCI_PAUSE => {
            cd.position = position(cd);
            mixer::stop(VOICE);
            cd.playing = None;
            cd.paused_at = None;
            if let Some(h) = cd.notify.take() {
                notify(m, h, NOTIFY_ABORTED);
            }
            0
        }
        MCI_RESUME => {
            if let (Some(at), Some(_)) = (cd.paused_at.take(), cd.playing) {
                start_voice(cd, at);
            }
            0
        }
        MCI_SEEK => {
            mixer::stop(VOICE);
            cd.playing = None;
            cd.paused_at = None;
            cd.position = if flags & MCI_SEEK_TO_START != 0 {
                0
            } else if flags & MCI_SEEK_TO_END != 0 {
                end
            } else {
                to_lba(cd, m.ld32(p + 4))
            };
            0
        }
        MCI_GETDEVCAPS => {
            m.st32(p + 4, 1);
            0
        }
        MCI_INFO => 0,
        _ => MCIERR_UNSUPPORTED_FUNCTION,
    };
    if r == 0 && flags & MCI_NOTIFY != 0 && msg != MCI_PLAY && callback != 0 {
        drop(g);
        notify(m, callback, NOTIFY_SUCCESSFUL);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_formats() {
        let mut cd = Cd {
            tracks: vec![
                Track {
                    number: 1,
                    lba: 0,
                    sectors: 1000,
                },
                Track {
                    number: 2,
                    lba: 1150,
                    sectors: 7500,
                },
            ],
            ..Cd::default()
        };
        cd.format = MCI_FORMAT_TMSF;
        // Track 2, 0:10:05.
        let v = 2 | (10 << 16) | (5 << 24);
        assert_eq!(to_lba(&cd, v), 1150 + 755);
        assert_eq!(from_lba(&cd, 1150 + 755), v);
        cd.format = MCI_FORMAT_MILLISECONDS;
        assert_eq!(to_lba(&cd, 2000), 150);
        assert_eq!(length_out(&cd, 75), 1000);
        cd.format = MCI_FORMAT_MSF;
        assert_eq!(from_lba(&cd, 0), 2 << 8); // 00:02:00
        assert_eq!(to_lba(&cd, 2 << 8), 0);
    }
}
