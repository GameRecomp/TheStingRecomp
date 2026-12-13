// SPDX-License-Identifier: MIT
//! Files made of pieces of others: a package of several languages keeps what their files have in
//! common once (`rc_convert::pieces`). Its list, [`FILE`], says which files are made of what; their
//! own places hold the bytes no other file has. [`crate::host`] looks here for every path it
//! opens or asks the size of, so that nothing above it knows.

use crate::host::{self, File, Open};
use std::collections::HashMap;
use std::io::{self, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

/// `rc_convert::pieces::FILE`.
pub const FILE: &str = "recomp-pieces.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Piece {
    /// Where in the file it begins, and how long it is.
    start: u64,
    len: u64,
    /// Where it is: which source, where in it.
    source: u32,
    at: u64,
}

/// A file made of pieces.
#[derive(Debug)]
pub struct Made {
    pub len: u64,
    pieces: Vec<Piece>,
}

#[derive(Debug, Default)]
struct Table {
    root: PathBuf,
    sources: Vec<String>,
    /// By the path below the root, in lower case with `/`.
    files: HashMap<String, Arc<Made>>,
}

static TABLE: OnceLock<Table> = OnceLock::new();

/// Reads the list of the package in `root`, if it has one. Once, before its files are used.
pub fn load(root: &Path) {
    if let Some(text) = host::read_to_string(&root.join(FILE)) {
        let _ = TABLE.set(parse(root, &text));
    }
}

fn parse(root: &Path, text: &str) -> Table {
    let mut table = Table {
        root: root.to_path_buf(),
        ..Table::default()
    };
    let mut file: Option<(String, Made)> = None;
    let keep = |files: &mut HashMap<String, Arc<Made>>, f: Option<(String, Made)>| {
        if let Some((path, made)) = f {
            files.insert(path.to_ascii_lowercase(), Arc::new(made));
        }
    };
    for line in text.lines() {
        let (kind, rest) = line.split_once(' ').unwrap_or((line, ""));
        match kind {
            "s" => table.sources.push(rest.to_string()),
            "f" => {
                let (_, path) = rest.split_once(' ').unwrap_or(("", rest));
                let made = Made {
                    len: 0,
                    pieces: Vec::new(),
                };
                keep(&mut table.files, file.replace((path.to_string(), made)));
            }
            "p" => {
                let mut n = rest.split(' ').filter_map(|x| x.parse::<u64>().ok());
                if let (Some((_, made)), Some(source), Some(at), Some(len)) =
                    (&mut file, n.next(), n.next(), n.next())
                {
                    made.pieces.push(Piece {
                        start: made.len,
                        len,
                        source: source as u32,
                        at,
                    });
                    made.len += len;
                }
            }
            _ => {}
        }
    }
    keep(&mut table.files, file);
    table
}

/// The file at `path`, if it is made of pieces.
pub fn find(path: &Path) -> Option<Arc<Made>> {
    let table = TABLE.get()?;
    let below = path.strip_prefix(&table.root).ok()?;
    let key = below.to_string_lossy().replace('\\', "/");
    table.files.get(&key.to_ascii_lowercase()).cloned()
}

/// Such a file, open for reading.
#[derive(Debug)]
pub struct Reader {
    made: Arc<Made>,
    at: u64,
    open: Vec<(u32, File)>,
}

impl Reader {
    pub fn new(made: Arc<Made>) -> Reader {
        Reader {
            made,
            at: 0,
            open: Vec::new(),
        }
    }

    fn source(&mut self, source: u32) -> io::Result<&mut File> {
        let k = match self.open.iter().position(|o| o.0 == source) {
            Some(k) => k,
            None => {
                let table = TABLE.get().ok_or(io::ErrorKind::NotFound)?;
                let path = table.sources.get(source as usize);
                let path = table.root.join(path.ok_or(io::ErrorKind::NotFound)?);
                self.open
                    .push((source, File::open_stored(&path, Open::default())?));
                self.open.len() - 1
            }
        };
        Ok(&mut self.open[k].1)
    }

    /// As much as there is, up to the whole of `buf`.
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let made = self.made.clone();
        let mut done = 0;
        while done < buf.len() && self.at < made.len {
            let k = made.pieces.partition_point(|p| p.start <= self.at) - 1;
            let p = made.pieces[k];
            let into = self.at - p.start;
            let n = (buf.len() - done).min((p.len - into) as usize);
            let f = self.source(p.source)?;
            f.seek(SeekFrom::Start(p.at + into))?;
            let n = f.read(&mut buf[done..done + n])?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
            self.at += n as u64;
        }
        Ok(done)
    }

    pub fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.at.checked_add_signed(d),
            SeekFrom::End(d) => self.made.len.checked_add_signed(d),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_put_together() {
        let root = std::env::temp_dir().join(format!("rc-pieces-{}", std::process::id()));
        for (path, data) in [("lang/de/A.wav", "0123456789"), ("lang/en/a.WAV", "xyz")] {
            assert!(host::write(&root.join(path), data.as_bytes()));
        }
        let list = "s lang/de/A.wav\ns lang/en/a.WAV\nf 9 lang/en/a.WAV\n\
                    p 1 0 2\np 0 3 4\np 1 2 1\np 0 0 2\n";
        assert!(host::write(&root.join(FILE), list.as_bytes()));
        load(&root);
        let path = root.join("lang").join("en").join("A.wav");
        // (The name's case is the one of the folder's entry in `vfs`; here it is not looked up.)
        assert_eq!(host::metadata(&root.join("lang/en/a.WAV")).unwrap().len, 9);
        assert_eq!(host::read(&path).unwrap(), b"xy3456z01");
        assert_eq!(
            host::read(&root.join("lang/de/A.wav")).unwrap(),
            b"0123456789"
        );
        let mut f = File::open(&path, Open::default()).unwrap();
        let mut b = [0; 4];
        assert_eq!(f.seek(SeekFrom::End(-4)).unwrap(), 5);
        assert_eq!(f.read(&mut b).unwrap(), 4);
        assert_eq!(&b, b"6z01");
        assert_eq!(f.read(&mut b).unwrap(), 0);
        assert!(f.seek(SeekFrom::Current(-10)).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
