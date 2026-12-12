// SPDX-License-Identifier: MIT
//! Native code (`native`) described to the debugger, through GDB's JIT interface: without it gdb
//! knows nothing of code that no file holds, shows it as `??` and loses the call stack there.
//!
//! The debugger puts a breakpoint on `__jit_debug_register_code` and reads
//! `__jit_debug_descriptor` when it is hit (both names are the interface's); the entry points to an
//! object file in memory. Ours is a small ELF with no code in it: a symbol for each function,
//! named by its guest address (`f_0053fe41`, also good for `break`), and the call frame
//! information of the one prologue Cranelift writes. x86-64 Linux; elsewhere nothing is done.

#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use std::ptr::{null, null_mut};
use std::sync::Mutex;

#[repr(C)]
struct CodeEntry {
    next: *mut CodeEntry,
    prev: *mut CodeEntry,
    file: *const u8,
    size: u64,
}

#[repr(C)]
struct Descriptor {
    version: u32,
    action: u32,
    relevant: *mut CodeEntry,
    first: *mut CodeEntry,
}

const REGISTER: u32 = 1;

#[no_mangle]
static mut __jit_debug_descriptor: Descriptor = Descriptor {
    version: 1,
    action: 0,
    relevant: null_mut(),
    first: null_mut(),
};

/// The debugger's breakpoint: called after each change of the descriptor.
#[no_mangle]
#[inline(never)]
extern "C" fn __jit_debug_register_code() {
    // Something the compiler keeps, so that neither the function nor its calls go away.
    std::hint::black_box(());
}

/// Cranelift's prologue: `push rbp; mov rbp, rsp`.
const PROLOGUE: [u8; 4] = [0x55, 0x48, 0x89, 0xe5];

/// Describe the functions of `code`, loaded for good: (guest address, offset), by offset.
pub fn describe(code: &'static [u8], functions: &[(u32, usize)]) {
    let file: &'static [u8] = Box::leak(object(code, functions).into_boxed_slice());
    static LOCK: Mutex<()> = Mutex::new(());
    let _one = LOCK.lock().expect("the debugger's list");
    let d = &raw mut __jit_debug_descriptor;
    // SAFETY: only this function touches the descriptor, under the lock; the debugger reads it
    // while the program stands in `__jit_debug_register_code`. Entries and files are leaked.
    unsafe {
        let first = (*d).first;
        let entry = Box::leak(Box::new(CodeEntry {
            next: first,
            prev: null_mut(),
            file: file.as_ptr(),
            size: file.len() as u64,
        }));
        if !first.is_null() {
            (*first).prev = entry;
        }
        (*d).first = entry;
        (*d).relevant = entry;
        (*d).action = REGISTER;
    }
    __jit_debug_register_code();
}

/// The ELF object: `.text` (where the code is, no bytes), `.symtab`, `.strtab`, `.debug_frame`,
/// `.shstrtab`.
fn object(code: &[u8], functions: &[(u32, usize)]) -> Vec<u8> {
    let base = if code.is_empty() {
        null()
    } else {
        code.as_ptr()
    } as u64;
    let mut strtab = vec![0u8];
    let mut symtab = vec![0u8; 24];
    let mut frame = cie();
    for (i, &(addr, at)) in functions.iter().enumerate() {
        let end = functions.get(i + 1).map_or(code.len(), |n| n.1);
        let name = strtab.len() as u32;
        strtab.extend_from_slice(format!("f_{addr:08x}\0").as_bytes());
        symtab.extend_from_slice(&name.to_le_bytes());
        // STB_GLOBAL, STT_FUNC; default visibility; section 1.
        symtab.extend_from_slice(&[0x12, 0, 1, 0]);
        symtab.extend_from_slice(&(base + at as u64).to_le_bytes());
        symtab.extend_from_slice(&((end - at) as u64).to_le_bytes());
        let framed = code[at..end].starts_with(&PROLOGUE);
        fde(&mut frame, base + at as u64, (end - at) as u64, framed);
    }

    const NAMES: &[u8] = b"\0.text\0.symtab\0.strtab\0.debug_frame\0.shstrtab\0";
    let name = |s: &str| {
        let n = NAMES.windows(s.len()).position(|w| w == s.as_bytes());
        n.expect("a section's name") as u32
    };
    let mut out = vec![0u8; 64];
    let mut put = |bytes: &[u8]| {
        out.resize(out.len().next_multiple_of(8), 0);
        let at = out.len() as u64;
        out.extend_from_slice(bytes);
        (at, bytes.len() as u64)
    };
    let (symtab, strtab, frame, names) = (put(&symtab), put(&strtab), put(&frame), put(NAMES));
    // name, type, flags, address, (offset, size), link, info, alignment, entry size
    type Section = (u32, u32, u64, u64, (u64, u64), u32, u32, u64, u64);
    let sections: [Section; 6] = [
        (0, 0, 0, 0, (0, 0), 0, 0, 0, 0),
        // SHT_NOBITS; SHF_ALLOC | SHF_EXECINSTR
        (
            name(".text"),
            8,
            6,
            base,
            (64, code.len() as u64),
            0,
            0,
            16,
            0,
        ),
        // SHT_SYMTAB, its strings in section 3, no local symbol after the first
        (name(".symtab"), 2, 0, 0, symtab, 3, 1, 8, 24),
        (name(".strtab"), 3, 0, 0, strtab, 0, 0, 1, 0),
        (name(".debug_frame"), 1, 0, 0, frame, 0, 0, 8, 0),
        (name(".shstrtab"), 3, 0, 0, names, 0, 0, 1, 0),
    ];
    out.resize(out.len().next_multiple_of(8), 0);
    let table = out.len() as u64;
    for (name, kind, flags, addr, (at, size), link, info, align, entry) in sections {
        out.extend_from_slice(&name.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        for v in [flags, addr, at, size] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&link.to_le_bytes());
        out.extend_from_slice(&info.to_le_bytes());
        out.extend_from_slice(&align.to_le_bytes());
        out.extend_from_slice(&entry.to_le_bytes());
    }
    // The header: 64 bits, little-endian, ET_EXEC (the addresses are final), x86-64.
    out[..8].copy_from_slice(b"\x7fELF\x02\x01\x01\0");
    out[16..18].copy_from_slice(&2u16.to_le_bytes());
    out[18..20].copy_from_slice(&62u16.to_le_bytes());
    out[20..24].copy_from_slice(&1u32.to_le_bytes());
    out[40..48].copy_from_slice(&table.to_le_bytes());
    out[52..54].copy_from_slice(&64u16.to_le_bytes());
    out[58..60].copy_from_slice(&64u16.to_le_bytes());
    out[60..62].copy_from_slice(&(sections.len() as u16).to_le_bytes());
    out[62..64].copy_from_slice(&5u16.to_le_bytes());
    out
}

// DWARF's registers on x86-64, and the instructions used.
const RBP: u8 = 6;
const RSP: u8 = 7;
const RETURN: u8 = 16;
const ADVANCE: u8 = 0x40;
const OFFSET: u8 = 0x80;
const DEF_CFA: u8 = 0x0c;
const DEF_CFA_REGISTER: u8 = 0x0d;
const DEF_CFA_OFFSET: u8 = 0x0e;

/// An entry's length and bytes, filled with DW_CFA_nop up to 8 bytes.
fn record(out: &mut Vec<u8>, body: &[u8]) {
    let len = (4 + body.len()).next_multiple_of(8) - 4;
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(body);
    out.resize(out.len() + len - body.len(), 0);
}

/// What all functions share: at the entry the caller's frame ends 8 bytes above the stack
/// pointer, below the return address.
fn cie() -> Vec<u8> {
    let mut body = u32::MAX.to_le_bytes().to_vec();
    // Version 1, no augmentation, code in steps of 1, data in steps of -8 (SLEB128).
    body.extend_from_slice(&[1, 0, 1, 0x78, RETURN]);
    body.extend_from_slice(&[DEF_CFA, RSP, 8, OFFSET | RETURN, 1]);
    let mut out = Vec::new();
    record(&mut out, &body);
    out
}

/// One function; `framed` with Cranelift's prologue, else a leaf that leaves the stack alone.
fn fde(out: &mut Vec<u8>, at: u64, size: u64, framed: bool) {
    let mut body = 0u32.to_le_bytes().to_vec();
    body.extend_from_slice(&at.to_le_bytes());
    body.extend_from_slice(&size.to_le_bytes());
    if framed {
        body.extend_from_slice(&[ADVANCE | 1, DEF_CFA_OFFSET, 16, OFFSET | RBP, 2]);
        body.extend_from_slice(&[ADVANCE | 3, DEF_CFA_REGISTER, RBP]);
    }
    record(out, &body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_object_names_each_function() {
        let mut code = vec![0x90u8; 48];
        code[..4].copy_from_slice(&PROLOGUE);
        let o = object(&code, &[(0x0053_fe41, 0), (0x0054_0020, 32)]);
        let rd = |at: usize| u64::from_le_bytes(o[at..at + 8].try_into().unwrap()) as usize;
        let section = |i: usize| {
            let h = rd(40) + 64 * i;
            (rd(h + 16), rd(h + 24), rd(h + 32))
        };
        assert_eq!(&o[..4], b"\x7fELF");
        assert_eq!(section(1).0, code.as_ptr() as usize);
        let (_, symbols, size) = section(2);
        assert_eq!(size, 3 * 24);
        assert_eq!(rd(symbols + 24 + 8), code.as_ptr() as usize);
        assert_eq!(rd(symbols + 24 + 16), 32);
        assert_eq!(rd(symbols + 48 + 16), 16);
        let (_, names, size) = section(3);
        assert_eq!(&o[names..names + size], b"\0f_0053fe41\0f_00540020\0");
        // The call frame information: entries of whole 8 bytes up to the section's end.
        let (_, frame, size) = section(4);
        let (mut p, mut n) = (frame, 0);
        while p < frame + size {
            p += 4 + u32::from_le_bytes(o[p..p + 4].try_into().unwrap()) as usize;
            assert_eq!((p - frame) % 8, 0);
            n += 1;
        }
        assert_eq!((p, n), (frame + size, 3));
    }
}
