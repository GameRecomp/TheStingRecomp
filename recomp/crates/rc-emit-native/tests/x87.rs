// SPDX-License-Identifier: MIT
//! The x87 operations in the code itself (`x87`) against the runtime's, which the code calls
//! without `Options::fpu_inline`: the same CPU state and memory from the same values, special
//! ones among them, in every rounding and precision the control word can ask for.

use rc_emit_native::{Compiler, Options, Target, link};
use rc_ir::{
    EAX, Expr as E, FArith, FConst, FLoc, FUnary, Fpu, Function, Insn, Reg, Stmt, Term, W,
};
use rc_runtime::cpu::{Cpu, ESP};
use rc_runtime::mem::GuestMemory;

/// The operand's guest address, and the stack's.
const AT: u32 = 0x8000;
const STACK: u32 = 0x9000;
/// The functions: the same ones, compiled both ways.
const INLINE: u32 = 0x10_0000;
const CALLS: u32 = 0x20_0000;

fn operations() -> Vec<Fpu> {
    let at = || E::c32(AT);
    let sources = || {
        vec![
            FLoc::St(0),
            FLoc::St(1),
            FLoc::St(6),
            FLoc::F32(at()),
            FLoc::F64(at()),
            FLoc::I16(at()),
            FLoc::I32(at()),
            FLoc::I64(at()),
            FLoc::F80(at()),
        ]
    };
    let mut ops = vec![
        Fpu::Xch(0),
        Fpu::Xch(1),
        Fpu::Xch(5),
        Fpu::Unary(FUnary::Chs),
        Fpu::Unary(FUnary::Abs),
        Fpu::Unary(FUnary::Sqrt),
        Fpu::Unary(FUnary::Tst),
        Fpu::Unary(FUnary::Xam),
        Fpu::Unary(FUnary::Rndint),
    ];
    for k in [
        FConst::One,
        FConst::Zero,
        FConst::Pi,
        FConst::L2e,
        FConst::L2t,
        FConst::Lg2,
        FConst::Ln2,
    ] {
        ops.push(Fpu::Const(k));
    }
    for src in sources() {
        ops.push(Fpu::Load(src.clone()));
        for pops in 0..3 {
            let src = src.clone();
            ops.push(Fpu::Compare { src, pops });
        }
        for pop in [false, true] {
            let dst = src.clone();
            ops.push(Fpu::Store { dst, pop });
            for op in [
                FArith::Add,
                FArith::Mul,
                FArith::Sub,
                FArith::SubR,
                FArith::Div,
                FArith::DivR,
            ] {
                for dst in [0, 3] {
                    let src = src.clone();
                    ops.push(Fpu::Arith { op, dst, src, pop });
                }
            }
        }
    }
    ops
}

/// A function of `op` alone, the status word then in ax (as `fnstsw ax`).
fn function(addr: u32, op: &Fpu) -> Function {
    Function {
        addr,
        insns: vec![Insn {
            addr,
            len: 1,
            text: String::new(),
            stmts: vec![
                Stmt::Fpu(op.clone()),
                Stmt::SetReg(Reg::d(EAX), E::FpuStatus.zext(W::B32)),
            ],
            term: Term::Ret(0),
        }],
        labels: vec![addr],
        ..Default::default()
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn value(&mut self) -> f64 {
        const SPECIAL: [f64; 12] = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            1e-310,
            3.5e38,
            -1e300,
            16_777_217.0,
            0.1,
        ];
        match self.next() % 4 {
            0 => SPECIAL[(self.next() % 12) as usize],
            1 => f64::from_bits(self.next()),
            2 => f64::from(f32::from_bits(self.next() as u32)),
            _ => (self.next() % 2_000_001) as f64 / 1000.0 - 1000.0,
        }
    }
}

/// What an operation can change; a NaN as one value (which of two it comes from is the host
/// compiler's choice).
fn outcome(c: &Cpu) -> impl PartialEq + std::fmt::Debug + use<> {
    let bits = |v: f64| if v.is_nan() { u64::MAX } else { v.to_bits() };
    let m = c.mem();
    let memory = (m.ld64(AT), m.ld16(AT + 8));
    let f32s = f32::from_bits(memory.0 as u32).is_nan();
    let f64s = f64::from_bits(memory.0).is_nan();
    (
        c.st.map(bits),
        (c.top, c.fpu_control, c.fpu_status, c.fpu_tag),
        c.r,
        if f32s || f64s { (0, 0) } else { memory },
    )
}

#[test]
fn inline_is_what_the_runtime_does() {
    let Some(target) = Target::host() else {
        return;
    };
    let ops = operations();
    for (base, fpu_inline) in [(INLINE, true), (CALLS, false)] {
        let options = Options {
            verify: true,
            fpu_inline,
            ..Default::default()
        };
        let compiler = Compiler::new(target, options).unwrap();
        let addr = |k: usize| base + 16 * k as u32;
        let entries = (0..ops.len()).map(addr).collect();
        let code: Vec<_> = ops
            .iter()
            .enumerate()
            .map(|(k, op)| compiler.compile(&function(addr(k), op), &entries).unwrap())
            .collect();
        rc_runtime::native::load(&link(target, &code, &[]).unwrap()).unwrap();
    }
    let m = GuestMemory::get(1 << 30).mem();
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for (k, op) in ops.iter().enumerate() {
        for _ in 0..300 {
            let st: [f64; 8] = std::array::from_fn(|_| random.value());
            let top = (random.next() % 8) as u8;
            let control = 0x7f | ((random.next() % 16) << 8) as u16;
            let (status, tag) = (random.next() as u16 & !0x3800, random.next() as u16);
            let operand = match random.next() % 3 {
                0 => random.next(),
                1 => random.value().to_bits(),
                _ => u64::from((random.value() as f32).to_bits()),
            };
            let run = |base: u32| {
                let mut c = Cpu::new(m);
                (c.st, c.top) = (st, top);
                (c.fpu_control, c.fpu_status, c.fpu_tag) = (control, status, tag);
                c.r[ESP] = STACK;
                m.st64(AT, operand);
                m.st16(AT + 8, 0x3fff);
                rc_runtime::dispatch::call_guest(&mut c, base + 16 * k as u32, &[]);
                outcome(&c)
            };
            assert!(
                run(INLINE) == run(CALLS),
                "{op:?}: {:?} and by the runtime {:?}; st {st:?} top {top} control {control:#x} \
                 operand {operand:#x}",
                run(INLINE),
                run(CALLS)
            );
        }
    }
}

#[test]
fn every_target_compiles_them() {
    for target in Target::ALL {
        let options = Options {
            verify: true,
            ..Default::default()
        };
        let compiler = Compiler::new(target, options).unwrap();
        for op in operations() {
            let f = function(INLINE, &op);
            compiler.compile(&f, &[INLINE].into()).unwrap();
        }
    }
}
