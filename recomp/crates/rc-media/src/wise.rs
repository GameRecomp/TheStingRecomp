// SPDX-License-Identifier: MIT
//! Wise installers (Wise InstallMaster / Installation System 8–9, `Setup.exe` with `WiseMain`):
//! the files the installer writes, taken out without running it.
//!
//! Layout as measured on The Sting's installers (docs/RESEARCH.md, "The installer"): after the
//! PE image (the overlay) comes a small header, then **raw deflate streams**, each followed by
//! the CRC-32 of its inflated bytes. The first ones are the installer's own (pictures, DLLs, its
//! dialogs); one of them is the **script**, which lists what to do. Of the script this reader
//! takes three records:
//!
//! - `0x00`, install a file from the installer: `u16` flags, `u32` start and `u32` end of its
//!   stream (relative to a base in the overlay), `u16` DOS date and time, `u32` size, 20 bytes
//!   (a version), `u32` CRC-32, the destination (`%MAINDIR%\Clou2.wld`), more strings;
//! - `0x12`, copy a file from the medium: `u16` flags, 8 bytes, `u16` date and time, `u32` size,
//!   24 bytes, the destination, descriptions, the source (`%INST%\Setup\Clou2.exe`);
//! - `0x0a`, write a registry value: `u16` root, the key, the value, the name.
//!
//! The records are found by their shape and every installed file is checked: its stream must
//! start where the record says (after the base most records agree on) and inflate to the
//! record's size and CRC-32. Only destinations below `%MAINDIR%` are the install's files; the
//! installer's own (`%TEMP%`) and the system's (`%SYS%`, `%WIN%`) are left out.

use crate::{format_err, Archive, DirSink, Entry, Error, ReadSeek, Result, Sink};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// One deflate stream of the overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stream {
    /// Offset of the deflate data in the installer.
    pub offset: u64,
    /// Length of the deflate data (without the CRC behind it).
    pub packed: u64,
    /// Inflated size.
    pub size: u64,
    pub crc: u32,
}

/// A file the installer copies from the medium it runs from (`%INST%\…`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediumCopy {
    /// Destination, relative to the install (`Clou2.exe`).
    pub path: String,
    /// Source, relative to the medium's root (`Setup/Clou2.exe`).
    pub source: String,
    pub size: u64,
}

/// A registry value the installer writes; `%MAINDIR%`, `%INST%` and friends stay in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryValue {
    /// `HKCR`, `HKCU`, `HKLM` or `HKU`.
    pub root: &'static str,
    pub key: String,
    pub name: String,
    pub value: String,
}

/// A Wise installer, read into memory (its streams are inflated when extracted).
pub struct Installer {
    data: Vec<u8>,
    streams: Vec<Stream>,
    entries: Vec<Entry>,
    /// The stream of each entry.
    sources: Vec<usize>,
    copies: Vec<MediumCopy>,
    registry: Vec<RegistryValue>,
    /// `registry` as [`Archive::registry`] reports it.
    inno_registry: Vec<crate::inno::RegistryEntry>,
}

/// Whether `r` is a Wise installer: an MZ executable whose image names `WiseMain`.
pub fn is_wise(r: &mut dyn ReadSeek) -> bool {
    let mut head = vec![0u8; 0x8000];
    let ok = r.seek(SeekFrom::Start(0)).is_ok();
    let n = if ok { read_up_to(r, &mut head) } else { 0 };
    let _ = r.seek(SeekFrom::Start(0));
    head.truncate(n);
    head.starts_with(b"MZ") && find(&head, b"WiseMain").is_some()
}

fn read_up_to(r: &mut dyn ReadSeek, buf: &mut [u8]) -> usize {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    n
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(o..o + 4)?.try_into().ok()?))
}

/// The end of the PE image: the largest raw end of its sections.
fn overlay_start(d: &[u8]) -> Result<usize> {
    let pe = u32_at(d, 0x3c).ok_or_else(|| Error::Format("wise: no PE header".into()))? as usize;
    if d.get(pe..pe + 4) != Some(b"PE\0\0") {
        return format_err("wise: no PE header");
    }
    let n = u16_at(d, pe + 6).unwrap_or(0) as usize;
    let opt = u16_at(d, pe + 20).unwrap_or(0) as usize;
    let mut end = 0usize;
    for i in 0..n {
        let s = pe + 24 + opt + 40 * i;
        let (Some(size), Some(raw)) = (u32_at(d, s + 16), u32_at(d, s + 20)) else {
            return format_err("wise: truncated section table");
        };
        end = end.max(raw as usize + size as usize);
    }
    Ok(end)
}

/// Inflates the raw deflate stream at `at`: its bytes and the length of its deflate data, if it
/// ends and the CRC-32 behind it matches.
fn inflate(d: &[u8], at: usize, limit: Option<u64>) -> Option<(Vec<u8>, usize)> {
    let mut z = flate2::Decompress::new(false);
    let mut out = Vec::with_capacity(1 << 16);
    loop {
        if out.capacity() - out.len() < 1 << 15 {
            out.reserve(out.capacity().max(1 << 16));
        }
        let before_in = z.total_in();
        let before_out = z.total_out();
        let input = d.get(at + z.total_in() as usize..)?;
        let status = z
            .decompress_vec(input, &mut out, flate2::FlushDecompress::None)
            .ok()?;
        if status == flate2::Status::StreamEnd {
            break;
        }
        if limit.is_some_and(|l| z.total_out() > l) {
            return None;
        }
        if z.total_in() == before_in && z.total_out() == before_out {
            return None; // no progress: truncated or not deflate
        }
    }
    let used = z.total_in() as usize;
    let crc = u32_at(d, at + used)?;
    (crc32fast::hash(&out) == crc).then_some((out, used))
}

/// The streams of the overlay, from the first one that inflates with a matching CRC.
fn walk(d: &[u8]) -> Result<Vec<Stream>> {
    let start = overlay_start(d)?;
    // The header before the first stream is short (sizes and a few strings).
    let first = (start..(start + 0x1000).min(d.len()))
        .find(|&p| inflate(d, p, Some(1 << 22)).is_some_and(|(o, _)| !o.is_empty()));
    let Some(mut p) = first else {
        return format_err("wise: no deflate stream after the executable");
    };
    let mut streams = Vec::new();
    while p < d.len() {
        let Some((out, used)) = inflate(d, p, None) else {
            break; // padding or the end
        };
        streams.push(Stream {
            offset: p as u64,
            packed: used as u64,
            size: out.len() as u64,
            crc: crc32fast::hash(&out),
        });
        p += used + 4;
    }
    Ok(streams)
}

/// A NUL-terminated string at `o` (Windows-1252, at most `MAX_PATH` bytes), and the offset after
/// its NUL.
fn cstr(d: &[u8], o: usize) -> Option<(String, usize)> {
    let rest = d.get(o..)?;
    let len = rest[..rest.len().min(260)].iter().position(|&b| b == 0)?;
    Some((crate::codepage::cp1252(&d[o..o + len]), o + len + 1))
}

/// A destination as the installer writes it: `%VAR%\rest`.
fn is_target(s: &str) -> bool {
    s.len() > 3
        && s.starts_with('%')
        && s[1..].contains("%\\")
        && s.chars().all(|c| !c.is_control())
}

/// `%MAINDIR%\Data\x.txt` → `Data/x.txt`; `None` below another variable (`%SYS%`, `%TEMP%`).
fn install_path(dest: &str) -> Option<String> {
    let (var, rest) = dest[1..].split_once("%\\")?;
    var.eq_ignore_ascii_case("MAINDIR")
        .then(|| rest.replace('\\', "/"))
}

/// What a script stream yields: its file records with their streams, the medium copies, the
/// registry values.
type Script = (
    Vec<(FileRecord, usize)>,
    Vec<MediumCopy>,
    Vec<RegistryValue>,
);

#[derive(Debug)]
struct FileRecord {
    start: u32,
    end: u32,
    size: u32,
    crc: u32,
    dest: String,
}

fn script_records(s: &[u8]) -> (Vec<FileRecord>, Vec<MediumCopy>, Vec<RegistryValue>) {
    let (mut files, mut copies, mut registry) = (Vec::new(), Vec::new(), Vec::new());
    for p in 0..s.len() {
        match s[p] {
            // Destinations start with a variable (`%MAINDIR%`): checked first, it is cheap.
            0x00 | 0x12 if s.get(p + 43) != Some(&b'%') => {}
            0x00 => {
                let (Some(start), Some(end), Some(size), Some(crc)) = (
                    u32_at(s, p + 3),
                    u32_at(s, p + 7),
                    u32_at(s, p + 15),
                    u32_at(s, p + 39),
                ) else {
                    continue;
                };
                let Some((dest, _)) = cstr(s, p + 43) else {
                    continue;
                };
                if end > start && size > 0 && is_target(&dest) {
                    files.push(FileRecord {
                        start,
                        end,
                        size,
                        crc,
                        dest,
                    });
                }
            }
            0x12 => {
                let Some(size) = u32_at(s, p + 15) else {
                    continue;
                };
                let Some((dest, mut q)) = cstr(s, p + 43) else {
                    continue;
                };
                if !is_target(&dest) {
                    continue;
                }
                // The source follows the destination, after the descriptions (one a language,
                // possibly empty).
                let mut source = None;
                for _ in 0..6 {
                    let Some((text, next)) = cstr(s, q) else {
                        break;
                    };
                    q = next;
                    if let Some(rest) = text.strip_prefix("%INST%\\") {
                        source = Some(rest.to_string());
                        break;
                    }
                }
                let Some(rest) = source else {
                    continue;
                };
                let Some(path) = install_path(&dest) else {
                    continue;
                };
                copies.push(MediumCopy {
                    path,
                    source: rest.replace('\\', "/"),
                    size: u64::from(size),
                });
            }
            0x0a => {
                let Some(root) = u16_at(s, p + 1) else {
                    continue;
                };
                let Some((key, q)) = cstr(s, p + 3) else {
                    continue;
                };
                let looks_like_key = key.len() > 3
                    && key.contains('\\')
                    && key.chars().all(|c| !c.is_control() && c != '%');
                if !looks_like_key || root > 3 {
                    continue;
                }
                let Some((value, q)) = cstr(s, q) else {
                    continue;
                };
                let Some((name, _)) = cstr(s, q) else {
                    continue;
                };
                if name.chars().any(|c| c.is_control()) {
                    continue;
                }
                registry.push(RegistryValue {
                    root: ["HKCR", "HKCU", "HKLM", "HKU"][root as usize],
                    key,
                    name,
                    value,
                });
            }
            _ => {}
        }
    }
    (files, copies, registry)
}

impl Installer {
    pub fn from_reader(mut r: Box<dyn ReadSeek>) -> Result<Self> {
        let mut data = Vec::new();
        r.seek(SeekFrom::Start(0))?;
        r.read_to_end(&mut data)?;
        Self::from_bytes(data)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let streams = walk(&data)?;
        // The script is the stream with the most file records that match the streams. The base
        // the records' offsets count from is the one most of them agree on; a candidate that
        // matches no stream by size and CRC is not a record (the shape is loose).
        let mut best: Option<Script> = None;
        for s in streams.iter().filter(|s| s.size < 1 << 22) {
            let (out, _) = inflate(&data, s.offset as usize, None).expect("walked before");
            let (files, copies, registry) = script_records(&out);
            let matches = |f: &FileRecord| -> Vec<(usize, Stream)> {
                let (crc, size) = (f.crc, u64::from(f.size));
                streams
                    .iter()
                    .copied()
                    .enumerate()
                    .filter(|(_, t)| t.crc == crc && t.size == size)
                    .collect()
            };
            let mut votes: Vec<(u64, usize)> = Vec::new();
            for f in &files {
                for (_, t) in matches(f) {
                    if let Some(b) = t.offset.checked_sub(u64::from(f.start)) {
                        match votes.iter_mut().find(|v| v.0 == b) {
                            Some(v) => v.1 += 1,
                            None => votes.push((b, 1)),
                        }
                    }
                }
            }
            let Some(&(base, _)) = votes.iter().max_by_key(|v| v.1) else {
                continue;
            };
            let mut found = Vec::new();
            for f in files {
                let m = matches(&f);
                if m.is_empty() {
                    continue; // not a record
                }
                let at = base + u64::from(f.start);
                let Some(&(i, t)) = m.iter().find(|(_, t)| t.offset == at) else {
                    return Err(Error::Checksum(format!(
                        "wise: {}: no stream with its size and CRC at {at:#x}",
                        f.dest
                    )));
                };
                if t.packed + 4 != u64::from(f.end - f.start) {
                    return Err(Error::Checksum(format!(
                        "wise: {}: the stream at {at:#x} is not as long as its record says",
                        f.dest
                    )));
                }
                found.push((f, i));
            }
            if best.as_ref().is_none_or(|b| b.0.len() < found.len()) {
                best = Some((found, copies, registry));
            }
        }
        let Some((files, copies, registry)) = best.filter(|b| !b.0.is_empty()) else {
            return format_err("wise: no script with installed files");
        };
        let mut entries = Vec::new();
        let mut sources = Vec::new();
        for (f, i) in &files {
            let Some(path) = install_path(&f.dest) else {
                continue; // not the install's (%TEMP%, %SYS%)
            };
            if entries
                .iter()
                .any(|e: &Entry| e.path.eq_ignore_ascii_case(&path))
            {
                continue; // a second record for the same file (another condition): the first
            }
            entries.push(Entry {
                path,
                size: streams[*i].size,
            });
            sources.push(*i);
        }
        let inno_registry = registry_entries(&registry);
        Ok(Installer {
            data,
            streams,
            entries,
            sources,
            copies,
            registry,
            inno_registry,
        })
    }

    /// The overlay's deflate streams, in order.
    pub fn streams(&self) -> &[Stream] {
        &self.streams
    }

    /// Files the installer copies from its medium rather than carrying them.
    pub fn medium_copies(&self) -> &[MediumCopy] {
        &self.copies
    }

    /// Registry values the installer writes.
    pub fn registry_values(&self) -> &[RegistryValue] {
        &self.registry
    }

    /// The bytes of entry `i`, checked by size and CRC-32.
    pub fn read_entry(&self, i: usize) -> Result<Vec<u8>> {
        let s = self.streams[self.sources[i]];
        match inflate(&self.data, s.offset as usize, Some(s.size)) {
            Some((out, _)) if out.len() as u64 == s.size => Ok(out),
            _ => Err(Error::Checksum(format!("wise: {}", self.entries[i].path))),
        }
    }
}

impl Archive for Installer {
    fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn extract(&mut self, dest: &Path, select: &dyn Fn(&Entry) -> bool) -> Result<usize> {
        self.extract_to(&mut DirSink::new(dest), select)
    }

    fn extract_to(
        &mut self,
        sink: &mut dyn Sink,
        select: &dyn Fn(&Entry) -> bool,
    ) -> Result<usize> {
        let mut n = 0;
        for i in 0..self.entries.len() {
            if !select(&self.entries[i]) {
                continue;
            }
            let data = self.read_entry(i)?;
            sink.begin(&self.entries[i].path, data.len() as u64)?;
            sink.write(&data)?;
            sink.end()?;
            n += 1;
        }
        Ok(n)
    }

    fn registry(&self) -> &[crate::inno::RegistryEntry] {
        &self.inno_registry
    }
}

/// The installer's registry values as the other readers report them ([`crate::registry_file`]):
/// `%MAINDIR%` becomes Inno's `{app}` and `%INST%` (the medium) `{src}`, for the runtime to fill
/// in (the install and the CD drive).
pub fn registry_entries(values: &[RegistryValue]) -> Vec<crate::inno::RegistryEntry> {
    let map = |s: &str| s.replace("%MAINDIR%", "{app}").replace("%INST%", "{src}");
    values
        .iter()
        .map(|v| crate::inno::RegistryEntry {
            root: v.root,
            key: v.key.clone(),
            name: v.name.clone(),
            kind: crate::inno::RegistryValue::String,
            value: map(&v.value),
            has_check: false,
            deletes: false,
        })
        .collect()
}

/// A CD with a Wise installer in its root: the files the installer writes, followed by the ones
/// it copies from the CD ([`MediumCopy`]).
pub struct WiseCd {
    iso: crate::iso::Iso,
    installer: Installer,
    entries: Vec<Entry>,
    /// The CD's file for each medium copy (after the installer's entries).
    copies: Vec<usize>,
    registry: Vec<crate::inno::RegistryEntry>,
}

impl WiseCd {
    /// `setup` is the installer's index among the image's files.
    pub fn open(mut iso: crate::iso::Iso, setup: usize) -> Result<Self> {
        let installer = Installer::from_bytes(iso.read_entry(setup)?)?;
        let mut entries = installer.entries().to_vec();
        let mut copies = Vec::new();
        for c in installer.medium_copies() {
            let Some(i) = iso.find(&c.source) else {
                return format_err(format!("wise: the CD lacks {}", c.source));
            };
            // The script's size is what the installer saw when it was built; the CD's file is
            // what it copies (a magazine's CD may carry its own readme). The manifest checks
            // the files that matter by SHA-256.
            if entries.iter().any(|e| e.path.eq_ignore_ascii_case(&c.path)) {
                continue;
            }
            entries.push(Entry {
                path: c.path.clone(),
                size: iso.entries()[i].size,
            });
            copies.push(i);
        }
        let registry = registry_entries(installer.registry_values());
        Ok(WiseCd {
            iso,
            installer,
            entries,
            copies,
            registry,
        })
    }

    /// The image itself (the CD's own files: videos, audio tracks' neighbours).
    pub fn iso(&mut self) -> &mut crate::iso::Iso {
        &mut self.iso
    }
}

impl Archive for WiseCd {
    fn entries(&self) -> &[Entry] {
        &self.entries
    }

    fn extract(&mut self, dest: &Path, select: &dyn Fn(&Entry) -> bool) -> Result<usize> {
        self.extract_to(&mut DirSink::new(dest), select)
    }

    fn extract_to(
        &mut self,
        sink: &mut dyn Sink,
        select: &dyn Fn(&Entry) -> bool,
    ) -> Result<usize> {
        let mut n = self.installer.extract_to(sink, select)?;
        let first = self.installer.entries().len();
        for (k, &i) in self.copies.clone().iter().enumerate() {
            let e = self.entries[first + k].clone();
            if !select(&e) {
                continue;
            }
            sink.begin(&e.path, e.size)?;
            let mut r = self.iso.open_entry(i);
            let mut buf = vec![0u8; 1 << 16];
            let mut left = e.size;
            while left > 0 {
                let want = buf.len().min(usize::try_from(left).unwrap_or(usize::MAX));
                let got = r.read(&mut buf[..want])?;
                if got == 0 {
                    return format_err(format!("{}: unexpected end on the CD", e.path));
                }
                sink.write(&buf[..got])?;
                left -= got as u64;
            }
            sink.end()?;
            n += 1;
        }
        Ok(n)
    }

    fn registry(&self) -> &[crate::inno::RegistryEntry] {
        &self.registry
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn deflate(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    /// A minimal PE whose one section ends at 0x200, then a header and the streams.
    fn installer(streams: &[Vec<u8>]) -> (Vec<u8>, Vec<u64>) {
        let mut d = vec![0u8; 0x200];
        d[..2].copy_from_slice(b"MZ");
        d[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        d[0x80..0x84].copy_from_slice(b"PE\0\0");
        d[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // one section
        d[0x94..0x96].copy_from_slice(&0u16.to_le_bytes()); // no optional header
        let s = 0x80 + 24;
        d[s + 16..s + 20].copy_from_slice(&0x100u32.to_le_bytes()); // raw size
        d[s + 20..s + 24].copy_from_slice(&0x100u32.to_le_bytes()); // raw offset
        d[0x120..0x128].copy_from_slice(b"WiseMain");
        d.extend_from_slice(&[0x11; 7]); // the header
        let mut offsets = Vec::new();
        for s in streams {
            offsets.push(d.len() as u64);
            d.extend(deflate(s));
            d.extend(crc32fast::hash(s).to_le_bytes());
        }
        (d, offsets)
    }

    fn file_record(start: u32, end: u32, data: &[u8], dest: &str) -> Vec<u8> {
        let mut r = vec![0x00, 0x80, 0x00];
        r.extend(start.to_le_bytes());
        r.extend(end.to_le_bytes());
        r.extend([0x21, 0x2a, 0x00, 0x60]);
        r.extend((data.len() as u32).to_le_bytes());
        r.extend([0u8; 20]);
        r.extend(crc32fast::hash(data).to_le_bytes());
        r.extend(dest.as_bytes());
        r.extend([0, 0, 0]);
        r
    }

    #[test]
    fn files_copies_and_registry_from_the_script() {
        let world = b"WRLD the world, repeated ".repeat(400);
        let sound = b"RIFF....WAVEfmt ".repeat(50);
        let packed = |d: &[u8]| deflate(d).len() as u32 + 4;
        // The script comes first; the files' offsets are relative to the stream after it.
        let mut script = Vec::new();
        script.extend(b"\x18\x00junk %MAINDIR%\\INSTALL.LOG\0");
        let w0 = 0u32;
        let w1 = w0 + packed(&world);
        script.extend(file_record(w0, w1, &world, "%MAINDIR%\\Clou2.wld"));
        script.extend(file_record(
            w1,
            w1 + packed(&sound),
            &sound,
            "%MAINDIR%\\Sounds\\a.wav",
        ));
        let mut copy = vec![0x12, 0xe0, 0x00];
        copy.extend([0u8; 12]);
        copy.extend(9_097_216u32.to_le_bytes());
        copy.extend([0u8; 24]);
        copy.extend(b"%MAINDIR%\\Clou2.exe\0\0\0%INST%\\Setup\\Clou2.exe\0");
        script.extend(copy);
        script.extend(b"\x0a\x02\x00SOFTWARE\\neoSoftware\\DerClou!2\0%INST%\\Game\0CdPath\0");
        let (d, _) = installer(&[script, world.clone(), sound.clone()]);
        let w = Installer::from_bytes(d).unwrap();
        assert_eq!(w.streams().len(), 3);
        let paths: Vec<_> = w.entries().iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["Clou2.wld", "Sounds/a.wav"]);
        assert_eq!(w.read_entry(0).unwrap(), world);
        assert_eq!(w.read_entry(1).unwrap(), sound);
        assert_eq!(
            w.medium_copies(),
            [MediumCopy {
                path: "Clou2.exe".into(),
                source: "Setup/Clou2.exe".into(),
                size: 9_097_216
            }]
        );
        assert_eq!(
            w.registry_values(),
            [RegistryValue {
                root: "HKLM",
                key: "SOFTWARE\\neoSoftware\\DerClou!2".into(),
                name: "CdPath".into(),
                value: "%INST%\\Game".into()
            }]
        );
    }

    #[test]
    fn a_record_that_does_not_match_its_stream_is_refused() {
        let world = b"WRLD the world".repeat(100);
        let other = b"other".repeat(100);
        let n = deflate(&world).len() as u32 + 4;
        let mut script = file_record(0, n, &world, "%MAINDIR%\\Clou2.wld");
        // The second record claims the first stream's place with another CRC.
        script.extend(file_record(
            n,
            n + deflate(&other).len() as u32 + 4,
            &world,
            "%MAINDIR%\\b",
        ));
        let (d, _) = installer(&[script, world, other]);
        assert!(matches!(Installer::from_bytes(d), Err(Error::Checksum(_))));
    }

    #[test]
    fn not_wise_without_the_marker() {
        let (mut d, _) = installer(&[b"x".to_vec()]);
        d[0x120..0x128].copy_from_slice(b"XiseMain");
        assert!(!is_wise(&mut std::io::Cursor::new(d)));
    }

    /// The German cover CD's installer, taken out of the image by hand (`orig/` is git-ignored).
    #[test]
    #[ignore = "needs orig/thesting/Setup-de.exe"]
    fn orig_german_installer() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let d = std::fs::read(root.join("orig/thesting/Setup-de.exe")).unwrap();
        let w = Installer::from_bytes(d).unwrap();
        assert!(w
            .entries()
            .iter()
            .any(|e| e.path == "Clou2.wld" && e.size == 89_582_520));
        assert!(w
            .medium_copies()
            .iter()
            .any(|c| c.source == "Setup/Clou2.exe"));
    }
}
