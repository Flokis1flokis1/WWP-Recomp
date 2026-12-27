//! Shared pieces: guest CPU context, NSO loader, and the fallback interpreter.
pub mod interp;
pub mod nso;

/// Guest CPU state. Translated code addresses it as [rbx + offset - 128].
#[repr(C, align(16))]
pub struct Ctx {
    pub x: [u64; 31],
    pub sp: u64,
    pub v: [u128; 32],
    /// Low byte = V, high byte = LAHF image with CF = !C.
    pub flags: u64,
    pub tls: u64,
    pub tpidr: u64,
    pub fpcr: u64,
    pub fpsr: u64,
    pub excl_addr: u64,
    pub excl_val: [u64; 2],
    pub h_interp: usize,
    pub h_ext: usize,
    pub h_svc: usize,
    pub h_hle: usize,
    pub exit_rsp: u64,
    pub base: u64,
    pub table: u64,
    pub code: u64,
    pub span: u64,
    pub thread: usize,
}
impl Ctx {
    pub fn new() -> Box<Ctx> { unsafe { Box::new(std::mem::zeroed()) } }
    pub fn nzcv(&self) -> u32 {
        let (v, f) = (self.flags & 1, self.flags >> 8);
        ((f >> 7 & 1) << 3 | (f >> 6 & 1) << 2 | (!f & 1) << 1 | v) as u32
    }
    pub fn set_nzcv(&mut self, n: u32) { self.flags = pack_nzcv(n) as u64 }
}
pub const fn pack_nzcv(n: u32) -> u16 {
    ((n & 1) | ((n >> 3 & 1) << 7 | (n >> 2 & 1) << 6 | 2 | (!(n >> 1) & 1)) << 8) as u16
}

/// AArch64 logical-immediate decoder.
pub fn bitmask(n: u32, immr: u32, imms: u32) -> Option<u64> {
    let v = n << 6 | (!imms & 0x3f);
    if v == 0 { return None }
    let len = 31 - v.leading_zeros();
    if len == 0 { return None }
    let size = 1u32 << len;
    let (s, r) = (imms & (size - 1), immr & (size - 1));
    if s == size - 1 { return None }
    let mut e = (1u64 << (s + 1)) - 1;
    let m = if size == 64 { !0 } else { (1u64 << size) - 1 };
    if r > 0 { e = (e >> r | e << (size - r)) & m }
    let mut sz = size;
    while sz < 64 { e |= e << sz; sz *= 2 }
    Some(e)
}

/// AdvSIMD modified immediate -> 64-bit pattern.
pub fn simd_imm(op: u32, cmode: u32, imm8: u64) -> u64 {
    let r32 = |x: u64| x | x << 32;
    let r16 = |x: u64| x * 0x0001_0001_0001_0001;
    match cmode >> 1 {
        0..=3 => r32(imm8 << (8 * (cmode >> 1))),
        4 | 5 => r16(imm8 << (8 * (cmode >> 1 & 1))),
        6 => r32(if cmode & 1 == 0 { imm8 << 8 | 0xff } else { imm8 << 16 | 0xffff }),
        _ => match (cmode & 1, op) {
            (0, 0) => imm8 * 0x0101_0101_0101_0101,
            (0, _) => (0..8).fold(0, |a, i| a | if imm8 >> i & 1 != 0 { 0xffu64 << (8 * i) } else { 0 }),
            (_, 0) => r32(fp_imm(imm8 as u32, false)),
            _ => fp_imm(imm8 as u32, true),
        },
    }
}
pub fn fp_imm(i: u32, double: bool) -> u64 {
    let (s, b, r) = ((i >> 7) as u64, (i >> 6 & 1) as u64, (i & 0x3f) as u64);
    if double { s << 63 | (b ^ 1) << 62 | (b * 0xff) << 54 | r << 48 }
    else { s << 31 | (b ^ 1) << 30 | (b * 0x1f) << 25 | r << 19 }
}
