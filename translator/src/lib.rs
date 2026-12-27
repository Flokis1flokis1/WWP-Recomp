//! AArch64 -> x86-64 static translator.
//! Every guest instruction owns a host entry point, so indirect branches,
//! jump tables and returns all go through one address table.
//! Host registers: rbx = ctx+128, r12 = guest base, r13 = table, r14 = code, r15 = span.
//! Guest flags live in ctx.flags as (LAHF<<8 | OF), with CF holding !C as x86 SUB does.
use a64::{bitmask, fp_imm, pack_nzcv, simd_imm};
use std::collections::HashMap;

macro_rules! off { ($f:ident) => { std::mem::offset_of!(a64::Ctx, $f) as i32 - 128 } }
const RAX: u8 = 0; const RCX: u8 = 1; const RDX: u8 = 2; const RBX: u8 = 3;
fn xo(n: u32) -> i32 { n as i32 * 8 - 128 }
fn vo(n: u32) -> i32 { off!(v) + 16 * n as i32 }
fn sx(v: u32, bits: u32) -> i32 { ((v << (32 - bits)) as i32) >> (32 - bits) }
/// A64 condition -> x86 condition nibble under the stored-flag convention.
const CC: [u8; 14] = [4, 5, 3, 2, 8, 9, 0, 1, 7, 6, 13, 12, 15, 14];

#[derive(Default)]
pub struct Emit {
    pub b: Vec<u8>,
    slow: usize, exit: usize, hle: usize,
    fix: Vec<(usize, usize)>, // rel32 position -> guest word index
    pub fallback: HashMap<u32, u32>,
    pub undefined: usize,
}
struct Lbl(usize);

impl Emit {
    pub fn new() -> Emit { let mut e = Emit::default(); e.prologue(); e }
    pub fn enter_offset(&self) -> u32 { ENTER as u32 }
    fn e(&mut self, x: &[u8]) { self.b.extend_from_slice(x) }
    fn i32(&mut self, v: i32) { self.e(&v.to_le_bytes()) }
    fn rex(&mut self, pre: u8, w: bool, r: u8, x: u8, b: u8, force: bool) {
        if pre != 0 { self.b.push(pre) }
        let v = 0x40 | (w as u8) << 3 | (r >> 3) << 2 | (x >> 3) << 1 | b >> 3;
        if v != 0x40 || force { self.b.push(v) }
    }
    /// op reg, [base+disp]
    fn m(&mut self, pre: u8, w: bool, op: &[u8], r: u8, base: u8, d: i32) {
        self.rex(pre, w, r, 0, base, false); self.e(op);
        let (md, rm) = (if d == 0 && base & 7 != 5 { 0 } else if (-128..128).contains(&d) { 1 } else { 2 }, base & 7);
        self.b.push(md << 6 | (r & 7) << 3 | rm);
        if rm == 4 { self.b.push(0x24) }
        if md == 1 { self.b.push(d as u8) } else if md == 2 { self.i32(d) }
    }
    fn r(&mut self, pre: u8, w: bool, op: &[u8], r: u8, rm: u8) {
        self.rex(pre, w, r, 0, rm, false); self.e(op); self.b.push(0xc0 | (r & 7) << 3 | rm & 7);
    }
    fn movi(&mut self, r: u8, v: u64) {
        if v <= u32::MAX as u64 { self.rex(0, false, 0, 0, r, false); self.b.push(0xb8 | r & 7); self.i32(v as i32) }
        else if v as i64 >= i32::MIN as i64 && (v as i64) < 0 { self.r(0, true, &[0xc7], 0, r); self.i32(v as i32) }
        else { self.rex(0, true, 0, 0, r, false); self.b.push(0xb8 | r & 7); self.e(&v.to_le_bytes()) }
    }
    /// ALU op with immediate; ext: 0 add 1 or 2 adc 3 sbb 4 and 5 sub 6 xor 7 cmp
    fn alui(&mut self, w: bool, ext: u8, r: u8, v: u64) {
        if !w || v as i64 == v as i32 as i64 { self.r(0, w, &[0x81], ext, r); self.i32(v as i32) }
        else { self.movi(8, v); self.r(0, w, &[ext << 3 | 1], 8, r) }
    }
    /// Load guest register (never touches host flags).
    fn rd(&mut self, r: u8, n: u32, sf: bool, sp: bool) {
        if n == 31 && !sp { self.rex(0, false, 0, 0, r, false); self.b.push(0xb8 | r & 7); self.i32(0) }
        else { self.m(0, sf, &[0x8b], r, RBX, xo(n)) }
    }
    fn wr(&mut self, n: u32, r: u8, sp: bool) { if n != 31 || sp { self.m(0, true, &[0x89], r, RBX, xo(n)) } }
    fn save(&mut self) { self.e(&[0x9f, 0x0f, 0x90, 0xc0]); self.m(0x66, false, &[0x89], RAX, RBX, off!(flags)) }
    fn restore(&mut self) { self.m(0, false, &[0x0f, 0xb7], RAX, RBX, off!(flags)); self.e(&[0x04, 0x7f, 0x9e]) }
    fn jcc(&mut self, cc: u8) -> Lbl { self.e(&[0x0f, 0x80 | cc]); self.i32(0); Lbl(self.b.len()) }
    fn jmp(&mut self) -> Lbl { self.b.push(0xe9); self.i32(0); Lbl(self.b.len()) }
    fn here(&mut self, l: Lbl) { let d = (self.b.len() - l.0) as i32; self.b[l.0 - 4..l.0].copy_from_slice(&d.to_le_bytes()) }
    fn to_abs(&mut self, l: Lbl, t: usize) { let d = t as i64 - l.0 as i64; self.b[l.0 - 4..l.0].copy_from_slice(&(d as i32).to_le_bytes()) }
    fn guest(&mut self, l: Lbl, idx: i64, n: usize) {
        if idx < 0 || idx as usize >= n { let s = self.slow; self.to_abs(l, s) } else { self.fix.push((l.0 - 4, idx as usize)) }
    }
    fn callm(&mut self, d: i32) { self.m(0, false, &[0xff], 2, RBX, d) }
    fn ctx_arg(&mut self) { self.m(0, true, &[0x8d], RCX, RBX, -128) }
    /// Jump to the guest address in rax.
    fn dispatch(&mut self) {
        self.e(&[0x48, 0x89, 0xc1, 0x4c, 0x29, 0xe1, 0x4c, 0x39, 0xf9]); // mov rcx,rax; sub rcx,r12; cmp rcx,r15
        let l = self.jcc(3); let s = self.slow; self.to_abs(l, s);
        self.e(&[0x41, 0x8b, 0x4c, 0x0d, 0x00, 0x4c, 0x01, 0xf1, 0xff, 0xe1]); // mov ecx,[r13+rcx]; add rcx,r14; jmp rcx
    }
    fn prologue(&mut self) {
        // Offset 0 is the target of every zero table entry: leave translated code.
        self.slow = 0;
        self.ctx_arg(); self.e(&[0x48, 0x89, 0xc2]); self.callm(off!(h_ext));
        self.e(&[0x48, 0x85, 0xc0]); let x = self.jcc(4); self.dispatch();
        self.here(x); self.exit = self.b.len();
        self.m(0, true, &[0x8b], 4, RBX, off!(exit_rsp)); // mov rsp,[exit_rsp]
        self.e(&[0x48, 0x8b, 0x44, 0x24, 0x20]); self.m(0, true, &[0x89], RAX, RBX, off!(exit_rsp));
        self.e(&[0x48, 0x83, 0xc4, 0x28, 0x41, 0x5f, 0x41, 0x5e, 0x41, 0x5d, 0x41, 0x5c, 0x5f, 0x5e, 0x5d, 0x5b, 0xc3]);
        self.hle = self.b.len();
        self.ctx_arg(); self.callm(off!(h_hle)); self.rd(RAX, 30, true, false); self.dispatch();
        while self.b.len() < ENTER { self.b.push(0xcc) }
        assert_eq!(self.b.len(), ENTER);
        // extern "win64" fn enter(ctx, guest_pc)
        self.e(&[0x53, 0x55, 0x56, 0x57, 0x41, 0x54, 0x41, 0x55, 0x41, 0x56, 0x41, 0x57, 0x48, 0x83, 0xec, 0x28]);
        self.e(&[0x48, 0x8d, 0x99, 0x80, 0, 0, 0]); // lea rbx,[rcx+128]
        self.m(0, true, &[0x8b], RAX, RBX, off!(exit_rsp)); self.e(&[0x48, 0x89, 0x44, 0x24, 0x20]);
        self.m(0, true, &[0x89], 4, RBX, off!(exit_rsp));
        for (r, o) in [(12, off!(base)), (13, off!(table)), (14, off!(code)), (15, off!(span))] { self.m(0, true, &[0x8b], r, RBX, o) }
        self.e(&[0x48, 0x89, 0xd0]); self.dispatch();
    }

    /// Translate a whole text section placed at guest offset `at`. Returns host offsets per word.
    pub fn module(&mut self, words: &[u32], at: u32, hooks: &HashMap<usize, u32>) -> Vec<u32> {
        let mut map = Vec::with_capacity(words.len());
        for i in 0..words.len() {
            map.push(self.b.len() as u32);
            if let Some(&id) = hooks.get(&i) { self.movi(RDX, id as u64); let l = self.jmp(); let h = self.hle; self.to_abs(l, h) }
            self.insn(words, i, at + 4 * i as u32);
        }
        let l = self.jmp(); self.to_abs(l, 0);
        for (p, t) in std::mem::take(&mut self.fix) {
            let d = map[t] as i64 - (p as i64 + 4);
            self.b[p..p + 4].copy_from_slice(&(d as i32).to_le_bytes());
        }
        map
    }

    fn interp(&mut self, w: u32, pc: u32) {
        *self.fallback.entry(w & 0xffe0fc00).or_default() += 1;
        self.ctx_arg(); self.movi(RDX, w as u64); self.movi(8, pc as u64); self.callm(off!(h_interp));
    }
    /// After a flag-setting instruction whose host flags are still live: fold the consumer.
    fn fuse(&mut self, ws: &[u32], i: usize) {
        self.save();
        let Some(&w) = ws.get(i + 1) else { return };
        if w & 0xff000010 == 0x54000000 && w & 15 < 14 {
            let l = self.jcc(CC[(w & 15) as usize]); self.guest(l, i as i64 + 1 + sx(w >> 5 & 0x7ffff, 19) as i64, ws.len());
            let l = self.jmp(); self.guest(l, i as i64 + 2, ws.len());
        } else if w & 0x3fe00800 == 0x1a800000 {
            self.csel(w); let l = self.jmp(); self.guest(l, i as i64 + 2, ws.len());
        }
    }
    fn csel(&mut self, w: u32) {
        let sf = w >> 31 != 0; let (inv, inc) = (w >> 30 & 1 != 0, w >> 10 & 1 != 0);
        self.rd(RAX, w >> 5 & 31, sf, false); self.rd(RCX, w >> 16 & 31, sf, false);
        if inv { self.r(0, sf, &[0xf7], 2, RCX) }
        if inc { self.m(0, sf, &[0x8d], RCX, RCX, 1) }
        let cc = w >> 12 & 15;
        if cc < 14 { self.r(0, sf, &[0x0f, 0x40 | CC[cc as usize] ^ 1], RAX, RCX) }
        self.wr(w & 31, RAX, false);
    }
    fn shift(&mut self, sf: bool, r: u8, ty: u32, n: u32) {
        if n != 0 { self.r(0, sf, &[0xc1], [4, 5, 7, 1][ty as usize], r); self.b.push(n as u8) }
    }
    fn mem_barrier(&mut self) { self.e(&[0xf0, 0x83, 0x0c, 0x24, 0x00]) } // lock or dword [rsp],0

    fn insn(&mut self, ws: &[u32], i: usize, pc: u32) {
        let w = ws[i];
        let ok = match w >> 25 & 15 {
            8 | 9 => self.dp_imm(ws, i, pc),
            10 | 11 => self.branch(ws, i, pc),
            4 | 6 | 12 | 14 => self.ldst(w, pc),
            5 | 13 => self.dp_reg(ws, i),
            7 | 15 => self.fp(ws, i),
            _ => false,
        };
        if !ok {
            let mut c = a64::Ctx::new();
            let known = match w >> 25 & 15 { 5 | 7 | 13 | 15 => unsafe { a64::interp::exec(&mut c, w) },
                4 | 6 | 12 | 14 => w & 0xbe000000 == 0x0c000000 || excl_pair(w), _ => false };
            if !known { self.undefined += 1 }
            self.interp(w, pc);
        }
    }

    fn dp_imm(&mut self, ws: &[u32], i: usize, pc: u32) -> bool {
        let w = ws[i]; let (sf, rd, rn) = (w >> 31 != 0, w & 31, w >> 5 & 31);
        match w >> 23 & 7 {
            0 | 1 => {
                let imm = sx((w >> 5 & 0x7ffff) << 2 | w >> 29 & 3, 21) as i64;
                let t = if sf { (pc & !0xfff) as i64 + (imm << 12) } else { pc as i64 + imm };
                if t as i32 as i64 != t { return false }
                self.m(0, true, &[0x8d], RAX, 12, t as i32); self.wr(rd, RAX, false);
            }
            2 => {
                let imm = (w >> 10 & 0xfff) << (12 * (w >> 22 & 1)); let (sub, s) = (w >> 30 & 1 != 0, w >> 29 & 1 != 0);
                self.rd(RAX, rn, sf, true);
                self.alui(sf, if sub { 5 } else { 0 }, RAX, imm as u64);
                self.wr(rd, RAX, !s);
                if s { if !sub { self.b.push(0xf5) } self.fuse(ws, i) }
            }
            4 => {
                let op = w >> 29 & 3; if !sf && w >> 22 & 1 != 0 { return false }
                let Some(v) = bitmask(w >> 22 & 1, w >> 16 & 63, w >> 10 & 63) else { return false };
                let v = if sf { v } else { v as u32 as u64 };
                self.rd(RAX, rn, sf, false);
                self.alui(sf, [4, 1, 6, 4][op as usize], RAX, v);
                self.wr(rd, RAX, op != 3);
                if op == 3 { self.b.push(0xf9); self.fuse(ws, i) }
            }
            5 => {
                let (hw, imm) = ((w >> 21 & 3) * 16, (w >> 5 & 0xffff) as u64); if !sf && hw > 16 { return false }
                match w >> 29 & 3 {
                    0 | 2 => { let v = imm << hw; let v = if w >> 30 & 1 == 0 { !v } else { v };
                        self.movi(RAX, if sf { v } else { v as u32 as u64 }) }
                    3 => { self.rd(RAX, rd, sf, false); self.shift(sf, RAX, 3, hw);
                        self.e(&[0x66, 0xb8]); self.e(&(imm as u16).to_le_bytes());
                        if hw != 0 { self.r(0, sf, &[0xc1], 0, RAX); self.b.push(hw as u8) } }
                    _ => return false,
                }
                self.wr(rd, RAX, false);
            }
            6 => {
                let (n, r, s, op) = (w >> 22 & 1, w >> 16 & 63, w >> 10 & 63, w >> 29 & 3); let sz = if sf { 64 } else { 32 };
                if op == 3 || (n != 0) != sf || r >= sz || s >= sz { return false }
                self.rd(RAX, rn, sf, false);
                self.shift(sf, RAX, 0, sz - 1 - s);
                self.shift(sf, RAX, if op == 0 { 2 } else { 1 }, if s >= r { sz - 1 - s + r } else { r - 1 - s });
                if op == 1 {
                    let (len, lsb) = if s >= r { (s - r + 1, 0) } else { (s + 1, sz - r) };
                    let m = (if len == 64 { !0 } else { (1u64 << len) - 1 }) << lsb;
                    self.rd(RCX, rd, sf, false);
                    self.alui(sf, 4, RCX, if sf { !m } else { !m as u32 as u64 });
                    self.r(0, sf, &[0x09], RCX, RAX);
                } else if sz - 1 - s + r == 0 && !sf { self.r(0, false, &[0x89], RAX, RAX) }
                self.wr(rd, RAX, false);
            }
            7 => {
                if w >> 29 & 3 != 0 || w >> 21 & 1 != 0 || (!sf && w >> 15 & 1 != 0) { return false }
                self.rd(RAX, w >> 16 & 31, sf, false); self.rd(RCX, rn, sf, false);
                let n = w >> 10 & 63; if n != 0 { self.r(0, sf, &[0x0f, 0xac], RCX, RAX); self.b.push(n as u8) }
                self.wr(rd, RAX, false);
            }
            _ => return false,
        }
        true
    }

    fn dp_reg(&mut self, ws: &[u32], i: usize) -> bool {
        let w = ws[i]; let (sf, rd, rn, rm) = (w >> 31 != 0, w & 31, w >> 5 & 31, w >> 16 & 31);
        let op = w >> 29 & 3;
        if w >> 28 & 1 == 0 {
            if w >> 24 & 1 == 0 { // logical, shifted
                let n = w >> 10 & 63; if !sf && n > 31 { return false }
                self.rd(RCX, rm, sf, false); self.shift(sf, RCX, w >> 22 & 3, n);
                if w >> 21 & 1 != 0 { self.r(0, sf, &[0xf7], 2, RCX) }
                if op == 1 && rn == 31 { self.wr(rd, RCX, false); return true }
                self.rd(RAX, rn, sf, false); self.r(0, sf, &[[0x21, 0x09, 0x31, 0x21][op as usize]], RCX, RAX);
                self.wr(rd, RAX, false);
                if op == 3 { self.b.push(0xf9); self.fuse(ws, i) }
                return true;
            }
            let (sub, s) = (op & 2 != 0, op & 1 != 0); let mut sp = false;
            if w >> 21 & 1 == 0 {
                let n = w >> 10 & 63; if w >> 22 & 3 == 3 || !sf && n > 31 { return false }
                self.rd(RCX, rm, sf, false); self.shift(sf, RCX, w >> 22 & 3, n);
            } else {
                if w >> 22 & 3 != 0 || w >> 10 & 7 > 4 { return false }
                self.rd(RCX, rm, true, false); self.extend(w >> 13 & 7, RCX); self.shift(true, RCX, 0, w >> 10 & 7); sp = true;
            }
            self.rd(RAX, rn, sf, sp); self.r(0, sf, &[if sub { 0x29 } else { 0x01 }], RCX, RAX);
            self.wr(rd, RAX, sp && !s);
            if s { if !sub { self.b.push(0xf5) } self.fuse(ws, i) }
            return true;
        }
        match w >> 21 & 15 {
            0 if w >> 10 & 63 == 0 => {
                self.rd(RCX, rn, sf, false); self.rd(RDX, rm, sf, false); self.restore();
                if op & 2 == 0 { self.b.push(0xf5); self.r(0, sf, &[0x11], RDX, RCX); } else { self.r(0, sf, &[0x19], RDX, RCX) }
                self.wr(rd, RCX, false);
                if op & 1 != 0 { if op & 2 == 0 { self.b.push(0xf5) } self.fuse(ws, i) }
            }
            2 if op & 1 == 1 && w & 0x410 == 0 => {
                let cc = w >> 12 & 15; let mut skip = None;
                if cc < 14 { self.restore(); skip = Some(self.jcc(CC[cc as usize] ^ 1)) }
                self.rd(RAX, rn, sf, false);
                if w >> 11 & 1 != 0 { self.movi(RCX, rm as u64) } else { self.rd(RCX, rm, sf, false) }
                if op & 2 != 0 { self.r(0, sf, &[0x39], RCX, RAX) } else { self.r(0, sf, &[0x01], RCX, RAX); self.b.push(0xf5) }
                self.save();
                if let Some(l) = skip {
                    let e = self.jmp(); self.here(l);
                    self.m(0x66, false, &[0xc7], 0, RBX, off!(flags)); self.e(&pack_nzcv(w & 15).to_le_bytes()); self.here(e);
                }
            }
            4 if op & 1 == 0 && w >> 11 & 1 == 0 => { if w >> 12 & 15 < 14 { self.restore() } self.csel(w) }
            6 if op == 0 => {
                let o = w >> 10 & 63;
                match o {
                    2 | 3 => {
                        self.rd(RCX, rm, sf, false); self.rd(RAX, rn, sf, false);
                        self.r(0, sf, &[0x85], RCX, RCX); let nz = self.jcc(5); self.movi(RAX, 0); let z = self.jmp(); self.here(nz);
                        if o == 2 { self.movi(RDX, 0); self.r(0, sf, &[0xf7], 6, RCX) } else {
                            self.r(0, sf, &[0x83], 7, RCX); self.b.push(0xff); let d = self.jcc(5);
                            self.r(0, sf, &[0xf7], 3, RAX); let e = self.jmp(); self.here(d);
                            self.rex(0, sf, 0, 0, 0, false); self.b.push(0x99); self.r(0, sf, &[0xf7], 7, RCX); self.here(e);
                        }
                        self.here(z);
                    }
                    8..=11 => { self.rd(RAX, rn, sf, false); self.rd(RCX, rm, false, false); self.r(0, sf, &[0xd3], [4, 5, 7, 1][o as usize - 8], RAX) }
                    _ => return false,
                }
                self.wr(rd, RAX, false);
            }
            6 if op == 2 && rm == 0 => {
                self.rd(RAX, rn, sf, false);
                match w >> 10 & 63 {
                    1 => { let m = if sf { 0x00ff00ff00ff00ffu64 } else { 0x00ff00ff }; // REV16
                        self.r(0, sf, &[0x89], RAX, RCX); self.shift(sf, RAX, 1, 8); self.shift(sf, RCX, 0, 8);
                        self.alui(sf, 4, RAX, m); self.alui(sf, 4, RCX, if sf { !m } else { !m as u32 as u64 }); self.r(0, sf, &[0x09], RCX, RAX) }
                    2 if sf => { self.e(&[0x48, 0x0f, 0xc8]); self.shift(true, RAX, 3, 32) }
                    2 => self.e(&[0x0f, 0xc8]),
                    3 if sf => self.e(&[0x48, 0x0f, 0xc8]),
                    4 => { self.movi(RCX, if sf { 127 } else { 63 }); self.r(0, sf, &[0x0f, 0xbd], RAX, RAX); self.r(0, sf, &[0x0f, 0x44], RAX, RCX);
                        self.alui(false, 6, RAX, if sf { 63 } else { 31 }) }
                    _ => return false,
                }
                self.wr(rd, RAX, false);
            }
            8..=15 if op == 0 => {
                let (o, sub, ra) = (w >> 21 & 7, w >> 15 & 1 != 0, w >> 10 & 31);
                match o {
                    0 => { self.rd(RAX, rn, sf, false); self.rd(RCX, rm, sf, false); self.r(0, sf, &[0x0f, 0xaf], RAX, RCX) }
                    1 | 5 if sf => { self.rd(RAX, rn, false, false); self.rd(RCX, rm, false, false);
                        if o == 1 { self.r(0, true, &[0x63], RAX, RAX); self.r(0, true, &[0x63], RCX, RCX) }
                        self.r(0, true, &[0x0f, 0xaf], RAX, RCX) }
                    2 | 6 if sf && !sub => { self.rd(RAX, rn, true, false); self.rd(RCX, rm, true, false);
                        self.r(0, true, &[0xf7], if o == 2 { 5 } else { 4 }, RCX); self.wr(rd, RDX, false); return true }
                    _ => return false,
                }
                if sub { self.rd(RCX, ra, sf, false); self.r(0, sf, &[0x29], RAX, RCX); self.wr(rd, RCX, false) }
                else { if ra != 31 { self.m(0, sf, &[0x03], RAX, RBX, xo(ra)) } self.wr(rd, RAX, false) }
            }
            _ => return false,
        }
        true
    }
    fn extend(&mut self, o: u32, r: u8) {
        match o { 0 => self.r(0, false, &[0x0f, 0xb6], r, r), 1 => self.r(0, false, &[0x0f, 0xb7], r, r), 2 => self.r(0, false, &[0x89], r, r),
            4 => self.r(0, true, &[0x0f, 0xbe], r, r), 5 => self.r(0, true, &[0x0f, 0xbf], r, r), 6 => self.r(0, true, &[0x63], r, r), _ => {} }
    }

    fn branch(&mut self, ws: &[u32], i: usize, pc: u32) -> bool {
        let w = ws[i]; let n = ws.len(); let ix = i as i64;
        match w >> 26 {
            0x05 | 0x25 => {
                if w >> 31 != 0 { self.m(0, true, &[0x8d], RAX, 12, pc as i32 + 4); self.wr(30, RAX, false) }
                let l = self.jmp(); self.guest(l, ix + sx(w & 0x3ffffff, 26) as i64, n); return true;
            }
            _ => {}
        }
        if w & 0xff000010 == 0x54000000 {
            let t = ix + sx(w >> 5 & 0x7ffff, 19) as i64;
            let l = if w & 15 < 14 { self.restore(); self.jcc(CC[(w & 15) as usize]) } else { self.jmp() };
            self.guest(l, t, n); return true;
        }
        if w & 0x7e000000 == 0x34000000 {
            let sf = w >> 31 != 0; self.rd(RAX, w & 31, sf, false); self.r(0, sf, &[0x85], RAX, RAX);
            let l = self.jcc(4 | (w >> 24 & 1) as u8); self.guest(l, ix + sx(w >> 5 & 0x7ffff, 19) as i64, n); return true;
        }
        if w & 0x7e000000 == 0x36000000 {
            let b = (w >> 31) << 5 | w >> 19 & 31; self.rd(RAX, w & 31, true, false);
            self.r(0, b > 31, &[0x0f, 0xba], 4, RAX); self.b.push(b as u8);
            let l = self.jcc(3 ^ (w >> 24 & 1) as u8 ^ 0); self.guest(l, ix + sx(w >> 5 & 0x3fff, 14) as i64, n); return true;
        }
        if w & 0xff9ffc1f == 0xd61f0000 && w >> 21 & 3 != 3 {
            self.rd(RAX, w >> 5 & 31, true, false);
            if w >> 21 & 3 == 1 { self.m(0, true, &[0x8d], RDX, 12, pc as i32 + 4); self.wr(30, RDX, false) }
            self.dispatch(); return true;
        }
        if w & 0xffe0001f == 0xd4000001 { self.ctx_arg(); self.movi(RDX, (w >> 5 & 0xffff) as u64); self.callm(off!(h_svc)); return true }
        if w & 0xfffff01f == 0xd503201f { if w >> 5 & 0x7f == 1 { self.e(&[0xf3, 0x90]) } return true } // hints
        if w & 0xfffff01f == 0xd503301f { match w >> 5 & 7 { 2 => { self.m(0, true, &[0xc7], 0, RBX, off!(excl_addr)); self.i32(0) } 4 | 5 => self.mem_barrier(), _ => {} } return true }
        if w & 0xfff00000 == 0xd5300000 || w & 0xfff00000 == 0xd5100000 {
            let (rd, reg, read) = (w & 31, w >> 5 & 0x7fff, w >> 21 & 1 != 0);
            let slot = match reg { 0x5e82 => off!(tpidr), 0x5e83 => off!(tls), 0x5a20 => off!(fpcr), 0x5a21 => off!(fpsr), _ => 0 };
            if slot != 0 {
                if read { self.m(0, true, &[0x8b], RAX, RBX, slot); self.wr(rd, RAX, false) } else { self.rd(RAX, rd, true, false); self.m(0, true, &[0x89], RAX, RBX, slot) }
                return true;
            }
            if read && reg == 0x5801 { self.movi(RAX, 0x8444c004); self.wr(rd, RAX, false); return true } // CTR_EL0
            if read && reg == 0x5807 { self.movi(RAX, 4); self.wr(rd, RAX, false); return true } // DCZID_EL0
            return false; // counters and NZCV: runtime helper
        }
        if w & 0xfff80000 == 0xd5080000 {
            if w & 0xffffffe0 == 0xd50b7420 { // DC ZVA, 64 bytes
                self.rd(RDX, w & 31, true, false); self.alui(true, 4, RDX, !63); self.r(0, false, &[0x0f, 0x57], 0, 0);
                for k in 0..4 { self.m(0, false, &[0x0f, 0x11], 0, RDX, 16 * k) }
            }
            return true; // other cache maintenance is a no-op
        }
        false
    }

    fn ldst(&mut self, w: u32, _pc: u32) -> bool {
        let (rt, rn, rt2) = (w & 31, w >> 5 & 31, w >> 10 & 31); let v = w >> 26 & 1 != 0;
        match w >> 28 & 3 {
            0 if !v && w >> 24 & 1 == 0 => return self.excl(w),
            1 if w >> 24 & 1 == 0 => { // literal
                self.m(0, true, &[0x8d], RDX, 12, _pc as i32 + (sx(w >> 5 & 0x7ffff, 19) << 2));
                let o = w >> 30;
                if v { if o == 3 { return false } self.vload(2 + o, 0, 0); self.vsave(rt, 0) }
                else if o != 3 { self.load([2, 3, 2][o as usize], if o == 2 { 2 } else { 1 }, 0); self.wr(rt, RAX, false) }
            }
            2 => {
                let (opc, l, mode) = (w >> 30, w >> 22 & 1 != 0, w >> 23 & 3);
                if opc == 3 || !v && opc == 1 && (!l || mode == 0) { return false }
                let scale = if v { 2 + opc } else { 2 + (opc >> 1) };
                let imm = sx(w >> 15 & 127, 7) << scale;
                self.rd(RDX, rn, true, true);
                if mode & 1 != 0 { if mode == 3 && imm != 0 { self.m(0, true, &[0x8d], RDX, RDX, imm) } }
                let d = if mode & 1 != 0 { 0 } else { imm }; let step = 1i32 << scale;
                if v {
                    if l { self.vload(scale, 0, d); self.vload(scale, 1, d + step); self.vsave(rt, 0); self.vsave(rt2, 1) }
                    else { self.vget(rt, 0); self.vget(rt2, 1); self.vstore(scale, 0, d); self.vstore(scale, 1, d + step) }
                } else if l {
                    let o = if opc == 1 { 2 } else { 1 };
                    self.load(scale, o, d); self.r(0, true, &[0x89], RAX, RCX); self.load(scale, o, d + step);
                    if mode & 1 != 0 { self.wb(rn, mode, imm) }
                    self.wr(rt, RCX, false); self.wr(rt2, RAX, false); return true;
                } else {
                    self.rd(RAX, rt, true, false); self.rd(RCX, rt2, true, false);
                    self.store(scale, RAX, d); self.store(scale, RCX, d + step);
                }
                if mode & 1 != 0 { self.wb(rn, mode, imm) }
            }
            3 => {
                let (mut size, opc) = (w >> 30, w >> 22 & 3);
                if v { if opc & 2 != 0 { if size != 0 { return false } size = 4 } }
                else if size == 3 && opc >= 2 {
                    if opc == 2 && (w >> 24 & 1 != 0 || w >> 21 & 1 != 0 || w >> 10 & 3 == 0) { return true } return false // PRFM
                } else if size == 2 && opc == 3 { return false }
                let load = if v { opc & 1 != 0 } else { opc != 0 };
                let (mut d, mut mode, mut imm) = (0, 0, 0);
                self.rd(RDX, rn, true, true);
                if w >> 24 & 1 != 0 { d = ((w >> 10 & 0xfff) << size) as i32 }
                else if w >> 21 & 1 == 0 {
                    imm = sx(w >> 12 & 0x1ff, 9);
                    match w >> 10 & 3 { 0 | 2 => d = imm, 1 => mode = 1, _ => { mode = 3; self.m(0, true, &[0x8d], RDX, RDX, imm) } }
                } else {
                    if w >> 10 & 3 != 2 || w >> 13 & 2 == 0 { return false }
                    self.rd(RCX, w >> 16 & 31, true, false); self.extend(w >> 13 & 7, RCX);
                    if w >> 12 & 1 != 0 { self.shift(true, RCX, 0, size) }
                    self.r(0, true, &[0x01], RCX, RDX);
                }
                if v { if load { self.vload(size, 0, d); self.vsave(rt, 0) } else { self.vget(rt, 0); self.vstore(size, 0, d) }
                    if mode != 0 { self.wb(rn, mode, imm) } }
                else if load { self.load(size, opc, d); if mode != 0 { self.wb(rn, mode, imm) } self.wr(rt, RAX, false) }
                else { self.rd(RAX, rt, true, false); self.store(size, RAX, d); if mode != 0 { self.wb(rn, mode, imm) } }
            }
            _ => return false,
        }
        true
    }
    /// Base write-back: rdx already holds the updated address for pre-index.
    fn wb(&mut self, rn: u32, mode: u32, imm: i32) { if mode == 1 { self.m(0, true, &[0x8d], RDX, RDX, imm) } self.wr(rn, RDX, true) }
    fn load(&mut self, size: u32, opc: u32, d: i32) {
        let s64 = opc == 2;
        match (size, opc) {
            (0, 1) => self.m(0, false, &[0x0f, 0xb6], RAX, RDX, d), (1, 1) => self.m(0, false, &[0x0f, 0xb7], RAX, RDX, d),
            (2, 1) => self.m(0, false, &[0x8b], RAX, RDX, d), (3, _) => self.m(0, true, &[0x8b], RAX, RDX, d),
            (0, _) => self.m(0, s64, &[0x0f, 0xbe], RAX, RDX, d), (1, _) => self.m(0, s64, &[0x0f, 0xbf], RAX, RDX, d),
            _ => self.m(0, true, &[0x63], RAX, RDX, d),
        }
    }
    fn store(&mut self, size: u32, r: u8, d: i32) {
        match size { 0 => self.m(0, false, &[0x88], r, RDX, d), 1 => self.m(0x66, false, &[0x89], r, RDX, d), 2 => self.m(0, false, &[0x89], r, RDX, d), _ => self.m(0, true, &[0x89], r, RDX, d) }
    }
    fn vget(&mut self, n: u32, x: u8) { self.m(0, false, &[0x0f, 0x10], x, RBX, vo(n)) }
    fn vsave(&mut self, n: u32, x: u8) { self.m(0, false, &[0x0f, 0x11], x, RBX, vo(n)) }
    fn vload(&mut self, size: u32, x: u8, d: i32) {
        match size { 0 | 1 => { self.m(0, false, &[0x0f, 0xb6 | size as u8], RAX, RDX, d); self.r(0x66, false, &[0x0f, 0x6e], x, RAX) }
            2 => self.m(0xf3, false, &[0x0f, 0x10], x, RDX, d), 3 => self.m(0xf3, false, &[0x0f, 0x7e], x, RDX, d), _ => self.m(0, false, &[0x0f, 0x10], x, RDX, d) }
    }
    fn vstore(&mut self, size: u32, x: u8, d: i32) {
        match size { 0 | 1 => { self.r(0x66, false, &[0x0f, 0x7e], x, RAX); self.store(size, RAX, d) }
            2 => self.m(0xf3, false, &[0x0f, 0x11], x, RDX, d), 3 => self.m(0x66, false, &[0x0f, 0xd6], x, RDX, d), _ => self.m(0, false, &[0x0f, 0x11], x, RDX, d) }
    }
    fn excl(&mut self, w: u32) -> bool {
        let (size, rs, rn, rt) = (w >> 30, w >> 16 & 31, w >> 5 & 31, w & 31);
        let (ord, load, pair, acq) = (w >> 23 & 1 != 0, w >> 22 & 1 != 0, w >> 21 & 1 != 0, w >> 15 & 1 != 0);
        if pair { return false }
        self.rd(RDX, rn, true, true);
        if ord { if load { self.load(size, 1, 0); self.wr(rt, RAX, false) } else { self.rd(RAX, rt, true, false); self.store(size, RAX, 0); if acq { self.mem_barrier() } } return true }
        if load {
            self.load(size, 1, 0); self.m(0, true, &[0x89], RDX, RBX, off!(excl_addr)); self.m(0, true, &[0x89], RAX, RBX, off!(excl_val)); self.wr(rt, RAX, false);
        } else {
            self.movi(9, 1); // status
            self.m(0, true, &[0x3b], RDX, RBX, off!(excl_addr)); let no = self.jcc(5);
            self.m(0, true, &[0x8b], RAX, RBX, off!(excl_val)); self.rd(RCX, rt, true, false);
            self.b.push(0xf0);
            match size { 0 => self.m(0, false, &[0x0f, 0xb0], RCX, RDX, 0), 1 => { self.b.pop(); self.b.push(0x66); self.b.push(0xf0); self.m(0, false, &[0x0f, 0xb1], RCX, RDX, 0) }
                _ => self.m(0, size == 3, &[0x0f, 0xb1], RCX, RDX, 0) }
            let f = self.jcc(5); self.movi(9, 0); self.here(f); self.here(no);
            self.m(0, true, &[0xc7], 0, RBX, off!(excl_addr)); self.i32(0);
            self.wr(rs, 9, false);
        }
        true
    }

    fn fp(&mut self, ws: &[u32], i: usize) -> bool {
        let w = ws[i]; let (rd, rn, rm) = (w & 31, w >> 5 & 31, w >> 16 & 31); let q = w >> 30 & 1 != 0;
        if w & 0x7f200000 == 0x1e200000 && w >> 22 & 3 < 2 || w & 0xfffe_fc00 == 0x9eae0000 {
            let dbl = w >> 22 & 1 != 0; let p = if dbl { 0xf2 } else { 0xf3 }; let sf = w >> 31 != 0;
            if w >> 10 & 63 == 0 {
                let l = (w >> 16 & 31, w >> 22 & 3);
                match l {
                    (6, 0) if !sf => { self.m(0, false, &[0x8b], RAX, RBX, vo(rn)); self.wr(rd, RAX, false) }
                    (6, 1) if sf => { self.m(0, true, &[0x8b], RAX, RBX, vo(rn)); self.wr(rd, RAX, false) }
                    (14, 2) if sf => { self.m(0, true, &[0x8b], RAX, RBX, vo(rn) + 8); self.wr(rd, RAX, false) }
                    (15, 2) if sf => { self.rd(RAX, rn, true, false); self.m(0, true, &[0x89], RAX, RBX, vo(rd) + 8) }
                    (7, 0) if !sf => { self.rd(RAX, rn, false, false); self.r(0x66, false, &[0x0f, 0x6e], 0, RAX); self.vsave(rd, 0) }
                    (7, 1) if sf => { self.rd(RAX, rn, true, false); self.r(0x66, true, &[0x0f, 0x6e], 0, RAX); self.vsave(rd, 0) }
                    (2, _) | (3, _) if l.1 < 2 && !(l.0 == 3 && sf) => {
                        self.rd(RAX, rn, sf, false); self.r(0, false, &[0x0f, 0x57], 0, 0);
                        self.r(p, sf || l.0 == 3, &[0x0f, 0x2a], 0, RAX); self.vsave(rd, 0);
                    }
                    (24, _) | (25, _) if l.1 < 2 => { // FCVTZS/FCVTZU, out of range goes to the interpreter
                        let u = l.0 == 25; self.vget(rn, 0); self.r(p, sf || u, &[0x0f, 0x2c], RAX, 0);
                        let bad = if u && !sf { self.r(0, true, &[0x89], RAX, RCX); self.shift(true, RCX, 1, 32); self.jcc(5) }
                            else if u { self.r(0, true, &[0x85], RAX, RAX); self.jcc(8) }
                            else { self.r(0, sf, &[0x89], RAX, RCX); self.r(0, sf, &[0x83], 5, RCX); self.b.push(1); self.jcc(0) };
                        self.wr(rd, RAX, false); let done = self.jmp(); self.here(bad); self.interp(w, 0); self.here(done);
                    }
                    _ => return false,
                }
                return true;
            }
            if sf || w >> 22 & 3 > 1 { return false }
            let ld = |e: &mut Emit, x: u8, n: u32| if dbl { e.m(0xf3, false, &[0x0f, 0x7e], x, RBX, vo(n)) } else { e.m(0xf3, false, &[0x0f, 0x10], x, RBX, vo(n)) };
            match w >> 10 & 3 {
                2 => { let o = match w >> 12 & 15 { 0 => 0x59, 1 => 0x5e, 2 => 0x58, 3 => 0x5c, _ => return false };
                    ld(self, 0, rn); self.m(p, false, &[0x0f, o], 0, RBX, vo(rm)); self.vsave(rd, 0) }
                3 => { let cc = w >> 12 & 15; if cc < 14 { self.restore() }
                    ld(self, 0, rn); if cc < 14 { let l = self.jcc(CC[cc as usize]); ld(self, 0, rm); self.here(l) } self.vsave(rd, 0) }
                0 if w >> 12 & 1 == 1 && rn == 0 => { self.movi(RAX, fp_imm(w >> 13 & 255, dbl)); self.r(0x66, true, &[0x0f, 0x6e], 0, RAX); self.vsave(rd, 0) }
                0 if w >> 10 & 15 == 8 && w & 7 == 0 => {
                    for (r, n) in [(0u8, 0u32), (RCX, 8), (RDX, 6), (8, 3)] { self.movi(r, if r == 0 { pack_nzcv(2) } else { pack_nzcv(n) } as u64) }
                    if w & 8 != 0 { self.r(0, false, &[0x0f, 0x57], 1, 1) } else { ld(self, 1, rm) }
                    ld(self, 0, rn); self.r(if dbl { 0x66 } else { 0 }, false, &[0x0f, 0x2e], 0, 1);
                    self.r(0, false, &[0x0f, 0x42], RAX, RCX); self.r(0, false, &[0x0f, 0x44], RAX, RDX); self.r(0, false, &[0x0f, 0x4a], RAX, 8);
                    self.m(0x66, false, &[0x89], RAX, RBX, off!(flags));
                }
                0 if w >> 10 & 31 == 16 => match w >> 15 & 63 {
                    0 => { ld(self, 0, rn); self.vsave(rd, 0) }
                    o @ (1 | 2) => { self.m(0, dbl, &[0x8b], RAX, RBX, vo(rn)); self.r(0, dbl, &[0x0f, 0xba], if o == 1 { 6 } else { 7 }, RAX); self.b.push(if dbl { 63 } else { 31 });
                        self.r(0x66, true, &[0x0f, 0x6e], 0, RAX); self.vsave(rd, 0) }
                    3 => { ld(self, 0, rn); self.r(p, false, &[0x0f, 0x51], 0, 0); self.vsave(rd, 0) }
                    4 if dbl => { ld(self, 0, rn); self.r(0xf2, false, &[0x0f, 0x5a], 0, 0); self.r(0x66, false, &[0x0f, 0x7e], 0, RAX); self.r(0x66, false, &[0x0f, 0x6e], 0, RAX); self.vsave(rd, 0) }
                    5 if !dbl => { ld(self, 0, rn); self.r(0xf3, false, &[0x0f, 0x5a], 0, 0); self.r(0xf3, false, &[0x0f, 0x7e], 0, 0); self.vsave(rd, 0) }
                    _ => return false,
                },
                _ => return false,
            }
            return true;
        }
        // Common NEON
        if w & 0x9ff80400 == 0x0f000400 {
            let (op, cm) = (w >> 29 & 1, w >> 12 & 15); if cm < 12 && cm & 1 == 1 { return false }
            let v = simd_imm(op, cm, ((w >> 16 & 7) << 5 | w >> 5 & 31) as u64); let v = if op == 1 && cm < 14 { !v } else { v };
            self.movi(RAX, v); self.m(0, true, &[0x89], RAX, RBX, vo(rd));
            if !q && v != 0 { self.movi(RAX, 0) } self.m(0, true, &[0x89], RAX, RBX, vo(rd) + 8); return true;
        }
        let bin = match w & 0xbfe0fc00 {
            0x0e201c00 => (0, 0x54), 0x0ea01c00 => (0, 0x56), 0x2e201c00 => (0, 0x57), 0x0e601c00 => (0, 0x55),
            0x0e20d400 => (0, 0x58), 0x0ea0d400 => (0, 0x5c), 0x2e20dc00 => (0, 0x59), 0x2e20fc00 if q => (0, 0x5e),
            0x0e208400 => (0x66, 0xfc), 0x0e608400 => (0x66, 0xfd), 0x0ea08400 => (0x66, 0xfe), 0x0ee08400 if q => (0x66, 0xd4),
            0x2e208400 => (0x66, 0xf8), 0x2e608400 => (0x66, 0xf9), 0x2ea08400 => (0x66, 0xfa), 0x2ee08400 if q => (0x66, 0xfb),
            0x2e208c00 => (0x66, 0x74), 0x2e608c00 => (0x66, 0x75), 0x2ea08c00 => (0x66, 0x76),
            _ => (1, 0),
        };
        if bin.0 != 1 {
            let andn = w & 0xbfe0fc00 == 0x0e601c00; let (a, b) = if andn { (rm, rn) } else { (rn, rm) };
            if q { self.vget(a, 0); self.vget(b, 1) } else { self.m(0xf3, false, &[0x0f, 0x7e], 0, RBX, vo(a)); self.m(0xf3, false, &[0x0f, 0x7e], 1, RBX, vo(b)) }
            self.r(bin.0, false, &[0x0f, bin.1], 0, 1);
            if !q { self.r(0xf3, false, &[0x0f, 0x7e], 0, 0) } // 0 == 0 would set the upper half
            self.vsave(rd, 0); return true;
        }
        if w & 0xbf80f400 == 0x0f809000 && w >> 22 & 1 == 0 { // FMUL by element .2S/.4S
            let k = (w >> 11 & 1) << 1 | w >> 21 & 1; self.vget(rm, 1); self.r(0, false, &[0x0f, 0xc6], 1, 1); self.b.push(k as u8 * 0x55);
            if q { self.vget(rn, 0) } else { self.m(0xf3, false, &[0x0f, 0x7e], 0, RBX, vo(rn)) }
            self.r(0, false, &[0x0f, 0x59], 0, 1); if !q { self.r(0xf3, false, &[0x0f, 0x7e], 0, 0) } self.vsave(rd, 0); return true;
        }
        if w & 0xbfe08400 == 0x0e000400 && rm & 15 != 0 {
            let sz = rm.trailing_zeros(); let idx = (rm >> (sz + 1)) as i32; let at = vo(rn) + (idx << sz);
            match (w >> 11 & 15, sz) {
                (0, 2) => { self.m(0xf3, false, &[0x0f, 0x10], 0, RBX, at); self.r(0, false, &[0x0f, 0xc6], 0, 0); self.b.push(0); if !q { self.r(0xf3, false, &[0x0f, 0x7e], 0, 0) } self.vsave(rd, 0) }
                (0 | 1, 3) if q => { if w >> 11 & 1 == 0 { self.m(0, true, &[0x8b], RAX, RBX, at) } else { self.rd(RAX, rn, true, false) } for k in [0, 8] { self.m(0, true, &[0x89], RAX, RBX, vo(rd) + k) } }
                (1, 2) => { self.rd(RAX, rn, false, false); self.r(0x66, false, &[0x0f, 0x6e], 0, RAX); self.r(0, false, &[0x0f, 0xc6], 0, 0); self.b.push(0); if !q { self.r(0xf3, false, &[0x0f, 0x7e], 0, 0) } self.vsave(rd, 0) }
                (7, _) => { match sz { 0 => self.m(0, false, &[0x0f, 0xb6], RAX, RBX, at), 1 => self.m(0, false, &[0x0f, 0xb7], RAX, RBX, at), _ => self.m(0, sz == 3, &[0x8b], RAX, RBX, at) } self.wr(rd, RAX, false) }
                (3, 2 | 3) if q => { self.rd(RAX, rn, sz == 3, false); self.m(0, sz == 3, &[0x89], RAX, RBX, vo(rd) + (idx << sz)) }
                _ => return false,
            }
            return true;
        }
        if w & 0xffe08400 == 0x6e000400 && rm & 3 == 0 && rm != 0 && rm & 12 != 0 { // INS element .S/.D
            let sz = rm.trailing_zeros(); let (di, si) = ((rm >> (sz + 1)) as i32, (w >> 11 & 15) as i32 >> sz);
            self.m(0, sz == 3, &[0x8b], RAX, RBX, vo(rn) + (si << sz)); self.m(0, sz == 3, &[0x89], RAX, RBX, vo(rd) + (di << sz)); return true;
        }
        if w & 0xffe0fc00 == 0x5e000400 && rm & 3 == 0 && rm != 0 { // DUP scalar .S/.D
            let sz = rm.trailing_zeros(); if sz > 3 { return false } let at = vo(rn) + (((rm >> (sz + 1)) as i32) << sz);
            if sz == 2 { self.m(0xf3, false, &[0x0f, 0x10], 0, RBX, at) } else { self.m(0xf3, false, &[0x0f, 0x7e], 0, RBX, at) } self.vsave(rd, 0); return true;
        }
        false
    }
}
pub fn excl_pair(w: u32) -> bool { w & 0xbfa00000 == 0x88200000 }
const ENTER: usize = 128;

/// Everything the runtime needs to run the translated modules.
pub struct Output { pub code: Vec<u8>, pub map: Vec<u8>, pub hooks: String }
impl Output { pub fn files(&self) -> [(&'static str, &[u8]); 3] { [("code.bin", &self.code), ("map.bin", &self.map), ("hooks.txt", self.hooks.as_bytes())] } }
/// Translates the game's four modules. `rules` is hooks.txt; `step` hears how many modules are done and a summary of the last one.
pub fn translate(exefs: &std::path::Path, rules: &str, step: &mut dyn FnMut(usize, &str)) -> Result<Output, String> {
    let rules: Vec<&str> = rules.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
    let glob = |p: &str, s: &str| match p.strip_suffix('*') { Some(p) => s.starts_with(p), None => p == s };
    let (mut names, mut e, mut map, mut at): (Vec<String>, _, Vec<u8>, _) = (vec![], Emit::new(), vec![], 0usize);
    for (k, name) in ["rtld", "main", "subsdk0", "sdk"].into_iter().enumerate() {
        let n = a64::nso::Nso::load(&exefs.join(name)).map_err(|x| format!("{name}: {x}"))?;
        let words: Vec<u32> = (0..n.text / 4).map(|i| n.word(4 * i)).collect();
        let mut hooks = std::collections::HashMap::new();
        if name == "sdk" {
            for s in n.symbols().into_iter().filter(|s| s.defined && s.func) {
                let hit = rules.iter().fold(false, |h, r| match r.strip_prefix('!') { Some(r) => h && !glob(r, &s.name), None => h || glob(r, &s.name) });
                if hit { let id = names.len() as u32; hooks.entry(s.value as usize / 4).or_insert_with(|| { names.push(s.name); id }); }
            }
        }
        for r in &rules { if let Some(o) = r.strip_prefix(&format!("{name}+0x")) { // by address, for functions without a symbol
            hooks.insert(usize::from_str_radix(o, 16).map_err(|_| r.to_string())? / 4, names.len() as u32); names.push(r.to_string()) } }
        let (u, len) = (e.undefined, e.b.len()); let m = e.module(&words, at as u32, &hooks);
        for v in [at as u32, words.len() as u32] { map.extend(v.to_le_bytes()) } map.extend(n.build_id);
        for x in m { map.extend(x.to_le_bytes()) }
        step(k + 1, &format!("{name:8} base={at:#09x} instr={:8} x86={:9} bytes  untranslated={} hooks={}", words.len(), e.b.len() - len, e.undefined - u, hooks.len()));
        at += n.span();
    }
    let mut f: Vec<_> = e.fallback.iter().collect(); f.sort_by_key(|x| (std::cmp::Reverse(x.1), x.0));
    step(4, &format!("interpreted: {} instructions, {} forms; most common: {}", f.iter().map(|x| *x.1 as usize).sum::<usize>(), f.len(), f.iter().take(12).map(|x| format!("{:08x}:{}", x.0, x.1)).collect::<Vec<_>>().join(" ")));
    Ok(Output { code: e.b, map, hooks: names.join("\n") })
}

