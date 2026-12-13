// SPDX-License-Identifier: MIT
//! The common x87 operations as machine code: what `rc_abi::x87` does (host doubles; results
//! rounded to single precision when the control word says so), without leaving the function. A
//! game of The Sting's age computes its world with them, and a call of the runtime for each
//! cost a fifth of a frame. Transcendental functions, 80-bit values, integer stores (rounding
//! by the control word) and the environment stay calls (`fpu::encode`).
//!
//! `tests/x87.rs` runs both ways on the same values.

use cranelift_codegen::ir::condcodes::FloatCC;
use cranelift_codegen::ir::{InstBuilder, MemFlagsData, Value, types};
use rc_ir::{FArith, FConst, FLoc, FUnary, Fpu};

use crate::{Emitter, layout};

/// The status word's condition bits.
const C0: i64 = 0x0100;
const C2: i64 = 0x0400;
const C3: i64 = 0x4000;
const CONDITIONS: i64 = 0x4700;

impl Emitter<'_, '_> {
    /// Emit `op`; false (and nothing emitted) for one the runtime does.
    pub(crate) fn fpu(&mut self, op: &Fpu) -> bool {
        match op {
            Fpu::Load(src) => {
                if !readable(src) {
                    return false;
                }
                let v = self.fpu_read(src);
                self.fpu_push(v);
            }
            Fpu::Const(k) => {
                let v = self.b.ins().f64const(match k {
                    FConst::One => 1.0,
                    FConst::Zero => 0.0,
                    FConst::Pi => std::f64::consts::PI,
                    FConst::L2e => std::f64::consts::LOG2_E,
                    FConst::L2t => std::f64::consts::LOG2_10,
                    FConst::Lg2 => std::f64::consts::LOG10_2,
                    FConst::Ln2 => std::f64::consts::LN_2,
                });
                self.fpu_push(v);
            }
            Fpu::Store { dst, pop } => {
                match dst {
                    FLoc::St(i) => {
                        let v = self.st(0);
                        self.set_st(*i, v);
                    }
                    FLoc::F32(a) => {
                        let v = self.st(0);
                        let v = self.b.ins().fdemote(types::F32, v);
                        let a = self.address(a);
                        self.b.ins().store(Self::guest(), v, a, 0);
                    }
                    FLoc::F64(a) => {
                        let v = self.st(0);
                        let a = self.address(a);
                        self.b.ins().store(Self::guest(), v, a, 0);
                    }
                    _ => return false,
                }
                if *pop {
                    self.fpu_pop();
                }
            }
            Fpu::Arith { op, dst, src, pop } => {
                if !readable(src) {
                    return false;
                }
                let b = self.fpu_read(src);
                let a = self.st(*dst);
                let ins = self.b.ins();
                let v = match op {
                    FArith::Add => ins.fadd(a, b),
                    FArith::Mul => ins.fmul(a, b),
                    FArith::Sub => ins.fsub(a, b),
                    FArith::SubR => ins.fsub(b, a),
                    FArith::Div => ins.fdiv(a, b),
                    FArith::DivR => ins.fdiv(b, a),
                };
                let v = self.fpu_round(v);
                self.set_st(*dst, v);
                if *pop {
                    self.fpu_pop();
                }
            }
            Fpu::Unary(u) => {
                let x = self.st(0);
                let v = match u {
                    FUnary::Chs => self.b.ins().fneg(x),
                    FUnary::Abs => self.b.ins().fabs(x),
                    FUnary::Sqrt => {
                        let v = self.b.ins().sqrt(x);
                        self.fpu_round(v)
                    }
                    FUnary::Tst => {
                        let zero = self.b.ins().f64const(0.0);
                        self.fpu_compare(x, zero);
                        return true;
                    }
                    _ => return false,
                };
                self.set_st(0, v);
            }
            Fpu::Compare { src, pops } => {
                if !readable(src) {
                    return false;
                }
                let b = self.fpu_read(src);
                let a = self.st(0);
                self.fpu_compare(a, b);
                for _ in 0..*pops {
                    self.fpu_pop();
                }
            }
            Fpu::Xch(i) => {
                let (a, b) = (self.st(0), self.st(*i));
                self.set_st(0, b);
                self.set_st(*i, a);
            }
            _ => return false,
        }
        true
    }

    /// The top of the stack (0 to 7), and the status word, as they are in the CPU state.
    pub(crate) fn fpu_top(&mut self) -> Value {
        let flags = MemFlagsData::trusted();
        self.b.ins().load(types::I8, flags, self.c, layout::FPU_TOP)
    }

    pub(crate) fn fpu_status(&mut self) -> Value {
        let flags = MemFlagsData::trusted();
        self.b
            .ins()
            .load(types::I16, flags, self.c, layout::FPU_STATUS)
    }

    /// The host address of register `top`'s value, `layout::ST` before it.
    fn slot(&mut self, top: Value) -> Value {
        let top = self.b.ins().uextend(self.ptr, top);
        let three = self.b.ins().iconst(types::I8, 3);
        let at = self.b.ins().ishl(top, three);
        self.b.ins().iadd(self.c, at)
    }

    /// `top + by`, around the eight registers.
    fn around(&mut self, top: Value, by: i64) -> Value {
        if by == 0 {
            return top;
        }
        let by = self.b.ins().iconst(types::I8, by & 7);
        let seven = self.b.ins().iconst(types::I8, 7);
        let sum = self.b.ins().iadd(top, by);
        self.b.ins().band(sum, seven)
    }

    fn st_at(&mut self, i: u8) -> Value {
        let top = self.fpu_top();
        let n = self.around(top, i64::from(i));
        self.slot(n)
    }

    fn st(&mut self, i: u8) -> Value {
        let at = self.st_at(i);
        let flags = MemFlagsData::trusted();
        self.b.ins().load(types::F64, flags, at, layout::ST)
    }

    fn set_st(&mut self, i: u8, v: Value) {
        let at = self.st_at(i);
        let flags = MemFlagsData::trusted();
        self.b.ins().store(flags, v, at, layout::ST);
    }

    /// The tag word's two bits of register `n`, as a mask.
    fn tag_of(&mut self, n: Value) -> Value {
        let n = self.b.ins().uextend(types::I32, n);
        let twice = self.b.ins().iadd(n, n);
        let three = self.b.ins().iconst(types::I32, 3);
        let mask = self.b.ins().ishl(three, twice);
        self.b.ins().ireduce(types::I16, mask)
    }

    fn fpu_push(&mut self, v: Value) {
        let flags = MemFlagsData::trusted();
        let top = self.fpu_top();
        let top = self.around(top, -1);
        self.b.ins().store(flags, top, self.c, layout::FPU_TOP);
        let at = self.slot(top);
        self.b.ins().store(flags, v, at, layout::ST);
        let used = self.tag_of(top);
        let tag = self
            .b
            .ins()
            .load(types::I16, flags, self.c, layout::FPU_TAG);
        let tag = self.b.ins().band_not(tag, used);
        self.b.ins().store(flags, tag, self.c, layout::FPU_TAG);
    }

    fn fpu_pop(&mut self) {
        let flags = MemFlagsData::trusted();
        let top = self.fpu_top();
        let empty = self.tag_of(top);
        let tag = self
            .b
            .ins()
            .load(types::I16, flags, self.c, layout::FPU_TAG);
        let tag = self.b.ins().bor(tag, empty);
        self.b.ins().store(flags, tag, self.c, layout::FPU_TAG);
        let top = self.around(top, 1);
        self.b.ins().store(flags, top, self.c, layout::FPU_TOP);
    }

    /// The value of an operand (`readable`).
    fn fpu_read(&mut self, l: &FLoc) -> Value {
        let (FLoc::F32(a) | FLoc::F64(a) | FLoc::I16(a) | FLoc::I32(a) | FLoc::I64(a)) = l else {
            let FLoc::St(i) = l else {
                unreachable!("readable");
            };
            return self.st(*i);
        };
        let ty = match l {
            FLoc::F32(_) => types::F32,
            FLoc::F64(_) => types::F64,
            FLoc::I16(_) => types::I16,
            FLoc::I32(_) => types::I32,
            _ => types::I64,
        };
        let a = self.address(a);
        let v = self.b.ins().load(ty, Self::guest(), a, 0);
        match l {
            FLoc::F32(_) => self.b.ins().fpromote(types::F64, v),
            FLoc::F64(_) => v,
            FLoc::I16(_) => {
                let v = self.b.ins().sextend(types::I32, v);
                self.b.ins().fcvt_from_sint(types::F64, v)
            }
            _ => self.b.ins().fcvt_from_sint(types::F64, v),
        }
    }

    /// `v` rounded to single precision when the control word's precision is that (0).
    fn fpu_round(&mut self, v: Value) -> Value {
        let flags = MemFlagsData::trusted();
        let control = self
            .b
            .ins()
            .load(types::I16, flags, self.c, layout::FPU_CONTROL);
        let precision = self.b.ins().iconst(types::I16, 0x300);
        let precision = self.b.ins().band(control, precision);
        let single = self.b.ins().fdemote(types::F32, v);
        let single = self.b.ins().fpromote(types::F64, single);
        self.b.ins().select(precision, v, single)
    }

    /// The condition bits from comparing `a` with `b`.
    fn fpu_compare(&mut self, a: Value, b: Value) {
        let zero = self.b.ins().iconst(types::I16, 0);
        let mut bits = zero;
        for (cc, set) in [
            (FloatCC::LessThan, C0),
            (FloatCC::Equal, C3),
            (FloatCC::Unordered, C3 | C2 | C0),
        ] {
            let is = self.b.ins().fcmp(cc, a, b);
            let set = self.b.ins().iconst(types::I16, set);
            let v = self.b.ins().select(is, set, zero);
            bits = self.b.ins().bor(bits, v);
        }
        let status = self.fpu_status();
        let others = self.b.ins().iconst(types::I16, !CONDITIONS & 0xffff);
        let status = self.b.ins().band(status, others);
        let status = self.b.ins().bor(status, bits);
        let flags = MemFlagsData::trusted();
        self.b
            .ins()
            .store(flags, status, self.c, layout::FPU_STATUS);
    }
}

/// Whether an operand is one `fpu_read` reads (not an 80-bit value).
fn readable(l: &FLoc) -> bool {
    !matches!(l, FLoc::F80(_))
}
