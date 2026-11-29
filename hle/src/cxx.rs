// SPDX-License-Identifier: MIT
//! Exception handling of MSVCRT 6, on kernel32's SEH (`RaiseException`, `RtlUnwind` over the
//! guest's `fs:[0]` chain): what a static CRT brings as code (TechnoMageRecomp lifts it), a CRT
//! DLL brings as imports, so they are HLE here.
//!
//! - `_except_handler3`: `__try`/`__except`/`__finally` frames (registration `prev, handler,
//!   scope table, try level` at `ebp-0x10`; the scope table's entries `enclosing level, filter,
//!   handler`). A filter and a `__finally` block are called as functions with the frame's `ebp`;
//!   an `__except` block is entered by continuing at its address in that frame (it resets `esp`
//!   itself from `[ebp-0x18]`).
//! - C++: `_CxxThrowException(object, throw info)` raises `0xE06D7363` with the magic
//!   `0x19930520`, the object and its throw info. `__CxxFrameHandler` (reached through a thunk
//!   with `eax` = the function's `FuncInfo`) runs the unwind map down to a state when unwinding;
//!   for a C++ exception it finds the try block around the frame's state, the first catch whose
//!   type the throw info lists (by type descriptor name; `catch (...)` takes everything), copies
//!   the object into the catch's variable, unwinds the frames inside and its own state, calls
//!   the catch block (a function with the frame's `ebp` that returns where to continue),
//!   destroys the object and continues there with `esp` from `[ebp-0x10]`.
//! - `_EH_prolog`: MFC's frame set-up for functions with C++ unwinding.

#![allow(non_snake_case)]

use crate::msvcrt::arg;
use rc_runtime::cpu::{Cpu, EAX, EBP, ECX, ESP};
use rc_runtime::dispatch;
use rc_runtime::imports::{self, ret_cdecl};
use rc_runtime::mem::Mem;
use std::cell::RefCell;

const EXCEPTION_UNWINDING: u32 = 0x2;
const EXCEPTION_EXIT_UNWIND: u32 = 0x4;
const EXCEPTION_NONCONTINUABLE: u32 = 0x1;
const CONTINUE_SEARCH: u32 = 1;
const CONTINUE_EXECUTION: u32 = 0;

pub const CXX_EXCEPTION: u32 = 0xe06d_7363;
const CXX_MAGIC: u32 = 0x1993_0520;

/// Call a funclet (a filter, a `__finally` block, an unwind action, a catch block) with the
/// frame's `ebp`; its `eax`.
fn funclet(c: &mut Cpu, addr: u32, ebp: u32) -> u32 {
    let saved = c.r[EBP];
    c.r[EBP] = ebp;
    let r = dispatch::call_guest(c, addr, &[]);
    if c.unwind == 0 {
        c.r[EBP] = saved;
    }
    r
}

/// Unwind the SEH frames inside `frame` (kernel32's `RtlUnwind` with the exception's record).
fn global_unwind(c: &mut Cpu, frame: u32, rec: u32) {
    let f = imports::address("kernel32.dll", "RtlUnwind");
    dispatch::call_guest(c, f, &[frame, 0, rec, 0]);
}

/// Continue at `target` in the frame whose `ebp` is `ebp` (`esp` as the code there sets it).
fn continue_at(c: &mut Cpu, ebp: u32, esp: u32, target: u32) {
    c.r[EBP] = ebp;
    c.r[ESP] = esp;
    dispatch::unwind_begin(c, target);
}

// --- __try / __except / __finally --------------------------------------------------------------

/// Run the `__finally` blocks of `frame` from its try level down to `stop`.
fn local_unwind(c: &mut Cpu, frame: u32, stop: u32) {
    let m = c.mem();
    let table = m.ld32(frame + 8);
    let ebp = frame + 0x10;
    loop {
        let level = m.ld32(frame + 12);
        if level == u32::MAX || level == stop {
            break;
        }
        let e = table + 12 * level;
        let (enclosing, filter, handler) = (m.ld32(e), m.ld32(e + 4), m.ld32(e + 8));
        m.st32(frame + 12, enclosing);
        if filter == 0 {
            funclet(c, handler, ebp);
        }
    }
}

/// `_except_handler3(record, frame, context, dispatcher context)`.
fn _except_handler3(c: &mut Cpu) {
    let m = c.mem();
    let (rec, frame, ctx) = (arg(c, 0), arg(c, 1), arg(c, 2));
    let entry_esp = c.r[ESP];
    let ebp = frame + 0x10;
    if m.ld32(rec + 4) & (EXCEPTION_UNWINDING | EXCEPTION_EXIT_UNWIND) != 0 {
        local_unwind(c, frame, u32::MAX);
        c.r[ESP] = entry_esp;
        return ret_cdecl(c, CONTINUE_SEARCH);
    }
    // EXCEPTION_POINTERS for GetExceptionInformation(), at [ebp-0x14].
    let xp = (entry_esp - 0x20) & !3;
    m.st32(xp, rec);
    m.st32(xp + 4, ctx);
    m.st32(frame - 4, xp);
    c.r[ESP] = xp - 0x10;
    let table = m.ld32(frame + 8);
    let mut level = m.ld32(frame + 12);
    while level != u32::MAX {
        let e = table + 12 * level;
        let (enclosing, filter, handler) = (m.ld32(e), m.ld32(e + 4), m.ld32(e + 8));
        if filter != 0 {
            let r = funclet(c, filter, ebp) as i32;
            if c.unwind != 0 {
                return;
            }
            if r < 0 {
                c.r[ESP] = entry_esp;
                return ret_cdecl(c, CONTINUE_EXECUTION);
            }
            if r > 0 {
                global_unwind(c, frame, rec);
                local_unwind(c, frame, level);
                m.st32(frame + 12, enclosing);
                let esp = m.ld32(frame - 8);
                return continue_at(c, ebp, esp, handler);
            }
        }
        level = enclosing;
    }
    c.r[ESP] = entry_esp;
    ret_cdecl(c, CONTINUE_SEARCH);
}

// --- C++ ---------------------------------------------------------------------------------------

// The exceptions being handled on this thread (for `throw;` inside a catch block): object and
// throw info.
thread_local! {
    static CURRENT: RefCell<Vec<(u32, u32)>> = const { RefCell::new(Vec::new()) };
}

/// `_CxxThrowException(object, throw info)`; `throw;` passes zeros and rethrows the current one.
fn _CxxThrowException(c: &mut Cpu) {
    let m = c.mem();
    let (mut obj, mut info) = (arg(c, 0), arg(c, 1));
    if info == 0 {
        match CURRENT.with(|s| s.borrow().last().copied()) {
            Some((o, i)) => {
                obj = o;
                info = i;
            }
            None => dispatch::fatal("throw; outside a catch block"),
        }
    }
    let params = (c.r[ESP] - 0x20) & !3;
    m.st32(params, CXX_MAGIC);
    m.st32(params + 4, obj);
    m.st32(params + 8, info);
    let saved = c.r[ESP];
    c.r[ESP] = params - 0x10;
    let f = imports::address("kernel32.dll", "RaiseException");
    dispatch::call_guest(c, f, &[CXX_EXCEPTION, EXCEPTION_NONCONTINUABLE, 3, params]);
    if c.unwind != 0 {
        return; // caught: the lifted code returns up to the catch's frame
    }
    c.r[ESP] = saved;
    dispatch::fatal("a C++ exception was not caught");
}

struct FuncInfo {
    max_state: u32,
    unwind_map: u32,
    n_try: u32,
    try_map: u32,
}

fn func_info(m: Mem, p: u32) -> Option<FuncInfo> {
    if m.ld32(p) != CXX_MAGIC {
        return None;
    }
    Some(FuncInfo {
        max_state: m.ld32(p + 4),
        unwind_map: m.ld32(p + 8),
        n_try: m.ld32(p + 12),
        try_map: m.ld32(p + 16),
    })
}

/// Run the unwind map's actions from the frame's state down to `target`.
fn unwind_to_state(c: &mut Cpu, frame: u32, fi: &FuncInfo, target: i32) {
    let m = c.mem();
    let ebp = frame + 0xc;
    let mut state = m.ld32(frame + 8) as i32;
    while state != target && state >= 0 && (state as u32) < fi.max_state {
        let e = fi.unwind_map + 8 * state as u32;
        let (next, action) = (m.ld32(e) as i32, m.ld32(e + 4));
        m.st32(frame + 8, next as u32);
        if action != 0 {
            funclet(c, action, ebp);
            if c.unwind != 0 {
                return;
            }
        }
        state = next;
    }
    m.st32(frame + 8, target as u32);
}

fn type_name(m: Mem, td: u32) -> Vec<u8> {
    m.cstr(td + 8, 512)
}

/// The catchable type of the throw info that the handler's type takes, if any.
fn catchable_for(m: Mem, handler_type: u32, info: u32) -> Option<u32> {
    let array = m.ld32(info + 12);
    let n = m.ld32(array);
    let want = type_name(m, handler_type);
    (0..n).map(|i| m.ld32(array + 4 + 4 * i)).find(|&ct| {
        let td = m.ld32(ct + 4);
        td == handler_type || type_name(m, td) == want
    })
}

/// Copy the thrown object into the catch's variable at `ebp + disp`.
fn copy_catch_object(c: &mut Cpu, obj: u32, ct: u32, adjectives: u32, dst: u32) {
    let m = c.mem();
    let (props, mdisp, pdisp) = (m.ld32(ct), m.ld32(ct + 8) as i32, m.ld32(ct + 12) as i32);
    let size = m.ld32(ct + 20);
    let copy = m.ld32(ct + 24);
    // The object adjusted to the caught class (no virtual bases: pdisp < 0).
    let adjusted = if pdisp < 0 {
        obj.wrapping_add(mdisp as u32)
    } else {
        obj
    };
    if props & 1 != 0 {
        // A simple type (or a pointer): its bytes.
        let mut b = vec![0u8; size as usize];
        m.read(obj, &mut b);
        if size == 4 && pdisp < 0 {
            // A pointer to a class: adjust what it points to.
            let p = m.ld32(obj);
            m.st32(
                dst,
                if p == 0 {
                    0
                } else {
                    p.wrapping_add(mdisp as u32)
                },
            );
        } else {
            m.write(dst, &b);
        }
    } else if adjectives & 8 != 0 {
        m.st32(dst, adjusted); // by reference
    } else if copy != 0 {
        c.r[ECX] = dst;
        if props & 4 != 0 {
            dispatch::call_guest(c, copy, &[adjusted, 1]);
        } else {
            dispatch::call_guest(c, copy, &[adjusted]);
        }
    } else {
        let mut b = vec![0u8; size as usize];
        m.read(adjusted, &mut b);
        m.write(dst, &b);
    }
}

/// `__CxxFrameHandler(record, frame, context, dispatcher context)`, `eax` = the `FuncInfo`.
fn __CxxFrameHandler(c: &mut Cpu) {
    let m = c.mem();
    let fip = c.r[EAX];
    let (rec, frame) = (arg(c, 0), arg(c, 1));
    let entry_esp = c.r[ESP];
    let Some(fi) = func_info(m, fip) else {
        return ret_cdecl(c, CONTINUE_SEARCH);
    };
    let flags = m.ld32(rec + 4);
    if flags & (EXCEPTION_UNWINDING | EXCEPTION_EXIT_UNWIND) != 0 {
        if fi.max_state > 0 {
            unwind_to_state(c, frame, &fi, -1);
        }
        c.r[ESP] = entry_esp;
        return ret_cdecl(c, CONTINUE_SEARCH);
    }
    let code = m.ld32(rec);
    let is_cxx = code == CXX_EXCEPTION && m.ld32(rec + 16) == 3 && m.ld32(rec + 20) == CXX_MAGIC;
    let (obj, info) = if is_cxx {
        (m.ld32(rec + 24), m.ld32(rec + 28))
    } else {
        (0, 0)
    };
    let state = m.ld32(frame + 8) as i32;
    let ebp = frame + 0xc;
    c.r[ESP] = (entry_esp - 0x40) & !3;
    for t in 0..fi.n_try {
        let tb = fi.try_map + 20 * t;
        let (low, high) = (m.ld32(tb) as i32, m.ld32(tb + 4) as i32);
        if state < low || state > high {
            continue;
        }
        let (n_catch, handlers) = (m.ld32(tb + 12), m.ld32(tb + 16));
        for h in 0..n_catch {
            let ht = handlers + 16 * h;
            let (adjectives, ptype, disp, address) =
                (m.ld32(ht), m.ld32(ht + 4), m.ld32(ht + 8), m.ld32(ht + 12));
            let ct = if ptype == 0 {
                None // catch (...)
            } else if is_cxx {
                match catchable_for(m, ptype, info) {
                    Some(ct) => Some(ct),
                    None => continue,
                }
            } else {
                continue; // only catch (...) takes a structured exception
            };
            if let Some(ct) = ct {
                if disp != 0 {
                    copy_catch_object(c, obj, ct, adjectives, ebp.wrapping_add(disp));
                }
            }
            global_unwind(c, frame, rec);
            unwind_to_state(c, frame, &fi, low);
            m.st32(frame + 8, (high + 1) as u32);
            if is_cxx {
                CURRENT.with(|s| s.borrow_mut().push((obj, info)));
            }
            let cont = funclet(c, address, ebp);
            if is_cxx {
                CURRENT.with(|s| s.borrow_mut().pop());
            }
            if c.unwind != 0 {
                return; // the catch block threw again
            }
            // The object's destructor, after the catch block.
            let dtor = if is_cxx { m.ld32(info + 4) } else { 0 };
            if dtor != 0 && obj != 0 {
                c.r[ECX] = obj;
                dispatch::call_guest(c, dtor, &[]);
            }
            let esp = m.ld32(frame - 4);
            if rc_runtime::host::env("RC_TRACE").is_some_and(|t| t.contains("eh")) {
                rc_runtime::log!(
                    "[eh] caught in frame {frame:#x} (ebp {ebp:#x}, state {state}) by {address:#x}: continues at {cont:#x}, esp {esp:#x}"
                );
            }
            return continue_at(c, ebp, esp, cont);
        }
    }
    c.r[ESP] = entry_esp;
    ret_cdecl(c, CONTINUE_SEARCH);
}

/// `_EH_prolog` (`eax` = the frame's handler): pushes the state -1, the handler and the old
/// `fs:[0]`, links the record, saves `ebp` in the return address's slot and makes `ebp` point
/// there; the caller continues with `esp` below the record.
fn _EH_prolog(c: &mut Cpu) {
    let m = c.mem();
    let e = c.r[ESP];
    let handler = c.r[EAX];
    let ret = m.ld32(e);
    m.st32(e - 4, u32::MAX);
    m.st32(e - 8, handler);
    m.st32(e - 12, m.ld32(c.fs_base));
    m.st32(c.fs_base, e - 12);
    m.st32(e, c.r[EBP]);
    c.r[EBP] = e;
    c.r[EAX] = ret;
    // As `push eax; ret`: the return pops nothing more, so esp ends at the record.
    c.r[ESP] = e - 16;
    m.st32(e - 16, ret);
    c.r[ESP] += 4;
}

pub fn register() {
    imports::register(
        "msvcrt.dll",
        &[
            (
                "_except_handler3",
                _except_handler3 as rc_runtime::dispatch::GuestFn,
            ),
            ("__CxxFrameHandler", __CxxFrameHandler),
            ("_CxxThrowException", _CxxThrowException),
            ("_EH_prolog", _EH_prolog),
        ],
    );
}
