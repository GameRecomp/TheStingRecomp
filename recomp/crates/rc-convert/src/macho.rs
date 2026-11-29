// SPDX-License-Identifier: MIT
//! iOS packages: the game's native code written into the shell program itself. iOS runs no code
//! that the program was not signed with, so the shell reserves a section for it,
//! `__TEXT,__rcode` (zeros), and the converter fills it; a sideloading tool (AltStore,
//! Sideloadly) signs the program with the code in it when it installs the package. The section
//! holds a directory and the blobs (`rc_runtime::native::section_blob` reads it): `RCCODES\0`,
//! the number of blobs (u32), an entry for each (the program's name, 64 bytes padded with zeros;
//! the blob's offset in the section and its length, u32 each), then the blobs.

use crate::Error;

/// The section the shell reserves for the code.
pub const SEGMENT: &str = "__TEXT";
pub const SECTION: &str = "__rcode";

const MAGIC: &[u8; 8] = b"RCCODES\0";
const ENTRY: usize = 72;
/// The blobs' alignment in the section (their code is 64-aligned within them).
const BLOB_ALIGN: usize = 64;

/// A 64-bit Mach-O program's section `segment,section`: its file offset and size.
pub fn find_section(bin: &[u8], segment: &str, section: &str) -> Option<(usize, usize)> {
    const MH_MAGIC_64: u32 = 0xfeed_facf;
    const LC_SEGMENT_64: u32 = 0x19;
    let rd32 = |o: usize| Some(u32::from_le_bytes(bin.get(o..o + 4)?.try_into().ok()?));
    let rd64 = |o: usize| Some(u64::from_le_bytes(bin.get(o..o + 8)?.try_into().ok()?));
    let name = |o: usize| -> Option<&[u8]> {
        let n = bin.get(o..o + 16)?;
        Some(&n[..n.iter().position(|&b| b == 0).unwrap_or(16)])
    };
    if rd32(0)? != MH_MAGIC_64 {
        return None;
    }
    let ncmds = rd32(16)? as usize;
    let mut at = 32;
    for _ in 0..ncmds {
        let (cmd, size) = (rd32(at)?, rd32(at + 4)? as usize);
        if cmd == LC_SEGMENT_64 && name(at + 8)? == segment.as_bytes() {
            let nsects = rd32(at + 64)? as usize;
            for s in 0..nsects {
                let sect = at + 72 + s * 80;
                if name(sect)? == section.as_bytes() {
                    let size = rd64(sect + 40)? as usize;
                    let offset = rd32(sect + 48)? as usize;
                    return (offset.checked_add(size)? <= bin.len()).then_some((offset, size));
                }
            }
        }
        if size == 0 {
            return None;
        }
        at += size;
    }
    None
}

/// `bin` with its code section holding `blobs` (the program's lower-case name, the blob).
pub fn fill(bin: &[u8], blobs: &[(String, &[u8])]) -> Result<Vec<u8>, Error> {
    let (offset, size) = find_section(bin, SEGMENT, SECTION)
        .ok_or("the iOS shell has no code section (__TEXT,__rcode): a shell for another system?")?;
    let mut section = Vec::with_capacity(size);
    section.extend_from_slice(MAGIC);
    section.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
    let mut at = (12 + blobs.len() * ENTRY).div_ceil(BLOB_ALIGN) * BLOB_ALIGN;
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
        section.extend_from_slice(&entry);
        places.push(at);
        at = (at + blob.len()).div_ceil(BLOB_ALIGN) * BLOB_ALIGN;
    }
    if at > size {
        return Err(format!(
            "the game's code ({:.1} MB) does not fit the iOS shell's code section ({:.1} MB)",
            at as f64 / 1e6,
            size as f64 / 1e6
        ));
    }
    section.resize(size, 0);
    for ((_, blob), &place) in blobs.iter().zip(&places) {
        section[place..place + blob.len()].copy_from_slice(blob);
    }
    let mut out = bin.to_vec();
    out[offset..offset + size].copy_from_slice(&section);
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A minimal 64-bit Mach-O: one `__TEXT` segment with `__text` and `__rcode` (`size` zeros
    /// at the end of the file).
    pub(crate) fn program(size: usize) -> Vec<u8> {
        let mut b = Vec::new();
        let put32 = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
        let put64 = |b: &mut Vec<u8>, v: u64| b.extend_from_slice(&v.to_le_bytes());
        let name = |b: &mut Vec<u8>, n: &str| {
            let mut a = [0u8; 16];
            a[..n.len()].copy_from_slice(n.as_bytes());
            b.extend_from_slice(&a);
        };
        let cmdsize = 72 + 2 * 80;
        let header = 32 + cmdsize;
        put32(&mut b, 0xfeed_facf);
        put32(&mut b, 0x0100_000c); // ARM64
        put32(&mut b, 0);
        put32(&mut b, 2); // executable
        put32(&mut b, 1);
        put32(&mut b, cmdsize as u32);
        put32(&mut b, 0);
        put32(&mut b, 0);
        put32(&mut b, 0x19);
        put32(&mut b, cmdsize as u32);
        name(&mut b, "__TEXT");
        for _ in 0..4 {
            put64(&mut b, 0);
        }
        for _ in 0..2 {
            put32(&mut b, 5);
        }
        put32(&mut b, 2);
        put32(&mut b, 0);
        for (sect, off, len) in [("__text", header, 16usize), ("__rcode", header + 16, size)] {
            name(&mut b, sect);
            name(&mut b, "__TEXT");
            put64(&mut b, 0);
            put64(&mut b, len as u64);
            put32(&mut b, off as u32);
            for _ in 0..7 {
                put32(&mut b, 0);
            }
        }
        b.resize(header + 16 + size, 0);
        b
    }

    #[test]
    fn the_code_goes_into_the_section() {
        let bin = program(4096);
        let (off, size) = find_section(&bin, SEGMENT, SECTION).unwrap();
        assert_eq!(size, 4096);
        let blob = vec![7u8; 1000];
        let out = fill(&bin, &[("technomage.exe".into(), &blob)]).unwrap();
        assert_eq!(out.len(), bin.len());
        assert_eq!(&out[..off], &bin[..off]);
        let section = &out[off..off + size];
        assert_eq!(&section[..8], MAGIC);
        assert_eq!(u32::from_le_bytes(section[8..12].try_into().unwrap()), 1);
        assert_eq!(&section[12..26], b"technomage.exe");
        let at = u32::from_le_bytes(section[76..80].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(section[80..84].try_into().unwrap()) as usize;
        assert_eq!(at % BLOB_ALIGN, 0);
        assert_eq!(&section[at..at + len], &blob[..]);
        // Too large.
        assert!(fill(&bin, &[("x".into(), &vec![1u8; 5000])]).is_err());
        // Not a Mach-O.
        assert!(find_section(&[0u8; 64], SEGMENT, SECTION).is_none());
    }
}
