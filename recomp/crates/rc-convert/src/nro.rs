// SPDX-License-Identifier: MIT
//! Nintendo Switch packages: the homebrew program (`.nro`) itself, with the game's native code
//! inside it and the game's files in its RomFS. Homebrew gets no memory it may make executable
//! (no JIT), so the shell reserves a code section in its text segment (marked by [`SPACE_MAGIC`]
//! and its size, zeros else; `games/thesting/src/switch.rs`) and the converter writes the code
//! there (the format `rc_runtime::native::section_blob` reads, as for iOS); the homebrew loader
//! maps the text segment executable as it is. An NRO's header carries no hashes of its segments,
//! so nothing else changes.
//!
//! After the program's segments comes the asset section (`ASET`): the icon (JPEG) and the NACP
//! (title, author, version) that `tools/build-switch` put there stay; the RomFS is a new one
//! holding the template's `data/` (`game/` with the game's files), which libnx mounts as
//! `romfs:`. It is written as the files come: the files' data lies after the RomFS's header, its
//! tables after the data, and their places follow from the files' sizes, which the plan lists
//! first (as for an AppImage), so nothing is held in memory but the file being written.
//!
//! The NRO header (little-endian): at 0x10 `NRO0`, at 0x18 the program's size (its segments,
//! without the assets), at 0x20 the text segment's file offset and size (the file holds the
//! segments as they are mapped). A RomFS (libnx's `romfs_dev`): a header of ten u64 (its size
//! 0x50, then offset and size of the directory hash table, the directory table, the file hash
//! table and the file table, and where the files' data starts), the data, the tables.

use std::io::Write;

use crate::Error;

/// The empty code section's first bytes in the shell, then its size (u32).
pub const SPACE_MAGIC: &[u8; 8] = b"RCSPACE\0";
/// The code section's alignment in the program.
const SPACE_ALIGN: usize = 0x1000;

const ASET: &[u8; 4] = b"ASET";
const ASET_HEADER: usize = 0x38;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// An NRO's program size (where the assets start) and its text segment (file offset, size).
fn layout(bin: &[u8]) -> Result<(usize, (usize, usize)), Error> {
    if bin.get(0x10..0x14) != Some(b"NRO0") {
        return Err("not a Switch program (.nro)".into());
    }
    let bad = || "a damaged .nro header".to_string();
    let size = u32_at(bin, 0x18).ok_or_else(bad)? as usize;
    let text = (
        u32_at(bin, 0x20).ok_or_else(bad)? as usize,
        u32_at(bin, 0x24).ok_or_else(bad)? as usize,
    );
    if size > bin.len() || text.0.checked_add(text.1).is_none_or(|e| e > size) {
        return Err(bad());
    }
    Ok((size, text))
}

/// The shell's empty code section: its file offset and size.
pub fn code_space(bin: &[u8]) -> Result<(usize, usize), Error> {
    let (_, (text, text_size)) = layout(bin)?;
    let end = text + text_size;
    let mut at = text.div_ceil(SPACE_ALIGN) * SPACE_ALIGN;
    while at + 16 <= end {
        if &bin[at..at + 8] == SPACE_MAGIC {
            let size = u32_at(bin, at + 8).unwrap_or(0) as usize;
            if size >= 16 && at + size <= end {
                return Ok((at, size));
            }
        }
        at += SPACE_ALIGN;
    }
    Err("the Switch shell has no code section: a shell for another system?".into())
}

/// The icon and the NACP of an NRO's asset section (empty when it has none).
fn icon_and_nacp(bin: &[u8], size: usize) -> Result<(&[u8], &[u8]), Error> {
    let aset = &bin[size..];
    if aset.is_empty() {
        return Ok((&[], &[]));
    }
    if aset.get(..4) != Some(&ASET[..]) {
        return Err("the .nro's assets are damaged".into());
    }
    let part = |i: usize| -> Result<&[u8], Error> {
        let damaged = || "the .nro's assets are damaged".to_string();
        let off = u64_at(aset, 8 + i * 16).ok_or_else(damaged)? as usize;
        let len = u64_at(aset, 16 + i * 16).ok_or_else(damaged)? as usize;
        aset.get(off..off.checked_add(len).ok_or_else(damaged)?)
            .ok_or_else(damaged)
    };
    Ok((part(0)?, part(1)?))
}

/// The code section's contents: the directory of blobs and the blobs (`rc_runtime::native::
/// section_blob` reads it): `RCCODES\0`, the count (u32), an entry each (the program's lower-case
/// name, 64 bytes; offset and length, u32 each), the blobs at multiples of 64; zeros to `size`.
fn section(size: usize, blobs: &[(String, &[u8])]) -> Result<Vec<u8>, Error> {
    const ENTRY: usize = 72;
    const ALIGN: usize = 64;
    let mut s = Vec::with_capacity(size);
    s.extend_from_slice(b"RCCODES\0");
    s.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
    let mut at = (12 + blobs.len() * ENTRY).div_ceil(ALIGN) * ALIGN;
    let mut places = Vec::new();
    for (name, blob) in blobs {
        if name.len() > 64 {
            return Err(format!(
                "{name}: a program's name has at most 64 bytes here"
            ));
        }
        let mut entry = [0u8; ENTRY];
        entry[..name.len()].copy_from_slice(name.as_bytes());
        entry[64..68].copy_from_slice(&(at as u32).to_le_bytes());
        entry[68..72].copy_from_slice(&(blob.len() as u32).to_le_bytes());
        s.extend_from_slice(&entry);
        places.push(at);
        at = (at + blob.len()).div_ceil(ALIGN) * ALIGN;
    }
    if at > size {
        return Err(format!(
            "the game's code ({} MB) does not fit the Switch shell's code section ({} MB)",
            at / 1_000_000,
            size / 1_000_000
        ));
    }
    for ((_, blob), p) in blobs.iter().zip(places) {
        s.resize(p, 0);
        s.extend_from_slice(blob);
    }
    s.resize(size, 0);
    Ok(s)
}

const NONE: u32 = u32::MAX;
/// Where the files' data starts in a RomFS (as devkitPro's build_romfs places it).
const DATA_AT: u64 = 0x200;
const HEADER: u64 = 0x50;
/// Each file's data starts at a multiple of this.
const FILE_ALIGN: u64 = 16;

/// The hash RomFS lookups use (libnx's `calcHash`), of a name in the directory at `parent`.
fn hash(parent: u32, name: &[u8], buckets: usize) -> usize {
    let mut h = parent ^ 123_456_789;
    for &c in name {
        h = h.rotate_right(5) ^ u32::from(c);
    }
    h as usize % buckets
}

/// The number of hash buckets for `n` entries (build_romfs's choice: odd, not divisible by small
/// primes).
fn buckets(n: usize) -> usize {
    if n < 3 {
        return 3;
    }
    if n < 19 {
        return n | 1;
    }
    let mut c = n;
    while [2, 3, 5, 7, 11, 13, 17]
        .iter()
        .any(|p| c.is_multiple_of(*p))
    {
        c += 1;
    }
    c
}

fn pad4(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}

/// An entry's size in its table: six (directories) or eight (files) words and the name, padded
/// to 4 bytes.
fn entry_size(words: usize, name: &str) -> u32 {
    (words * 4 + name.len().div_ceil(4) * 4) as u32
}

/// A directory of the RomFS: its name, its parent's index, its directories and files (indices),
/// its entry's offset in the directory table.
struct Dir {
    name: String,
    parent: usize,
    dirs: Vec<usize>,
    files: Vec<usize>,
    at: u32,
}

/// A RomFS laid out from its files' paths and sizes: where each file's data goes, the tables
/// and the header (`write_head`, then the data, then `tables`).
pub struct RomFs {
    dirs: Vec<Dir>,
    /// Each file: its name, its directory, its size, its data's offset (from the data's start).
    files: Vec<(String, usize, u64, u64)>,
    /// The data's size, every file padded to [`FILE_ALIGN`].
    data: u64,
    tables: Vec<u8>,
    header: [u64; 10],
}

impl RomFs {
    /// The layout for `files` (paths below the root with `/`, sizes) and the directories
    /// `dirs` (also empty ones).
    pub fn new(dirs: &[String], files: &[(String, u64)]) -> Result<RomFs, Error> {
        let mut fs = RomFs {
            dirs: vec![Dir {
                name: String::new(),
                parent: 0,
                dirs: Vec::new(),
                files: Vec::new(),
                at: 0,
            }],
            files: Vec::new(),
            data: 0,
            tables: Vec::new(),
            header: [0; 10],
        };
        for d in dirs {
            fs.dir_of(&format!("{}/x", d.trim_end_matches('/')))?;
        }
        for (path, size) in files {
            let (d, name) = fs.dir_of(path)?;
            if fs.dirs[d].files.iter().any(|&f| fs.files[f].0 == name)
                || fs.dirs[d].dirs.iter().any(|&c| fs.dirs[c].name == name)
            {
                return Err(format!("{path}: twice in the RomFS"));
            }
            fs.dirs[d].files.push(fs.files.len());
            fs.files.push((name, d, *size, fs.data));
            fs.data += size.div_ceil(FILE_ALIGN) * FILE_ALIGN;
        }
        fs.lay_out();
        Ok(fs)
    }

    /// The directory `path` lies in (made as needed), and its name.
    fn dir_of(&mut self, path: &str) -> Result<(usize, String), Error> {
        let parts: Vec<&str> = path.split('/').collect();
        if parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == "..")
        {
            return Err(format!("{path:?}: not a path for the RomFS"));
        }
        let (name, within) = parts.split_last().expect("split gives a part");
        let mut d = 0;
        for part in within {
            d = match self.dirs[d]
                .dirs
                .iter()
                .find(|&&c| self.dirs[c].name == *part)
            {
                Some(&c) => c,
                None => {
                    self.dirs.push(Dir {
                        name: part.to_string(),
                        parent: d,
                        dirs: Vec::new(),
                        files: Vec::new(),
                        at: 0,
                    });
                    let c = self.dirs.len() - 1;
                    self.dirs[d].dirs.push(c);
                    c
                }
            };
        }
        Ok((d, name.to_string()))
    }

    /// The tables and the header from the layout.
    fn lay_out(&mut self) {
        let mut at = 0;
        for d in &mut self.dirs {
            d.at = at;
            at += entry_size(6, &d.name);
        }
        let mut file_at = Vec::with_capacity(self.files.len());
        let mut at = 0;
        for (name, ..) in &self.files {
            file_at.push(at);
            at += entry_size(8, name);
        }
        let dirs = &self.dirs;
        let nd = buckets(dirs.len());
        let mut dir_hash = vec![NONE; nd];
        let mut dir_table = Vec::new();
        for d in dirs {
            let parent = dirs[d.parent].at;
            let siblings = &dirs[d.parent].dirs;
            let sibling = siblings
                .iter()
                .position(|&c| dirs[c].at == d.at && d.at != 0)
                .and_then(|k| siblings.get(k + 1))
                .map_or(NONE, |&c| dirs[c].at);
            let b = hash(parent, d.name.as_bytes(), nd);
            let next = dir_hash[b];
            dir_hash[b] = d.at;
            for v in [
                parent,
                sibling,
                d.dirs.first().map_or(NONE, |&c| dirs[c].at),
                d.files.first().map_or(NONE, |&f| file_at[f]),
                next,
                d.name.len() as u32,
            ] {
                dir_table.extend_from_slice(&v.to_le_bytes());
            }
            dir_table.extend_from_slice(d.name.as_bytes());
            pad4(&mut dir_table);
        }
        let nf = buckets(self.files.len());
        let mut file_hash = vec![NONE; nf];
        let mut file_table = Vec::new();
        for (i, (name, d, size, place)) in self.files.iter().enumerate() {
            let parent = dirs[*d].at;
            let in_dir = &dirs[*d].files;
            let k = in_dir.iter().position(|&f| f == i).expect("listed");
            let sibling = in_dir.get(k + 1).map_or(NONE, |&f| file_at[f]);
            let b = hash(parent, name.as_bytes(), nf);
            let next = file_hash[b];
            file_hash[b] = file_at[i];
            file_table.extend_from_slice(&parent.to_le_bytes());
            file_table.extend_from_slice(&sibling.to_le_bytes());
            file_table.extend_from_slice(&place.to_le_bytes());
            file_table.extend_from_slice(&size.to_le_bytes());
            file_table.extend_from_slice(&next.to_le_bytes());
            file_table.extend_from_slice(&(name.len() as u32).to_le_bytes());
            file_table.extend_from_slice(name.as_bytes());
            pad4(&mut file_table);
        }
        // The tables after the data, each at a multiple of 4.
        let start = DATA_AT + self.data;
        let mut tables = Vec::new();
        let mut place = |bytes: &[u8]| {
            let at = start + tables.len() as u64;
            tables.extend_from_slice(bytes);
            pad4(&mut tables);
            (at, bytes.len() as u64)
        };
        let words = |t: &[u32]| t.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let dh = place(&words(&dir_hash));
        let dt = place(&dir_table);
        let fh = place(&words(&file_hash));
        let ft = place(&file_table);
        self.header = [
            HEADER, dh.0, dh.1, dt.0, dt.1, fh.0, fh.1, ft.0, ft.1, DATA_AT,
        ];
        self.tables = tables;
    }

    /// The whole image's size.
    pub fn size(&self) -> u64 {
        DATA_AT + self.data + self.tables.len() as u64
    }

    /// The header, padded to where the data starts.
    fn head(&self) -> Vec<u8> {
        let mut h: Vec<u8> = self.header.iter().flat_map(|v| v.to_le_bytes()).collect();
        h.resize(DATA_AT as usize, 0);
        h
    }

    /// The file at `path` (below the root): its index.
    fn index_of(&self, path: &str) -> Option<usize> {
        let (dirs, name) = match path.rsplit_once('/') {
            Some((d, n)) => (d.split('/').collect::<Vec<_>>(), n),
            None => (Vec::new(), path),
        };
        let mut d = 0;
        for part in dirs {
            d = *self.dirs[d]
                .dirs
                .iter()
                .find(|&&c| self.dirs[c].name == part)?;
        }
        self.dirs[d]
            .files
            .iter()
            .copied()
            .find(|&f| self.files[f].0 == name)
    }
}

/// Writes a Switch package to `out` as its files come: the program (the shell with `blobs` in its
/// code section), the asset section's header, icon and NACP, the RomFS's header; then the
/// RomFS's files in any order, each at the next place in the data as it comes ([`begin`],
/// [`write`], [`end`]); then [`NroWriter::finish`] the tables with the files' places. The data's
/// size and the tables' do not depend on the order, so the headers before are right.
///
/// [`begin`]: NroWriter::begin
/// [`write`]: NroWriter::write
/// [`end`]: NroWriter::end
pub struct NroWriter<W: Write> {
    out: W,
    fs: RomFs,
    /// The bytes of the RomFS's data written so far.
    written: u64,
    /// The file being written: the bytes still to come.
    current: Option<u64>,
    /// Which files have come.
    done: Vec<bool>,
}

impl<W: Write> NroWriter<W> {
    /// The program and everything before the RomFS's data: `shell` (the template's `.nro`) with
    /// `blobs` (program name, code) in its code section; the RomFS laid out for `dirs` and
    /// `files` (paths below its root, sizes).
    pub fn new(
        mut out: W,
        shell: &[u8],
        blobs: &[(String, &[u8])],
        dirs: &[String],
        files: &[(String, u64)],
    ) -> Result<NroWriter<W>, Error> {
        let io = |e: std::io::Error| e.to_string();
        let (size, _) = layout(shell)?;
        let (at, space) = code_space(shell)?;
        let (icon, nacp) = icon_and_nacp(shell, size)?;
        let code = section(space, blobs)?;
        let fs = RomFs::new(dirs, files)?;
        out.write_all(&shell[..at]).map_err(io)?;
        out.write_all(&code).map_err(io)?;
        out.write_all(&shell[at + space..size]).map_err(io)?;
        let mut off = ASET_HEADER as u64;
        let mut parts = Vec::new();
        for len in [icon.len() as u64, nacp.len() as u64, fs.size()] {
            parts.push((off, len));
            off += len;
        }
        let mut aset = Vec::with_capacity(ASET_HEADER);
        aset.extend_from_slice(ASET);
        aset.extend_from_slice(&0u32.to_le_bytes());
        for (o, l) in parts {
            aset.extend_from_slice(&o.to_le_bytes());
            aset.extend_from_slice(&l.to_le_bytes());
        }
        out.write_all(&aset).map_err(io)?;
        out.write_all(icon).map_err(io)?;
        out.write_all(nacp).map_err(io)?;
        out.write_all(&fs.head()).map_err(io)?;
        let done = vec![false; fs.files.len()];
        Ok(NroWriter {
            out,
            fs,
            written: 0,
            current: None,
            done,
        })
    }

    /// The next file, `path` (as in the plan) of `size` bytes, starts.
    pub fn begin(&mut self, path: &str, size: u64) -> Result<(), Error> {
        let i = self
            .fs
            .index_of(path)
            .ok_or_else(|| format!("{path}: not in the package's plan"))?;
        if self.fs.files[i].2 != size || self.done[i] || self.current.is_some() {
            return Err(format!("{path}: not as the package's plan has it"));
        }
        self.done[i] = true;
        self.fs.files[i].3 = self.written;
        self.current = Some(size);
        Ok(())
    }

    /// Bytes of the current file.
    pub fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        let Some(left) = &mut self.current else {
            return Err("data outside a file".into());
        };
        if data.len() as u64 > *left {
            return Err("a file longer than the plan has it".into());
        }
        *left -= data.len() as u64;
        self.out.write_all(data).map_err(|e| e.to_string())?;
        self.written += data.len() as u64;
        Ok(())
    }

    /// The current file is done: the next one starts at a multiple of [`FILE_ALIGN`].
    pub fn end(&mut self) -> Result<(), Error> {
        match self.current.take() {
            Some(0) => self.pad_to(self.written.div_ceil(FILE_ALIGN) * FILE_ALIGN),
            _ => Err("a file shorter than the plan has it".into()),
        }
    }

    fn pad_to(&mut self, at: u64) -> Result<(), Error> {
        const ZEROS: [u8; 4096] = [0; 4096];
        while self.written < at {
            let n = (at - self.written).min(ZEROS.len() as u64) as usize;
            self.out.write_all(&ZEROS[..n]).map_err(|e| e.to_string())?;
            self.written += n as u64;
        }
        Ok(())
    }

    /// The rest: the tables with the files' places. Every file of the plan must have come.
    pub fn finish(mut self) -> Result<W, Error> {
        if self.current.is_some() {
            return Err("a file left unfinished".into());
        }
        if let Some(i) = self.done.iter().position(|d| !d) {
            return Err(format!("{}: planned but not written", self.fs.files[i].0));
        }
        if self.written != self.fs.data {
            return Err("the data's size is not as planned".into());
        }
        let size = self.fs.tables.len();
        self.fs.lay_out();
        debug_assert_eq!(size, self.fs.tables.len());
        let tables = std::mem::take(&mut self.fs.tables);
        self.out.write_all(&tables).map_err(|e| e.to_string())?;
        Ok(self.out)
    }
}

/// A RomFS's file, looked up as libnx does (each part of the path by its hash bucket): for
/// tests.
#[cfg(test)]
pub fn romfs_file<'a>(image: &'a [u8], path: &str) -> Option<&'a [u8]> {
    let h = |i: usize| u64_at(image, i * 8).map(|v| v as usize);
    let (dh_at, dh_len, dt_at) = (h(1)?, h(2)?, h(3)?);
    let (fh_at, fh_len, ft_at, data_at) = (h(5)?, h(6)?, h(7)?, h(9)?);
    let (parts, name) = match path.rsplit_once('/') {
        Some((dirs, name)) => (dirs.split('/').collect::<Vec<_>>(), name),
        None => (Vec::new(), path),
    };
    let mut dir = 0u32;
    for part in parts {
        let b = hash(dir, part.as_bytes(), dh_len / 4);
        let mut e = u32_at(image, dh_at + b * 4)?;
        loop {
            if e == NONE {
                return None;
            }
            let at = dt_at + e as usize;
            let len = u32_at(image, at + 20)? as usize;
            if u32_at(image, at)? == dir && image.get(at + 24..at + 24 + len)? == part.as_bytes() {
                dir = e;
                break;
            }
            e = u32_at(image, at + 16)?;
        }
    }
    let b = hash(dir, name.as_bytes(), fh_len / 4);
    let mut e = u32_at(image, fh_at + b * 4)?;
    while e != NONE {
        let at = ft_at + e as usize;
        let len = u32_at(image, at + 28)? as usize;
        if u32_at(image, at)? == dir && image.get(at + 32..at + 32 + len)? == name.as_bytes() {
            let off = u64_at(image, at + 8)? as usize;
            let size = u64_at(image, at + 16)? as usize;
            return image.get(data_at + off..data_at + off + size);
        }
        e = u32_at(image, at + 24)?;
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal shell: an NRO header, a text segment of `text` bytes holding a code section of
    /// `space` bytes at 0x1000, and an asset section with an icon and a NACP.
    pub(crate) fn program(text: usize, space: usize) -> Vec<u8> {
        let mut b = vec![0u8; text];
        b[0x10..0x14].copy_from_slice(b"NRO0");
        b[0x18..0x1c].copy_from_slice(&(text as u32).to_le_bytes());
        b[0x20..0x24].copy_from_slice(&0u32.to_le_bytes());
        b[0x24..0x28].copy_from_slice(&(text as u32).to_le_bytes());
        b[0x1000..0x1008].copy_from_slice(SPACE_MAGIC);
        b[0x1008..0x100c].copy_from_slice(&(space as u32).to_le_bytes());
        let (icon, nacp) = (b"ICON".as_slice(), b"NACP".as_slice());
        let mut aset = Vec::new();
        aset.extend_from_slice(ASET);
        aset.extend_from_slice(&0u32.to_le_bytes());
        let mut off = ASET_HEADER as u64;
        for len in [icon.len(), nacp.len(), 0] {
            aset.extend_from_slice(&off.to_le_bytes());
            aset.extend_from_slice(&(len as u64).to_le_bytes());
            off += len as u64;
        }
        aset.extend_from_slice(icon);
        aset.extend_from_slice(nacp);
        b.extend_from_slice(&aset);
        b
    }

    #[test]
    fn the_package_holds_the_code_and_the_files() {
        let shell = program(0x4000, 0x2000);
        assert_eq!(code_space(&shell).unwrap(), (0x1000, 0x2000));
        let files = vec![
            ("game/TechnoMage.exe".to_string(), 5),
            ("game/cd/Mov/Intro.bik".to_string(), 33),
            ("game/lang/de/Txt/Ger/globals.dlg".to_string(), 0),
            ("LICENSES.txt".to_string(), 3),
        ];
        let dirs = vec!["game/Saves".to_string()];
        let blob = [7u8; 100];
        let mut w = NroWriter::new(
            Vec::new(),
            &shell,
            &[("technomage.exe".to_string(), &blob[..])],
            &dirs,
            &files,
        )
        .unwrap();
        // Not in the plan's order.
        for (path, data) in [
            ("LICENSES.txt", &b"MIT"[..]),
            ("game/cd/Mov/Intro.bik", &[9u8; 33][..]),
            ("game/TechnoMage.exe", &b"MZexe"[..]),
            ("game/lang/de/Txt/Ger/globals.dlg", &[][..]),
        ] {
            w.begin(path, data.len() as u64).unwrap();
            w.write(data).unwrap();
            w.end().unwrap();
        }
        let out = w.finish().unwrap();
        assert_eq!(&out[0x1000..0x1008], b"RCCODES\0");
        assert_eq!(&out[0x1000 + 12..0x1000 + 12 + 14], b"technomage.exe");
        assert_eq!(&out[0x4000..0x4004], ASET);
        let rom_at = u64_at(&out, 0x4000 + 8 + 32).unwrap() as usize + 0x4000;
        let rom_len = u64_at(&out, 0x4000 + 16 + 32).unwrap() as usize;
        assert_eq!(rom_at + rom_len, out.len());
        let fs = &out[rom_at..];
        assert_eq!(romfs_file(fs, "game/TechnoMage.exe"), Some(&b"MZexe"[..]));
        assert_eq!(
            romfs_file(fs, "game/cd/Mov/Intro.bik"),
            Some(&[9u8; 33][..])
        );
        assert_eq!(
            romfs_file(fs, "game/lang/de/Txt/Ger/globals.dlg"),
            Some(&[][..])
        );
        assert_eq!(romfs_file(fs, "LICENSES.txt"), Some(&b"MIT"[..]));
        assert_eq!(romfs_file(fs, "game/missing"), None);
    }

    #[test]
    fn a_file_out_of_the_plan_is_refused() {
        let shell = program(0x4000, 0x2000);
        let files = vec![("a".to_string(), 1)];
        let mut w = NroWriter::new(Vec::new(), &shell, &[], &[], &files).unwrap();
        assert!(w.begin("b", 1).is_err());
        assert!(w.begin("a", 2).is_err());
        w.begin("a", 1).unwrap();
        w.write(b"x").unwrap();
        w.end().unwrap();
        assert!(w.begin("a", 1).is_err());
        assert!(NroWriter::new(Vec::new(), b"MZ", &[], &[], &files).is_err());
    }
}
