//! Fallback for instructions the translator does not emit natively (mostly NEON).
//! `exec` returns false when the encoding is unknown.
use crate::{simd_imm, Ctx};

type V = u128;
fn mask(bits: u32) -> u64 { if bits >= 64 { !0 } else { (1u64 << bits) - 1 } }
fn sx(v: u64, bits: u32) -> i64 { ((v << (64 - bits)) as i64) >> (64 - bits) }
fn g(v: V, bits: u32, i: u32) -> u64 { (v >> (bits * i)) as u64 & mask(bits) }
fn put(v: &mut V, bits: u32, i: u32, x: u64) {
    let m = (mask(bits) as V) << (bits * i);
    *v = *v & !m | ((x & mask(bits)) as V) << (bits * i);
}
fn low(v: V, q: bool) -> V { if q { v } else { v & (u64::MAX as V) } }
fn ext(v: u64, bits: u32, unsigned: bool) -> i128 { if unsigned { (v & mask(bits)) as i128 } else { sx(v, bits) as i128 } }
fn sat(v: i128, bits: u32, unsigned: bool) -> u64 {
    if unsigned { v.clamp(0, (1i128 << bits) - 1) as u64 }
    else { v.clamp(-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) as u64 & mask(bits) }
}
fn f(b: u64) -> f32 { f32::from_bits(b as u32) }
fn d(b: u64) -> f64 { f64::from_bits(b) }
fn all(c: bool, bits: u32) -> u64 { if c { mask(bits) } else { 0 } }

fn half_to_f32(h: u64) -> f32 {
    let (s, e, m) = ((h >> 15 & 1) as u32, (h >> 10 & 31) as u32, (h & 0x3ff) as u32);
    let v = match e {
        0 => m as f32 / 16777216.0,
        31 => f32::from_bits(0x7f80_0000 | m << 13),
        _ => f32::from_bits((e + 112) << 23 | m << 13),
    };
    if s != 0 { -v } else { v }
}
fn f64_to_half(x: f64) -> u64 {
    let s = (x.to_bits() >> 63) << 15;
    let a = x.abs();
    if a.is_nan() { return s | 0x7e00 }
    if a >= 65520.0 { return s | 0x7c00 }
    if a < 6.103515625e-05 { return s | (a * 16777216.0).round_ties_even() as u64 }
    let e = (a.to_bits() >> 52) as i64 - 1023;
    let m = (a / 2f64.powi(e as i32) * 1024.0).round_ties_even() as u64; // 1024..=2048
    s | (((e + 15) as u64) << 10) + (m - 1024)
}

macro_rules! fp_ops { ($name:ident, $t:ty) => { mod $name {
    fn sel(a: $t, b: $t, max: bool) -> $t {
        if a.is_nan() { return a } if b.is_nan() { return b }
        if a == b { return if max == a.is_sign_negative() { b } else { a } }
        if (a > b) == max { a } else { b }
    }
    pub fn minmax(a: $t, b: $t, max: bool, nm: bool) -> $t {
        if nm { if a.is_nan() && !b.is_nan() { return b } if b.is_nan() && !a.is_nan() { return a } }
        sel(a, b, max)
    }
    pub fn mulx(a: $t, b: $t) -> $t {
        if (a == 0.0 && b.is_infinite()) || (b == 0.0 && a.is_infinite()) {
            if a.is_sign_negative() != b.is_sign_negative() { -2.0 } else { 2.0 }
        } else { a * b }
    }
    pub fn step(a: $t, b: $t, rsqrt: bool) -> $t {
        let z = (a == 0.0 && b.is_infinite()) || (b == 0.0 && a.is_infinite());
        if rsqrt { if z { 1.5 } else { ((3.0 as $t) - a * b) / 2.0 } }
        else if z { 2.0 } else { (-a).mul_add(b, 2.0) }
    }
    /// mode: 0 nearest-even, 1 +inf, 2 -inf, 3 zero, 4 ties away
    pub fn round(a: $t, mode: u32) -> $t { match mode { 0 => a.round_ties_even(), 1 => a.ceil(), 2 => a.floor(), 3 => a.trunc(), _ => a.round() } }
    pub fn to_int(a: $t, mode: u32, bits: u32, unsigned: bool) -> u64 {
        let r = round(a, mode);
        match (bits, unsigned) { (32, false) => r as i32 as u32 as u64, (32, true) => r as u32 as u64, (_, false) => r as i64 as u64, _ => r as u64 }
    }
} } }
fp_ops!(fs, f32);
fp_ops!(fd, f64);

/// Unsigned 8-bit reciprocal (sqrt) estimate tables, as defined by the Arm ARM.
fn recip_est(a: u64) -> u64 { let a = a * 2 + 1; let b = (1 << 19) / a; (b + 1) / 2 }
fn rsqrt_est(mut a: u64) -> u64 {
    if a < 256 { a = a * 2 + 1 } else { a = (a >> 1 << 1) + 1; a *= 2 }
    let mut b = 512; while a * (b + 1) * (b + 1) < 1 << 28 { b += 1 } (b + 1) / 2
}
fn frecpe(x: f64, single: bool) -> f64 {
    if x.is_nan() { return x } if x.is_infinite() { return 0f64.copysign(x) }
    if x == 0.0 { return f64::INFINITY.copysign(x) }
    let b = x.abs().to_bits(); let e = (b >> 52) as i64 - 1023;
    if single && e < -128 { return f64::INFINITY.copysign(x) }
    let est = recip_est(256 | b >> 44 & 0xff) as f64 / 256.0; // 1.0..2.0
    (est * 2f64.powi((-e - 1) as i32)).copysign(x)
}
fn frsqrte(x: f64) -> f64 {
    if x.is_nan() { return x } if x == 0.0 { return f64::INFINITY.copysign(x) }
    if x < 0.0 { return f64::NAN } if x.is_infinite() { return 0.0 }
    let b = x.to_bits(); let e = (b >> 52) as i64 - 1023;
    let idx = if e & 1 == 0 { 128 | b >> 45 & 0x7f } else { 256 | b >> 44 & 0xff };
    rsqrt_est(idx) as f64 / 256.0 * 2f64.powi(((253 - e) / 2 - 127) as i32)
}

fn shl_var(a: u64, amt: i8, bits: u32, uns: bool, round: bool, satur: bool) -> u64 {
    let v = ext(a, bits, uns); let s = amt as i32;
    if s >= 0 {
        if satur { if v == 0 { 0 } else if s as u32 >= bits { sat(if v > 0 { i128::MAX } else { i128::MIN }, bits, uns) } else { sat(v << s, bits, uns) } }
        else if s >= bits as i32 { 0 } else { (v << s) as u64 & mask(bits) }
    } else {
        let n = (-s).min(127) as u32;
        let r = if round && n <= 65 { (v + (1i128 << (n - 1))) >> n } else if round { 0 } else { v >> n };
        if satur { sat(r, bits, uns) } else { r as u64 & mask(bits) }
    }
}

fn int3(u: bool, op: u32, bits: u32, a: u64, b: u64, dst: u64) -> Option<u64> {
    let (x, y) = (ext(a, bits, u), ext(b, bits, u));
    Some(match op {
        0 => (x + y >> 1) as u64, 1 => sat(x + y, bits, u), 2 => (x + y + 1 >> 1) as u64,
        4 => (x - y >> 1) as u64, 5 => sat(x - y, bits, u),
        6 => all(x > y, bits), 7 => all(x >= y, bits),
        8 => shl_var(a, b as i8, bits, u, false, false), 9 => shl_var(a, b as i8, bits, u, false, true),
        10 => shl_var(a, b as i8, bits, u, true, false), 11 => shl_var(a, b as i8, bits, u, true, true),
        12 | 20 => x.max(y) as u64, 13 | 21 => x.min(y) as u64,
        14 => (x - y).abs() as u64, 15 => dst.wrapping_add((x - y).abs() as u64),
        16 => if u { a.wrapping_sub(b) } else { a.wrapping_add(b) },
        17 => if u { all(a == b, bits) } else { all(a & b != 0, bits) },
        18 => if u { dst.wrapping_sub(a.wrapping_mul(b)) } else { dst.wrapping_add(a.wrapping_mul(b)) },
        19 => if u { (0..8).fold(0, |r, i| if b >> i & 1 != 0 { r ^ a << i } else { r }) } else { a.wrapping_mul(b) },
        22 => { let p = sx(a, bits) as i128 * sx(b, bits) as i128 * 2 + if u { 1i128 << (bits - 1) } else { 0 }; sat(p >> bits, bits, false) }
        23 if !u => a.wrapping_add(b),
        _ => return None,
    } & mask(bits))
}

/// key = U<<6 | a<<5 | opcode
fn fp3(key: u32, dbl: bool, a: u64, b: u64, dst: u64) -> Option<u64> {
    macro_rules! go { ($c:ident, $m:ident, $bits:expr) => {{
        let (x, y, z) = ($c(a), $c(b), $c(dst));
        let c = |r: bool| Some(all(r, $bits));
        let r = match key & 0x7f {
            0x18 | 0x58 => $m::minmax(x, y, true, true), 0x38 | 0x78 => $m::minmax(x, y, false, true),
            0x1e | 0x5e => $m::minmax(x, y, true, false), 0x3e | 0x7e => $m::minmax(x, y, false, false),
            0x19 => x.mul_add(y, z), 0x39 => (-x).mul_add(y, z),
            0x1a | 0x5a => x + y, 0x3a => x - y, 0x1b => $m::mulx(x, y), 0x5b => x * y, 0x5f => x / y,
            0x1f => $m::step(x, y, false), 0x3f => $m::step(x, y, true), 0x7a => (x - y).abs(),
            0x1c => return c(x == y), 0x5c => return c(x >= y), 0x7c => return c(x > y),
            0x5d => return c(x.abs() >= y.abs()), 0x7d => return c(x.abs() > y.abs()),
            _ => return None,
        };
        Some(r.to_bits() as u64)
    }} }
    if dbl { go!(d, fd, 64) } else { go!(f, fs, 32) }
}

fn three_same(c: &mut Ctx, w: u32, scalar: bool) -> bool {
    let (q, u, size, op) = (w >> 30 & 1 != 0, w >> 29 & 1 != 0, w >> 22 & 3, w >> 11 & 31);
    let (n, m, rd) = (c.v[(w >> 5 & 31) as usize], c.v[(w >> 16 & 31) as usize], (w & 31) as usize);
    let dd = c.v[rd];
    let mut r: V = 0;
    if op == 3 {
        r = match (u, size) { (false, 0) => n & m, (false, 1) => n & !m, (false, 2) => n | m, (false, _) => n | !m,
            (true, 0) => n ^ m, (true, 1) => dd & n | !dd & m, (true, 2) => dd & !m | n & m, _ => dd & m | n & !m };
        c.v[rd] = low(r, q); return true;
    }
    let fp = op >= 24;
    let bits = if fp { 32 << (size & 1) } else { 8 << size };
    let lanes = if scalar { 1 } else { (if q { 128 } else { 64 }) / bits };
    let key = (u as u32) << 6 | (size >> 1) << 5 | op;
    let pair = if fp { u && matches!(op, 0x18 | 0x1e) || key == 0x5a } else { matches!(op, 20 | 21 | 23) };
    for i in 0..lanes {
        let (a, b) = if pair {
            let s = if i < lanes / 2 { n } else { m }; let j = i % (lanes / 2) * 2;
            (g(s, bits, j), g(s, bits, j + 1))
        } else { (g(n, bits, i), g(m, bits, i)) };
        let x = if fp { fp3(key, bits == 64, a, b, g(dd, bits, i)) } else { int3(u, op, bits, a, b, g(dd, bits, i)) };
        match x { Some(x) => put(&mut r, bits, i, x), None => return false }
    }
    c.v[rd] = r; true
}

fn two_misc(c: &mut Ctx, w: u32, scalar: bool) -> bool {
    let (q, u, size, op) = (w >> 30 & 1 != 0, w >> 29 & 1 != 0, w >> 22 & 3, w >> 12 & 31);
    let rd = (w & 31) as usize;
    let n = c.v[(w >> 5 & 31) as usize]; let dd = c.v[rd];
    let mut r: V = 0;
    let bits = 8 << size; let total = if q { 128 } else { 64 };
    let lanes = if scalar { 1 } else { total / bits };
    match (op, u) {
        (0, _) | (1, false) => {
            let cont = match (op, u) { (0, false) => 64, (0, true) => 32, _ => 16 };
            let k = cont / bits; if k < 2 { return false }
            for i in 0..lanes { put(&mut r, bits, i / k * k + (k - 1 - i % k), g(n, bits, i)) }
        }
        (2, _) | (6, _) => for i in 0..lanes / 2 {
            let s = ext(g(n, bits, 2 * i), bits, u) + ext(g(n, bits, 2 * i + 1), bits, u);
            put(&mut r, bits * 2, i, (s as u64).wrapping_add(if op == 6 { g(dd, bits * 2, i) } else { 0 }))
        },
        (3, _) => for i in 0..lanes { put(&mut r, bits, i, sat(ext(g(dd, bits, i), bits, u) + ext(g(n, bits, i), bits, !u), bits, u)) },
        (5, true) => for i in 0..total / 8 { let b = g(n, 8, i) as u8; put(&mut r, 8, i, if size == 0 { !b } else { b.reverse_bits() } as u64) },
        (4 | 5 | 7..=11, _) => for i in 0..lanes {
            let a = g(n, bits, i); let s = sx(a, bits) as i128;
            put(&mut r, bits, i, match (op, u) {
                (4, false) => { let x = if s < 0 { !s } else { s } as u64; (x.leading_zeros() - (64 - bits) - 1) as u64 }
                (4, true) => (a.leading_zeros() - (64 - bits)) as u64,
                (5, _) => a.count_ones() as u64,
                (7, false) => sat(s.abs(), bits, false), (7, true) => sat(-s, bits, false),
                (8, false) => all(s > 0, bits), (8, true) => all(s >= 0, bits),
                (9, false) => all(s == 0, bits), (9, true) => all(s <= 0, bits),
                (10, false) => all(s < 0, bits),
                (11, false) => s.abs() as u64, (11, true) => (-s) as u64,
                _ => return false,
            })
        },
        (0x12 | 0x14, _) => {
            if size == 3 { return false }
            let cnt = if scalar { 1 } else { 64 / bits };
            for i in 0..cnt {
                let a = g(n, bits * 2, i);
                put(&mut r, bits, i, match (op, u) { (0x12, false) => a, (0x12, true) => sat(sx(a, bits * 2) as i128, bits, true),
                    _ => sat(ext(a, bits * 2, u), bits, u) })
            }
            if q && !scalar { r = r << 64 | dd & u64::MAX as V }
        }
        (0x13, true) => { let s = if q { n >> 64 } else { n }; for i in 0..64 / bits { put(&mut r, bits * 2, i, g(s, bits, i) << bits) } }
        (0x16, _) => {
            for i in 0..if scalar { 1 } else { 2 << (size & 1 ^ 1) } {
                if size & 1 == 1 { put(&mut r, 32, i, (d(g(n, 64, i)) as f32).to_bits() as u64) }
                else { put(&mut r, 16, i, f64_to_half(f(g(n, 32, i)) as f64)) }
            }
            if q && !scalar { r = r << 64 | dd & u64::MAX as V }
        }
        (0x17, false) => {
            let s = if q { n >> 64 } else { n };
            if size & 1 == 1 { for i in 0..2 { put(&mut r, 64, i, (f(g(s, 32, i)) as f64).to_bits()) } }
            else { for i in 0..4 { put(&mut r, 32, i, half_to_f32(g(s, 16, i)).to_bits() as u64) } }
        }
        _ => {
            let dbl = size & 1 == 1; let bits = 32 << (size & 1);
            let lanes = if scalar { 1 } else { total / bits };
            for i in 0..lanes {
                let a = g(n, bits, i);
                macro_rules! go { ($c:ident, $m:ident, $t:ty) => {{
                    let x = $c(a);
                    let v: $t = match (op, u, size >> 1) {
                        (0x18, false, 0) => $m::round(x, 0), (0x18, false, 1) => $m::round(x, 1),
                        (0x19, false, 0) => $m::round(x, 2), (0x19, false, 1) => $m::round(x, 3),
                        (0x18, true, 0) => $m::round(x, 4), (0x19, true, _) => $m::round(x, 0),
                        (0xf, false, 1) => x.abs(), (0xf, true, 1) => -x, (0x1f, true, 1) => x.sqrt(),
                        (0x1d, false, 0) => sx(a, bits) as $t, (0x1d, true, 0) => a as $t,
                        (0x1d, false, 1) => frecpe(x as f64, !dbl) as $t, (0x1d, true, 1) => frsqrte(x as f64) as $t,
                        (0x1a, _, h) => { put(&mut r, bits, i, $m::to_int(x, h, bits, u)); continue }
                        (0x1b, _, h) => { put(&mut r, bits, i, $m::to_int(x, 2 + h, bits, u)); continue }
                        (0x1c, _, 0) => { put(&mut r, bits, i, $m::to_int(x, 4, bits, u)); continue }
                        (0xc, false, 1) => { put(&mut r, bits, i, all(x > 0.0, bits)); continue }
                        (0xc, true, 1) => { put(&mut r, bits, i, all(x >= 0.0, bits)); continue }
                        (0xd, false, 1) => { put(&mut r, bits, i, all(x == 0.0, bits)); continue }
                        (0xd, true, 1) => { put(&mut r, bits, i, all(x <= 0.0, bits)); continue }
                        (0xe, false, 1) => { put(&mut r, bits, i, all(x < 0.0, bits)); continue }
                        _ => return false,
                    };
                    put(&mut r, bits, i, v.to_bits() as u64)
                }} }
                if dbl { go!(d, fd, f64) } else { go!(f, fs, f32) }
            }
        }
    }
    c.v[rd] = r; true
}

fn shift_imm(c: &mut Ctx, w: u32, scalar: bool) -> bool {
    let (q, u, op, imm) = (w >> 30 & 1 != 0, w >> 29 & 1 != 0, w >> 11 & 31, w >> 16 & 0x7f);
    let rd = (w & 31) as usize;
    let n = c.v[(w >> 5 & 31) as usize]; let dd = c.v[rd];
    if imm >> 3 == 0 { return false }
    let bits = 8u32 << (31 - (imm >> 3).leading_zeros());
    let (sr, sl) = (2 * bits - imm, imm - bits);
    let lanes = if scalar { 1 } else { (if q { 128 } else { 64 }) / bits };
    let mut r: V = 0;
    let shr = |a: u64, b: u32, uns: bool, rnd: bool| (ext(a, b, uns) + if rnd { 1i128 << (sr - 1) } else { 0 }) >> sr;
    match op {
        0 | 2 | 4 | 6 => for i in 0..lanes {
            let x = shr(g(n, bits, i), bits, u, op >= 4) as u64;
            put(&mut r, bits, i, if op & 2 != 0 { x.wrapping_add(g(dd, bits, i)) } else { x })
        },
        8 if u => for i in 0..lanes { let m = if sr >= bits { 0 } else { mask(bits) >> sr };
            put(&mut r, bits, i, g(dd, bits, i) & !m | if sr >= 64 { 0 } else { g(n, bits, i) >> sr }) },
        10 => for i in 0..lanes { let x = g(n, bits, i) << sl; put(&mut r, bits, i, if u { x | g(dd, bits, i) & mask(sl) } else { x }) },
        12 | 14 => for i in 0..lanes {
            let v = ext(g(n, bits, i), bits, u && op == 14);
            put(&mut r, bits, i, sat(v << sl, bits, u))
        },
        16..=19 => {
            let cnt = if scalar { 1 } else { 64 / bits };
            for i in 0..cnt {
                let a = g(n, bits * 2, i); let rnd = op & 1 != 0;
                put(&mut r, bits, i, if op < 18 { if u { sat(shr(a, bits * 2, false, rnd), bits, true) } else { shr(a, bits * 2, true, rnd) as u64 } }
                    else { sat(shr(a, bits * 2, u, rnd), bits, u) })
            }
            if q && !scalar { r = r << 64 | dd & u64::MAX as V }
        }
        20 => { let s = if q { n >> 64 } else { n }; for i in 0..64 / bits { put(&mut r, bits * 2, i, (ext(g(s, bits, i), bits, u) << sl) as u64) } }
        28 | 31 if bits >= 32 => for i in 0..lanes {
            let a = g(n, bits, i); let k = 2f64.powi(sr as i32);
            put(&mut r, bits, i, match (op, bits) {
                (28, 32) => ((if u { a as f64 } else { sx(a, 32) as f64 } / k) as f32).to_bits() as u64,
                (28, _) => (if u { a as f64 } else { a as i64 as f64 } / k).to_bits(),
                (_, 32) => { let x = f(a) as f64 * k; if u { x as u32 as u64 } else { x as i32 as u32 as u64 } }
                _ => fd::to_int(d(a) * k, 3, 64, u),
            })
        },
        _ => return false,
    }
    c.v[rd] = r; true
}

fn by_element(c: &mut Ctx, w: u32, scalar: bool) -> bool {
    let (q, u, size, op) = (w >> 30 & 1 != 0, w >> 29 & 1 != 0, w >> 22 & 3, w >> 12 & 15);
    let (h, l, mb) = (w >> 11 & 1, w >> 21 & 1, w >> 20 & 1);
    let rd = (w & 31) as usize;
    let n = c.v[(w >> 5 & 31) as usize]; let dd = c.v[rd];
    let (bits, idx, rm) = match size { 1 => (16, h << 2 | l << 1 | mb, w >> 16 & 15), 2 => (32, h << 1 | l, w >> 16 & 31), 3 => (64, h, w >> 16 & 31), _ => return false };
    let e = g(c.v[rm as usize], bits, idx);
    let lanes = if scalar { 1 } else { (if q { 128 } else { 64 }) / bits };
    let mut r: V = 0;
    match op {
        1 | 5 | 9 => { if bits == 16 { return false }
            let key = match (op, u) { (1, false) => 0x19, (5, false) => 0x39, (9, false) => 0x5b, (9, true) => 0x1b, _ => return false };
            for i in 0..lanes { put(&mut r, bits, i, fp3(key, bits == 64, g(n, bits, i), e, g(dd, bits, i)).unwrap()) } }
        0 | 4 | 8 | 12 | 13 => for i in 0..lanes {
            let (o3, u3) = match op { 0 => (18, false), 4 => (18, true), 8 => (19, false), 12 => (22, false), _ => (22, true) };
            put(&mut r, bits, i, int3(u3, o3, bits, g(n, bits, i), e, g(dd, bits, i)).unwrap())
        },
        _ => { let s = if q && !scalar { n >> 64 } else { n };
            for i in 0..if scalar { 1 } else { 64 / bits } {
                match widen(match op { 2 => 8, 3 => 9, 6 => 10, 7 => 11, 10 => 12, 11 => 13, _ => return false }, u, bits, g(s, bits, i), e, g(dd, bits * 2, i)) {
                    Some(x) => put(&mut r, bits * 2, i, x), None => return false } } }
    }
    c.v[rd] = r; true
}
fn widen(op: u32, u: bool, bits: u32, a: u64, b: u64, dst: u64) -> Option<u64> {
    let (x, y, z) = (ext(a, bits, u), ext(b, bits, u), ext(dst, bits * 2, false));
    let dbl = |p: i128| sx(sat(2 * p, bits * 2, false), bits * 2) as i128;
    Some(match op {
        0 => x + y, 2 => x - y, 5 => z + (x - y).abs(), 7 => (x - y).abs(), 8 => z + x * y, 10 => z - x * y, 12 => x * y,
        9 => sat(z + dbl(x * y), bits * 2, false) as i128, 11 => sat(z - dbl(x * y), bits * 2, false) as i128, 13 => dbl(x * y),
        14 if bits == 8 => (0..8).fold(0u64, |r, i| if b >> i & 1 != 0 { r ^ a << i } else { r }) as i128,
        _ => return None,
    } as u64)
}
fn three_diff(c: &mut Ctx, w: u32, scalar: bool) -> bool {
    let (q, u, size, op) = (w >> 30 & 1 != 0, w >> 29 & 1 != 0, w >> 22 & 3, w >> 12 & 15);
    let rd = (w & 31) as usize;
    let (n, m, dd) = (c.v[(w >> 5 & 31) as usize], c.v[(w >> 16 & 31) as usize], c.v[rd]);
    let mut r: V = 0;
    if op == 14 && size == 3 {
        let (a, b) = if q { (n >> 64, m >> 64) } else { (n & u64::MAX as V, m & u64::MAX as V) };
        for i in 0..64 { if b >> i & 1 != 0 { r ^= a << i } }
        c.v[rd] = r; return true;
    }
    if size == 3 { return false }
    let bits = 8 << size; let h = |v: V| if q && !scalar { v >> 64 } else { v };
    let cnt = if scalar { 1 } else { 64 / bits };
    for i in 0..cnt {
        match op {
            4 | 6 => { let (a, b) = (g(n, bits * 2, i), g(m, bits * 2, i));
                let s = if op == 4 { a.wrapping_add(b) } else { a.wrapping_sub(b) }.wrapping_add(if u { 1 << (bits - 1) } else { 0 });
                put(&mut r, bits, i, s >> bits) }
            1 | 3 => { let (a, b) = (g(n, bits * 2, i), ext(g(h(m), bits, i), bits, u) as u64);
                put(&mut r, bits * 2, i, if op == 1 { a.wrapping_add(b) } else { a.wrapping_sub(b) }) }
            _ => match widen(op, u, bits, g(h(n), bits, i), g(h(m), bits, i), g(dd, bits * 2, i)) {
                Some(x) => put(&mut r, bits * 2, i, x), None => return false },
        }
    }
    if matches!(op, 4 | 6) && q { r = r << 64 | dd & u64::MAX as V }
    c.v[rd] = r; true
}

fn scalar_fp(c: &mut Ctx, w: u32) -> bool {
    let (ty, rn, rd) = (w >> 22 & 3, (w >> 5 & 31) as usize, (w & 31) as usize);
    if ty == 2 { return false }
    let dbl = ty == 1; let bits = if dbl { 64 } else { 32 };
    let a = c.v[rn] as u64;
    let sf = w >> 31 != 0;
    if w >> 21 & 1 == 0 || w >> 10 & 63 == 0 {
        if ty == 3 { return false }
        let fixed = w >> 21 & 1 == 0;
        let (rm, op) = (w >> 19 & 3, w >> 16 & 7);
        let k = if fixed { 2f64.powi(64 - (w >> 10 & 63) as i32) } else { 1.0 };
        let gx = if rn == 31 { 0 } else { c.x[rn] }; let gx = if sf { gx } else { gx as u32 as u64 };
        let ib = if sf { 64 } else { 32 };
        if op == 2 || op == 3 {
            c.v[rd] = if dbl { (if op == 3 { gx as f64 } else { sx(gx, ib) as f64 } / k).to_bits() as V }
                else { (if op == 3 { gx as f32 } else { sx(gx, ib) as f32 } / k as f32).to_bits() as V };
            return true;
        }
        let mode = match op { 0 | 1 => rm, 4 | 5 => 4, _ => return false };
        let r = if dbl { fd::to_int(d(a) * k, mode, ib, op & 1 != 0) } else if fixed { fd::to_int(f(a) as f64 * k, mode, ib, op & 1 != 0) } else { fs::to_int(f(a), mode, ib, op & 1 != 0) };
        if rd != 31 { c.x[rd] = r }
        return true;
    }
    if w >> 10 & 31 == 16 {
        let op = w >> 15 & 63;
        let r: u64 = match op {
            0 => a & mask(bits), 1 => a & mask(bits - 1), 2 => (a ^ 1 << (bits - 1)) & mask(bits),
            3 => if dbl { d(a).sqrt().to_bits() } else { f(a).sqrt().to_bits() as u64 },
            4 | 5 | 7 => { let x = if ty == 3 { half_to_f32(a) as f64 } else if dbl { d(a) } else { f(a) as f64 };
                match op { 4 => (x as f32).to_bits() as u64, 5 => x.to_bits(), _ => f64_to_half(x) } }
            8..=15 => { let m = match op { 8 => 0, 9 => 1, 10 => 2, 11 => 3, 12 => 4, 14 | 15 => 0, _ => return false };
                if dbl { fd::round(d(a), m).to_bits() } else { fs::round(f(a), m).to_bits() as u64 } }
            _ => return false,
        };
        c.v[rd] = r as V; return true;
    }
    if w >> 10 & 3 == 2 {
        let b = c.v[(w >> 16 & 31) as usize] as u64;
        let r = match w >> 12 & 15 {
            0 => fp3(0x5b, dbl, a, b, 0), 1 => fp3(0x5f, dbl, a, b, 0), 2 => fp3(0x1a, dbl, a, b, 0), 3 => fp3(0x3a, dbl, a, b, 0),
            4 => fp3(0x1e, dbl, a, b, 0), 5 => fp3(0x3e, dbl, a, b, 0), 6 => fp3(0x18, dbl, a, b, 0), 7 => fp3(0x38, dbl, a, b, 0),
            8 => fp3(0x5b, dbl, a, b, 0).map(|r| r ^ 1 << (bits - 1)), _ => None };
        return match r { Some(r) => { c.v[rd] = r as V; true } None => false };
    }
    if w >> 10 & 3 == 1 { // FCCMP
        let b = c.v[(w >> 16 & 31) as usize] as u64;
        let n = if cond(c.nzcv(), w >> 12 & 15) {
            let (x, y) = if dbl { (d(a), d(b)) } else { (f(a) as f64, f(b) as f64) };
            if x.is_nan() || y.is_nan() { 3 } else if x < y { 8 } else if x == y { 6 } else { 2 }
        } else { w & 15 };
        c.set_nzcv(n); return true;
    }
    false
}
pub fn cond(nzcv: u32, cc: u32) -> bool {
    let (n, z, c, v) = (nzcv & 8 != 0, nzcv & 4 != 0, nzcv & 2 != 0, nzcv & 1 != 0);
    let r = match cc >> 1 { 0 => z, 1 => c, 2 => n, 3 => v, 4 => c && !z, 5 => n == v, 6 => n == v && !z, _ => return true };
    r != (cc & 1 != 0)
}

unsafe fn ldst_multi(c: &mut Ctx, w: u32) -> bool {
    let (q, load, rn, rt) = (w >> 30 & 1, w >> 22 & 1 != 0, (w >> 5 & 31) as usize, w & 31);
    let start = if rn == 31 { c.sp } else { c.x[rn] };
    let mut a = start;
    if w >> 24 & 1 == 0 {
        let (rpt, sel) = match w >> 12 & 15 { 0 => (1, 4), 2 => (4, 1), 4 => (1, 3), 6 => (3, 1), 7 => (1, 1), 8 => (1, 2), 10 => (2, 1), _ => return false };
        let eb = 1u32 << (w >> 10 & 3); let n = (8 << q) / eb;
        if load { for r in 0..rpt * sel { c.v[((rt + r) & 31) as usize] = 0 } }
        for r in 0..rpt { for e in 0..n { for s in 0..sel {
            let t = ((rt + r + s) & 31) as usize;
            if load { let mut b = [0u8; 8]; std::ptr::copy_nonoverlapping(a as *const u8, b.as_mut_ptr(), eb as usize); put(&mut c.v[t], eb * 8, e, u64::from_le_bytes(b)) }
            else { let b = g(c.v[t], eb * 8, e).to_le_bytes(); std::ptr::copy_nonoverlapping(b.as_ptr(), a as *mut u8, eb as usize) }
            a += eb as u64;
        } } }
    } else {
        let sel = ((w >> 13 & 1) << 1 | w >> 21 & 1) + 1;
        let (scale, sz) = (w >> 14 & 3, w >> 10 & 3); let sbit = w >> 12 & 1;
        let (eb, idx, rep) = match scale { 0 => (1, q << 3 | sbit << 2 | sz, false), 1 => (2, q << 2 | sbit << 1 | sz >> 1, false),
            2 => if sz & 1 == 1 { (8, q, false) } else { (4, q << 1 | sbit, false) }, _ => (1u32 << sz, 0, true) };
        for s in 0..sel {
            let t = ((rt + s) & 31) as usize;
            if load { let mut b = [0u8; 8]; std::ptr::copy_nonoverlapping(a as *const u8, b.as_mut_ptr(), eb as usize); let x = u64::from_le_bytes(b);
                if rep { c.v[t] = 0; for i in 0..(8 << q) / eb { put(&mut c.v[t], eb * 8, i, x) } } else { put(&mut c.v[t], eb * 8, idx, x) } }
            else { let b = g(c.v[t], eb * 8, idx).to_le_bytes(); std::ptr::copy_nonoverlapping(b.as_ptr(), a as *mut u8, eb as usize) }
            a += eb as u64;
        }
    }
    if w >> 23 & 1 != 0 {
        let rm = (w >> 16 & 31) as usize;
        let v = if rm == 31 { a } else { start.wrapping_add(c.x[rm]) };
        if rn == 31 { c.sp = v } else { c.x[rn] = v }
    }
    true
}

pub unsafe fn exec(c: &mut Ctx, w: u32) -> bool {
    let (rd, rn, rm) = ((w & 31) as usize, (w >> 5 & 31) as usize, (w >> 16 & 31) as usize);
    let (q, sf) = (w >> 30 & 1 != 0, w >> 31 != 0);
    let gx = |c: &Ctx, r: usize| if r == 31 { 0 } else { c.x[r] };
    if w & 0xbe000000 == 0x0c000000 { return ldst_multi(c, w) }
    // integer odds and ends: RBIT, CLS, CRC32
    if w & 0x7ffffc00 == 0x5ac00000 { let a = gx(c, rn); if rd != 31 { c.x[rd] = if sf { a.reverse_bits() } else { (a as u32).reverse_bits() as u64 } } return true }
    if w & 0x7ffffc00 == 0x5ac01400 { let a = gx(c, rn); let v = if sf { let s = a as i64; ((s ^ s >> 63) as u64).leading_zeros() } else { let s = a as i32; ((s ^ s >> 31) as u32).leading_zeros() } - 1; if rd != 31 { c.x[rd] = v as u64 } return true }
    if w & 0x7fe0e000 == 0x1ac04000 {
        let poly: u32 = if w >> 12 & 1 != 0 { 0x82f63b78 } else { 0xedb88320 };
        let mut k = gx(c, rn) as u32; let v = gx(c, rm).to_le_bytes();
        for b in &v[..1 << (w >> 10 & 3)] { k ^= *b as u32; for _ in 0..8 { k = k >> 1 ^ if k & 1 != 0 { poly } else { 0 } } }
        if rd != 31 { c.x[rd] = k as u64 } return true;
    }
    if w & 0x5f000000 == 0x1f000000 {
        let (dbl, ra) = (w >> 22 & 1 != 0, (w >> 10 & 31) as usize);
        let (neg_n, neg_a) = (w >> 21 & 1 != w >> 15 & 1, w >> 21 & 1 != 0);
        let (a, b, z) = (c.v[rn] as u64, c.v[rm] as u64, c.v[ra] as u64);
        c.v[rd] = if dbl { (if neg_n { -d(a) } else { d(a) }).mul_add(d(b), if neg_a { -d(z) } else { d(z) }).to_bits() as V }
            else { (if neg_n { -f(a) } else { f(a) }).mul_add(f(b), if neg_a { -f(z) } else { f(z) }).to_bits() as V };
        return true;
    }
    if w & 0x5f000000 == 0x1e000000 { return scalar_fp(c, w) }
    if w >> 25 & 7 != 7 { return false }
    if w & 0xff3e0c00 == 0x4e280800 { return aes(c, w) }
    let scalar = w & 0xde000000 == 0x5e000000;
    if !scalar && sf { return false }
    if w >> 24 & 1 == 0 {
        if w >> 21 & 1 == 0 {
            if scalar { if w & 0xffe0fc00 != 0x5e000400 { return false } }
            if w & 0x9fe08400 == 0x0e000400 || scalar {
                let imm5 = rm as u32; if imm5 & 15 == 0 { return false }
                let sz = imm5.trailing_zeros(); let (bits, idx) = (8 << sz, imm5 >> (sz + 1)); let i4 = w >> 11 & 15;
                if w >> 29 & 1 != 0 { let e = g(c.v[rn], bits, i4 >> sz); put(&mut c.v[rd], bits, idx, e); return true }
                match i4 {
                    0 | 1 => { let e = if i4 == 0 { g(c.v[rn], bits, idx) } else { gx(c, rn) }; let mut r = 0;
                        for i in 0..if scalar { 1 } else { (if q { 128 } else { 64 }) / bits } { put(&mut r, bits, i, e) } c.v[rd] = r }
                    3 => { let e = gx(c, rn); put(&mut c.v[rd], bits, idx, e) }
                    5 => { let e = sx(g(c.v[rn], bits, idx), bits) as u64; if rd != 31 { c.x[rd] = if q { e } else { e as u32 as u64 } } }
                    7 => { let e = g(c.v[rn], bits, idx); if rd != 31 { c.x[rd] = e } }
                    _ => return false,
                }
                return true;
            }
            let (n, m) = (c.v[rn], c.v[rm]); let total = if q { 128 } else { 64 };
            if w & 0xbfe08400 == 0x2e000000 {
                let i = w >> 11 & 15; let (a, b) = (low(n, q), low(m, q));
                c.v[rd] = if i == 0 { a } else { low(a >> (8 * i) | b << (total - 8 * i), q) }; return true;
            }
            if w & 0xbfe08c00 == 0x0e000000 {
                let len = (w >> 13 & 3) + 1; let tbx = w >> 12 & 1 != 0; let mut r = 0; let old = c.v[rd];
                for i in 0..total / 8 { let k = g(m, 8, i) as u32;
                    put(&mut r, 8, i, if k < len * 16 { g(c.v[(rn + (k / 16) as usize) & 31], 8, k % 16) } else if tbx { g(old, 8, i) } else { 0 }) }
                c.v[rd] = r; return true;
            }
            if w & 0xbf208c00 == 0x0e000800 {
                let bits = 8 << (w >> 22 & 3); let l = total / bits; let op = w >> 12 & 3; let hi = w >> 14 & 1; let mut r = 0;
                for i in 0..l { let e = match op {
                    1 => { let k = 2 * i + hi; if k < l { g(n, bits, k) } else { g(m, bits, k - l) } }
                    2 => g(if i & 1 == 0 { n } else { m }, bits, (i & !1) + hi),
                    3 => g(if i & 1 == 0 { n } else { m }, bits, i / 2 + hi * l / 2),
                    _ => return false }; put(&mut r, bits, i, e) }
                c.v[rd] = r; return true;
            }
            return false;
        }
        if w >> 10 & 1 == 1 { return three_same(c, w, scalar) }
        if w >> 10 & 3 == 0 { return three_diff(c, w, scalar) }
        match w >> 17 & 15 {
            0 => return two_misc(c, w, scalar),
            8 => {
                let (u, size, op) = (w >> 29 & 1 != 0, w >> 22 & 3, w >> 12 & 31); let n = c.v[rn];
                if scalar {
                    if op == 0x1b { c.v[rd] = (n as u64).wrapping_add((n >> 64) as u64) as V; return !u }
                    let bits = 32 << (size & 1);
                    let key = match op { 0xc => 0x58, 0xd => 0x5a, 0xf => 0x5e, _ => return false } | (size >> 1) << 5;
                    return match fp3(key, bits == 64, g(n, bits, 0), g(n, bits, 1), 0) { Some(r) => { c.v[rd] = r as V; true } None => false };
                }
                if matches!(op, 0xc | 0xf) { // FMAXV family, .4S
                    let key = if op == 0xc { 0x58 } else { 0x5e } | (size >> 1) << 5;
                    let a = fp3(key, false, g(n, 32, 0), g(n, 32, 1), 0).unwrap(); let b = fp3(key, false, g(n, 32, 2), g(n, 32, 3), 0).unwrap();
                    c.v[rd] = fp3(key, false, a, b, 0).unwrap() as V; return u;
                }
                let bits = 8 << size; let l = (if q { 128 } else { 64 }) / bits;
                let it = (0..l).map(|i| ext(g(n, bits, i), bits, u));
                let (r, b) = match op { 3 => (it.sum::<i128>(), bits * 2), 0xa => (it.max().unwrap(), bits), 0x1a => (it.min().unwrap(), bits), 0x1b => (it.sum(), bits), _ => return false };
                c.v[rd] = (r as u64 & mask(b)) as V; return true;
            }
            _ => return false,
        }
    }
    if w >> 10 & 1 == 0 { return by_element(c, w, scalar) }
    if w >> 23 & 1 != 0 { return false }
    if w >> 19 & 15 == 0 {
        if scalar { return false }
        let (op, cm) = (w >> 29 & 1, w >> 12 & 15);
        let imm = simd_imm(op, cm, ((w >> 16 & 7) << 5 | w >> 5 & 31) as u64);
        let r = |x: u64| low(x as V | (x as V) << 64, q);
        c.v[rd] = if cm < 12 && cm & 1 == 1 { if op == 0 { low(c.v[rd], q) | r(imm) } else { low(c.v[rd], q) & !r(imm) } }
            else if op == 1 && cm < 14 { r(!imm) } else { r(imm) };
        return true;
    }
    shift_imm(c, w, scalar)
}

fn sbox() -> &'static ([u8; 256], [u8; 256]) {
    static T: std::sync::OnceLock<([u8; 256], [u8; 256])> = std::sync::OnceLock::new();
    T.get_or_init(|| { let (mut s, mut i) = ([0u8; 256], [0u8; 256]);
        for x in 0..256usize { let mut inv = 0u8; if x != 0 { for y in 1..=255u8 { if gmul(x as u8, y) == 1 { inv = y; break } } }
            let v = inv ^ inv.rotate_left(1) ^ inv.rotate_left(2) ^ inv.rotate_left(3) ^ inv.rotate_left(4) ^ 0x63; s[x] = v; i[v as usize] = x as u8 } (s, i) })
}
fn gmul(mut a: u8, mut b: u8) -> u8 { let mut r = 0; while b != 0 { if b & 1 != 0 { r ^= a } a = a << 1 ^ if a & 0x80 != 0 { 0x1b } else { 0 }; b >>= 1 } r }
fn aes(c: &mut Ctx, w: u32) -> bool {
    let (rd, rn, op) = ((w & 31) as usize, (w >> 5 & 31) as usize, w >> 12 & 31);
    let mut s = match op { 4 | 5 => c.v[rd] ^ c.v[rn], 6 | 7 => c.v[rn], _ => return false }.to_le_bytes(); let t = s;
    match op {
        4 => for i in 0..16 { s[i] = sbox().0[t[(i + 4 * (i % 4)) % 16] as usize] },
        5 => for i in 0..16 { s[(i + 4 * (i % 4)) % 16] = sbox().1[t[i] as usize] },
        _ => { let k = if op == 6 { [2, 3, 1, 1] } else { [14, 11, 13, 9] };
            for col in 0..4 { for r in 0..4 { s[4 * col + r] = (0..4).fold(0, |a, j| a ^ gmul(t[4 * col + (r + j) % 4], k[j])) } } }
    }
    c.v[rd] = u128::from_le_bytes(s); true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(w: u32, set: &[(usize, V)]) -> V { let mut c = Ctx::new(); for &(i, v) in set { c.v[i] = v } unsafe { assert!(exec(&mut c, w), "{w:08x}") } c.v[0] }
    const A: V = 0x0f0e0d0c0b0a09080706050403020100;
    const B: V = 0x1f1e1d1c1b1a19181716151413121110;
    fn fv(a: [f32; 4]) -> V { a.iter().rev().fold(0, |r, x| r << 32 | x.to_bits() as V) }
    // Expected values worked out by hand from the Arm ARM pseudocode.
    #[test] fn permutes() {
        let s = &[(1, A), (2, B)];
        assert_eq!(run(0x4e023820, s), 0x17071606150514041303120211011000); // zip1 .16b
        assert_eq!(run(0x4e821820, s), 0x1b1a1918131211100b0a090803020100); // uzp1 .4s
        assert_eq!(run(0x4ec26820, s) , 0x1f1e1d1c1b1a19180f0e0d0c0b0a0908); // trn2 .2d
        assert_eq!(run(0x6e021820, s), 0x1211100f0e0d0c0b0a09080706050403); // ext #3
        assert_eq!(run(0x4e200820, s), 0x08090a0b0c0d0e0f0001020304050607); // rev64 .16b
        assert_eq!(run(0x4e020020, s), 0); // tbl, indices >= 16
        assert_eq!(run(0x4e010040, s), B); // tbl v0,{v2},v1
    }
    #[test] fn ints() {
        assert_eq!(run(0x4e228420, &[(1, 0xff), (2, 2)]), 1); // add .16b wraps
        assert_eq!(run(0x6e220c20, &[(1, 0xff), (2, 2)]), 0xff); // uqadd saturates
        assert_eq!(run(0x0f08a420, &[(1, 0xff80)]), 0xffffff80); // sshll .8h,#0
        assert_eq!(run(0x2f08a420, &[(1, 0xff80)]), 0x00ff0080); // ushll
        assert_eq!(run(0x4f3c0420, &[(1, 0x80000000)]), 0xf8000000); // sshr .4s,#4
        assert_eq!(run(0x6f3c0420, &[(1, 0x80000000)]), 0x08000000); // ushr .4s,#4
        assert_eq!(run(0x4f245420, &[(1, 0x81)]), 0x810); // shl .4s,#4
        assert_eq!(run(0x0f0c8420, &[(1, 0x1234)]), 0x23); // shrn .8b,#4
        assert_eq!(run(0x4eb1b820, &[(1, 0x00000004_00000003_00000002_00000001)]), 10); // addv
        assert_eq!(run(0x0e205820, &[(1, 0xff03)]), 0x0802); // cnt
        assert_eq!(run(0x0ea0c020 | 2 << 16, &[(1, 0xffffffff), (2, 3)]), 0xffff_ffff_ffff_fffd); // smull .2d
        assert_eq!(run(0x0e612820, &[(1, 0x00012345_0000abcd)]), 0x2345abcd); // xtn .4h
    }
    #[test] fn floats() {
        let s = &[(1, fv([1., 2., 3., 4.])), (2, fv([10., 20., 30., 40.])), (0, fv([1., 1., 1., 1.]))];
        assert_eq!(run(0x4e22cc20, s), fv([11., 41., 91., 161.])); // fmla
        assert_eq!(run(0x4fa29020, s), fv([20., 40., 60., 80.])); // fmul by v2.s[1]
        assert_eq!(run(0x6e22d420, s), fv([3., 7., 30., 70.])); // faddp
        assert_eq!(run(0x4ea1b820, &[(1, fv([-1.5, 2.9, f32::NAN, 1e20]))]), 0x7fffffff_00000000_00000002_ffffffff); // fcvtzs
        assert_eq!(run(0x1e624020, &[(1, 0.1f64.to_bits() as V)]), 0.1f32.to_bits() as V); // fcvt s,d
        assert_eq!(run(0x4ea1d820, &[(1, fv([1., 1., 1., 1.]))]), fv([0.998046875; 4])); // frecpe
        assert_eq!(run(0x6ea1d820, &[(1, fv([1., 1., 1., 1.]))]), fv([0.998046875; 4])); // frsqrte
        assert_eq!(run(0x6ea1d820, &[(1, fv([4., 4., 4., 4.]))]), fv([0.4990234375; 4]));
        assert_eq!(run(0x6ea1d820, &[(1, fv([2., 2., 2., 2.]))]), fv([0.705078125; 4]));
    }
    #[test] fn half() { for h in 0..0x7c00u64 { assert_eq!(f64_to_half(half_to_f32(h) as f64), h) } }
    #[test] fn aes_round() { // FIPS-197 appendix B, round 1
        let load = |x: u128| V::from_le_bytes(x.to_be_bytes());
        let mut c = Ctx::new(); c.v[0] = load(0x3243f6a8885a308d313198a2e0370734); c.v[1] = load(0x2b7e151628aed2a6abf7158809cf4f3c);
        unsafe { exec(&mut c, 0x4e284820); exec(&mut c, 0x4e286800); }
        assert_eq!(c.v[0], load(0x046681e5e0cb199a48f8d37a2806264c));
    }
}
