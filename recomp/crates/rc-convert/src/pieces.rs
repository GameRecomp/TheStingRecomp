// SPDX-License-Identifier: MIT
//! What the releases of a game have in common, kept once.
//!
//! Few of their large files are the same from end to end, yet most are for the greater part: the
//! CDs' music is one recording that begins some thousand bytes earlier or later, the worlds
//! differ in their texts. So files are cut into chunks where their contents say (a rolling hash:
//! the same bytes are cut alike wherever they are), and a chunk that is there already is not
//! stored again. A file in the package then holds only its own bytes, at its own place, and
//! [`FILE`] says which pieces of which files it is made of (`rc_runtime::pieces` reads it). Files
//! that have nothing in common with an earlier one are whole and not listed.
//!
//! Languages can be added one after the other ([`Pieces::save`], [`Pieces::load`]): a package in
//! a browser's storage grows that way.

use rc_media::Sink;
use std::collections::{BTreeMap, HashMap};

use crate::Error;

/// In a package of several languages: the files made of pieces. A line `s <path>` for each file
/// pieces are taken from, numbered from 0; `f <length> <path>` for each file made of pieces, and
/// its pieces in their order, `p <number> <offset> <length>`.
pub const FILE: &str = "recomp-pieces.txt";

/// Smaller files are kept whole.
const SMALLEST: u64 = 64 << 10;
/// The chunks' sizes: 8 KiB on average.
const MIN: usize = 2 << 10;
const MAX: usize = 64 << 10;
const MASK: u64 = !0 << (64 - 13);
/// What is in common for less than this is stored again: a file is made of few pieces.
const MIN_RUN: u64 = 8 << 10;

/// A number for each byte value (splitmix64), for the rolling hash.
const GEAR: [u64; 256] = {
    let mut g = [0u64; 256];
    let mut i = 0;
    while i < 256 {
        let mut z = (i as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        g[i] = z ^ (z >> 31);
        i += 1;
    }
    g
};

/// Files the program or the converter reads by themselves are never made of pieces.
fn may_be_cut(path: &str, size: u64) -> bool {
    let path = path.to_ascii_lowercase();
    size >= SMALLEST
        && ![".exe", ".dll", ".res", ".txt"]
            .iter()
            .any(|e| path.ends_with(e))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Piece {
    /// Which file (an index into the sources), where in what is stored of it, how much.
    pub source: u32,
    pub at: u64,
    pub len: u64,
}

/// The chunks stored so far, and the files made of them.
#[derive(Default)]
pub struct Pieces {
    sources: Vec<String>,
    known: HashMap<[u8; 16], (u32, u64)>,
    /// The files made of pieces: path, length, pieces.
    files: Vec<(String, u64, Vec<Piece>)>,
    /// What is stored of each file in this session.
    stored: BTreeMap<String, u64>,
}

const MAGIC: &[u8; 8] = b"RCPIECE1";

impl Pieces {
    /// What is stored of the file `path` (its whole length if it is not made of pieces).
    pub fn stored(&self, path: &str) -> Option<u64> {
        self.stored.get(path).copied()
    }

    /// The pieces of `path`, if it is made of any but its own whole.
    fn of(&self, path: &str) -> Option<&[Piece]> {
        let f = self.files.iter().find(|f| f.0 == path)?;
        Some(&f.2)
    }

    /// [`FILE`]'s text.
    pub fn table(&self) -> String {
        use std::fmt::Write;
        let mut numbers: BTreeMap<u32, usize> = BTreeMap::new();
        for p in self.files.iter().flat_map(|f| &f.2) {
            numbers.entry(p.source).or_default();
        }
        let mut out = String::new();
        for (k, (source, number)) in numbers.iter_mut().enumerate() {
            *number = k;
            let _ = writeln!(out, "s {}", self.sources[*source as usize]);
        }
        for (path, len, pieces) in &self.files {
            let _ = writeln!(out, "f {len} {path}");
            for p in pieces {
                let _ = writeln!(out, "p {} {} {}", numbers[&p.source], p.at, p.len);
            }
        }
        out
    }

    /// Everything, to go on with later.
    pub fn save(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + 28 * self.known.len());
        let num = |out: &mut Vec<u8>, n: u64| out.extend_from_slice(&n.to_le_bytes());
        fn text(out: &mut Vec<u8>, s: &str) {
            out.extend_from_slice(&(s.len() as u64).to_le_bytes());
            out.extend_from_slice(s.as_bytes());
        }
        out.extend_from_slice(MAGIC);
        num(&mut out, self.sources.len() as u64);
        for s in &self.sources {
            text(&mut out, s);
        }
        num(&mut out, self.files.len() as u64);
        for (path, len, pieces) in &self.files {
            text(&mut out, path);
            num(&mut out, *len);
            num(&mut out, pieces.len() as u64);
            for p in pieces {
                num(&mut out, u64::from(p.source));
                num(&mut out, p.at);
                num(&mut out, p.len);
            }
        }
        num(&mut out, self.known.len() as u64);
        for (key, (source, at)) in &self.known {
            out.extend_from_slice(key);
            out.extend_from_slice(&source.to_le_bytes());
            out.extend_from_slice(&at.to_le_bytes());
        }
        out
    }

    /// What [`Pieces::save`] gave.
    pub fn load(data: &[u8]) -> Result<Pieces, Error> {
        struct In<'a>(&'a [u8]);
        impl<'a> In<'a> {
            fn take(&mut self, n: usize) -> Option<&'a [u8]> {
                let (a, b) = self.0.split_at_checked(n)?;
                self.0 = b;
                Some(a)
            }
            fn num(&mut self) -> Option<u64> {
                Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
            }
            fn text(&mut self) -> Option<String> {
                let n = self.num()? as usize;
                String::from_utf8(self.take(n)?.to_vec()).ok()
            }
        }
        let mut i = In(data);
        let mut read = || -> Option<Pieces> {
            if i.take(8)? != MAGIC {
                return None;
            }
            let mut p = Pieces::default();
            for _ in 0..i.num()? {
                p.sources.push(i.text()?);
            }
            for _ in 0..i.num()? {
                let (path, len) = (i.text()?, i.num()?);
                let mut pieces = Vec::new();
                for _ in 0..i.num()? {
                    pieces.push(Piece {
                        source: i.num()? as u32,
                        at: i.num()?,
                        len: i.num()?,
                    });
                }
                p.files.push((path, len, pieces));
            }
            for _ in 0..i.num()? {
                let key = i.take(16)?.try_into().ok()?;
                let source = u32::from_le_bytes(i.take(4)?.try_into().ok()?);
                p.known.insert(key, (source, i.num()?));
            }
            Some(p)
        };
        read().ok_or_else(|| "the stored game's list of pieces is damaged".into())
    }
}

/// Cuts the files it gets: hands on what is new of each, and notes the rest in `pieces`. The
/// size it begins a file with is the whole file's, whatever is stored of it.
pub struct Cutter<'a> {
    pieces: &'a mut Pieces,
    to: &'a mut dyn Sink,
    file: Option<Cut>,
    path: String,
    size: u64,
}

/// The file being cut.
struct Cut {
    source: u32,
    chunk: Vec<u8>,
    hash: u64,
    /// How much of it is stored.
    own: u64,
    pieces: Vec<Piece>,
    /// Chunks in a row that are there already, in a row there too; their bytes until they are
    /// enough to be a piece.
    run: Option<Piece>,
    held: Vec<u8>,
}

impl Cut {
    fn add(&mut self, p: Piece) {
        match self.pieces.last_mut() {
            Some(l) if l.source == p.source && l.at + l.len == p.at => l.len += p.len,
            _ => self.pieces.push(p),
        }
    }

    /// `data` is stored.
    fn store(&mut self, data: &[u8], to: &mut dyn Sink) -> rc_media::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        to.write(data)?;
        self.add(Piece {
            source: self.source,
            at: self.own,
            len: data.len() as u64,
        });
        self.own += data.len() as u64;
        Ok(())
    }

    fn end_run(&mut self, to: &mut dyn Sink) -> rc_media::Result<()> {
        if let Some(run) = self.run.take() {
            if run.len >= MIN_RUN {
                self.add(run);
            } else {
                let held = std::mem::take(&mut self.held);
                self.store(&held, to)?;
            }
        }
        self.held.clear();
        Ok(())
    }

    fn end_chunk(
        &mut self,
        known: &mut HashMap<[u8; 16], (u32, u64)>,
        to: &mut dyn Sink,
    ) -> rc_media::Result<()> {
        use sha2::Digest;
        self.hash = 0;
        let chunk = std::mem::take(&mut self.chunk);
        let len = chunk.len() as u64;
        if len == 0 {
            return Ok(());
        }
        let digest = sha2::Sha256::digest(&chunk);
        let key: [u8; 16] = digest[..16].try_into().expect("16 bytes");
        if let Some(&(source, at)) = known.get(&key) {
            let goes_on = |r: &Piece| r.source == source && r.at + r.len == at;
            if !self.run.as_ref().is_some_and(goes_on) {
                self.end_run(to)?;
            }
            let run = self.run.get_or_insert(Piece { source, at, len: 0 });
            run.len += len;
            if run.len < MIN_RUN {
                self.held.extend_from_slice(&chunk);
            } else {
                self.held.clear();
            }
        } else {
            self.end_run(to)?;
            known.insert(key, (self.source, self.own));
            self.store(&chunk, to)?;
        }
        self.chunk = chunk;
        self.chunk.clear();
        Ok(())
    }
}

impl<'a> Cutter<'a> {
    pub fn new(pieces: &'a mut Pieces, to: &'a mut dyn Sink) -> Cutter<'a> {
        Cutter {
            pieces,
            to,
            file: None,
            path: String::new(),
            size: 0,
        }
    }
}

impl Sink for Cutter<'_> {
    fn dir(&mut self, path: &str) -> rc_media::Result<()> {
        self.to.dir(path)
    }

    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        self.path = path.to_string();
        self.size = size;
        self.file = may_be_cut(path, size).then(|| {
            self.pieces.sources.push(path.to_string());
            Cut {
                source: self.pieces.sources.len() as u32 - 1,
                chunk: Vec::with_capacity(MAX),
                hash: 0,
                own: 0,
                pieces: Vec::new(),
                run: None,
                held: Vec::new(),
            }
        });
        self.to.begin(path, size)
    }

    fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
        let Some(f) = &mut self.file else {
            return self.to.write(data);
        };
        let mut rest = data;
        while !rest.is_empty() {
            let most = rest.len().min(MAX - f.chunk.len());
            let least = MIN.saturating_sub(f.chunk.len());
            let (mut n, mut hash) = (0, f.hash);
            let mut done = false;
            while n < most && !done {
                hash = (hash << 1).wrapping_add(GEAR[rest[n] as usize]);
                n += 1;
                done = n >= least && hash & MASK == 0;
            }
            f.hash = hash;
            f.chunk.extend_from_slice(&rest[..n]);
            rest = &rest[n..];
            if done || f.chunk.len() == MAX {
                f.end_chunk(&mut self.pieces.known, self.to)?;
            }
        }
        Ok(())
    }

    fn end(&mut self) -> rc_media::Result<()> {
        let mut stored = self.size;
        if let Some(mut f) = self.file.take() {
            f.end_chunk(&mut self.pieces.known, self.to)?;
            f.end_run(self.to)?;
            stored = f.own;
            let len = f.pieces.iter().map(|p| p.len).sum();
            if f.own != len {
                let path = self.path.clone();
                self.pieces.files.push((path, len, f.pieces));
            }
        }
        self.pieces.stored.insert(self.path.clone(), stored);
        self.to.end()
    }
}

/// The files a [`Cutter`] has cut before, once more: hands on the bytes that are stored, each
/// file begun with how many they are.
pub struct Cutting<'a> {
    pieces: &'a Pieces,
    to: &'a mut dyn Sink,
    file: Option<Again<'a>>,
}

/// The file made of pieces that comes.
struct Again<'a> {
    source: u32,
    /// The pieces to come, and how much of the first of them has come.
    pieces: &'a [Piece],
    done: u64,
    stored: u64,
}

impl<'a> Cutting<'a> {
    pub fn new(pieces: &'a Pieces, to: &'a mut dyn Sink) -> Cutting<'a> {
        Cutting {
            pieces,
            to,
            file: None,
        }
    }
}

impl Sink for Cutting<'_> {
    fn dir(&mut self, path: &str) -> rc_media::Result<()> {
        self.to.dir(path)
    }

    fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
        let source = self.pieces.sources.iter().rposition(|s| s == path);
        self.file = self.pieces.of(path).zip(source).map(|(p, s)| Again {
            source: s as u32,
            pieces: p,
            done: 0,
            stored: 0,
        });
        let stored = self.pieces.stored(path).unwrap_or(size);
        self.to.begin(path, stored)
    }

    fn write(&mut self, mut data: &[u8]) -> rc_media::Result<()> {
        let Some(f) = &mut self.file else {
            return self.to.write(data);
        };
        while let (false, Some(p)) = (data.is_empty(), f.pieces.first()) {
            let n = data.len().min((p.len - f.done) as usize);
            // Its own bytes come in their order: a piece from further back is there already.
            if p.source == f.source && p.at + f.done == f.stored {
                self.to.write(&data[..n])?;
                f.stored += n as u64;
            }
            data = &data[n..];
            f.done += n as u64;
            if f.done == p.len {
                f.pieces = &f.pieces[1..];
                f.done = 0;
            }
        }
        Ok(())
    }

    fn end(&mut self) -> rc_media::Result<()> {
        self.file = None;
        self.to.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Mem(BTreeMap<String, Vec<u8>>, String, u64);

    impl Sink for Mem {
        fn dir(&mut self, _: &str) -> rc_media::Result<()> {
            Ok(())
        }
        fn begin(&mut self, path: &str, size: u64) -> rc_media::Result<()> {
            self.1 = path.into();
            self.2 = size;
            self.0.insert(path.into(), Vec::new());
            Ok(())
        }
        fn write(&mut self, data: &[u8]) -> rc_media::Result<()> {
            self.0.get_mut(&self.1).unwrap().extend_from_slice(data);
            Ok(())
        }
        fn end(&mut self) -> rc_media::Result<()> {
            Ok(())
        }
    }

    fn noise(seed: u64, n: usize) -> Vec<u8> {
        let mut x = seed;
        (0..n)
            .map(|_| {
                x = x
                    .wrapping_mul(0x5851_f42d_4c95_7f2d)
                    .wrapping_add(0x1405_7b7e_f767_814f);
                (x >> 56) as u8
            })
            .collect()
    }

    fn feed(sink: &mut dyn Sink, files: &[(&str, Vec<u8>)], step: usize) {
        for (path, data) in files {
            sink.begin(path, data.len() as u64).unwrap();
            for part in data.chunks(step) {
                sink.write(part).unwrap();
            }
            sink.end().unwrap();
        }
    }

    /// The files as the runtime puts them together from [`FILE`]'s text.
    fn whole(table: &str, stored: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
        let (mut sources, mut out) = (Vec::new(), stored.clone());
        let mut path = String::new();
        for l in table.lines() {
            let (kind, rest) = l.split_once(' ').unwrap();
            match kind {
                "s" => sources.push(rest.to_string()),
                "f" => {
                    path = rest.split_once(' ').unwrap().1.to_string();
                    out.insert(path.clone(), Vec::new());
                }
                _ => {
                    let n: Vec<usize> = rest.split(' ').map(|x| x.parse().unwrap()).collect();
                    let from = &stored[&sources[n[0]]][n[1]..n[1] + n[2]];
                    out.get_mut(&path).unwrap().extend_from_slice(from);
                }
            }
        }
        out
    }

    #[test]
    fn what_is_in_common_is_stored_once() {
        let music = noise(1, 900_000);
        let shifted = [&noise(2, 1234)[..], &music[5000..], &[0; 4000]].concat();
        let (world, mut other) = (noise(3, 400_000), noise(3, 400_000));
        other[200_000] ^= 1;
        let twice = [&noise(4, 100_000)[..], &noise(4, 100_000)[..]].concat();
        let first = [
            ("de/a.wav", music.clone()),
            ("de/w.wld", world),
            ("de/x.exe", music),
        ];
        let second = [
            ("en/a.wav", shifted),
            ("en/w.wld", other),
            ("en/twice.mpg", twice),
            ("en/small", vec![7; 100]),
        ];
        let (mut p, mut mem) = (Pieces::default(), Mem::default());
        feed(&mut Cutter::new(&mut p, &mut mem), &first, 1 << 20);
        assert_eq!(p.table(), "", "nothing in common yet");
        // Kept and gone on with, the bytes coming in other portions.
        let mut p = Pieces::load(&p.save()).unwrap();
        feed(&mut Cutter::new(&mut p, &mut mem), &second, 777);
        let total: usize = mem
            .0
            .iter()
            .filter(|f| f.0.starts_with("en/"))
            .map(|f| f.1.len())
            .sum();
        assert!(total < 300_000, "{total} bytes of 1,500,000 are new");
        assert_eq!(p.stored("en/a.wav"), Some(mem.0["en/a.wav"].len() as u64));
        let out = whole(&p.table(), &mem.0);
        for (path, data) in first.iter().chain(&second) {
            assert!(out[*path] == *data, "{path}");
        }
        // Once more, by what is known: the same bytes, the sizes told first.
        let mut again = Mem::default();
        for f in &second {
            feed(
                &mut Cutting::new(&p, &mut again),
                std::slice::from_ref(f),
                5001,
            );
            assert_eq!(again.2, again.0[f.0].len() as u64);
            assert!(again.0[f.0] == mem.0[f.0], "{}", f.0);
        }
        assert!(Pieces::load(&p.save()[..500]).is_err());
    }
}
