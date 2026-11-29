// SPDX-License-Identifier: MIT
//! `printf` and `scanf` as MSVCRT 6 has them, on bytes (the game's code page), independent of
//! guest memory: the caller hands over the arguments ([`Args`]) and receives the conversions'
//! results ([`Scanned`]). Used by `msvcrt` (and later `wsprintfA`).
//!
//! MSVCRT's own ways kept: `%e` and `%g` write the exponent with at least three digits
//! (`1.000000e+000`), `%p` is eight upper-case hex digits, `%I64` is the 64-bit length,
//! `%S`/`%C` (wide) are taken as narrow after conversion by the caller, `%n` stores the count.

/// What the formatter asks the caller for, one argument at a time.
pub trait Args {
    /// The next 32-bit argument.
    fn u32(&mut self) -> u32;
    /// The next 64-bit argument (`double`, `__int64`): two stack slots.
    fn u64(&mut self) -> u64;
    /// The bytes of the string at a guest address (up to `max` of them), without the NUL.
    fn str_at(&mut self, addr: u32, max: usize) -> Vec<u8>;
    /// A wide string at a guest address, converted to bytes.
    fn wstr_at(&mut self, addr: u32, max: usize) -> Vec<u8>;
    /// `%n`: store `count` at the guest address.
    fn store_count(&mut self, addr: u32, count: u32);
}

#[derive(Default, Clone, Copy)]
struct Spec {
    left: bool,
    plus: bool,
    space: bool,
    alt: bool,
    zero: bool,
    width: Option<usize>,
    prec: Option<usize>,
}

fn pad(out: &mut Vec<u8>, s: &[u8], sp: &Spec, numeric: bool) {
    let w = sp.width.unwrap_or(0);
    if s.len() >= w {
        out.extend_from_slice(s);
        return;
    }
    let fill = w - s.len();
    if sp.left {
        out.extend_from_slice(s);
        out.resize(out.len() + fill, b' ');
    } else if sp.zero && numeric {
        // Zeros after the sign or the 0x.
        let lead = match s {
            [b'-' | b'+' | b' ', ..] => 1,
            [b'0', b'x' | b'X', ..] => 2,
            _ => 0,
        };
        out.extend_from_slice(&s[..lead]);
        out.resize(out.len() + fill, b'0');
        out.extend_from_slice(&s[lead..]);
    } else {
        out.resize(out.len() + fill, b' ');
        out.extend_from_slice(s);
    }
}

fn integer(v: u64, neg: bool, radix: u32, upper: bool, sp: &Spec, conv: u8) -> Vec<u8> {
    let mut digits = if v == 0 {
        Vec::new()
    } else {
        let mut d = Vec::new();
        let mut x = v;
        while x > 0 {
            let k = (x % u64::from(radix)) as u8;
            d.push(match k {
                0..=9 => b'0' + k,
                _ if upper => b'A' + k - 10,
                _ => b'a' + k - 10,
            });
            x /= u64::from(radix);
        }
        d.reverse();
        d
    };
    let prec = sp.prec.unwrap_or(1);
    if digits.len() < prec {
        let mut z = vec![b'0'; prec - digits.len()];
        z.extend(digits);
        digits = z;
    }
    let mut s = Vec::new();
    if neg {
        s.push(b'-');
    } else if matches!(conv, b'd' | b'i') && sp.plus {
        s.push(b'+');
    } else if matches!(conv, b'd' | b'i') && sp.space {
        s.push(b' ');
    }
    if sp.alt && v != 0 {
        match conv {
            b'x' => s.extend_from_slice(b"0x"),
            b'X' => s.extend_from_slice(b"0X"),
            b'o' if digits.first() != Some(&b'0') => s.push(b'0'),
            _ => {}
        }
    }
    s.extend(digits);
    s
}

/// `d.ddde+XXX` with MSVCRT's three exponent digits.
fn exp_form(v: f64, prec: usize, upper: bool, alt: bool) -> Vec<u8> {
    let s = format!("{v:.prec$e}");
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let e: i32 = exp.parse().unwrap_or(0);
    let mut out = mant.as_bytes().to_vec();
    if alt && prec == 0 {
        out.push(b'.');
    }
    out.push(if upper { b'E' } else { b'e' });
    out.push(if e < 0 { b'-' } else { b'+' });
    out.extend(format!("{:03}", e.unsigned_abs()).bytes());
    out
}

fn float(v: f64, conv: u8, sp: &Spec) -> Vec<u8> {
    let upper = conv.is_ascii_uppercase();
    let mut body = if v.is_nan() {
        b"1.#QNAN0".to_vec()
    } else if v.is_infinite() {
        b"1.#INF00".to_vec()
    } else {
        let a = v.abs();
        let prec = sp.prec.unwrap_or(6);
        match conv {
            b'f' => {
                let mut s = format!("{a:.prec$}").into_bytes();
                if sp.alt && prec == 0 {
                    s.push(b'.');
                }
                s
            }
            b'e' | b'E' => exp_form(a, prec, upper, sp.alt),
            _ => {
                // %g: %e if the exponent is below -4 or not below the precision.
                let p = prec.max(1);
                let e = if a == 0.0 {
                    0
                } else {
                    let s = format!("{a:.*e}", p - 1);
                    s.split_once('e')
                        .map_or(0, |(_, x)| x.parse::<i32>().unwrap_or(0))
                };
                let mut s = if e < -4 || e >= p as i32 {
                    exp_form(a, p - 1, upper, sp.alt)
                } else {
                    let decimals = (p as i32 - 1 - e).max(0) as usize;
                    format!("{a:.decimals$}").into_bytes()
                };
                if !sp.alt {
                    // Trailing zeros of the fraction go (before an exponent too).
                    let epos = s.iter().position(|&c| c == b'e' || c == b'E');
                    let (mut m, tail) = match epos {
                        Some(i) => (s[..i].to_vec(), s[i..].to_vec()),
                        None => (s.clone(), Vec::new()),
                    };
                    if m.contains(&b'.') {
                        while m.last() == Some(&b'0') {
                            m.pop();
                        }
                        if m.last() == Some(&b'.') {
                            m.pop();
                        }
                    }
                    m.extend(tail);
                    s = m;
                }
                s
            }
        }
    };
    let neg = v.is_sign_negative()
        && !v.is_nan()
        && (v != 0.0 || body.iter().any(|&c| c != b'0' && c != b'.'));
    let mut s = Vec::new();
    if neg {
        s.push(b'-');
    } else if sp.plus {
        s.push(b'+');
    } else if sp.space {
        s.push(b' ');
    }
    s.append(&mut body);
    s
}

/// `printf` of `fmt` with the arguments `args` gives: the bytes written.
pub fn printf(fmt: &[u8], args: &mut dyn Args) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < fmt.len() {
        let c = fmt[i];
        i += 1;
        if c != b'%' {
            out.push(c);
            continue;
        }
        let mut sp = Spec::default();
        while let Some(&f) = fmt.get(i) {
            match f {
                b'-' => sp.left = true,
                b'+' => sp.plus = true,
                b' ' => sp.space = true,
                b'#' => sp.alt = true,
                b'0' => sp.zero = true,
                _ => break,
            }
            i += 1;
        }
        if fmt.get(i) == Some(&b'*') {
            i += 1;
            let w = args.u32() as i32;
            if w < 0 {
                sp.left = true;
            }
            sp.width = Some(w.unsigned_abs() as usize);
        } else {
            let mut w = None;
            while let Some(d) = fmt.get(i).filter(|d| d.is_ascii_digit()) {
                w = Some(w.unwrap_or(0) * 10 + usize::from(d - b'0'));
                i += 1;
            }
            sp.width = w;
        }
        if fmt.get(i) == Some(&b'.') {
            i += 1;
            if fmt.get(i) == Some(&b'*') {
                i += 1;
                let p = args.u32() as i32;
                sp.prec = (p >= 0).then_some(p as usize);
            } else {
                let mut p = 0;
                while let Some(d) = fmt.get(i).filter(|d| d.is_ascii_digit()) {
                    p = p * 10 + usize::from(d - b'0');
                    i += 1;
                }
                sp.prec = Some(p);
            }
        }
        // Length: h, l, L, I64, I32, I.
        let mut long64 = false;
        let mut wide = None::<bool>;
        loop {
            match fmt.get(i) {
                Some(b'h') => {
                    wide = Some(false);
                    i += 1;
                }
                Some(b'l') | Some(b'w') => {
                    wide = Some(true);
                    i += 1;
                }
                Some(b'L') => i += 1,
                Some(b'I') if fmt.get(i + 1..i + 3) == Some(b"64") => {
                    long64 = true;
                    i += 3;
                }
                Some(b'I') if fmt.get(i + 1..i + 3) == Some(b"32") => i += 3,
                Some(b'I') => i += 1,
                _ => break,
            }
        }
        let Some(&conv) = fmt.get(i) else {
            break;
        };
        i += 1;
        match conv {
            b'%' => out.push(b'%'),
            b'd' | b'i' => {
                let v = if long64 {
                    args.u64() as i64
                } else {
                    i64::from(args.u32() as i32)
                };
                let s = integer(v.unsigned_abs(), v < 0, 10, false, &sp, conv);
                pad(&mut out, &s, &sp, sp.prec.is_none());
            }
            b'u' | b'x' | b'X' | b'o' => {
                let v = if long64 {
                    args.u64()
                } else {
                    u64::from(args.u32())
                };
                let radix = match conv {
                    b'u' => 10,
                    b'o' => 8,
                    _ => 16,
                };
                let s = integer(v, false, radix, conv == b'X', &sp, conv);
                pad(&mut out, &s, &sp, sp.prec.is_none());
            }
            b'p' => {
                let v = args.u32();
                pad(&mut out, format!("{v:08X}").as_bytes(), &sp, false);
            }
            b'c' | b'C' => {
                let v = args.u32();
                let b = if conv == b'C' || wide == Some(true) {
                    u8::try_from(v & 0xffff).unwrap_or(b'?')
                } else {
                    v as u8
                };
                pad(&mut out, &[b], &sp, false);
            }
            b's' | b'S' => {
                let a = args.u32();
                let max = sp.prec.unwrap_or(usize::MAX);
                let is_wide =
                    (conv == b'S' && wide != Some(false)) || (conv == b's' && wide == Some(true));
                let s = if a == 0 {
                    b"(null)"[..b"(null)".len().min(max)].to_vec()
                } else if is_wide {
                    args.wstr_at(a, max)
                } else {
                    args.str_at(a, max)
                };
                pad(&mut out, &s, &sp, false);
            }
            b'f' | b'e' | b'E' | b'g' | b'G' => {
                let v = f64::from_bits(args.u64());
                let s = float(v, conv, &sp);
                pad(&mut out, &s, &sp, true);
            }
            b'n' => {
                let a = args.u32();
                args.store_count(a, out.len() as u32);
            }
            other => out.push(other),
        }
    }
    out
}

/// A conversion `scanf` made.
#[derive(Debug, Clone, PartialEq)]
pub enum Scanned {
    /// An integer to store with `size` bytes (1, 2, 4 or 8).
    Int { value: u64, size: u8 },
    /// A floating point number (`double` when `size` is 8, `float` when 4).
    Float { value: f64, size: u8 },
    /// Characters (`%c`: no NUL added) or a string (`%s`, `%[`: NUL added).
    Bytes { data: Vec<u8>, nul: bool },
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// `sscanf` of `input` by `fmt`: the stored conversions in order (each to the next pointer
/// argument) and the count `sscanf` returns (`-1` at the input's end before any conversion).
pub fn scanf(input: &[u8], fmt: &[u8]) -> (Vec<Scanned>, i32) {
    let mut out = Vec::new();
    let mut count = 0i32;
    let (mut i, mut k) = (0usize, 0usize);
    let mut failed_at_end = false;
    while k < fmt.len() {
        let f = fmt[k];
        if is_space(f) {
            while input.get(i).is_some_and(|&b| is_space(b)) {
                i += 1;
            }
            k += 1;
            continue;
        }
        if f != b'%' {
            if input.get(i) != Some(&f) {
                failed_at_end = i >= input.len();
                break;
            }
            i += 1;
            k += 1;
            continue;
        }
        k += 1;
        if fmt.get(k) == Some(&b'%') {
            while input.get(i).is_some_and(|&b| is_space(b)) {
                i += 1;
            }
            if input.get(i) != Some(&b'%') {
                break;
            }
            i += 1;
            k += 1;
            continue;
        }
        let suppress = fmt.get(k) == Some(&b'*');
        if suppress {
            k += 1;
        }
        let mut width = None;
        while let Some(d) = fmt.get(k).filter(|d| d.is_ascii_digit()) {
            width = Some(width.unwrap_or(0) * 10 + usize::from(d - b'0'));
            k += 1;
        }
        let mut size = 4u8;
        loop {
            match fmt.get(k) {
                Some(b'h') => {
                    size = 2;
                    k += 1;
                }
                Some(b'l') => {
                    size = 8; // long: 4 for integers, double for floats
                    k += 1;
                }
                Some(b'L') => {
                    size = 10;
                    k += 1;
                }
                Some(b'I') if fmt.get(k + 1..k + 3) == Some(b"64") => {
                    size = 16;
                    k += 3;
                }
                _ => break,
            }
        }
        let Some(&conv) = fmt.get(k) else {
            break;
        };
        k += 1;
        if !matches!(conv, b'c' | b'[' | b'n') {
            while input.get(i).is_some_and(|&b| is_space(b)) {
                i += 1;
            }
        }
        if i >= input.len() && conv != b'n' {
            failed_at_end = true;
            break;
        }
        let limit =
            |w: Option<usize>, i: usize| w.map_or(input.len(), |w| (i + w).min(input.len()));
        let int_size = match size {
            2 => 2,
            16 => 8,
            _ => 4,
        };
        match conv {
            b'd' | b'i' | b'u' | b'x' | b'X' | b'o' => {
                let end = limit(width, i);
                let start = i;
                let mut j = i;
                let neg = matches!(input.get(j), Some(b'-'));
                if j < end && matches!(input[j], b'-' | b'+') {
                    j += 1;
                }
                let mut radix = match conv {
                    b'x' | b'X' => 16,
                    b'o' => 8,
                    _ => 10,
                };
                if conv == b'i' || radix == 16 {
                    if j + 1 < end && input[j] == b'0' && matches!(input[j + 1], b'x' | b'X') {
                        radix = 16;
                        j += 2;
                    } else if conv == b'i' && j < end && input[j] == b'0' {
                        radix = 8;
                    }
                }
                let digits_start = j;
                let mut v: u64 = 0;
                while j < end && (input[j] as char).is_digit(radix) {
                    v = v
                        .wrapping_mul(u64::from(radix))
                        .wrapping_add(u64::from((input[j] as char).to_digit(radix).unwrap_or(0)));
                    j += 1;
                }
                if j == digits_start && !(radix == 16 && j > start + 1) {
                    break;
                }
                i = j;
                if !suppress {
                    let value = if neg { v.wrapping_neg() } else { v };
                    out.push(Scanned::Int {
                        value,
                        size: int_size,
                    });
                    count += 1;
                }
            }
            b'e' | b'f' | b'g' | b'E' | b'G' => {
                let end = limit(width, i);
                let mut j = i;
                if j < end && matches!(input[j], b'-' | b'+') {
                    j += 1;
                }
                let m0 = j;
                while j < end && input[j].is_ascii_digit() {
                    j += 1;
                }
                if j < end && input[j] == b'.' {
                    j += 1;
                    while j < end && input[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                if j == m0 || (j == m0 + 1 && input[m0] == b'.') {
                    break;
                }
                if j < end && matches!(input[j], b'e' | b'E') {
                    let mut e = j + 1;
                    if e < end && matches!(input[e], b'-' | b'+') {
                        e += 1;
                    }
                    if e < end && input[e].is_ascii_digit() {
                        while e < end && input[e].is_ascii_digit() {
                            e += 1;
                        }
                        j = e;
                    }
                }
                let text = std::str::from_utf8(&input[i..j]).unwrap_or("0");
                let v: f64 = text.parse().unwrap_or(0.0);
                i = j;
                if !suppress {
                    out.push(Scanned::Float {
                        value: v,
                        size: if size == 8 || size == 10 { 8 } else { 4 },
                    });
                    count += 1;
                }
            }
            b's' => {
                let end = limit(width, i);
                let j = (i..end).find(|&j| is_space(input[j])).unwrap_or(end);
                if !suppress {
                    out.push(Scanned::Bytes {
                        data: input[i..j].to_vec(),
                        nul: true,
                    });
                    count += 1;
                }
                i = j;
            }
            b'c' => {
                let n = width.unwrap_or(1);
                if i + n > input.len() {
                    failed_at_end = true;
                    break;
                }
                if !suppress {
                    out.push(Scanned::Bytes {
                        data: input[i..i + n].to_vec(),
                        nul: false,
                    });
                    count += 1;
                }
                i += n;
            }
            b'[' => {
                let negate = fmt.get(k) == Some(&b'^');
                if negate {
                    k += 1;
                }
                let mut set = Vec::new();
                if fmt.get(k) == Some(&b']') {
                    set.push(b']');
                    k += 1;
                }
                while let Some(&b) = fmt.get(k) {
                    k += 1;
                    if b == b']' {
                        break;
                    }
                    if b == b'-' && !set.is_empty() && fmt.get(k).is_some_and(|&n| n != b']') {
                        let (lo, hi) = (*set.last().unwrap(), fmt[k]);
                        set.extend(lo..=hi);
                        k += 1;
                    } else {
                        set.push(b);
                    }
                }
                let end = limit(width, i);
                let j = (i..end)
                    .find(|&j| set.contains(&input[j]) == negate)
                    .unwrap_or(end);
                if j == i {
                    break;
                }
                if !suppress {
                    out.push(Scanned::Bytes {
                        data: input[i..j].to_vec(),
                        nul: true,
                    });
                    count += 1;
                }
                i = j;
            }
            b'n' => {
                if !suppress {
                    out.push(Scanned::Int {
                        value: i as u64,
                        size: 4,
                    });
                }
            }
            _ => break,
        }
    }
    if count == 0 && failed_at_end {
        return (out, -1);
    }
    (out, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct V(Vec<u64>, Vec<(u32, Vec<u8>)>, Vec<(u32, u32)>);
    impl Args for V {
        fn u32(&mut self) -> u32 {
            self.0.remove(0) as u32
        }
        fn u64(&mut self) -> u64 {
            self.0.remove(0)
        }
        fn str_at(&mut self, addr: u32, max: usize) -> Vec<u8> {
            let s = self
                .1
                .iter()
                .find(|s| s.0 == addr)
                .map(|s| s.1.clone())
                .unwrap_or_default();
            s[..s.len().min(max)].to_vec()
        }
        fn wstr_at(&mut self, addr: u32, max: usize) -> Vec<u8> {
            self.str_at(addr, max)
        }
        fn store_count(&mut self, addr: u32, count: u32) {
            self.2.push((addr, count));
        }
    }

    fn p(fmt: &str, args: Vec<u64>) -> String {
        let mut v = V(args, vec![(0x100, b"Matt".to_vec())], Vec::new());
        String::from_utf8(printf(fmt.as_bytes(), &mut v)).unwrap()
    }

    #[test]
    fn integers_and_strings() {
        assert_eq!(
            p(
                "%d|%5d|%-5d|%05d|%+d",
                vec![42, (-7i32) as u32 as u64, 3, (-12i32) as u32 as u64, 5]
            ),
            "42|   -7|3    |-0012|+5"
        );
        assert_eq!(
            p("%x %X %#x %08X %o", vec![255, 255, 255, 0xbeef, 8]),
            "ff FF 0xff 0000BEEF 10"
        );
        assert_eq!(
            p(
                "%u %I64d %.3d",
                vec![u64::from(u32::MAX), (-5i64) as u64, 7]
            ),
            "4294967295 -5 007"
        );
        assert_eq!(
            p("[%s] [%.2s] [%6s] [%s]", vec![0x100, 0x100, 0x100, 0]),
            "[Matt] [Ma] [  Matt] [(null)]"
        );
        assert_eq!(
            p("%c%c %p %%", vec![u64::from(b'O'), u64::from(b'K'), 0x1234]),
            "OK 00001234 %"
        );
        assert_eq!(p("%*d|%-*d|", vec![4, 1, 3, 2]), "   1|2  |");
    }

    #[test]
    fn floats_as_msvcrt() {
        let f = |x: f64| x.to_bits();
        assert_eq!(
            p(
                "%f %.2f %8.3f %.0f",
                vec![f(3.5), f(-1.005), f(2.25), f(2.5)]
            ),
            "3.500000 -1.00    2.250 2"
        );
        assert_eq!(
            p("%e %E %.2e", vec![f(1.0), f(12345.678), f(0.000123)]),
            "1.000000e+000 1.234568E+004 1.23e-004"
        );
        assert_eq!(
            p(
                "%g %g %g %g %g",
                vec![f(100.0), f(0.0001), f(1e-5), f(123456789.0), f(0.5)]
            ),
            "100 0.0001 1e-005 1.23457e+008 0.5"
        );
        assert_eq!(p("%g %.3g", vec![f(0.0), f(1.23456)]), "0 1.23");
    }

    #[test]
    fn counting() {
        let mut v = V(vec![0x200], Vec::new(), Vec::new());
        assert_eq!(printf(b"abc%n", &mut v), b"abc");
        assert_eq!(v.2, [(0x200, 3)]);
    }

    #[test]
    fn scanning() {
        let (v, n) = scanf(b" 12 -3 0x1f abc 2.5", b"%d %d %x %s %f");
        assert_eq!(n, 5);
        assert_eq!(v[0], Scanned::Int { value: 12, size: 4 });
        assert_eq!(
            v[1],
            Scanned::Int {
                value: (-3i64) as u64,
                size: 4
            }
        );
        assert_eq!(v[2], Scanned::Int { value: 31, size: 4 });
        assert_eq!(
            v[3],
            Scanned::Bytes {
                data: b"abc".to_vec(),
                nul: true
            }
        );
        assert_eq!(
            v[4],
            Scanned::Float {
                value: 2.5,
                size: 4
            }
        );
        let (v, n) = scanf(b"key=value;x", b"%[^=]=%[^;]");
        assert_eq!(n, 2);
        assert_eq!(
            v[1],
            Scanned::Bytes {
                data: b"value".to_vec(),
                nul: true
            }
        );
        assert_eq!(scanf(b"", b"%d").1, -1);
        assert_eq!(scanf(b"x", b"%d").1, 0);
        let (v, n) = scanf(b"1.5e2,7", b"%lf,%*d");
        assert_eq!(
            (n, &v[0]),
            (
                1,
                &Scanned::Float {
                    value: 150.0,
                    size: 8
                }
            )
        );
    }
}
