//! NSO0 loader (LZ4 block decompression, symbols).
use std::{collections::HashMap, io, path::Path};
pub struct Nso {
    pub image: Vec<u8>,
    pub text: usize,
    pub ro: (usize, usize),
    pub data: (usize, usize),
    pub bss: usize,
    pub build_id: [u8; 32],
}
pub struct Sym { pub name: String, pub value: u64, pub defined: bool, pub func: bool }

fn lz4(s: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut o = Vec::with_capacity(size);
    let mut i = 0;
    while i < s.len() {
        let t = s[i] as usize; i += 1;
        let mut l = t >> 4;
        if l == 15 { loop { let b = *s.get(i)? as usize; i += 1; l += b; if b != 255 { break } } }
        o.extend_from_slice(s.get(i..i + l)?); i += l;
        if i >= s.len() { break }
        let off = s[i] as usize | (*s.get(i + 1)? as usize) << 8; i += 2;
        let mut m = t & 15;
        if m == 15 { loop { let b = *s.get(i)? as usize; i += 1; m += b; if b != 255 { break } } }
        if off == 0 || off > o.len() || o.len() + m + 4 > size { return None }
        for _ in 0..m + 4 { o.push(o[o.len() - off]) }
    }
    (o.len() == size).then_some(o)
}
pub fn r32(d: &[u8], o: usize) -> usize { u32::from_le_bytes(d[o..o + 4].try_into().unwrap()) as usize }
pub fn r64(d: &[u8], o: usize) -> u64 { u64::from_le_bytes(d[o..o + 8].try_into().unwrap()) }

impl Nso {
    pub fn load(p: &Path) -> io::Result<Nso> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {m}", p.display()));
        let d = std::fs::read(p).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.display())))?;
        if d.len() < 0x100 || &d[..4] != b"NSO0" { return Err(bad("not an NSO0 file")) }
        let flags = r32(&d, 12);
        let seg = |i: usize| (r32(&d, 16 + 16 * i), r32(&d, 20 + 16 * i), r32(&d, 24 + 16 * i));
        let mut image = vec![0; (0..3).map(|i| seg(i).1 + seg(i).2).max().unwrap()];
        for i in 0..3 {
            let (f, m, s) = seg(i);
            let c = r32(&d, 0x60 + 4 * i);
            let raw = d.get(f..f + c).ok_or_else(|| bad("truncated"))?;
            if flags >> i & 1 != 0 { image[m..m + s].copy_from_slice(&lz4(raw, s).ok_or_else(|| bad("invalid LZ4 data"))?) }
            else { image[m..m + s].copy_from_slice(&raw[..s]) }
        }
        Ok(Nso { image, text: seg(0).2, ro: (seg(1).1, seg(1).2), data: (seg(2).1, seg(2).2), bss: r32(&d, 0x3c),
            build_id: d[0x40..0x60].try_into().unwrap() })
    }
    /// Mapped size, page aligned, including bss.
    pub fn span(&self) -> usize { (self.data.0 + self.data.1 + self.bss + 0xfff) & !0xfff }
    pub fn word(&self, off: usize) -> u32 { r32(&self.image, off) as u32 }
    pub fn dynamic(&self) -> HashMap<u64, u64> {
        let m = r32(&self.image, 4);
        let mut p = (m as i64 + r32(&self.image, m + 4) as i32 as i64) as usize;
        let mut h = HashMap::new();
        while p + 16 <= self.image.len() {
            let (k, v) = (r64(&self.image, p), r64(&self.image, p + 8));
            if k == 0 { break }
            h.insert(k, v); p += 16;
        }
        h
    }
    pub fn symbols(&self) -> Vec<Sym> {
        let d = self.dynamic();
        let (Some(&st), Some(&sy), Some(&h)) = (d.get(&5), d.get(&6), d.get(&4)) else { return vec![] };
        (1..r32(&self.image, h as usize + 4)).map(|i| {
            let o = sy as usize + 24 * i;
            let n = st as usize + r32(&self.image, o);
            let e = n + self.image[n..].iter().position(|&b| b == 0).unwrap();
            Sym { name: String::from_utf8_lossy(&self.image[n..e]).into_owned(), value: r64(&self.image, o + 8),
                defined: self.image[o + 6] | self.image[o + 7] != 0, func: self.image[o + 4] & 15 == 2 }
        }).collect()
    }
}
