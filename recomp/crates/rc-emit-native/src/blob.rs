// SPDX-License-Identifier: MIT
//! The blob: compiled functions laid out and linked, with the tables the
//! runtime needs to load them (runtime/src/native.c reads this format).
//!
//! All numbers are little-endian u32.
//!
//! ```text
//! 0   "RCNATIVE"
//! 8   version (2)
//! 12  target id (Target::id)
//! 16  offset of rc_cpu.mem      (layout::MEM)
//! 20  offset of rc_cpu.helpers  (layout::HELPERS)
//! 24  function count
//! 28  trap message count
//! 32  module count
//! 36  offset of the code from the start of the blob (64-aligned)
//! 40  code size
//! 44  0; 1: the code is not in this blob but in another, several programs' ([`link_programs`]),
//!     the offsets of the functions are in that
//! 48  functions: (guest address, offset in the code), by address
//!     trap messages: (instruction address, number, length, bytes)
//!     modules: (length, bytes)   DLLs whose code is in the blob
//!     zeros up to the code
//!     code
//! ```

use std::collections::HashMap;

use crate::{Call, CallKind, Compiled, Error, Target, layout};

pub const MAGIC: &[u8; 8] = b"RCNATIVE";
pub const VERSION: u32 = 2;
const FUNC_ALIGN: usize = 16;

fn put(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn len32(n: usize, what: &str) -> Result<u32, Error> {
    u32::try_from(n).map_err(|_| Error(format!("{what}: {n} is too large")))
}

/// The functions by address, none twice.
fn in_order(funcs: &[Compiled]) -> Result<Vec<&Compiled>, Error> {
    let mut order: Vec<&Compiled> = funcs.iter().collect();
    order.sort_by_key(|f| f.addr);
    for w in order.windows(2) {
        if w[0].addr == w[1].addr {
            return Err(Error(format!("function {:#010x} twice", w[0].addr)));
        }
    }
    Ok(order)
}

fn not_compiled(f: &Compiled, target: u32) -> Error {
    Error(format!(
        "function {:#010x} calls {target:#010x}, which is not compiled",
        f.addr
    ))
}

/// `f`'s code at the end of `code`, at a function's boundary; where it is.
fn place(code: &mut Vec<u8>, f: &Compiled) -> usize {
    code.resize(code.len().div_ceil(FUNC_ALIGN) * FUNC_ALIGN, 0);
    let at = code.len();
    code.extend_from_slice(&f.code);
    at
}

/// The call at `site` of the code goes to `to`.
fn resolve(code: &mut [u8], c: &Call, site: usize, to: usize) -> Result<(), Error> {
    let d = to as i64 + c.addend - site as i64;
    match c.kind {
        CallKind::X64Rel32 => {
            let d =
                i32::try_from(d).map_err(|_| Error(format!("call at {site:#x} out of range")))?;
            code[site..site + 4].copy_from_slice(&d.to_le_bytes());
        }
        CallKind::Arm64Branch26 => {
            if d % 4 != 0 || !(-(1 << 27)..(1 << 27)).contains(&d) {
                return Err(Error(format!("call at {site:#x} out of range")));
            }
            let mut w = [0u8; 4];
            w.copy_from_slice(&code[site..site + 4]);
            let insn = u32::from_le_bytes(w);
            let insn = (insn & 0xfc00_0000) | (((d >> 2) as u32) & 0x03ff_ffff);
            code[site..site + 4].copy_from_slice(&insn.to_le_bytes());
        }
    }
    Ok(())
}

/// Lay out `funcs` (any order) and resolve the calls between them.
/// `modules` are the DLLs (file names) whose code is part of the program.
pub fn link(target: Target, funcs: &[Compiled], modules: &[String]) -> Result<Vec<u8>, Error> {
    let order = in_order(funcs)?;
    let mut code = Vec::new();
    let mut at: HashMap<u32, usize> = HashMap::with_capacity(order.len());
    for f in &order {
        at.insert(f.addr, place(&mut code, f));
    }
    for f in &order {
        for c in &f.calls {
            let to = *at.get(&c.target).ok_or_else(|| not_compiled(f, c.target))?;
            resolve(&mut code, c, at[&f.addr] + c.offset as usize, to)?;
        }
    }
    let at: Vec<usize> = order.iter().map(|f| at[&f.addr]).collect();
    blob(target, &order, &at, modules, Some(&code), code.len())
}

/// The name of the blob with the code of several programs, beside theirs.
pub const SHARED: &str = "*";

/// Several programs (their functions and modules) with one code: what they have in common is in it
/// once. Builds of a game share its libraries and much of its own code, and a program that holds
/// the code itself (iOS, the Switch) has little room. Returns the code, and for each program a
/// blob of its tables alone.
pub fn link_programs(
    target: Target,
    programs: &[(Vec<Compiled>, Vec<String>)],
) -> Result<(Vec<u8>, Vec<Vec<u8>>), Error> {
    // Every function of every program, its calls as numbers of functions.
    let orders = programs
        .iter()
        .map(|p| in_order(&p.0))
        .collect::<Result<Vec<_>, _>>()?;
    let all: Vec<&Compiled> = orders.iter().flatten().copied().collect();
    let mut calls: Vec<Vec<u32>> = Vec::with_capacity(all.len());
    let mut first = 0;
    for order in &orders {
        for f in order {
            let to = |c: &Call| {
                let k = order.binary_search_by_key(&c.target, |g| g.addr);
                k.map(|k| (first + k) as u32)
                    .map_err(|_| not_compiled(f, c.target))
            };
            calls.push(f.calls.iter().map(to).collect::<Result<_, _>>()?);
        }
        first += order.len();
    }
    // Two functions are the same if their code is, but for where its calls lead, and these lead to
    // functions that are the same. Begun with all that may be, and split until nothing changes.
    let mut class: Vec<u32> = {
        // (What a call site holds before it is resolved is the compiler's, the same for all.)
        type Shape<'a> = (&'a [u8], Vec<(u32, CallKind, i64)>);
        let mut seen: HashMap<Shape<'_>, u32> = HashMap::with_capacity(all.len());
        all.iter()
            .map(|f| {
                let calls = f.calls.iter().map(|c| (c.offset, c.kind, c.addend));
                let next = seen.len() as u32;
                *seen.entry((&f.code, calls.collect())).or_insert(next)
            })
            .collect()
    };
    let mut count = class.iter().max().map_or(0, |m| m + 1);
    loop {
        let mut seen: HashMap<(u32, Vec<u32>), u32> = HashMap::with_capacity(count as usize);
        let next: Vec<u32> = class
            .iter()
            .zip(&calls)
            .map(|(&own, calls)| {
                let calls = calls.iter().map(|&c| class[c as usize]).collect();
                let next = seen.len() as u32;
                *seen.entry((own, calls)).or_insert(next)
            })
            .collect();
        class = next;
        let now = seen.len() as u32;
        if now == count {
            break;
        }
        count = now;
    }
    // The first of each class is the one there.
    let mut code = Vec::new();
    let mut at = vec![usize::MAX; count as usize];
    let mut there = Vec::new();
    for (k, f) in all.iter().enumerate() {
        let a = &mut at[class[k] as usize];
        if *a == usize::MAX {
            *a = place(&mut code, f);
            there.push(k);
        }
    }
    for k in there {
        let from = at[class[k] as usize];
        for (c, &to) in all[k].calls.iter().zip(&calls[k]) {
            let to = at[class[to as usize] as usize];
            resolve(&mut code, c, from + c.offset as usize, to)?;
        }
    }
    let mut blobs = Vec::new();
    let mut first = 0;
    for (order, (_, modules)) in orders.iter().zip(programs) {
        let at: Vec<usize> = (first..first + order.len())
            .map(|k| at[class[k] as usize])
            .collect();
        blobs.push(blob(target, order, &at, modules, None, code.len())?);
        first += order.len();
    }
    Ok((code, blobs))
}

/// The blob of the functions `order`, which are `at` these places of the code; `code`: in this
/// blob.
fn blob(
    target: Target,
    order: &[&Compiled],
    at: &[usize],
    modules: &[String],
    code: Option<&[u8]>,
    code_size: usize,
) -> Result<Vec<u8>, Error> {
    let mut traps: Vec<&(u32, u32, String)> = order.iter().flat_map(|f| f.traps.iter()).collect();
    traps.sort_by_key(|t| (t.0, t.1));
    let mut tables = Vec::new();
    for (f, &at) in order.iter().zip(at) {
        put(&mut tables, f.addr);
        put(&mut tables, len32(at, "code offset")?);
    }
    for (addr, n, text) in &traps {
        put(&mut tables, *addr);
        put(&mut tables, *n);
        put(&mut tables, len32(text.len(), "trap message")?);
        tables.extend_from_slice(text.as_bytes());
    }
    for m in modules {
        put(&mut tables, len32(m.len(), "module name")?);
        tables.extend_from_slice(m.as_bytes());
    }

    let header = 48;
    let code_at = (header + tables.len()).div_ceil(64) * 64;
    let mut out = Vec::with_capacity(code_at + code.map_or(0, <[u8]>::len));
    out.extend_from_slice(MAGIC);
    put(&mut out, crate::VERSION);
    put(&mut out, target.id());
    put(&mut out, layout::MEM as u32);
    put(&mut out, layout::HELPERS as u32);
    put(&mut out, len32(order.len(), "functions")?);
    put(&mut out, len32(traps.len(), "trap messages")?);
    put(&mut out, len32(modules.len(), "modules")?);
    put(&mut out, len32(code_at, "code offset")?);
    put(&mut out, len32(code_size, "code size")?);
    put(&mut out, u32::from(code.is_none()));
    out.extend_from_slice(&tables);
    out.resize(code_at, 0);
    out.extend_from_slice(code.unwrap_or_default());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function: its code, the last word of which is a `bl` to each of `calls`.
    fn func(addr: u32, word: u32, calls: &[u32]) -> Compiled {
        let mut code = word.to_le_bytes().to_vec();
        let calls = calls
            .iter()
            .map(|&target| {
                code.extend_from_slice(&0x9400_0000u32.to_le_bytes());
                Call {
                    offset: code.len() as u32 - 4,
                    kind: CallKind::Arm64Branch26,
                    target,
                    addend: 0,
                }
            })
            .collect();
        Compiled {
            addr,
            code,
            calls,
            traps: Vec::new(),
        }
    }

    fn word(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    /// Where the functions of a blob are, in their order.
    fn places(b: &[u8]) -> Vec<u32> {
        (0..word(b, 24) as usize)
            .map(|k| word(b, 48 + 8 * k + 4))
            .collect()
    }

    #[test]
    fn programs_share_what_is_the_same() {
        let first = vec![
            func(0x10, 1, &[0x20, 0x30]),
            func(0x20, 2, &[]),
            func(0x30, 3, &[0x10]),
            func(0x40, 4, &[0x20]),
        ];
        // The same at other addresses, calling each other in a circle; but the last calls
        // another function, and so does the one that calls it.
        let second = vec![
            func(0x110, 1, &[0x120, 0x130]),
            func(0x120, 2, &[]),
            func(0x130, 3, &[0x110]),
            func(0x140, 4, &[0x150]),
            func(0x150, 5, &[]),
        ];
        let target = Target::Arm64Linux;
        let programs = [(first.clone(), vec!["A.DLL".into()]), (second, vec![])];
        let (code, blobs) = link_programs(target, &programs).unwrap();
        let (a, b) = (places(&blobs[0]), places(&blobs[1]));
        assert_eq!(a[..3], b[..3]);
        assert_ne!(a[3], b[3]);
        assert_eq!(a.len() + 2, code.len().div_ceil(FUNC_ALIGN));
        for (blob, calls) in [(&a, &[(0, 1), (0, 2), (2, 0), (3, 1)][..]), (&b, &[(3, 4)])] {
            for (n, &(from, to)) in calls.iter().enumerate() {
                let at = blob[from] as usize + if (from, to) == (0, 2) { 8 } else { 4 };
                let d = (word(&code, at) << 6) as i32 >> 4;
                assert_eq!(at as i64 + i64::from(d), i64::from(blob[to]), "call {n}");
            }
        }
        assert_eq!(
            (word(&blobs[0], 44), word(&blobs[0], 40)),
            (1, code.len() as u32)
        );
        // One alone has the same functions as linked by itself.
        let alone = link(target, &first, &[]).unwrap();
        assert_eq!(word(&alone, 44), 0);
        assert_eq!(places(&alone), a);
        assert!(link_programs(target, &[(vec![func(1, 1, &[9])], vec![])]).is_err());
    }
}
