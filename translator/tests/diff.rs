//! Runs emitted x86 for real instruction words taken from generated encodings and
//! compares with (a) an independent integer model, (b) the interpreter for FP/NEON.
use a64::{interp, Ctx};
use translator::Emit;
/// Memory that can be written and executed.
#[cfg(windows)] unsafe fn memory(n: usize) -> *mut u8 { extern "system" { fn VirtualAlloc(a: usize, s: usize, t: u32, p: u32) -> *mut u8; } VirtualAlloc(0, n, 0x3000, 0x40) }
#[cfg(not(windows))] unsafe fn memory(n: usize) -> *mut u8 { extern "C" { fn mmap(a: usize, n: usize, p: i32, f: i32, fd: i32, o: i64) -> *mut u8; } let p = mmap(0, n, 7, 0x22, -1, 0); assert!(p as isize != -1); p }
extern "win64" fn ext(_: *mut Ctx, _: u64) -> u64 { 0 }
extern "win64" fn fallback(c: *mut Ctx, w: u32, _: u32) { unsafe { assert!(interp::exec(&mut *c, w), "{w:08x}") } }
struct Rng(u64);
impl Rng {
    fn n(&mut self) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0.wrapping_mul(0x2545F4914F6CDD1D) }
    fn val(&mut self) -> u64 { match self.n() % 8 { 0 => 0, 1 => !0, 2 => 1 << 63, 3 => 0x7fffffff, 4 => 0x80000000, 5 => self.n() & 0xff, _ => self.n() } }
}
struct Jit { code: *mut u8, table: Vec<u32>, e: Emit, base: u64 }
impl Jit {
    fn new(words: &[u32]) -> Jit { unsafe {
        let mut e = Emit::new(); let table = e.module(words, 0, &Default::default());
        let code = memory(e.b.len()); std::ptr::copy_nonoverlapping(e.b.as_ptr(), code, e.b.len());
        Jit { code, table, e, base: 0x10_0000_0000 }
    } }
    fn run(&self, c: &mut Ctx, idx: usize) { unsafe {
        c.base = self.base; c.table = self.table.as_ptr() as u64; c.code = self.code as u64; c.span = self.table.len() as u64 * 4;
        c.h_ext = ext as usize; c.h_interp = fallback as usize; c.x[30] = 0;
        let f: extern "win64" fn(*mut Ctx, u64) = std::mem::transmute(self.code.add(self.e.enter_offset() as usize));
        f(c, self.base + 4 * idx as u64);
    } }
}
const RET: u32 = 0xd65f03c0;
fn clone(c: &Ctx) -> Box<Ctx> { let mut d = Ctx::new(); unsafe { std::ptr::copy_nonoverlapping(c, &mut *d, 1) } d }

fn addc(a: u64, b: u64, ci: u64, sf: bool) -> (u64, u32) {
    if sf { let r = a as u128 + b as u128 + ci as u128; let v = r as u64;
        (v, ((v >> 63) as u32) << 3 | ((v == 0) as u32) << 2 | ((r >> 64) as u32) << 1 | (((a ^ v) & (b ^ v)) >> 63) as u32) }
    else { let (a, b) = (a as u32, b as u32); let r = a as u64 + b as u64 + ci; let v = r as u32;
        (v as u64, (v >> 31) << 3 | ((v == 0) as u32) << 2 | ((r >> 32) as u32) << 1 | ((a ^ v) & (b ^ v)) >> 31) }
}
fn shift(v: u64, t: u32, n: u32, sf: bool) -> u64 {
    if sf { match t { 0 => v << n, 1 => v >> n, 2 => (v as i64 >> n) as u64, _ => v.rotate_right(n) } }
    else { let v = v as u32; (match t { 0 => v << n, 1 => v >> n, 2 => (v as i32 >> n) as u32, _ => v.rotate_right(n) }) as u64 }
}
/// Integer data-processing model written from the architecture pseudocode.
fn model(c: &mut Ctx, w: u32, base: u64) -> bool {
    let sf = w >> 31 != 0; let (rd, rn, rm, ra) = ((w & 31) as usize, (w >> 5 & 31) as usize, (w >> 16 & 31) as usize, (w >> 10 & 31) as usize);
    let mk = |v: u64| if sf { v } else { v as u32 as u64 }; let sz = if sf { 64u32 } else { 32 };
    let z = |c: &Ctx, r: usize| if r == 31 { 0 } else { c.x[r] }; let s = |c: &Ctx, r: usize| if r == 31 { c.sp } else { c.x[r] };
    let (n, m, a) = (mk(z(c, rn)), mk(z(c, rm)), mk(z(c, ra)));
    let ci = (c.nzcv() >> 1 & 1) as u64; let cc = w >> 12 & 15; let op = w >> 29 & 3;
    let mut sp = false; let mut fl = None;
    let r = if w >> 24 & 31 == 0x10 { sp = false; let i = ((((w >> 5 & 0x7ffff) << 2 | op) << 11) as i32 >> 11) as i64; if sf { base.wrapping_add((i << 12) as u64) } else { base.wrapping_add(i as u64) } }
    else if w >> 23 & 63 == 0x22 { let i = ((w >> 10 & 0xfff) << (12 * (w >> 22 & 1))) as u64; let a = mk(s(c, rn));
        let (r, f) = if op & 2 != 0 { addc(a, !i, 1, sf) } else { addc(a, i, 0, sf) }; if op & 1 != 0 { fl = Some(f) } else { sp = true } r }
    else if w >> 23 & 63 == 0x24 { if !sf && w >> 22 & 1 != 0 { return false } let Some(i) = a64::bitmask(w >> 22 & 1, w >> 16 & 63, w >> 10 & 63) else { return false }; let i = mk(i);
        let r = match op { 0 | 3 => n & i, 1 => n | i, _ => n ^ i }; if op == 3 { fl = Some(((r >> (sz - 1)) as u32) << 3 | ((r == 0) as u32) << 2) } else { sp = true } r }
    else if w >> 23 & 63 == 0x25 { let h = (w >> 21 & 3) * 16; if h >= sz || op == 1 { return false } let i = ((w >> 5 & 0xffff) as u64) << h;
        match op { 0 => mk(!i), 2 => i, _ => mk(z(c, rd)) & !(0xffff << h) | i } }
    else if w >> 23 & 63 == 0x26 { let (r, s) = (w >> 16 & 63, w >> 10 & 63); if op == 3 || (w >> 22 & 1 != 0) != sf || r >= sz || s >= sz { return false }
        let d = mk(z(c, rd)); let mut o = if op == 1 { d } else { 0 };
        let (len, from, to) = if s >= r { (s - r + 1, r, 0) } else { (s + 1, 0, sz - r) };
        for k in 0..len { o = o & !(1 << (to + k)) | (n >> (from + k) & 1) << (to + k) }
        if op == 0 && n >> s & 1 != 0 { for k in to + len..sz { o |= 1 << k } } o }
    else if w >> 23 & 63 == 0x27 { let l = w >> 10 & 63; if op != 0 || w >> 21 & 1 != 0 || (w >> 22 & 1 != 0) != sf || l >= sz { return false }
        if l == 0 { m } else { mk(m >> l | n << (sz - l)) } }
    else if w >> 24 & 31 == 0x0a { let l = w >> 10 & 63; if l >= sz { return false } let mut b = shift(m, w >> 22 & 3, l, sf); if w >> 21 & 1 != 0 { b = mk(!b) }
        let r = match op { 0 | 3 => n & b, 1 => n | b, _ => n ^ b }; if op == 3 { fl = Some(((r >> (sz - 1)) as u32) << 3 | ((r == 0) as u32) << 2) } r }
    else if w >> 24 & 31 == 0x0b { let (a, b);
        if w >> 21 & 1 == 0 { let l = w >> 10 & 63; if l >= sz || w >> 22 & 3 == 3 { return false } a = n; b = shift(m, w >> 22 & 3, l, sf) }
        else { let l = w >> 10 & 7; if l > 4 || w >> 22 & 3 != 0 { return false } let v = z(c, rm); a = mk(s(c, rn)); sp = op & 1 == 0;
            b = mk((match w >> 13 & 7 { 0 => v as u8 as u64, 1 => v as u16 as u64, 2 => v as u32 as u64, 4 => v as i8 as u64, 5 => v as i16 as u64, 6 => v as i32 as u64, _ => v }) << l) }
        let (r, f) = if op & 2 != 0 { addc(a, mk(!b), 1, sf) } else { addc(a, b, 0, sf) }; if op & 1 != 0 { fl = Some(f) } r }
    else if w >> 21 & 255 == 0xd0 { if w >> 10 & 63 != 0 { return false } let (r, f) = addc(n, if op & 2 != 0 { mk(!m) } else { m }, ci, sf); if op & 1 != 0 { fl = Some(f) } r }
    else if w >> 21 & 255 == 0xd2 { if op & 1 == 0 || w & 0x410 != 0 { return false }
        let b = if w >> 11 & 1 != 0 { rm as u64 } else { m };
        let f = if interp::cond(c.nzcv(), cc) { if op & 2 != 0 { addc(n, mk(!b), 1, sf).1 } else { addc(n, b, 0, sf).1 } } else { w & 15 }; c.set_nzcv(f); return true }
    else if w >> 21 & 255 == 0xd4 { if op & 1 != 0 || w >> 11 & 1 != 0 { return false }
        if interp::cond(c.nzcv(), cc) { n } else { mk(match (op >> 1, w >> 10 & 1) { (0, 0) => m, (0, _) => m.wrapping_add(1), (_, 0) => !m, _ => m.wrapping_neg() }) } }
    else if w >> 21 & 255 == 0xd6 && op == 0 { match w >> 10 & 63 { 2 => if m == 0 { 0 } else { n / m },
        3 => if m == 0 { 0 } else if sf { (n as i64).wrapping_div(m as i64) as u64 } else { (n as i32).wrapping_div(m as i32) as u32 as u64 },
        o @ 8..=11 => shift(n, o - 8, (m % sz as u64) as u32, sf), _ => return false } }
    else if w >> 21 & 255 == 0xd6 && op == 2 { if rm != 0 { return false } match w >> 10 & 63 {
        0 => if sf { n.reverse_bits() } else { (n as u32).reverse_bits() as u64 },
        1 => (0..sz / 16).fold(0, |r, i| r | ((n >> (16 * i)) as u16).swap_bytes() as u64 * (1 << (16 * i))),
        2 => (0..sz / 32).fold(0, |r, i| r | ((n >> (32 * i)) as u32).swap_bytes() as u64 * (1 << (32 * i))),
        3 if sf => n.swap_bytes(), 4 => (0..sz).rev().take_while(|b| n >> b & 1 == 0).count() as u64,
        5 => { let t = n >> (sz - 1) & 1; (0..sz - 1).rev().take_while(|b| n >> b & 1 == t).count() as u64 } _ => return false } }
    else if w >> 24 & 31 == 0x1b && op == 0 { let sub = w >> 15 & 1 != 0; let p = match w >> 21 & 7 { 0 => n.wrapping_mul(m),
            1 if sf => (n as i32 as i64 * m as i32 as i64) as u64, 5 if sf => n as u32 as u64 * m as u32 as u64,
            2 if sf && !sub => { let r = (n as i64 as i128 * m as i64 as i128 >> 64) as u64; if rd != 31 { c.x[rd] = r } return true }
            6 if sf && !sub => { let r = (n as u128 * m as u128 >> 64) as u64; if rd != 31 { c.x[rd] = r } return true } _ => return false };
        mk(if sub { a.wrapping_sub(p) } else { a.wrapping_add(p) }) }
    else { return false };
    if rd != 31 { c.x[rd] = r } else if sp { c.sp = r }
    if let Some(f) = fl { c.set_nzcv(f) }
    true
}
fn same(w: u32, a: &Ctx, b: &Ctx, what: &str) {
    for i in 0..30 { assert_eq!(a.x[i], b.x[i], "{what} {w:08x}: x{i} got {:x} want {:x}", a.x[i], b.x[i]) }
    assert_eq!(a.sp, b.sp, "{what} {w:08x}: sp"); assert_eq!(a.nzcv(), b.nzcv(), "{what} {w:08x}: nzcv");
    for i in 0..32 { assert_eq!(a.v[i], b.v[i], "{what} {w:08x}: v{i} got {:032x} want {:032x}", a.v[i], b.v[i]) }
}
#[test]
fn integer_matches_model() {
    let mut r = Rng(0x1234_5678_9abc); let mut seen = std::collections::HashMap::<u32, u32>::new(); let mut ws = vec![];
    let groups: &[(u32, u32)] = &[(0x1f, 0x10), (0x1f, 0x11), (0x1f, 0x12), (0x1f, 0x13), (0x1f, 0x0a), (0x1f, 0x0b), (0x1f, 0x1a), (0x1f, 0x1b)];
    while ws.len() < 120_000 {
        let g = groups[(r.n() % 8) as usize]; let mut w = r.n() as u32 & !(0x1f << 24) | g.1 << 24;
        if g.1 == 0x1a { w = w & !(15 << 21) | [0, 2, 4, 6][(r.n() % 4) as usize] << 21; if w >> 21 & 15 == 0 { w &= !(63 << 10) }
            if w >> 21 & 15 == 6 { if w >> 30 & 1 != 0 { w &= !(0x3f << 15 | 1 << 29); w = w & !(63 << 10) | (r.n() as u32 % 6) << 10 } else { w = w & !(63 << 10 | 1 << 29) | [2, 3, 8, 9, 10, 11][(r.n() % 6) as usize] << 10 } } }
        if g.1 == 0x10 && w >> 31 != 0 { w &= !(0x3f << 18) } // ADRP within the 2 GiB image
        if w & 31 == 30 || w >> 5 & 31 == 30 { continue }
        let mut t = Ctx::new(); if !model(&mut t, w, 0) { continue }
        *seen.entry(w >> 21).or_default() += 1; ws.push(w); ws.push(RET);
    }
    let j = Jit::new(&ws);
    for i in (0..ws.len()).step_by(2) { for _ in 0..3 {
        let mut c = Ctx::new(); for k in 0..30 { c.x[k] = r.val() } c.sp = r.val(); c.set_nzcv(r.n() as u32 & 15);
        let mut m = clone(&c); model(&mut m, ws[i], if ws[i] >> 31 != 0 && ws[i] >> 24 & 31 == 16 { (j.base + 4 * i as u64) & !0xfff } else { j.base + 4 * i as u64 });
        j.run(&mut c, i); same(ws[i], &c, &m, "int");
    } }
    assert!(seen.len() > 150, "cobertura baixa: {}", seen.len());
}
#[test]
fn flags_feed_branches_and_selects() { // setter ; b.cond +2 / csel, both fused and standalone
    let mut r = Rng(77); let mut ws = vec![];
    for _ in 0..4000 { let set = [0xeb010000u32, 0xab010000, 0xea010000, 0x6b010000, 0x2b010000, 0x6a010000][(r.n() % 6) as usize] | 5; let cc = r.n() as u32 % 15;
        ws.extend([set, 0x54000060 | cc, 0xd2800022, RET, 0xd2800042, RET]); // x2 = 1 or 2
        ws.extend([set, 0x9a830482 | cc << 12, RET, RET, RET, RET]); }
    let j = Jit::new(&ws);
    for i in (0..ws.len()).step_by(6) { for _ in 0..20 {
        let mut c = Ctx::new(); for k in 0..30 { c.x[k] = r.val() } if r.n() % 3 == 0 { c.x[1] = c.x[0] } let mut m = clone(&c); model(&mut m, ws[i], 0);
        let mut alone = clone(&m); let cc = if ws[i + 1] >> 24 == 0x54 { ws[i + 1] & 15 } else { ws[i + 1] >> 12 & 15 }; let t = interp::cond(m.nzcv(), cc);
        if ws[i + 1] >> 24 == 0x54 { m.x[2] = if t { 2 } else { 1 } } else { model(&mut m, ws[i + 1], 0); }
        j.run(&mut c, i); same(ws[i + 1], &c, &m, "fused"); j.run(&mut alone, i + 1); same(ws[i + 1], &alone, &m, "alone");
    } }
}
#[test]
fn fp_and_neon_match_interpreter() {
    let fp: &[(u32, u32)] = &[(0x1e200800, 0x1f03ff), (0x1e201800, 0x1f03ff), (0x1e202800, 0x1f03ff), (0x1e203800, 0x1f03ff), (0x1e600800, 0x1f03ff), (0x1e601800, 0x1f03ff), (0x1e602800, 0x1f03ff), (0x1e603800, 0x1f03ff),
        (0x1e214000, 0x3ff), (0x1e20c000, 0x3ff), (0x1e21c000, 0x3ff), (0x1e614000, 0x3ff), (0x1e60c000, 0x3ff), (0x1e61c000, 0x3ff), (0x1e22c000, 0x3ff), (0x1e624000, 0x3ff),
        (0x1e220000, 0x3ff), (0x9e220000, 0x3ff), (0x1e620000, 0x3ff), (0x9e620000, 0x3ff), (0x1e230000, 0x3ff), (0x1e630000, 0x3ff), (0x1e380000, 0x3ff), (0x9e380000, 0x3ff), (0x1e780000, 0x3ff), (0x9e780000, 0x3ff),
        (0x1e390000, 0x3ff), (0x9e390000, 0x3ff), (0x1e790000, 0x3ff), (0x9e790000, 0x3ff),
        (0x0e20d400, 0x401f03ff), (0x0ea0d400, 0x401f03ff), (0x2e20dc00, 0x401f03ff), (0x6e20fc00, 0x1f03ff), (0x0e201c00, 0x40df03ff), (0x2e201c00, 0x401f03ff), (0x0e208400, 0x405f03ff), (0x0ea08400, 0x401f03ff), (0x4ee08400, 0x1f03ff),
        (0x2e208400, 0x405f03ff), (0x2ea08400, 0x401f03ff), (0x6ee08400, 0x1f03ff), (0x2e208c00, 0x405f03ff), (0x2ea08c00, 0x401f03ff), (0x0f809000, 0x403f0bff),
        (0x0e040400, 0x401803ff), (0x4e080400, 0x1003ff), (0x0e040c00, 0x401803ff), (0x4e080c00, 0x1003ff), (0x0e013c00, 0x1e03ff), (0x0e023c00, 0x1c03ff), (0x0e043c00, 0x1803ff), (0x4e083c00, 0x1003ff), (0x4e041c00, 0x1803ff), (0x4e081c00, 0x1003ff),
        (0x6e040400, 0x1863ff), (0x6e080400, 0x1043ff), (0x5e040400, 0x1803ff), (0x5e080400, 0x1003ff),
        (0x0f000400, 0x6007e3ff), (0x0f00e400, 0x6007f3ff & !0x1000), (0x0f00f400, 0x4007e3ff & !0xe000), (0x6f00f400, 0x703ff)];
    let mut r = Rng(99); let mut ws = vec![];
    for &(b, m) in fp { for _ in 0..200 { let mut w = b | r.n() as u32 & m; if m & 31 != 0 && w & 31 == 30 || w >> 5 & 31 == 30 { w &= !0x3ff; } if b == 0x0f000400 { w &= !0x9000 } ws.push(w); ws.push(RET) } }
    let j = Jit::new(&ws);
    let nan = |v: u128, d: bool| if d { [v as u64, (v >> 64) as u64].iter().map(|x| if f64::from_bits(*x).is_nan() { 1 } else { *x }).fold(0u128, |a, x| a << 64 | x as u128) }
        else { (0..4).map(|i| (v >> (32 * i)) as u32).map(|x| if f32::from_bits(x).is_nan() { 1 } else { x }).fold(0, |a, x| a << 32 | x as u128) };
    for i in (0..ws.len()).step_by(2) { for _ in 0..8 {
        let mut c = Ctx::new(); for k in 0..30 { c.x[k] = r.val() } let w = ws[i]; let dbl = w >> 22 & 1 != 0;
        for k in 0..32 { c.v[k] = match r.n() % 4 { 0 => r.val() as u128 | (r.val() as u128) << 64,
            1 if w >> 24 & 0x1f == 0x1e && dbl => ((r.n() as i32 as f64) / 7.0).to_bits() as u128,
            2 if w >> 24 & 0x1f == 0x1e && dbl => [0.0, -0.0, 1e300, f64::INFINITY, f64::NAN, -1.5][(r.n() % 6) as usize].to_bits() as u128,
            _ => (0..4).fold(0, |a, _| a << 32 | match r.n() % 4 { 0 => [0.0, -0.0, 1e30, f32::INFINITY, f32::NAN, -1.5][(r.n() % 6) as usize], _ => (r.n() as i32 as f32) / 1e5 }.to_bits() as u128) } }
        let mut m = clone(&c); if w & 0xbf3ffc00 == 0x9e260000 { continue }
        unsafe { assert!(interp::exec(&mut m, w), "{w:08x}") } j.run(&mut c, i);
        let isfp = w >> 24 & 0x1f == 0x1e || w & 0x9f20d400 == 0x0e20d400 || w & 0xbf80f400 == 0x0f809000;
        if isfp { for k in 0..32 { c.v[k] = nan(c.v[k], dbl && w >> 24 & 31 == 0x1e || w & 0xff60fc00 == 0x1e204000 && dbl); m.v[k] = nan(m.v[k], dbl && w >> 24 & 31 == 0x1e) } }
        same(w, &c, &m, "fp");
    } }
}
#[test]
fn fcmp_and_fcsel() {
    let v = [0.0f64, -0.0, 1.0, -1.0, 5.5, f64::INFINITY, f64::NEG_INFINITY, f64::NAN];
    let j = Jit::new(&[0x1e612000, RET, 0x1e212000, RET, 0x1e602008, RET, 0x1e620c20 | 0x3 << 12 & 0, RET]);
    for a in v { for b in v { for (i, d, z) in [(0, true, false), (2, false, false), (4, true, true)] {
        let b = if z { 0.0 } else { b }; let mut c = Ctx::new();
        c.v[0] = if d { a.to_bits() as u128 } else { (a as f32).to_bits() as u128 }; c.v[1] = if d { b.to_bits() as u128 } else { (b as f32).to_bits() as u128 };
        j.run(&mut c, i); let want = if a.is_nan() || b.is_nan() { 3 } else if a < b { 8 } else if a == b { 6 } else { 2 };
        assert_eq!(c.nzcv(), want, "fcmp {a} {b}");
        for cc in 0..14 { assert_eq!(interp::cond(c.nzcv(), cc), interp::cond(want, cc)) }
    } } }
}
#[test]
fn loads_and_stores() {
    let mut buf = [0u64; 32]; for i in 0..32 { buf[i] = 0x8182838485868788u64.wrapping_mul(i as u64 + 1) } let p = buf.as_ptr() as u64; let at = |o: usize| p + o as u64;
    let b = |o: usize, n: usize| (0..n).fold(0u64, |a, k| a | ((buf[(o + k) / 8] >> (8 * ((o + k) % 8)) & 255) << (8 * k)));
    let ws = [0x39400c20u32, 0x39800c20, 0x39c00c20, 0x79400420, 0x79800420, 0x79c00420, 0xb9400420, 0xb9800420, 0xf9400420, 0xf85f8020, 0xf8408c20, 0xf8408420, 0xf8627820, 0xb862d820, 0xa9410c20, 0xa9c10c20, 0xa8c10c20, 0x69410c20, 0x3dc00420, 0xbd400420, 0xfd400420, 0x3d400420, 0xad410c20];
    let mut code = vec![]; for w in ws { code.extend([w, RET]) }
    code.extend([0xc85f7c20, 0x91000400, 0xc8037c20, RET]); let j = Jit::new(&code);
    let base = 64usize; let mut go = |k: usize| { let mut c = Ctx::new(); c.x[1] = at(base); c.x[2] = (-2i64) as u64; j.run(&mut c, 2 * k); c };
    let se = |v: u64, n: u32| ((v << (64 - n)) as i64 >> (64 - n)) as u64;
    assert_eq!(go(0).x[0], b(67, 1)); assert_eq!(go(1).x[0], se(b(67, 1), 8)); assert_eq!(go(2).x[0], se(b(67, 1), 8) as u32 as u64);
    assert_eq!(go(3).x[0], b(66, 2)); assert_eq!(go(4).x[0], se(b(66, 2), 16)); assert_eq!(go(5).x[0], se(b(66, 2), 16) as u32 as u64);
    assert_eq!(go(6).x[0], b(68, 4)); assert_eq!(go(7).x[0], se(b(68, 4), 32)); assert_eq!(go(8).x[0], b(72, 8)); assert_eq!(go(9).x[0], b(56, 8));
    let c = go(10); assert_eq!((c.x[0], c.x[1]), (b(72, 8), at(72))); let c = go(11); assert_eq!((c.x[0], c.x[1]), (b(64, 8), at(72)));
    assert_eq!(go(12).x[0], b(48, 8)); assert_eq!(go(13).x[0], b(56, 4));
    let c = go(14); assert_eq!((c.x[0], c.x[3], c.x[1]), (b(80, 8), b(88, 8), at(64))); let c = go(15); assert_eq!((c.x[0], c.x[3], c.x[1]), (b(80, 8), b(88, 8), at(80)));
    let c = go(16); assert_eq!((c.x[0], c.x[3], c.x[1]), (b(64, 8), b(72, 8), at(80))); let c = go(17); assert_eq!((c.x[0], c.x[3]), (se(b(72, 4), 32), se(b(76, 4), 32)));
    let q = |o| b(o, 8) as u128 | (b(o + 8, 8) as u128) << 64;
    assert_eq!(go(18).v[0], q(80)); assert_eq!(go(19).v[0], b(68, 4) as u128); assert_eq!(go(20).v[0], b(72, 8) as u128); assert_eq!(go(21).v[0], b(65, 1) as u128);
    let c = go(22); assert_eq!((c.v[0], c.v[3]), (q(96), q(112)));
    let mut cell = 41u64; let mut c = Ctx::new(); c.x[1] = &mut cell as *mut u64 as u64; j.run(&mut c, 2 * ws.len()); assert_eq!((cell, c.x[3]), (42, 0));
    // store-exclusive without a reservation must fail
    let mut c = Ctx::new(); c.x[1] = &mut cell as *mut u64 as u64; j.run(&mut c, 2 * ws.len() + 2); assert_eq!((cell, c.x[3]), (42, 1));
}
