// SPDX-License-Identifier: MIT
//! Indirect calls and jumps: patches first, then the sorted tables of the lifted binaries, then
//! the import resolver (reserved import addresses → HLE). As the sister projects' `dispatch.c`.

use crate::cpu::{Cpu, EBP, ESP};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::RwLock;

pub use rc_abi::lifted::GuestFn;

/// Finds the HLE function behind a reserved import address.
pub type ImportResolver = fn(u32) -> Option<GuestFn>;

/// What an address resolves to: a Rust function (lifted Rust, HLE) or native code.
#[derive(Clone, Copy)]
enum Callable {
    Rust(GuestFn),
    Native(crate::native::NativeFn),
}

impl Callable {
    fn call(self, c: &mut Cpu) {
        match self {
            Callable::Rust(f) => f(c),
            Callable::Native(f) => {
                if c.helpers.is_null() {
                    crate::native::bind(c);
                }
                // SAFETY: native code from a loaded blob takes the CPU state's address, valid
                // and exclusively ours for the call.
                unsafe { f(c) }
            }
        }
    }
}

#[derive(Default)]
struct Registry {
    tables: Vec<&'static [(u32, GuestFn)]>,
    native: Vec<&'static [(u32, crate::native::NativeFn)]>,
    hooks: Vec<(u32, GuestFn)>,
    points: Vec<(u32, GuestFn)>,
    resolver: Option<ImportResolver>,
}

static REGISTRY: RwLock<Registry> = RwLock::new(Registry {
    tables: Vec::new(),
    native: Vec::new(),
    hooks: Vec::new(),
    points: Vec::new(),
    resolver: None,
});

/// What was found at the addresses asked for last, in a table: asked thousands of times a frame. Guest
/// threads run one at a time, so one table does for all, and no lock.
struct Found {
    /// 0: none.
    addr: AtomicU32,
    native: AtomicU32,
    f: AtomicUsize,
}

const FOUND: usize = 4096;

static LAST: [Found; FOUND] = [const {
    Found {
        addr: AtomicU32::new(0),
        native: AtomicU32::new(0),
        f: AtomicUsize::new(0),
    }
}; FOUND];

impl Found {
    fn at(addr: u32) -> &'static Found {
        &LAST[((addr ^ (addr >> 12)) as usize) & (FOUND - 1)]
    }

    #[inline]
    fn get(&self, addr: u32) -> Option<Callable> {
        if self.addr.load(Ordering::Acquire) != addr || addr == 0 {
            return None;
        }
        let f = self.f.load(Ordering::Relaxed);
        // SAFETY: only `set` stores here, a function of the kind it says.
        Some(unsafe {
            if self.native.load(Ordering::Relaxed) != 0 {
                Callable::Native(std::mem::transmute::<usize, crate::native::NativeFn>(f))
            } else {
                Callable::Rust(std::mem::transmute::<usize, GuestFn>(f))
            }
        })
    }

    fn set(&self, addr: u32, f: Callable) {
        self.addr.store(0, Ordering::Release);
        let (native, f) = match f {
            Callable::Rust(f) => (0, f as usize),
            Callable::Native(f) => (1, f as usize),
        };
        self.native.store(native, Ordering::Relaxed);
        self.f.store(f, Ordering::Relaxed);
        self.addr.store(addr, Ordering::Release);
    }
}

/// (With the registry locked.)
fn changed() {
    LAST.iter().for_each(|f| f.addr.store(0, Ordering::Release));
    crate::imports::forget();
}

/// Add a lifted binary's table (sorted by address).
pub fn add_lifted(table: &'static [(u32, GuestFn)]) {
    let mut r = REGISTRY.write().expect("registry");
    r.tables.push(table);
    changed();
}

/// Add a table of native code (sorted by address).
pub fn add_native(table: &'static [(u32, crate::native::NativeFn)]) {
    let mut r = REGISTRY.write().expect("registry");
    r.native.push(table);
    changed();
}

/// Remove every table, hook, point and the resolver (tests).
pub fn reset() {
    let mut r = REGISTRY.write().expect("registry");
    r.tables.clear();
    r.hooks.clear();
    r.points.clear();
    r.resolver = None;
    changed();
}

pub fn set_import_resolver(f: ImportResolver) {
    let mut r = REGISTRY.write().expect("registry");
    r.resolver = Some(f);
    changed();
}

/// Replace the function at `addr` (a game patch); returns the one it replaces, if any hook did.
pub fn hook(addr: u32, f: GuestFn) -> Option<GuestFn> {
    let mut r = REGISTRY.write().expect("registry");
    changed();
    if let Some(h) = r.hooks.iter_mut().find(|h| h.0 == addr) {
        return Some(std::mem::replace(&mut h.1, f));
    }
    r.hooks.push((addr, f));
    None
}

/// Run `f` when lifted code passes patch point `addr`.
pub fn on_point(addr: u32, f: GuestFn) {
    let mut r = REGISTRY.write().expect("registry");
    if let Some(p) = r.points.iter_mut().find(|p| p.0 == addr) {
        p.1 = f;
    } else {
        r.points.push((addr, f));
    }
    changed();
}

#[export_name = "rc_rt_point"]
pub fn point(c: &mut Cpu, addr: u32) {
    let f = {
        let r = REGISTRY.read().expect("registry");
        r.points.iter().find(|p| p.0 == addr).map(|p| p.1)
    };
    if let Some(f) = f {
        c.eip = addr;
        f(c);
    }
}

/// Run the game's own function at `addr` (lifted or compiled), past any hook: how a hook
/// calls the function it wraps. The CPU state is as at the call (return address on the stack).
pub fn call_original(c: &mut Cpu, addr: u32) {
    let f = unhooked(&REGISTRY.read().expect("registry"), addr);
    match f {
        Some(f) => f.call(c),
        None => fatal(&format!(
            "no lifted function at {addr:#010x} behind its hook"
        )),
    }
}

fn resolve(addr: u32) -> Option<Callable> {
    let r = REGISTRY.read().expect("registry");
    if let Some(h) = r.hooks.iter().find(|h| h.0 == addr) {
        return Some(Callable::Rust(h.1));
    }
    // No lifted function is at an import's address: not looked for among them all.
    if addr >= crate::imports::IMPORT_BASE {
        return r.resolver.and_then(|f| f(addr)).map(Callable::Rust);
    }
    unhooked(&r, addr).or_else(|| r.resolver.and_then(|f| f(addr)).map(Callable::Rust))
}

/// The lifted or compiled function at `addr`, hooks aside.
fn unhooked(r: &Registry, addr: u32) -> Option<Callable> {
    for t in &r.tables {
        if let Ok(i) = t.binary_search_by_key(&addr, |e| e.0) {
            return Some(Callable::Rust(t[i].1));
        }
    }
    for t in &r.native {
        if let Ok(i) = t.binary_search_by_key(&addr, |e| e.0) {
            return Some(Callable::Native(t[i].1));
        }
    }
    None
}

/// Whether `addr` is something the dispatcher can call.
pub fn is_known(addr: u32) -> bool {
    lookup(addr).is_some()
}

/// The function at `addr`: a hook, a lifted function or an import.
fn lookup(addr: u32) -> Option<Callable> {
    // Reserved import addresses are in a table of their own, but for the traced wrapper
    // (`RC_TRACE=imports`), which must know which import it stands for.
    if addr >= crate::imports::IMPORT_BASE {
        if let Some(f) = crate::imports::kept(addr) {
            return Some(Callable::Rust(f));
        }
        let found = resolve(addr);
        if let Some(Callable::Rust(f)) = found {
            crate::imports::keep(addr, f);
        }
        return found;
    }
    let at = Found::at(addr);
    at.get(addr).or_else(|| {
        let f = resolve(addr)?;
        at.set(addr, f);
        Some(f)
    })
}

/// An indirect call: the return address is already pushed.
#[export_name = "rc_rt_dispatch"]
pub fn dispatch(c: &mut Cpu, target: u32) {
    // (What is watched is asked for each time: `imports::keep`.)
    if let Some(f) = crate::imports::kept(target) {
        return f(c);
    }
    if let Some(a) = watch() {
        watch_check(c, a, target);
    }
    match lookup(target) {
        Some(f) => f.call(c),
        None => {
            c.eip = target;
            let ret = c.mem().ld32(c.r[ESP]);
            fatal(&format!(
                "indirect transfer to {target:#010x}, which is not a lifted function (esp {:#010x}, ebp {:#010x}, ecx {:#010x}, return address {ret:#010x})",
                c.r[ESP],
                c.r[crate::cpu::EBP],
                c.r[crate::cpu::ECX]
            ));
        }
    }
}

/// An indirect jump: during an exception a jump out of the handler's frame continues there.
#[export_name = "rc_rt_dispatch_jump"]
pub fn dispatch_jump(c: &mut Cpu, target: u32) {
    if c.eh_depth != 0 && c.r[ESP] > c.eh_esp {
        c.unwind = 1;
        c.unwind_eip = target;
        c.unwind_ebp = c.r[EBP];
        c.eip = target;
        return;
    }
    dispatch(c, target);
}

/// After a call returned while unwinding: the frame with `ebp` whose code holds the place to
/// continue at (`lo..hi` or one of `at`) takes it over.
#[export_name = "rc_rt_unwind_claim"]
pub fn unwind_claim(c: &mut Cpu, ebp: u32, lo: u32, hi: u32, at: &[u32]) {
    if c.unwind_ebp != ebp {
        return;
    }
    let mine = (lo..hi).contains(&c.unwind_eip) || at.contains(&c.unwind_eip);
    if !mine {
        return;
    }
    c.unwind = 0;
    if trace_eh() {
        crate::log!(
            "[eh] frame {ebp:#x} continues at {:#x} (esp {:#x})",
            c.unwind_eip,
            c.r[ESP]
        );
    }
    c.resume_eip = c.unwind_eip;
    let target = c.unwind_eip;
    dispatch(c, target);
    c.resume_eip = 0;
}

#[export_name = "rc_rt_unwind_begin"]
pub fn unwind_begin(c: &mut Cpu, eip: u32) {
    c.unwind = 1;
    c.unwind_eip = eip;
    c.unwind_ebp = c.r[EBP];
    c.eip = eip;
}

/// `RC_WATCH=<address>`: a 32-bit value watched at every indirect call and import (a debugging
/// aid: which call changed it, roughly).
pub(crate) fn watch() -> Option<u32> {
    static AT: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *AT.get_or_init(|| {
        let v = crate::host::env("RC_WATCH")?;
        u32::from_str_radix(v.trim_start_matches("0x"), 16).ok()
    })
}

fn watch_check(c: &Cpu, a: u32, target: u32) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
    let v = u64::from(c.mem().ld32(a));
    let old = LAST.swap(v, Ordering::Relaxed);
    if old != v {
        crate::log!(
            "[watch] [{a:#x}] {old:#x} -> {v:#x} before a call of {target:#x} {:?} (thread {:?}, esp {:#x}, ebp {:#x}, return address {:#x})",
            crate::imports::name_of(target),
            std::thread::current().name(),
            c.r[ESP],
            c.r[EBP],
            c.mem().ld32(c.r[ESP])
        );
    }
}

/// `RC_TRACE=eh`: exceptions as they unwind.
fn trace_eh() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::host::env("RC_TRACE").is_some_and(|t| t.contains("eh")))
}

/// Stop with a message (the process cannot go on).
pub fn fatal(msg: &str) -> ! {
    panic!("fatal: {msg}");
}

/// A lifted instruction the runtime cannot execute.
#[export_name = "rc_rt_trap"]
pub fn trap(c: &mut Cpu, addr: u32, why: &str) -> ! {
    c.eip = addr;
    let r = &c.r;
    fatal(&format!(
        "{why} (at {addr:#010x}; eax {:#x} ecx {:#x} edx {:#x} ebx {:#x} esp {:#x} ebp {:#x} esi {:#x} edi {:#x})",
        r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7]
    ));
}

/// A P6-class CPU with FPU, TSC, CX8, CMOV and MMX, as the sister projects report.
#[export_name = "rc_rt_cpuid"]
pub fn cpuid(eax: &mut u32, ebx: &mut u32, ecx: &mut u32, edx: &mut u32) {
    match *eax {
        0 => {
            *eax = 1;
            *ebx = 0x756e_6547;
            *edx = 0x4965_6e69;
            *ecx = 0x6c65_746e;
        }
        1 => {
            *eax = 0x0000_0683;
            *ebx = 0;
            *ecx = 0;
            *edx = 0x0080_8111;
        }
        _ => {
            *eax = 0;
            *ebx = 0;
            *ecx = 0;
            *edx = 0;
        }
    }
}

/// The time-stamp counter: nanoseconds (a 1 GHz CPU); on the virtual clock its time plus a
/// step per reading, so that it always grows.
#[export_name = "rc_rt_rdtsc"]
pub fn rdtsc(eax: &mut u32, edx: &mut u32) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static READS: AtomicU64 = AtomicU64::new(0);
    let mut t = crate::clock::ticks_ns();
    if crate::clock::is_virtual() {
        t += READS.fetch_add(1, Ordering::Relaxed) % 1_000_000;
    }
    *eax = t as u32;
    *edx = (t >> 32) as u32;
}

/// Where a callback the host makes into guest code returns to: never executed, the lifted
/// function's `ret` pops it and returns to the host.
pub const CALLBACK_RETURN: u32 = 0xefff_fff0;

/// Call the guest function at `addr` with stdcall/cdecl arguments `args` (first argument first)
/// and return `eax`. The callee-saved registers survive as on Windows; `esp` is restored for
/// cdecl callees too. While an exception unwinds (`c.unwind`), the registers are left as the
/// callee set them.
///
/// A call made while an exception unwinds (an HLE function whose earlier callback threw past
/// it, going on with its work) is not made: the guest is in the catching frame already.
pub fn call_guest(c: &mut Cpu, addr: u32, args: &[u32]) -> u32 {
    if c.unwind != 0 {
        return 0;
    }
    if let Some(a) = watch() {
        watch_check(c, a, addr);
    }
    let saved = c.r;
    for &a in args.iter().rev() {
        c.push32(a);
    }
    c.push32(CALLBACK_RETURN);
    dispatch(c, addr);
    let eax = c.r[crate::cpu::EAX];
    if c.unwind != 0 && trace_eh() {
        crate::log!(
            "[eh] the exception unwinds past a host call of {addr:#x} {:?} (esp at the call {:#x})",
            crate::imports::name_of(addr),
            saved[ESP]
        );
    }
    if c.unwind != 0 {
        // The callee continues in a frame further up (an exception): the registers are that
        // frame's now, and the lifted functions return until it takes over.
        return eax;
    }
    let edx = c.r[crate::cpu::EDX];
    c.r = saved;
    c.r[crate::cpu::EAX] = eax;
    c.r[crate::cpu::EDX] = edx;
    eax
}
