// SPDX-License-Identifier: MIT
//! The common x87 operations as machine code: what `rc_abi::x87` does (host doubles; results
//! rounded to single precision when the control word says so), without leaving the function. A
//! game of The Sting's age computes its world with them, and a call of the runtime for each
//! cost a fifth of a frame. Transcendental functions, 80-bit values, integer stores (rounding
//! by the control word) and the environment stay calls (`fpu::encode`).
//!
//! `tests/x87.rs` runs both ways on the same values.

use cranelift_codegen::ir::condcodes::FloatCC;
use cranelift_codegen::ir::{BlockArg, InstBuilder, MemFlagsData, Value, types};
use rc_ir::{FArith, FConst, FLoc, FUnary, Fpu, Insn, Stmt, Term};

use crate::{Emitter, layout};

/// The status word's condition bits.
const C0: i64 = 0x0100;
const C2: i64 = 0x0400;
const C3: i64 = 0x4000;
const CONDITIONS: i64 = 0x4700;

/// The registers within a straight piece of code, where it is known which operation finds what: held
/// in the host's registers, and written back ([`Emitter::fpu_settle`]) only where someone else can
/// look, before a jump to a place with other ways to it, a call, a return. (A product of two
/// matrices, The Sting does thousands a frame, was 140 operations that each looked for the top of
/// the stack and wrote it back: 17 kB of code.)
#[derive(Clone)]
pub(crate) struct Stack {
    /// The top as the piece began; the registers here are counted from it, around the eight.
    base: Value,
    /// Where the top is now.
    top: u8,
    /// The values known, and whether they are not written back yet.
    st: [Option<(Value, bool)>; 8],
    /// The registers filled or emptied since, as the tag word is to say.
    filled: [Option<bool>; 8],
    /// Whether the control word asks for more than single precision, once it was asked.
    precise: Option<Value>,
}

impl Stack {
    fn n(&self, i: u8) -> usize {
        usize::from((self.top + i) & 7)
    }
}

impl Emitter<'_, '_> {
    /// The registers as they are known here (from the CPU state, if nothing is).
    fn stack(&mut self) -> &mut Stack {
        if self.x87.is_none() {
            let flags = MemFlagsData::trusted();
            let base = self.b.ins().load(types::I8, flags, self.c, layout::FPU_TOP);
            self.x87 = Some(Stack {
                base,
                top: 0,
                st: [None; 8],
                filled: [None; 8],
                precise: None,
            });
        }
        self.x87.as_mut().expect("made above")
    }

    /// Everything into the CPU state; what is known stays so, until [`Self::fpu_forget`]. The values
    /// of registers emptied meanwhile are not written: no one may ask for them.
    pub(crate) fn fpu_settle(&mut self) {
        let Some(mut s) = self.x87.take() else {
            return;
        };
        let flags = MemFlagsData::trusted();
        for n in 0..8 {
            if let Some((v, true)) = s.st[n] {
                if s.filled[n] != Some(false) {
                    let at = self.around(s.base, n as i64);
                    let at = self.slot(at);
                    self.b.ins().store(flags, v, at, layout::ST);
                }
                s.st[n] = Some((v, false));
            }
        }
        // The tag word's two bits of each, moved round to where the base is.
        let mask = |want: bool| {
            let of = |n: usize| {
                if s.filled[n] == Some(want) {
                    3u16 << (2 * n)
                } else {
                    0
                }
            };
            (0..8).map(of).fold(0, |a, b| a | b)
        };
        let (filled, emptied) = (mask(true), mask(false));
        if filled | emptied != 0 {
            let by = self.b.ins().iadd(s.base, s.base);
            let mut around = |m: u16| {
                let m = self.b.ins().iconst(types::I16, i64::from(m));
                self.b.ins().rotl(m, by)
            };
            let set = (emptied != 0).then(|| around(emptied));
            let clear = (filled != 0).then(|| around(filled));
            let mut tag = self
                .b
                .ins()
                .load(types::I16, flags, self.c, layout::FPU_TAG);
            if let Some(m) = set {
                tag = self.b.ins().bor(tag, m);
            }
            if let Some(m) = clear {
                tag = self.b.ins().band_not(tag, m);
            }
            self.b.ins().store(flags, tag, self.c, layout::FPU_TAG);
            s.filled = [None; 8];
        }
        if s.top != 0 {
            let top = self.around(s.base, i64::from(s.top));
            self.b.ins().store(flags, top, self.c, layout::FPU_TOP);
            // (Counted from there now.)
            s.base = top;
            s.st.rotate_left(usize::from(s.top));
            s.top = 0;
        }
        self.x87 = Some(s);
    }

    /// Nothing is known any more: someone else may have changed it, or this place is come to from
    /// elsewhere too.
    pub(crate) fn fpu_forget(&mut self) {
        self.x87 = None;
    }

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

    /// The top of the stack (0 to 7) now.
    pub(crate) fn fpu_top(&mut self) -> Value {
        let s = self.stack();
        let (base, top) = (s.base, i64::from(s.top));
        self.around(base, top)
    }

    /// The status word as it is in the CPU state.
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

    fn st(&mut self, i: u8) -> Value {
        let s = self.stack();
        let (n, base) = (s.n(i), s.base);
        if let Some((v, _)) = s.st[n] {
            return v;
        }
        let at = self.around(base, n as i64);
        let at = self.slot(at);
        let flags = MemFlagsData::trusted();
        let v = self.b.ins().load(types::F64, flags, at, layout::ST);
        self.stack().st[n] = Some((v, false));
        v
    }

    fn set_st(&mut self, i: u8, v: Value) {
        let s = self.stack();
        let n = s.n(i);
        s.st[n] = Some((v, true));
    }

    fn fpu_push(&mut self, v: Value) {
        let s = self.stack();
        s.top = (s.top + 7) & 7;
        let n = s.n(0);
        s.st[n] = Some((v, true));
        s.filled[n] = Some(true);
    }

    fn fpu_pop(&mut self) {
        let s = self.stack();
        let n = s.n(0);
        s.filled[n] = Some(false);
        s.top = (s.top + 1) & 7;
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

    /// How long a piece of straight code from the first of `insns` on is (but for how its last one goes
    /// on) that does enough for [`Self::piece`]: which are alone come to from the one before, `targets`
    /// says.
    pub(crate) fn piece_len(&self, insns: &[Insn]) -> Option<usize> {
        let mut n = 0;
        let mut rounds = 0;
        for (k, ins) in insns.iter().enumerate() {
            if !ins.stmts.iter().all(straight) {
                break;
            }
            let of =
                |s: &&Stmt| matches!(s, Stmt::Fpu(Fpu::Arith { .. } | Fpu::Unary(FUnary::Sqrt)));
            rounds += ins.stmts.iter().filter(of).count();
            n = k + 1;
            let next = ins.next();
            let goes_on = matches!(ins.term, Term::Next)
                && insns.get(n).is_some_and(|i| i.addr == next)
                && !self.targets.contains(&next);
            if !goes_on {
                break;
            }
        }
        (rounds >= 2).then_some(n)
    }

    /// The statements of `insns`, a piece of straight code, twice: for a control word that asks for more
    /// than single precision, as nearly always, and for one that does not. So that is asked once,
    /// not after each operation.
    pub(crate) fn piece(&mut self, insns: &[Insn]) {
        let precise = self.precision();
        let (on, cold) = (self.b.create_block(), self.b.create_block());
        let end = self.b.create_block();
        self.b.set_cold_block(cold);
        self.b.ins().brif(precise, on, &[], cold, &[]);
        let before = self.x87.clone();
        for (block, single) in [(on, false), (cold, true)] {
            self.b.switch_to_block(block);
            self.x87 = before.clone();
            self.single = Some(single);
            for ins in insns {
                self.stmts(&ins.stmts, ins.addr);
            }
            self.single = None;
            // The same registers are known after either way, with other values.
            let s = self.x87.as_ref().expect("the precision was asked");
            let values = s.st.iter().flatten();
            let values: Vec<_> = values.map(|(v, _)| BlockArg::Value(*v)).collect();
            self.b.ins().jump(end, &values);
        }
        self.b.switch_to_block(end);
        for n in 0..8 {
            let known = self.x87.as_ref().expect("as above").st[n];
            if let Some((_, open)) = known {
                let v = self.b.append_block_param(end, types::F64);
                self.x87.as_mut().expect("as above").st[n] = Some((v, open));
            }
        }
    }

    /// Not zero when the control word asks for more than single precision.
    fn precision(&mut self) -> Value {
        match self.stack().precise {
            Some(p) => p,
            None => {
                let flags = MemFlagsData::trusted();
                let control = self
                    .b
                    .ins()
                    .load(types::I16, flags, self.c, layout::FPU_CONTROL);
                let precision = self.b.ins().iconst(types::I16, 0x300);
                let precision = self.b.ins().band(control, precision);
                self.stack().precise = Some(precision);
                precision
            }
        }
    }

    /// `v` rounded to single precision when the control word's precision is that (0).
    fn fpu_round(&mut self, v: Value) -> Value {
        if self.single == Some(false) {
            return v;
        }
        if self.single.is_none() {
            return self.fpu_round_if(v);
        }
        let single = self.b.ins().fdemote(types::F32, v);
        self.b.ins().fpromote(types::F64, single)
    }

    /// The same where it is not known.
    fn fpu_round_if(&mut self, v: Value) -> Value {
        let precision = self.precision();
        // Beside the way: a program computes in one precision, and this is asked after each
        // operation. (As a choice between the two, the rounding was done each time.)
        let round = self.b.create_block();
        let on = self.b.create_block();
        self.b.append_block_param(on, types::F64);
        self.b.set_cold_block(round);
        self.b
            .ins()
            .brif(precision, on, &[BlockArg::Value(v)], round, &[]);
        self.b.switch_to_block(round);
        let single = self.b.ins().fdemote(types::F32, v);
        let single = self.b.ins().fpromote(types::F64, single);
        self.b.ins().jump(on, &[BlockArg::Value(single)]);
        self.b.switch_to_block(on);
        self.b.block_params(on)[0]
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

/// Whether a statement goes on to the next one whatever happens, without a call of the runtime.
fn straight(s: &Stmt) -> bool {
    match s {
        Stmt::Let(..) | Stmt::SetReg(..) | Stmt::SetFlag(..) | Stmt::Store(..) => true,
        Stmt::Fpu(op) => match op {
            Fpu::Load(l) | Fpu::Arith { src: l, .. } | Fpu::Compare { src: l, .. } => readable(l),
            Fpu::Store { dst, .. } => matches!(dst, FLoc::St(_) | FLoc::F32(_) | FLoc::F64(_)),
            Fpu::Unary(u) => {
                matches!(u, FUnary::Chs | FUnary::Abs | FUnary::Sqrt | FUnary::Tst)
            }
            Fpu::Const(_) | Fpu::Xch(_) => true,
            _ => false,
        },
        _ => false,
    }
}

/// Whether an operand is one `fpu_read` reads (not an 80-bit value).
fn readable(l: &FLoc) -> bool {
    !matches!(l, FLoc::F80(_))
}
